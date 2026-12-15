use super::{engine::run, file_font::FileFont};
use document_store::{Block, Ram, ReadingState, Store, chunks, digest};
use document_sync::{Header, Server, op};
use fmc_reader::reader::{Input, LINE_SLOTS, Reader, Screen, WORK_BYTES, surface};
use reader_core::{MAX_ROWS, Slot};
use reader_text::{Engine, Paged, ReadAt, Surface};

#[test]
fn confirmation_requires_release_on_the_same_button() {
    let press = (232, 223);
    for (screen, disconnecting) in [
        (Screen::ConfirmDelete, false),
        (Screen::ConfirmRemove, false),
        (Screen::ConfirmStart, false),
        (Screen::Library, true),
    ] {
        for ms in [0, 125, 249, 250, 600] {
            assert!(screen.accepts_release(disconnecting, press, (233, 227), ms));
            assert!(!screen.accepts_release(disconnecting, (i16::MIN, i16::MIN), press, ms));
            for up in [(232, 336), (0, 0), (-1, 200), (90, 173), (466, 200)] {
                assert!(!screen.accepts_release(disconnecting, press, up, ms));
            }
        }
    }
    assert!(Screen::Keyboard.accepts_release(false, press, (232, 336), 125));
    assert!(!Screen::Keyboard.accepts_release(false, press, (232, 336), 250));
}

pub(super) fn run_reader(test: impl FnOnce(&mut Engine<Paged<FileFont>>, Reader, Server)) {
    run(|engine| {
        let mut sync = [0; document_sync::WORK_BYTES];
        let mut memory = vec![0; WORK_BYTES];
        let mut index = [0; 704];
        let mut slots = std::array::from_fn::<_, LINE_SLOTS, _>(|_| Slot::default());
        let reader = Reader::new(&mut slots, &mut index, &mut memory).unwrap();
        test(engine, reader, Server::new(&mut sync).unwrap());
    });
}

pub(super) fn put(store: &mut Store<Ram>, name: &str, text: &str) -> u32 {
    let source = text.as_bytes();
    let id = store
        .begin(0, 0, name, source.len() as u32, digest(source))
        .unwrap();
    for piece in chunks(source) {
        let block = Block {
            len: piece.len() as u32,
            hash: digest(piece),
        };
        if !store.offer(block).unwrap() {
            store.write(piece).unwrap();
        }
    }
    assert_eq!(store.commit().unwrap().id, id);
    id
}

pub(super) fn prepare(
    reader: &mut Reader,
    store: &mut Store<impl document_store::Backend>,
    engine: &mut Engine<impl ReadAt>,
) {
    for _ in 0..5000 {
        if !reader.pending() {
            assert!(reader.ready());
            return;
        }
        reader.prepare(store, engine, 3).unwrap();
    }
    panic!("reader did not settle");
}

pub(super) fn settle(reader: &mut Reader, store: &mut Store<Ram>, now: &mut u32) {
    for _ in 0..60 {
        *now += 16;
        reader.turn_time(store, 16, *now).unwrap();
    }
    assert!(!reader.moving());
}

