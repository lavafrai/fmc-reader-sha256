use super::reader::{frame, run_reader};
use document_store::{Ram, Store, digest};
use document_sync::{Header, SNAPSHOT_BYTES, Server, op};
use fmc_reader::reader::Input;

const LIME: u16 = 0xd7ce;

fn send(server: &mut Server, store: &mut Store<Ram>, seq: u32, op: u8, data: &[u8]) {
    let request = Header::request(op, 17, seq);
    let mut buffer = [0; 128];
    let mut part = 0;
    while let Some(packet) = request.packet(data, part, &mut buffer) {
        server.receive(store, packet, 0);
        part += 1;
    }
    assert!(server.outgoing().is_some());
    while let Some(reply) = server.outgoing() {
        if op != op::HELLO {
            assert_eq!(reply[3], 0);
        }
        server.sent();
    }
}

fn create(tx: u64, length: u32, hash: [u8; 32], title: &str) -> Vec<u8> {
    let mut request = tx.to_le_bytes().to_vec();
    request.extend([0; SNAPSHOT_BYTES]);
    request.extend(length.to_le_bytes());
    request.extend(hash);
    request.extend([0, 0, 0]);
    request.extend(title.as_bytes());
    request
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn receipt_expires_in_a_live_session_and_delete_clears_it_immediately() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        send(&mut server, &mut store, 0, op::HELLO, &[]);
        server.approve(true);
        let idle = frame(&mut reader, &mut store, &server, engine, "connected");

        let now = u32::MAX - 2000;
        send(
            &mut server,
            &mut store,
            1,
            op::BEGIN,
            &create(1, 0, digest(b""), "First"),
        );
        send(&mut server, &mut store, 2, op::COMMIT, &[]);
        reader.sync_progress(&server, now);
        assert!(idle != frame(&mut reader, &mut store, &server, engine, "saved-active"));
        send(&mut server, &mut store, 3, op::INFO, &[]);
        reader.sync_progress(&server, now.wrapping_add(2999));
        reader
            .turn_time(&mut store, 2999, now.wrapping_add(2999))
            .unwrap();
        assert!(reader.showing_receipt());
        reader
            .turn_time(&mut store, 1, now.wrapping_add(3000))
            .unwrap();
        assert!(reader.needs_frame());
        send(&mut server, &mut store, 4, op::INFO, &[]);
        reader.sync_progress(&server, now.wrapping_add(3001));
        assert!(!reader.showing_receipt());
        assert!(idle == frame(&mut reader, &mut store, &server, engine, "saved-expired"));

        send(
            &mut server,
            &mut store,
            5,
            op::BEGIN,
            &create(2, 0, digest(b""), "Second"),
        );
        reader.sync_progress(&server, 2000);
        send(&mut server, &mut store, 6, op::COMMIT, &[]);
        reader.sync_progress(&server, 2100);
        assert!(reader.showing_receipt());
        let mut delete = 2u32.to_le_bytes().to_vec();
        delete.extend(digest(b""));
        delete.extend([0; 34]); // No overlay, plain text.
        delete.extend(digest(b"Second"));
        send(&mut server, &mut store, 7, op::DELETE, &delete);
        reader.sync_progress(&server, 2200);
        assert!(!reader.showing_receipt());
        assert!(idle == frame(&mut reader, &mut store, &server, engine, "deleted-active"));
        send(&mut server, &mut store, 8, op::CLOSE, &[]);
        reader.sync_progress(&server, 2300);
        assert!(!reader.showing_receipt());
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn transfer_redraws_on_progress_and_only_confirms_a_committed_book() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        send(&mut server, &mut store, 0, op::HELLO, &[]);
        reader
            .input(Input::Tap(302, 302), 10, &mut store, &mut server)
            .unwrap();
        reader
            .input(Input::Tap(302, 302), 160, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && !reader.confirming_disconnect());

        let source = [b'a'; 4000];
        let length = (source.len() as u32).to_le_bytes();
        let hash = digest(&source);
        let begin = create(1, source.len() as u32, hash, "Lorem ipsum");
        let offer = [&[0; 4][..], &length, &hash].concat();
        send(&mut server, &mut store, 1, op::BEGIN, &begin);
        reader.sync_progress(&server, u32::MAX - 99);
        let start = frame(&mut reader, &mut store, &server, engine, "start");
        send(&mut server, &mut store, 2, op::OFFER, &offer);
        send(&mut server, &mut store, 3, op::WRITE, &source[..2000]);
        reader.sync_progress(&server, 50);
        assert!(!reader.needs_frame());
        reader.sync_progress(&server, 500);
        assert!(reader.needs_frame());
        let half = frame(&mut reader, &mut store, &server, engine, "half");
        let bar = 175 * 466 + 73;
        assert!(half[bar..bar + 160].iter().all(|&pixel| pixel == LIME));
        assert_eq!(half[bar + 160..bar + 320], start[bar + 160..bar + 320]);
        reader.sync_progress(&server, 1200);
        assert!(!reader.needs_frame());
        reader.turn_time(&mut store, 4000, 4500).unwrap();
        assert!(reader.needs_frame());
        let waiting = frame(&mut reader, &mut store, &server, engine, "waiting");
        assert!(half != waiting);
        assert_eq!(half[bar..bar + 320], waiting[bar..bar + 320]);

        reader
            .input(Input::Back, 4510, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && reader.confirming_disconnect());
        let disconnect = frame(&mut reader, &mut store, &server, engine, "disconnect");
        assert!(disconnect != waiting);
        reader
            .input(Input::Back, 4520, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && !reader.confirming_disconnect());
        assert!(waiting == frame(&mut reader, &mut store, &server, engine, "wait-again"));

        send(&mut server, &mut store, 4, op::WRITE, &source[2000..]);
        reader.sync_progress(&server, 4700);
        assert!(reader.needs_frame());
        let full = frame(&mut reader, &mut store, &server, engine, "received");
        assert!(!full[bar..bar + 320].contains(&LIME));
        reader.turn_time(&mut store, 4000, 8700).unwrap();
        assert!(reader.needs_frame());
        let stalled = frame(&mut reader, &mut store, &server, engine, "waiting-for-commit");
        assert!(full[..214 * 466] == stalled[..214 * 466]);
        assert!(full[214 * 466..] != stalled[214 * 466..]);
        assert!(!reader.showing_receipt());
        assert!(store.is_empty());

        // A pending confirmation must not suspend the transfer or outlive COMMIT.
        reader
            .input(Input::Back, 8701, &mut store, &mut server)
            .unwrap();
        assert!(reader.confirming_disconnect());
        frame(&mut reader, &mut store, &server, engine, "disconnect-received");
        send(&mut server, &mut store, 5, op::COMMIT, &[]);
        reader.sync_progress(&server, 8710);
        assert!(!reader.confirming_disconnect());
        frame(&mut reader, &mut store, &server, engine, "committed");
        // A later explicit request is valid even while the peer holds
        // the connection open with the same committed progress.
        reader
            .input(Input::Back, 8711, &mut store, &mut server)
            .unwrap();
        reader.sync_progress(&server, 8712);
        assert!(reader.confirming_disconnect());
        frame(&mut reader, &mut store, &server, engine, "disconnect-saved");
        reader
            .input(Input::Back, 8713, &mut store, &mut server)
            .unwrap();
        assert!(!reader.confirming_disconnect());
        send(&mut server, &mut store, 6, op::CLOSE, &[]);
        reader.sync_progress(&server, 8720);
        reader.library_changed(store.len());
        assert!(reader.showing_receipt());
        let saved = frame(&mut reader, &mut store, &server, engine, "saved");
        reader.turn_time(&mut store, 3000, 11720).unwrap();
        assert!(!reader.showing_receipt());
        assert!(reader.needs_frame());
        let library = frame(&mut reader, &mut store, &server, engine, "new");
        assert!(saved[..80 * 466] != library[..80 * 466]);
        assert!(saved[80 * 466..] == library[80 * 466..]);

        let mut progress = store.progress(1).unwrap();
        progress.byte_offset = 1;
        store.save_progress(1, &progress).unwrap();
        reader.library_changed(store.len());
        let started = frame(&mut reader, &mut store, &server, engine, "started");
        assert!(started[249 * 466..302 * 466] != library[249 * 466..302 * 466]);

        send(&mut server, &mut store, 0, op::HELLO, &[]);
        server.approve(true);
        let read = [
            &1u32.to_le_bytes()[..],
            &hash,
            &0u32.to_le_bytes(),
            &1250u32.to_le_bytes(),
        ]
        .concat();
        send(&mut server, &mut store, 1, op::READ, &read);
        reader.sync_progress(&server, 11730);
        frame(&mut reader, &mut store, &server, engine, "download");

        // The first bytes of a large upload show a non-zero fraction and a low rate.
        let large = create(2, 1_000_000, [0; 32], "Notes");
        let block = [b'b'; 4000];
        let offer = [&[0; 4][..], &length, &digest(&block)].concat();
        send(&mut server, &mut store, 2, op::BEGIN, &large);
        reader.sync_progress(&server, 11750);
        send(&mut server, &mut store, 3, op::OFFER, &offer);
        send(&mut server, &mut store, 4, op::WRITE, &block[..100]);
        reader.sync_progress(&server, 12000);
        let first = frame(&mut reader, &mut store, &server, engine, "first-bytes");
        assert_eq!(first[bar], LIME);
        assert_ne!(first[bar + 1], LIME);
        reader
            .input(Input::Tap(235, 308), 12100, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && reader.confirming_disconnect());
        frame(&mut reader, &mut store, &server, engine, "disconnect-active");
        reader
            .input(Input::Tap(235, 308), 12250, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && reader.confirming_disconnect());
        reader
            .input(Input::Tap(233, 341), 12500, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && !reader.confirming_disconnect());
        send(&mut server, &mut store, 5, op::WRITE, &block[100..1500]);
        reader.sync_progress(&server, 12505);
        frame(&mut reader, &mut store, &server, engine, "large-upload");
        reader
            .input(Input::Back, 12510, &mut store, &mut server)
            .unwrap();
        assert!(server.active() && reader.confirming_disconnect());
        reader
            .input(Input::Tap(233, 223), 12600, &mut store, &mut server)
            .unwrap();
        assert!(!server.active());
        assert!(!reader.showing_receipt());
        assert!(started == frame(&mut reader, &mut store, &server, engine, "cancel"));
    });
}
