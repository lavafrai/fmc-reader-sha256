use document_store::{Ram, STORE_BYTES, Store, digest};
use document_sync::{
    Direction, Fragment, HEADER, HISTORY, Header, META_BYTES, PACKET, SNAPSHOT_BYTES, Server,
    TransferProgress, WORK_BYTES, op, status,
};

struct Watch<'a> {
    store: Store<'a, Ram>,
    server: Server<'a>,
    history: [u8; HISTORY],
}

fn with_watch(test: impl FnOnce(&mut Watch)) {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut watch = Watch {
        store: Store::open(Ram::default(), &mut arena).unwrap(),
        server: Server::new(&mut work).unwrap(),
        history: [0; HISTORY],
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

    fn request(&mut self, seq: u32, op: u8, data: &[u8], expected: u8) -> Vec<u8> {
        let header = Header::request(op, 17, seq);
        let mut frame = [0; PACKET];
        let before = self.server.progress();
        let mut part = 0;
        while let Some(packet) = header.packet(data, part, &mut frame) {
            self.server
                .receive_with_history(&mut self.store, packet, 0, &mut self.history);
            if self.server.outgoing().is_none() {
                assert_eq!(self.server.progress(), before);
            }
            part += 1;
        }
        assert!(self.server.outgoing().is_some());
        let mut bytes = Vec::new();
        while let Some(reply) = self.server.outgoing() {
            assert_eq!(Fragment::parse(reply).unwrap().header, header.reply(expected));
            bytes.extend_from_slice(&reply[HEADER..]);
            self.server.sent();
        }
        bytes
    }

    fn send(&mut self, seq: u32, op: u8, data: &[u8]) -> Vec<u8> {
        self.request(seq, op, data, status::OK)
    }

    fn begin(&mut self, seq: u32, text: &[u8]) -> Vec<u8> {
        self.send(seq, op::BEGIN, &create(u64::from(seq), text))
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

fn create(tx: u64, text: &[u8]) -> Vec<u8> {
    let mut data = tx.to_le_bytes().to_vec();
    data.extend([0; SNAPSHOT_BYTES]);
    data.extend((text.len() as u32).to_le_bytes());
    data.extend(digest(text));
    data.extend([0, 0, 0]); // preserve, unchanged format, no previous format
    data.extend(b"Book");
    data
}

fn read(id: u32, bytes: &[u8], range: &[u32]) -> Vec<u8> {
    let mut data = words(&[id]);
    data.extend(digest(bytes));
    data.extend(words(range));
    data
}

#[test]
fn formatted_upload_is_snapshot_checked_and_replay_safe() {
    with_watch(|watch| {
        let text = b"# abc";
        let mut begin = create(7, text);
        begin[114] = 3;
        watch.request(1, op::BEGIN, &begin, status::INVALID);
        begin[114] = 2;
        watch.send(2, op::BEGIN, &begin);
        watch.offer(3, 0, text);
        watch.send(4, op::WRITE, text);
        assert!(watch.store.is_empty());
        watch.server.tick(120_000);
        watch.connect();
        assert_eq!(watch.send(1, op::BEGIN, &begin), words(&[1, 1, 5, 1]));
        watch.check(Direction::Upload, 5, 5, 0, false);
        watch.send(2, op::COMMIT, &[]);
        let doc = watch.store.at(0).unwrap();
        assert_eq!(doc.version, 1);
        assert_eq!(watch.store.markdown(doc.id), Ok(true));

        let mut request = words(&[doc.id]);
        request.extend([0, 0]);
        watch.request(3, op::SET_FORMAT, &request, status::CONFLICT);
        request[4] = 1;
        request[5] = 3;
        watch.request(4, op::SET_FORMAT, &request, status::INVALID);
        assert_eq!(watch.store.markdown(doc.id), Ok(true));
        request[5] = 0;
        watch.send(5, op::SET_FORMAT, &request);
        watch.send(5, op::SET_FORMAT, &request);
        assert_eq!(watch.store.markdown(doc.id), Ok(false));
        assert_eq!(watch.store.meta(doc.id), Ok(doc));
    });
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
        assert_eq!(watch.begin(1, b"abcxyzabc"), words(&[1, 0, 0, 1]));
        watch.offer(2, 0, b"abc");
        watch.send(3, op::WRITE, b"abc");
        watch.offer(4, 1, b"xyz");
        watch.send(5, op::WRITE, b"xy");
        watch.check(Direction::Upload, 5, 9, 5, false);
        watch.server.tick(120_000);
        assert_eq!(watch.server.progress(), None);

        watch.connect();
        assert_eq!(watch.begin(1, b"abcxyzabc"), words(&[1, 1, 3, 0]));
        watch.check(Direction::Upload, 3, 9, 0, false);
        assert_eq!(watch.send(2, op::RESUME, &[]), words(&[1, 1, 3, 1]));
        watch.offer(3, 1, b"xyz");
        watch.send(4, op::WRITE, b"xyz");
        watch.check(Direction::Upload, 6, 9, 3, false);
        watch.offer(5, 2, b"abc");
        watch.check(Direction::Upload, 9, 9, 3, false);
        watch.send(6, op::COMMIT, &[]);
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
        watch.request(3, op::BEGIN, &create(2, b"abc"), status::BUSY);
        assert_eq!(watch.send(4, op::GC, &[]), words(&[0]));
        assert_eq!(watch.send(5, op::GC, &[]), words(&[1]));
        watch.begin(6, b"abc");
        watch.offer(7, 0, b"abc");
        watch.request(8, op::WRITE, b"bad", status::CORRUPT);
        assert_eq!(watch.server.progress(), None);
        watch.request(9, op::BEGIN, &create(3, b""), status::BUSY);
        watch.send(10, op::ABORT, &[]);
        assert_eq!(watch.send(11, op::GC, &[]), words(&[0]));
        // Deleting the manifest page and finalizing the empty library now
        // run on separate ticks to keep the NAND budget bounded.
        assert_eq!(watch.send(12, op::GC, &[]), words(&[0]));
        assert_eq!(watch.send(13, op::GC, &[]), words(&[1]));
        watch.begin(14, b"");
        watch.check(Direction::Upload, 0, 0, 0, false);
        watch.send(15, op::COMMIT, &[]);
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
            watch.send(seq, op::READ, &read(1, b"abcdef", &[2, 2]));
            watch.check(Direction::Download, 4, 6, sent, false);
        }
        watch.send(7, op::READ, &read(1, b"abcdef", &[4]));
        watch.check(Direction::Download, 6, 6, 6, false);
        watch.request(8, op::READ, &read(1, b"abcdef", &[7]), status::INVALID);
        assert_eq!(watch.server.progress(), None);
    });
}