pub(super) fn frame(
    reader: &mut Reader,
    store: &mut Store<impl document_store::Backend>,
    server: &Server,
    engine: &mut Engine<impl ReadAt>,
    name: &str,
) -> Vec<u16> {
    let mut buffer = vec![0x531d; 466 * 466];
    let mut surface = surface(&mut buffer).unwrap();
    surface.clear(0);
    reader.prepare_titles(store, engine, server).unwrap();
    reader.draw(&mut surface, engine, store, server).unwrap();
    assert!(buffer.iter().any(|&p| p != 0));
    reader.presented();
    if let Some(dir) = std::env::var_os("READER_FRAMES") {
        let path = std::path::PathBuf::from(dir).join(format!("{name}.rgb565"));
        let data: Vec<_> = buffer.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(path, data).unwrap();
    }
    buffer
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn library_to_reading_restart_resize_bookmarks_and_deletion() {
    run(|engine| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let mut sync = [0; document_sync::WORK_BYTES];
        let mut server = Server::new(&mut sync).unwrap();
        let mut memory = vec![0; WORK_BYTES];
        let mut index = [0; 1024];
        let mut slots = std::array::from_fn::<_, LINE_SLOTS, _>(|_| Slot::default());
        let mut reader = Reader::new(&mut slots, &mut index, &mut memory).unwrap();
        frame(&mut reader, &mut store, &server, engine, "empty");

        let mut packet = [0; 128];
        let hello = Header::request(op::HELLO, 12345, 0)
            .packet(&[], 0, &mut packet)
            .unwrap();
        server.receive(&mut store, hello, 0);
        server.sent();
        assert_eq!(server.pending(), Some(12345));
        frame(&mut reader, &mut store, &server, engine, "allow");
        reader
            .input(Input::Tap(302, 302), 10, &mut store, &mut server)
            .unwrap();
        assert!(server.active());
        frame(&mut reader, &mut store, &server, engine, "sync");
        reader
            .input(Input::Back, 11, &mut store, &mut server)
            .unwrap();
        frame(&mut reader, &mut store, &server, engine, "disconnect-idle");
        reader
            .input(Input::Back, 12, &mut store, &mut server)
            .unwrap();
        server.close();
        let paragraph = "К рассвету ветер стих. В гавани зажглись огни первого парома.\n\n";
        let id = put(&mut store, "Гавань", &paragraph.repeat(1024));
        put(
            &mut store,
            &"日本語の繰り返し".repeat(34),
            "窓の外には静かな海がある。\n清晨的阳光照进了我的房间。\n오늘 아침에는 바람이 잔잔했다.",
        );
        put(&mut store, "The first ferry", "The ferry left at dawn.");
        put(&mut store, "Пустая книга", "");
        reader.library_changed(store.len());
        frame(&mut reader, &mut store, &server, engine, "library");
        let mut now = 10;
        // Separate intentional actions from a repeated tap in the transition guard.
        macro_rules! act {
            ($reader:expr, $store:expr, $event:expr) => {{
                let event = $event;
                now += 400;
                assert!(!$reader.input(event, now, &mut $store, &mut server).unwrap());
                if matches!(event, Input::Turn(_)) {
                    settle(&mut $reader, &mut $store, &mut now);
                }
            }};
        }
        act!(reader, store, Input::Tap(233, 133));
        frame(&mut reader, &mut store, &server, engine, "loading");
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        act!(reader, store, Input::Tap(91, 233));
        assert_eq!(reader.screen(), Screen::Reading, "menu must not steal text taps");
        frame(&mut reader, &mut store, &server, engine, "opening");
        assert!(!reader.needs_frame());

        for tick in 1..=195 {
            now += 16;
            if tick < 140 && tick % 5 == 1 {
                reader
                    .input(Input::Turn(1), now, &mut store, &mut server)
                    .unwrap();
            }
            reader.turn_time(&mut store, 16, now).unwrap();
            reader.prepare(&mut store, engine, 5).unwrap();
        }
        prepare(&mut reader, &mut store, engine);
        let at = reader.progress();
        assert!(at.byte_offset > 300);
        let before = frame(&mut reader, &mut store, &server, engine, "scroll");
        act!(reader, store, Input::Pause);
        assert!(reader.paused() && !reader.needs_frame());
        assert_eq!(store.progress(id).unwrap(), at);
        assert_eq!(store.reading_state(id), Ok(ReadingState::Reading));
        act!(reader, store, Input::Resume);
        assert!(reader.needs_frame());
        assert!(before == frame(&mut reader, &mut store, &server, engine, "resume"));

        act!(reader, store, Input::Tap(27, 233));
        assert_eq!(reader.screen(), Screen::Menu);
        frame(&mut reader, &mut store, &server, engine, "menu");
        act!(reader, store, Input::Tap(193, 249));
        act!(reader, store, Input::Tap(193, 249));
        assert_eq!(reader.progress().count, 1);
        assert_eq!(reader.screen(), Screen::Menu);
        frame(&mut reader, &mut store, &server, engine, "menu-bookmarked");
        act!(reader, store, Input::Turn(1));
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::Size);
        frame(&mut reader, &mut store, &server, engine, "size");
        act!(reader, store, Input::Turn(-1));
        frame(&mut reader, &mut store, &server, engine, "size-top");
        act!(reader, store, Input::Tap(193, 133));
        assert_eq!(reader.screen(), Screen::Menu);
        assert_eq!(reader.progress().px, 20);
        // The size selector returns to the same row. Skip Search to reach Start.
        act!(reader, store, Input::Turn(2));
        let menu = frame(&mut reader, &mut store, &server, engine, "menu-start");
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::ConfirmStart);
        act!(reader, store, Input::Tap(233, 341));
        assert_eq!(reader.screen(), Screen::Menu);
        assert!(menu == frame(&mut reader, &mut store, &server, engine, "menu-return"));
        act!(reader, store, Input::Turn(1));
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::Details);
        let details = frame(&mut reader, &mut store, &server, engine, "details");
        act!(reader, store, Input::Turn(2));
        assert!(details != frame(&mut reader, &mut store, &server, engine, "details-scrolled"));
        act!(reader, store, Input::Turn(5));
        frame(&mut reader, &mut store, &server, engine, "details-bottom");
        act!(reader, store, Input::Tap(388, 233));
        assert_eq!(reader.screen(), Screen::Menu);
        act!(reader, store, Input::Tap(388, 233));
        assert_eq!(reader.screen(), Screen::Reading);
        prepare(&mut reader, &mut store, engine);
        assert!(reader.progress().byte_offset.abs_diff(at.byte_offset) <= 192);
        now += 1500;
        reader.turn_time(&mut store, 16, now).unwrap();
        assert_eq!(store.progress(id).unwrap(), reader.progress());
        let earlier = frame(&mut reader, &mut store, &server, engine, "size20");
        act!(reader, store, Input::Back);
        assert_eq!(reader.screen(), Screen::Library);
        assert!(
            reader
                .input(Input::Back, now + 1, &mut store, &mut server)
                .unwrap()
        );

        let mut store = Store::open(store.into_backend(), &mut data).unwrap();
        let mut slots = std::array::from_fn::<_, MAX_ROWS, _>(|_| Slot::default());
        let mut reader = Reader::new(&mut slots, &mut index, &mut memory).unwrap();
        act!(reader, store, Input::Tap(233, 133));
        prepare(&mut reader, &mut store, engine);
        assert!(earlier == frame(&mut reader, &mut store, &server, engine, "restart"));
        act!(reader, store, Input::Tap(27, 233));
        act!(reader, store, Input::Turn(4));
        let saved = reader.progress();
        act!(reader, store, Input::Tap(220, 220));
        assert_eq!(reader.screen(), Screen::ConfirmStart);
        frame(&mut reader, &mut store, &server, engine, "confirm-start");
        reader
            .input(Input::Tap(220, 220), now + 150, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::ConfirmStart);
        act!(reader, store, Input::Tap(233, 341));
        assert_eq!(reader.screen(), Screen::Menu);
        assert_eq!(reader.progress(), saved);
        act!(reader, store, Input::Tap(193, 249));
        assert_eq!(reader.screen(), Screen::ConfirmStart);
        act!(reader, store, Input::Tap(233, 223));
        assert_eq!(reader.screen(), Screen::Reading);
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.progress().byte_offset, 0);
        act!(reader, store, Input::Tap(27, 233));
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::Marks);
        frame(&mut reader, &mut store, &server, engine, "marks");
        act!(reader, store, Input::Tap(193, 249));
        assert_eq!(reader.screen(), Screen::Mark);
        frame(&mut reader, &mut store, &server, engine, "mark");
        act!(reader, store, Input::Tap(233, 223));
        assert_eq!(reader.screen(), Screen::Reading);
        prepare(&mut reader, &mut store, engine);
        now += 1500;
        reader.turn_time(&mut store, 16, now).unwrap();
        assert_eq!(reader.progress(), store.progress(id).unwrap());
        assert!(reader.progress().byte_offset.abs_diff(at.byte_offset) <= 192);
        act!(reader, store, Input::Tap(27, 233));
        act!(reader, store, Input::Tap(193, 365));
        act!(reader, store, Input::Tap(193, 249));
        act!(reader, store, Input::Tap(306, 340));
        assert_eq!(reader.screen(), Screen::ConfirmRemove);
        frame(&mut reader, &mut store, &server, engine, "confirm-remove");
        act!(reader, store, Input::Back);
        assert_eq!(reader.screen(), Screen::Mark);
        assert_eq!(store.progress(id).unwrap().count, 1);
        act!(reader, store, Input::Tap(306, 340));
        act!(reader, store, Input::Tap(233, 223));
        assert_eq!(reader.screen(), Screen::Menu);
        assert_eq!(store.progress(id).unwrap().count, 0);
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::Marks);
        frame(&mut reader, &mut store, &server, engine, "no-marks");
        act!(reader, store, Input::Tap(233, 328));
        assert_eq!(reader.screen(), Screen::Menu);
        act!(reader, store, Input::Turn(5));
        let bottom = frame(&mut reader, &mut store, &server, engine, "menu-bottom");
        act!(reader, store, Input::Turn(1));
        assert!(bottom == frame(&mut reader, &mut store, &server, engine, "menu-limit"));
        act!(reader, store, Input::Tap(270, 340));
        assert_eq!(reader.screen(), Screen::ConfirmDelete);
        frame(&mut reader, &mut store, &server, engine, "delete");
        reader
            .input(Input::Tap(270, 340), now + 150, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::ConfirmDelete);
        act!(reader, store, Input::Tap(233, 341));
        assert_eq!(reader.screen(), Screen::Menu);
        assert_eq!(store.len(), 4);
        act!(reader, store, Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::ConfirmDelete);
        act!(reader, store, Input::Tap(233, 223));
        assert_eq!(store.len(), 3);
        assert!(store.meta(id).is_err());
        assert_eq!(reader.screen(), Screen::Library);
        frame(&mut reader, &mut store, &server, engine, "library-empty-file");
        act!(reader, store, Input::Tap(233, 365));
        assert_eq!(reader.screen(), Screen::Reading);
        frame(&mut reader, &mut store, &server, engine, "empty-file");
        act!(reader, store, Input::Tap(27, 233));
        act!(reader, store, Input::Tap(193, 249));
        assert_eq!(reader.progress().count, 0);
        frame(&mut reader, &mut store, &server, engine, "menu-empty-file");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn full_bookmarks_show_different_offset_units_and_refuse_another_mark() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let text = "Chapter 1\n".repeat(120_000);
        let id = put(&mut store, "Notes", &text);
        let mut progress = store.progress(id).unwrap();
        progress.count = progress.bookmarks.len() as u8;
        progress.bookmarks = std::array::from_fn(|i| 10 * i as u32);
        // The last visible preview starts on a trailing newline.
        progress.bookmarks[..3].copy_from_slice(&[200, 1250, text.len() as u32 - 1]);
        store.save_progress(id, &progress).unwrap();
        reader.open(&store, 0).unwrap();
        reader
            .input(Input::Tap(27, 233), 0, &mut store, &mut server)
            .unwrap();
        frame(&mut reader, &mut store, &server, engine, "menu-bookmark-limit");
        for (now, y) in [(400, 249), (800, 365)] {
            reader
                .input(Input::Tap(193, y), now, &mut store, &mut server)
                .unwrap();
        }
        assert_eq!(reader.screen(), Screen::Marks);
        assert_eq!(reader.progress(), progress);
        frame(&mut reader, &mut store, &server, engine, "marks-units");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn tall_title_fits_the_delete_confirmation() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();

        // These two iteration marks span the full vertical extent of sans32.
        let title = "日本語の繰り返し記号〱〲漢";
        let metrics = engine.measure(title, 25).unwrap();
        let bytes = reader_text::CachedLine::required_bytes(title, metrics).unwrap();
        assert!(metrics.advance.round() <= 352 && bytes > 3520, "{metrics:?}, {bytes}");
        put(&mut store, title, "Text");
        reader.open(&store, 0).unwrap();
        reader
            .input(Input::Tap(27, 233), 0, &mut store, &mut server)
            .unwrap();
        reader
            .input(Input::Turn(5), 400, &mut store, &mut server)
            .unwrap();
        let mut now = 400;
        settle(&mut reader, &mut store, &mut now);
        reader
            .input(Input::Tap(193, 365), now, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::ConfirmDelete);
        frame(&mut reader, &mut store, &server, engine, "tall-title");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn library_credits_follow_the_last_document_without_becoming_a_button() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let mut now = 0;
        for (i, title) in ["", "Война и мир", "Список покупок", "План поездки"]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                put(&mut store, title, title);
                reader.library_changed(store.len());
            }
            reader
                .input(Input::Turn(1), now, &mut store, &mut server)
                .unwrap();
            assert_eq!(reader.moving(), i == 3);
            settle(&mut reader, &mut store, &mut now);

            let shot = frame(&mut reader, &mut store, &server, engine, &format!("credits-{i}"));
            for center in [350, 380] {
                let band = &shot[(center - 10) * 466..(center + 10) * 466];
                assert!(band.iter().any(|&pixel| pixel != 0));
                reader
                    .input(Input::Tap(233, center as i16), now, &mut store, &mut server)
                    .unwrap();
                assert_eq!(reader.screen(), Screen::Library);
            }
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn library_scroll_ignores_accidental_taps_and_short_documents_finish_at_byte_zero() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        for title in ["Море", "Ветер", "Harbour", "砂浜"] {
            put(&mut store, title, title);
        }
        let id = put(&mut store, "Планы на день", "Позвонить в 12:00");
        reader.library_changed(store.len());
        assert_eq!(store.reading_state(id), Ok(ReadingState::New));

        reader
            .input(Input::Turn(-1), 0, &mut store, &mut server)
            .unwrap();
        assert!(!reader.moving());
        reader
            .input(Input::Turn(3), 0, &mut store, &mut server)
            .unwrap();
        reader.turn_time(&mut store, 16, 16).unwrap();
        assert!(reader.moving());
        reader
            .input(Input::Tap(233, 249), 20, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
        let mut now = 20;
        settle(&mut reader, &mut store, &mut now);
        reader
            .input(Input::Turn(1), now, &mut store, &mut server)
            .unwrap();
        assert!(!reader.moving());
        let before = frame(&mut reader, &mut store, &server, engine, "library-scrolled");
        reader
            .input(Input::Tap(233, 249), now, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        prepare(&mut reader, &mut store, engine);
        frame(&mut reader, &mut store, &server, engine, "short");
        reader
            .input(Input::Turn(3), now + 50, &mut store, &mut server)
            .unwrap();
        assert!(!reader.moving());
        reader
            .input(Input::Back, now + 100, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
        assert_eq!(store.progress(id).unwrap().byte_offset, 0);
        assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
        let after = frame(&mut reader, &mut store, &server, engine, "finished");
        // Returning from the last document must not reset the library scroll.
        assert!(before[..196 * 466] == after[..196 * 466]);
        assert!(before[196 * 466..302 * 466] != after[196 * 466..302 * 466]);
        assert!(before[302 * 466..] == after[302 * 466..]);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn reversing_at_the_first_buffered_pixel_wakes_prefetch() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        // The four taller lines fill exactly the 116 px above the anchor.
        let text = "A\n".repeat(10) + &"Å\n".repeat(4) + &"A\n".repeat(40);
        let id = put(&mut store, "Steps", &text);
        let mut p = store.progress(id).unwrap();
        p.px = 20;
        p.byte_offset = 32;
        store.save_progress(id, &p).unwrap();

        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.progress().byte_offset, 32);
        reader
            .input(Input::Turn(-1), 0, &mut store, &mut server)
            .unwrap();
        reader.turn_time(&mut store, 16, 16).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader.turn_time(&mut store, 16, 32).unwrap();
        assert!(reader.progress().byte_offset < 32);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn crown_inertia_stops_at_document_edges_and_ignores_outward_turns() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        put(&mut store, "Steps", "a\nb\nc\nd\ne\nf\ng\nh");
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);

        let mut now = 0;
        for direction in [1, -1] {
            reader
                .input(Input::Turn(-direction), now, &mut store, &mut server)
                .unwrap();
            assert!(!reader.moving());

            // A burst of detents should coast to the opposite edge.
            for _ in 0..3 {
                reader
                    .input(Input::Turn(direction), now, &mut store, &mut server)
                    .unwrap();
            }
            reader.turn_time(&mut store, 0, now).unwrap();
            assert!(reader.moving());
            for frame in 1..=12 {
                let before = reader.progress();
                now += 16;
                reader.turn_time(&mut store, 16, now).unwrap();
                assert_ne!(reader.progress(), before);
                if !reader.moving() {
                    assert!(frame > 2, "expected several frames of inertia");
                    break;
                }
            }
            assert!(!reader.moving(), "velocity must stop at the edge");
            let p = reader.progress();
            assert_eq!(p.byte_offset == 0 && p.offset_y == 0, direction < 0);
        }
    });
}

