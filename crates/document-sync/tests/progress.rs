use document_store::{Ram, STORE_BYTES, Store, digest};
use document_sync::{
    Direction, Fragment, Header, PACKET, Server, TransferProgress, WORK_BYTES, op, status,
};

struct Watch<'a> {
    store: Store<'a, Ram>,
    server: Server<'a>,
}

fn with_watch(test: impl FnOnce(&mut Watch)) {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut watch = Watch {
        store: Store::open(Ram::default(), &mut arena).unwrap(),
        server: Server::new(&mut work).unwrap(),
    };
    watch.connect();
    test(&mut watch);
}

impl Watch<'_> {
    fn connect(&mut self) {
        self.request(0, op::HELLO, &[], status::PENDING);
        assert_eq!(self.server.progress(), None);
        self.server.approve(true);
    }

    fn request(&mut self, seq: u32, op: u8, data: &[u8], expected: u8) {
        let header = Header::request(op, 17, seq);
        let mut frame = [0; PACKET];
        let before = self.server.progress();
        let mut part = 0;
        while let Some(packet) = header.packet(data, part, &mut frame) {
            self.server.receive(&mut self.store, packet, 0);
            if self.server.outgoing().is_none() {
                assert_eq!(self.server.progress(), before);
            }
            part += 1;
        }
        assert!(self.server.outgoing().is_some());
        while let Some(reply) = self.server.outgoing() {
            assert_eq!(Fragment::parse(reply).unwrap().header, header.reply(expected));
            self.server.sent();
        }
    }

    fn send(&mut self, seq: u32, op: u8, data: &[u8]) {
        self.request(seq, op, data, status::OK);
    }

    fn begin(&mut self, seq: u32, text: &[u8]) {
        let mut data = words(&[0, 0, text.len() as u32]);
        data.extend(digest(text));
        data.extend(b"Book");
        self.send(seq, op::BEGIN, &data);
    }

    fn offer(&mut self, seq: u32, index: u32, block: &[u8]) {
        let mut data = words(&[index, block.len() as u32]);
        data.extend(digest(block));
        self.send(seq, op::OFFER, &data);
    }

    fn check(
        &self,
        direction: Direction,
        bytes: u32,
        total: u32,
        transferred: u32,
        committed: bool,
    ) {
        assert_eq!(
            self.server.progress(),
            Some(TransferProgress {
                direction,
                bytes,
                total,
                transferred,
                committed,
            })
        );
    }
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_le_bytes()).collect()
}

#[test]
fn assembled_writes_count_once_and_commit_marks_publication() {
    with_watch(|watch| {
        let text = [b'x'; 800];
        watch.begin(1, &text);
        watch.offer(2, 0, &text);
        watch.check(Direction::Upload, 0, 800, 0, false);
        for _ in 0..2 {
            watch.send(3, op::WRITE, &text[..300]);
            watch.check(Direction::Upload, 300, 800, 300, false);
        }
        watch.send(4, op::WRITE, &text[300..]);
        watch.check(Direction::Upload, 800, 800, 800, false);
        watch.send(5, op::COMMIT, &[]);
        watch.check(Direction::Upload, 800, 800, 800, true);
        watch.send(6, op::CLOSE, &[]);
        assert_eq!(watch.server.progress(), None);
    });
}

#[test]
fn resume_keeps_verified_blocks_and_reused_offers_advance_without_writes() {
    with_watch(|watch| {
        watch.begin(1, b"abcxyzabc");
        watch.offer(2, 0, b"abc");
        watch.send(3, op::WRITE, b"abc");
        watch.offer(4, 1, b"xyz");
        watch.send(5, op::WRITE, b"xy");
        watch.check(Direction::Upload, 5, 9, 5, false);
        watch.server.tick(120_000);
        assert_eq!(watch.server.progress(), None);

        watch.connect();
        watch.begin(1, b"abcxyzabc");
        watch.check(Direction::Upload, 3, 9, 0, false);
        watch.offer(2, 1, b"xyz");
        watch.send(3, op::WRITE, b"xyz");
        watch.check(Direction::Upload, 6, 9, 3, false);
        watch.offer(4, 2, b"abc");
        watch.check(Direction::Upload, 9, 9, 3, false);
        watch.send(5, op::COMMIT, &[]);
        watch.check(Direction::Upload, 9, 9, 3, true);
    });
}

#[test]
fn complete_input_with_an_incorrect_document_hash_never_appears_committed() {
    with_watch(|watch| {
        watch.begin(1, b"abc");
        watch.offer(2, 0, b"xyz");
        watch.send(3, op::WRITE, b"xyz");
        watch.check(Direction::Upload, 3, 3, 3, false);
        watch.request(4, op::COMMIT, &[], status::CORRUPT);
        assert_eq!(watch.server.progress(), None);
        assert!(watch.store.is_empty());
    });
}

#[test]
fn abort_and_failed_integrity_checks_clear_progress() {
    with_watch(|watch| {
        watch.begin(1, b"abc");
        watch.send(2, op::ABORT, &[]);
        assert_eq!(watch.server.progress(), None);
        watch.begin(3, b"abc");
        watch.offer(4, 0, b"abc");
        watch.request(5, op::WRITE, b"bad", status::CORRUPT);
        assert_eq!(watch.server.progress(), None);
        watch.begin(6, b"");
        watch.check(Direction::Upload, 0, 0, 0, false);
        watch.send(7, op::COMMIT, &[]);
        watch.check(Direction::Upload, 0, 0, 0, true);
    });
}

#[test]
fn downloads_report_the_actual_end_of_each_successful_range() {
    with_watch(|watch| {
        watch.begin(1, b"abcdef");
        watch.offer(2, 0, b"abcdef");
        watch.send(3, op::WRITE, b"abcdef");
        watch.send(4, op::COMMIT, &[]);
        for (seq, sent) in [(5, 2), (5, 2), (6, 4)] {
            watch.send(seq, op::READ, &words(&[1, 1, 2, 2]));
            watch.check(Direction::Download, 4, 6, sent, false);
        }
        watch.send(7, op::READ, &words(&[1, 1, 4]));
        watch.check(Direction::Download, 6, 6, 6, false);
        watch.request(8, op::READ, &words(&[1, 1, 7]), status::INVALID);
        assert_eq!(watch.server.progress(), None);
    });
}