#[test]
fn idle_info_clears_the_download_meter_without_ending_the_session() {
    with_watch(|watch| {
        let text = b"abcdef";
        watch.begin(1, text);
        watch.offer(2, 0, text);
        watch.send(3, op::WRITE, text);
        watch.send(4, op::COMMIT, &[]);
        let info = watch.send(5, op::INFO, &[]);
        watch.check(Direction::Upload, 6, 6, 6, true);

        assert_eq!(watch.send(6, op::READ, &read(1, text, &[0, 2])), b"ab");
        watch.check(Direction::Download, 2, 6, 2, false);
        assert_eq!(watch.send(7, op::INFO, &[]), info);
        assert_eq!(watch.server.progress(), None);
        assert_eq!(watch.send(8, op::READ, &read(1, text, &[0, 3])), b"abc");
        watch.check(Direction::Download, 3, 6, 3, false);
    });
}

#[test]
fn raw_prefix_overlapping_lz4_matches_and_retries_count_decoded_bytes_once() {
    with_watch(|watch| {
        let text = b"abcdabcdabcdabcdabcdabcde";
        watch.begin(1, text);
        watch.offer(2, 0, text);
        watch.send(3, op::WRITE, b"abcd");
        let block = [21, 0, 0x0c, 4, 0, 0x50, b'a', b'b', b'c', b'd', b'e'];
        for _ in 0..2 {
            watch.send(4, op::WRITE_LZ4, &block);
            watch.check(Direction::Upload, 25, 25, 25, false);
        }
        let meta = watch.send(5, op::COMMIT, &[]);
        assert_eq!(meta.len(), META_BYTES);
        assert_eq!(watch.send(6, op::READ, &read(1, text, &[0])), text);
        watch.server.tick(120_000);
        watch.connect();
        assert_eq!(watch.send(1, op::TX_STATUS, &1u64.to_le_bytes()), words(&[2, 1]));
        watch.request(2, op::BEGIN, &create(1, text), status::CONFLICT);
        assert_eq!(watch.store.len(), 1);
    });
}