#[test]
fn repeated_taps_cannot_remove_a_bookmark_and_back_keeps_the_scrolled_selection() {
    let mut data = [0; 10240];
    let mut store = Store::open(Ram::default(), &mut data).unwrap();
    let id = put(&mut store, "План", "один\nдва\nтри\nчетыре\nпять");
    let mut progress = store.progress(id).unwrap();
    progress.count = 5;
    progress.bookmarks[..5].copy_from_slice(&[0, 9, 16, 23, 36]);
    store.save_progress(id, &progress).unwrap();
    let mut sync = [0; document_sync::WORK_BYTES];
    let mut server = Server::new(&mut sync).unwrap();
    let mut memory = vec![0; WORK_BYTES];
    let mut index = [0; 1024];
    let mut slots = std::array::from_fn::<_, MAX_ROWS, _>(|_| Slot::default());
    let mut reader = Reader::new(&mut slots, &mut index, &mut memory).unwrap();
    reader.open(&store, 0).unwrap();
    reader
        .input(Input::Tap(27, 233), 0, &mut store, &mut server)
        .unwrap();
    reader
        .input(Input::Tap(193, 365), 400, &mut store, &mut server)
        .unwrap();
    assert_eq!(reader.screen(), Screen::Marks);
    reader
        .input(Input::Turn(1), 500, &mut store, &mut server)
        .unwrap();
    let mut now = 500;
    settle(&mut reader, &mut store, &mut now);

    // The bottom visible row overlaps the destructive button on the next screen.
    for (delta, event, screen) in [
        (0, Input::Tap(270, 340), Screen::Mark),
        (100, Input::Tap(270, 340), Screen::Mark),
        (400, Input::Tap(306, 340), Screen::ConfirmRemove),
        (800, Input::Tap(233, 341), Screen::Mark),
        (1200, Input::Tap(150, 340), Screen::Marks),
        (1600, Input::Tap(270, 340), Screen::Mark),
        (2000, Input::Tap(306, 340), Screen::ConfirmRemove),
    ] {
        reader
            .input(event, now + delta, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), screen);
        assert_eq!(store.progress(id), Ok(progress));
    }
    reader
        .input(Input::Tap(233, 223), now + 2400, &mut store, &mut server)
        .unwrap();
    assert_eq!(reader.screen(), Screen::Menu);
    let changed = store.progress(id).unwrap();
    assert_eq!(changed.count, 4);
    assert_eq!(changed.bookmarks[..4], [0, 9, 16, 36]);
}

pub(super) struct FailingStorage {
    storage: Ram,
    reads: usize,
    loads_left: usize,
    fail_after_save: bool,
}

impl FailingStorage {
    pub(super) fn full(storage: Ram) -> Self {
        Self {
            storage,
            reads: 0,
            loads_left: usize::MAX,
            fail_after_save: false,
        }
    }

    pub(super) fn after_save(storage: Ram) -> Self {
        Self {
            fail_after_save: true,
            ..Self::full(storage)
        }
    }
}

impl document_store::Backend for FailingStorage {
    fn load(&mut self, data: &mut [u8]) -> document_store::Result<usize> {
        if self.loads_left == 0 {
            return Err(document_store::Error::Io);
        }
        self.loads_left -= 1;
        self.storage.load(data)
    }
    fn save(&mut self, bytes: &[u8]) -> document_store::Result<()> {
        if !self.fail_after_save {
            return Err(document_store::Error::NoSpace);
        }
        self.storage.save(bytes)?;
        Err(document_store::Error::Io)
    }
    fn read(&mut self, name: &str, skip: u32, dst: &mut [u8]) -> document_store::Result<usize> {
        self.reads += 1;
        self.storage.read(name, skip, dst)
    }
    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> document_store::Result<()> {
        if !self.fail_after_save {
            return Err(document_store::Error::NoSpace);
        }
        self.storage.write(name, bytes, append)
    }
    fn delete(&mut self, name: &str) -> document_store::Result<()> {
        self.storage.delete(name)
    }
}