#[test]
fn malformed_lz4_never_advances_or_publishes_and_new_offer_resets_history() {
    with_watch(|watch| {
        let text = b"abcdabcdabcdabcdabcdabcde";
        watch.begin(1, text);
        watch.offer(2, 0, &text[..4]);
        watch.send(3, op::WRITE, b"abcd");
        watch.offer(4, 1, &text[4..]);
        let invalid: &[(&[u8], u8)] = &[
            (&[21], status::INVALID), // truncated length
            (&[0, 0], status::INVALID),
            (&[22, 0], status::INVALID), // beyond offer
            (
                &[21, 0, 0x0c, 4, 0, 0x50, b'a', b'b', b'c', b'd', b'e'],
                status::CORRUPT,
            ),
            (&[21, 0, 0x10, b'x', 0, 0], status::CORRUPT), // zero distance
            (&[21, 0, 0x1f, b'x', 1, 0, 255], status::CORRUPT), // truncated run
            (&[21, 0, 0x1f, b'x', 1, 0, 255, 0], status::CORRUPT), // overflow
            (&[21, 0, 0xf0, 6, b'x'], status::CORRUPT),    // short literals
            (&[21, 0, 0x10, b'x'], status::CORRUPT),       // decoded length mismatch
        ];
        let mut seq = 5;
        for &(packet, code) in invalid {
            watch.request(seq, op::WRITE_LZ4, packet, code);
            assert_eq!(watch.store.staged_len(), 4);
            assert_eq!(watch.server.progress(), None);
            assert!(watch.store.is_empty());
            seq += 1;
        }
        watch.send(seq, op::ABORT, &[]);
        assert_eq!(watch.send(seq + 1, op::TX_STATUS, &1u64.to_le_bytes()), words(&[0, 0]));
    });
}

#[test]
fn metadata_separates_raw_source_overlay_and_title_with_independent_guards() {
    with_watch(|watch| {
        let text = b"- [ ] task";
        watch.begin(1, text);
        watch.offer(2, 0, text);
        watch.send(3, op::WRITE, text);
        let clean = watch.send(4, op::COMMIT, &[]);
        watch.store.patch_task(1, 3, b'x').unwrap();
        let meta = watch.send(5, op::LIST, &words(&[0]));
        let snapshot = &meta[..SNAPSHOT_BYTES];
        let patch = [3, 0, 0, 0, b'x'];
        assert_eq!(meta, watch.send(6, op::META, &words(&[1])));
        assert_eq!(&meta[4..36], &digest(text));
        assert_eq!(meta[36], 1);
        assert_eq!(&meta[37..69], &digest(&patch));
        assert_eq!(&meta[78..META_BYTES], &digest(b"Book"));
        assert_eq!(&meta[META_BYTES..], b"Book");
        watch.request(7, op::READ_OVERLAY, &clean[..SNAPSHOT_BYTES], status::CONFLICT);
        assert_eq!(watch.send(8, op::READ_OVERLAY, snapshot), patch);
        assert_eq!(watch.send(9, op::READ, &read(1, text, &[0])), text);
        watch.request(10, op::READ, &read(1, b"- [x] task", &[0]), status::CONFLICT);
        let mut rename = read(1, b"Old", &[]);
        rename.extend(b"Updated");
        watch.request(11, op::RENAME, &rename, status::CONFLICT);
        rename[4..36].copy_from_slice(&digest(b"Book"));
        let updated = watch.send(12, op::RENAME, &rename);
        assert_eq!(&updated[..SNAPSHOT_BYTES], snapshot);
        let mut delete = [snapshot, &meta[77..META_BYTES]].concat();
        watch.request(13, op::DELETE, &delete, status::CONFLICT);
        delete[70..].copy_from_slice(&updated[78..META_BYTES]);
        watch.store.patch_task(1, 3, b' ').unwrap();
        watch.request(14, op::DELETE, &delete, status::CONFLICT);
        watch.store.patch_task(1, 3, b'x').unwrap();
        watch.send(15, op::DELETE, &delete);
        assert!(watch.store.is_empty());
        assert_eq!(watch.send(16, op::GC, &[]), words(&[0]));
        assert_eq!(watch.send(17, op::GC, &[]), words(&[0]));
        assert_eq!(watch.send(18, op::GC, &[]), words(&[1]));
    });
}