fn unavailable_catalogue(data: &mut [u8]) -> Store<'_, FailingStorage> {
    let mut store = Store::open(Ram::default(), data).unwrap();
    let id = put(&mut store, "Tasks", "Read a book");
    let mut backend = FailingStorage::full(store.into_backend());
    backend.loads_left = 1; // Start normally, then fail both save and reload.
    let mut store = Store::open(backend, data).unwrap();
    assert_eq!(store.set_markdown(id, true), Err(document_store::Error::Io));
    assert_eq!(store.try_len(), Err(document_store::Error::Io));
    store
}

#[test]
fn failed_catalogue_reload_never_reports_an_empty_library_to_the_client() {
    use document_sync::status;

    let mut data = [0; 10240];
    let mut work = [0; document_sync::WORK_BYTES];
    let mut server = Server::new(&mut work).unwrap();
    let mut packet = [0; 128];
    let hello = Header::request(op::HELLO, 17, 0)
        .packet(&[], 0, &mut packet)
        .unwrap();
    let mut empty = Store::open(Ram::default(), &mut data).unwrap();
    assert_eq!(empty.try_len(), Ok(0));
    server.receive(&mut empty, hello, 0);
    server.sent();
    server.approve(true);

    let mut store = unavailable_catalogue(&mut data);
    let mut info = [0; 128];
    let request = Header::request(op::INFO, 17, 1)
        .packet(&[], 0, &mut info)
        .unwrap();
    server.receive(&mut store, request, 1);
    assert_eq!(server.outgoing().unwrap()[3], status::IO);
    server.sent();
    server.close();
    server.receive(&mut store, hello, 2);
    assert_eq!(server.outgoing().unwrap()[3], status::IO);
    assert_eq!(server.pending(), None);

    let reopened = Store::open(store.into_backend().storage, &mut data).unwrap();
    assert_eq!(reopened.try_len(), Ok(1));
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn unavailable_catalogue_shows_reopen_notice_and_back_exits() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let empty = frame(&mut reader, &mut store, &server, engine, "empty-library");
        let mut store = unavailable_catalogue(&mut data);
        let notice = frame(&mut reader, &mut store, &server, engine, "unavailable-library");
        assert!(notice != empty);
        assert!(
            reader
                .input(Input::Back, 0, &mut store, &mut server)
                .unwrap()
        );
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn failure_messages_render_with_and_without_unsaved_changes() {
    use document_store::Error as Storage;
    use fmc_reader::{locale, reader::Failure};
    use reader_text::Error as Text;

    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        for (name, failure) in [
            ("error-no-space", Storage::NoSpace.into()),
            ("error-storage", Storage::Io.into()),
            ("error-corrupt", Storage::Corrupt.into()),
            ("error-conflict", Storage::Conflict.into()),
            ("error-busy", Storage::Busy.into()),
            ("error-memory", Text::NoSpace.into()),
            ("error-missing-glyph", Text::MissingGlyph.into()),
            ("error-read", Text::Io.into()),
            ("error-font", Text::InvalidFont.into()),
            ("error-title-long", Failure(locale::TITLE_TOO_LONG)),
        ] {
            reader.fail(failure);
            frame(&mut reader, &mut store, &server, engine, name);
        }

        put(&mut store, "Note", "Test");
        let mut store = Store::open(FailingStorage::full(store.into_backend()), &mut data).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let failure = reader
            .input(Input::Back, 400, &mut store, &mut server)
            .unwrap_err();
        reader.fail(failure);
        frame(&mut reader, &mut store, &server, engine, "error-unsaved");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn unreadable_title_is_retried_on_the_next_library_visit() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        put(&mut store, "Harbour", "Test");
        let original = store.into_backend();
        let mut missing = original.clone();
        missing.files.retain(|name, _| !name.starts_with('t'));
        let mut store = Store::open(missing, &mut data).unwrap();
        let error = frame(&mut reader, &mut store, &server, engine, "missing-title");
        assert!(!reader.warm_list(&mut store, engine));
        reader.open(&store, 0).unwrap();
        reader
            .input(Input::Back, 0, &mut store, &mut server)
            .unwrap();
        let mut restored = Store::open(original, &mut data).unwrap();
        let normal = frame(&mut reader, &mut restored, &server, engine, "retry-title");
        assert!(normal != error);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn five_cached_library_rows_scroll_back_without_file_reads_or_glyph_work() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        for title in ["Море", "Ветер", "Harbour", "砂浜", "Планы"] {
            put(&mut store, title, title);
        }
        let mut store = Store::open(FailingStorage::full(store.into_backend()), &mut data).unwrap();
        let mut pixels = vec![0; 466 * 466];
        let mut surface = Surface::new(&mut pixels, 466, 466, true).unwrap();
        let mut now = 0;
        let mut draw =
            |reader: &mut Reader, engine: &mut Engine<_>, store: &mut Store<_>, direction| {
                reader
                    .input(Input::Turn(direction), now, store, &mut server)
                    .unwrap();
                let mut frames = 0;
                for _ in 0..60 {
                    now += 16;
                    reader.turn_time(store, 16, now).unwrap();
                    if reader.needs_frame() {
                        surface.clear(0);
                        reader.draw(&mut surface, engine, store, &server).unwrap();
                        reader.presented();
                        frames += 1;
                    }
                }
                assert!(!reader.moving());
                assert!(frames > 10, "a two-row turn should have intermediate frames");
            };
        draw(&mut reader, engine, &mut store, 2);
        let warm = engine.stats();
        draw(&mut reader, engine, &mut store, -2);
        assert_eq!(engine.stats().decompressions, warm.decompressions);
        assert_eq!(engine.stats().scales, warm.scales);
        assert_eq!(store.into_backend().reads, 5, "one title read per document");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn full_catalogue_reuses_idle_masks_and_yields_between_titles() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        for i in 0..document_store::MAX_DOCS {
            let title = format!("{} · {i:02}", "Документ 中文 한글 ".repeat(24));
            put(&mut store, &title, "Проверка");
        }
        let mut store = Store::open(FailingStorage::full(store.into_backend()), &mut data).unwrap();
        for _ in 0..store.len() {
            assert!(reader.warm_list(&mut store, engine));
        }
        assert!(!reader.warm_list(&mut store, engine));
        let first = frame(&mut reader, &mut store, &server, engine, "full-library");
        // The dimmed fourth tile reaches the circle at the bottom. Red
        // fractions must never wrap into a saturated blue stripe.
        let edge = first[444 * 466 + 233];
        assert!(edge & 31 <= 1, "unexpected blue component in {edge:#06x}");
        let mut now = 0;
        for (delta, name) in [
            (i16::MAX, "full-library-edge"),
            (i16::MIN, "full-library-top"),
        ] {
            reader
                .input(Input::Turn(delta), now, &mut store, &mut server)
                .unwrap();
            for _ in 0..140 {
                now += 16;
                reader.turn_time(&mut store, 16, now).unwrap();
            }
            assert!(!reader.moving());
            let shot = frame(&mut reader, &mut store, &server, engine, name);
            assert_eq!(first == shot, delta < 0);
        }
        reader.open(&store, 0).unwrap();
        assert!(!reader.warm_list(&mut store, engine));
        // A quick return from reading restores visible titles even though
        // the text window has reclaimed their idle buffers.
        reader
            .input(Input::Back, now + 1, &mut store, &mut server)
            .unwrap();
        let again = frame(&mut reader, &mut store, &server, engine, "restored-library");
        assert!(first == again);
        assert_eq!(store.into_backend().reads, document_store::MAX_DOCS);
    });
}

#[test]
fn full_storage_cannot_trap_user_in_a_save_retry_loop() {
    let mut data = [0; 10240];
    let mut store = Store::open(Ram::default(), &mut data).unwrap();
    let id = put(&mut store, "Проверка", "Несколько слов");
    let mut store = Store::open(FailingStorage::full(store.into_backend()), &mut data).unwrap();
    let mut sync = [0; document_sync::WORK_BYTES];
    let mut server = Server::new(&mut sync).unwrap();
    let mut memory = vec![0; WORK_BYTES];
    let mut index = [0; 1024];
    let mut slots = std::array::from_fn::<_, MAX_ROWS, _>(|_| Slot::default());
    let mut reader = Reader::new(&mut slots, &mut index, &mut memory).unwrap();
    reader.open(&store, 0).unwrap();
    reader
        .input(Input::Tap(27, 233), 0, &mut store, &mut server)
        .unwrap();
    let failure = reader
        .input(Input::Tap(193, 249), 400, &mut store, &mut server)
        .unwrap_err();
    reader.fail(failure);
    assert!(!reader.saving());
    assert!(
        reader
            .input(Input::Tap(320, 297), 800, &mut store, &mut server)
            .is_err()
    );
    assert!(
        !reader
            .input(Input::Back, 900, &mut store, &mut server)
            .unwrap()
    );
    assert_eq!(reader.screen(), Screen::Library);
    assert_eq!(store.progress(id).unwrap().count, 0);
    assert!(
        reader
            .input(Input::Back, 1000, &mut store, &mut server)
            .unwrap()
    );
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn markdown_format_is_per_document_and_returns_to_the_menu() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Notes", "[Chapter](#one)\n\n# First chapter");
        let other = put(&mut store, "Plain", "Another document");
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let plain = frame(&mut reader, &mut store, &server, engine, "format-plain");
        reader
            .input(Input::Tap(97, 136), 0, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        let mut now = 0;
        for enabled in [true, false] {
            for input in [
                Input::Tap(27, 233),
                Input::Turn(1),
                Input::Tap(193, 365),
                Input::Turn(2),
            ] {
                now += 400;
                reader.input(input, now, &mut store, &mut server).unwrap();
                if matches!(input, Input::Turn(_)) {
                    settle(&mut reader, &mut store, &mut now);
                }
            }
            assert_eq!(reader.screen(), Screen::Size);
            let name = if enabled {
                "format-list-plain"
            } else {
                "format-list-markdown"
            };
            frame(&mut reader, &mut store, &server, engine, name);
            now += 400;
            let y = if enabled { 365 } else { 249 };
            reader
                .input(Input::Tap(193, y), now, &mut store, &mut server)
                .unwrap();
            assert_eq!(reader.screen(), Screen::Menu);
            assert_eq!(store.markdown(id), Ok(enabled));
            assert_eq!(store.markdown(other), Ok(false));
            let name = if enabled {
                "format-menu-markdown"
            } else {
                "format-menu-plain"
            };
            frame(&mut reader, &mut store, &server, engine, name);
            prepare(&mut reader, &mut store, engine);
            now += 400;
            reader
                .input(Input::Back, now, &mut store, &mut server)
                .unwrap();
            assert_eq!(reader.screen(), Screen::Reading);
            let after = frame(&mut reader, &mut store, &server, engine, "format-return");
            assert_eq!(after != plain, enabled);
            now += 400;
            reader
                .input(Input::Back, now, &mut store, &mut server)
                .unwrap();
            reader.open(&store, 0).unwrap();
            prepare(&mut reader, &mut store, engine);
            assert!(after == frame(&mut reader, &mut store, &server, engine, "format-reopen"));
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn markdown_link_overlay_scrolls_independently_and_closes_without_reflow() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let url = concat!(
            "https://example.org/reader/guide/markdown/links-and-bookmarks/",
            "getting-started?language=en&document=manual&edition=2026#navigation"
        );
        let text = format!(
            "[Reader guide]({url})\n[First steps](#first-steps)\n\n# First steps\n\
             Open a document from your library. Use the crown to scroll through the text."
        );
        let id = put(&mut store, "Links", &text);
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let before = frame(&mut reader, &mut store, &server, engine, "links-reading");
        let progress = reader.progress();

        let mut now = 400;
        let tap = Input::Tap(97, 136);
        reader
            .input(Input::Turn(1), now, &mut store, &mut server)
            .unwrap();
        assert!(reader.moving());
        reader.input(tap, now, &mut store, &mut server).unwrap();
        assert!(!reader.moving());
        assert_eq!(reader.screen(), Screen::Reading);
        now += 400;
        reader.input(tap, now, &mut store, &mut server).unwrap();
        assert_eq!(reader.screen(), Screen::Link(url.len() as u16));
        let top = frame(&mut reader, &mut store, &server, engine, "link-start");
        reader
            .input(Input::Turn(5), now, &mut store, &mut server)
            .unwrap();
        settle(&mut reader, &mut store, &mut now);
        let end = frame(&mut reader, &mut store, &server, engine, "link-end");
        assert!(top != end);
        reader
            .input(Input::Turn(-1), now, &mut store, &mut server)
            .unwrap();
        assert!(reader.moving(), "Close remains fixed while scrolling");
        reader
            .input(Input::Tap(233, 349), now, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(before == frame(&mut reader, &mut store, &server, engine, "link-closed"));

        reader
            .input(Input::Tap(97, 178), now + 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Searching);
        frame(&mut reader, &mut store, &server, engine, "link-anchor");
        reader
            .input(Input::Back, now + 800, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        assert_eq!(reader.progress(), progress);
        assert!(before == frame(&mut reader, &mut store, &server, engine, "link-back"));
        reader
            .input(Input::Tap(97, 178), now + 1200, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        let destination = frame(&mut reader, &mut store, &server, engine, "link-target");
        assert_ne!(before, destination);
        reader
            .input(Input::Tap(438, 233), now + 1600, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(progress, reader.progress());
    });
}
