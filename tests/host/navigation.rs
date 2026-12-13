use super::reader::{frame, prepare, put, run_reader, settle};
use document_store::{Ram, ReadingState, Store};
use fmc_reader::reader::{Input, Screen};

#[test]
#[ignore = "requires SANS32_FONT"]
fn search_previews_are_reversible_and_pause_stops_reads() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let context = "Read the next page.\n".repeat(165);
        let text = format!("{context}ABC one\n{context}aBc two\n{context}");
        let id = put(&mut store, "Search", &text);
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let start = reader.progress();
        let mut now = 0;
        macro_rules! act {
            ($event:expr) => {{
                now += 400;
                reader.input($event, now, &mut store, &mut server).unwrap();
            }};
        }
        macro_rules! capture {
            ($name:literal) => {
                frame(&mut reader, &mut store, &server, engine, $name)
            };
        }

        act!(Input::Tap(24, 233));
        act!(Input::Turn(2));
        settle(&mut reader, &mut store, &mut now);
        capture!("search-menu");
        act!(Input::Tap(193, 365));
        assert_eq!(reader.screen(), Screen::Keyboard);
        assert!(reader.accepts_touch(193, 365, now + 120));
        #[cfg(feature = "locale-ru")]
        {
            capture!("keyboard-ru");
            act!(Input::Tap(122, 385));
        }
        let idle = capture!("keyboard-en");
        let misses = engine.stats().line_misses;
        assert_eq!(reader.key_preview(Some((49, 237))), cfg!(feature = "haptic"));
        let held = capture!("keyboard-held");
        assert!(held != idle);
        assert!(!reader.key_preview(None));
        assert!(capture!("keyboard-up") == idle);
        // The keycaps are glyphs. Only the query and layout name need lines.
        assert!(engine.stats().line_misses - misses <= 5);
        // A B C, temporary 1, erase and submit.
        act!(Input::Tap(49, 237));
        act!(Input::Tap(287, 309));
        act!(Input::Tap(179, 309));
        act!(Input::Tap(122, 385));
        act!(Input::Tap(109, 140));
        capture!("keyboard-numeric");
        act!(Input::Tap(270, 385));
        act!(Input::Tap(344, 385));
        assert_eq!(reader.screen(), Screen::Searching);
        reader.prepare(&mut store, engine, 1).unwrap();
        capture!("search-start");
        act!(Input::Tap(353, 361));
        assert_eq!(reader.screen(), Screen::Paused);
        let reads = reader.page_reads();
        for _ in 0..5 {
            reader.prepare(&mut store, engine, 1).unwrap();
        }
        assert!(!reader.pending());
        assert_eq!(reader.page_reads(), reads);
        capture!("search-paused");
        act!(Input::Tap(353, 361));
        act!(Input::Pause);
        act!(Input::Resume);
        assert_eq!(reader.screen(), Screen::Paused);
        act!(Input::Tap(353, 361));
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Results);
        let first = capture!("search-first");
        assert_eq!(reader.progress(), start);
        act!(Input::Tap(353, 361));
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Results);
        assert!(capture!("search-second") != first);
        act!(Input::Tap(353, 361));
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Missing);
        capture!("search-end");
        act!(Input::Tap(113, 361));
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Results);
        assert!(capture!("search-previous") == first);
        act!(Input::Turn(1));
        settle(&mut reader, &mut store, &mut now);
        act!(Input::Back);
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert_eq!(reader.progress(), start);
        assert_eq!(store.progress(id).unwrap(), start);
        act!(Input::Tap(24, 233));
        act!(Input::Turn(2));
        settle(&mut reader, &mut store, &mut now);
        act!(Input::Tap(193, 365));
        // The last query persists while this document remains open.
        act!(Input::Tap(344, 385));
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Results);
        act!(Input::Tap(233, 361));
        assert_eq!(reader.screen(), Screen::Reading);
        assert_eq!(reader.progress().byte_offset, context.len() as u32);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn encoded_hash_belongs_to_the_name_and_only_a_literal_hash_starts_the_anchor() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Index", "[C](C%23.md#first)");
        let target = put(&mut store, "C#.md", &format!("{}# First\n", "Body\n".repeat(24)));
        store.set_markdown(id, true).unwrap();
        store.set_markdown(target, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let source = frame(&mut reader, &mut store, &server, engine, "link-hash");
        reader
            .input(Input::Tap(62, 135), 400, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(reader.progress().byte_offset > 0);
        reader
            .input(Input::Back, 800, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert!(source == frame(&mut reader, &mut store, &server, engine, "link-hash-return"));
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn long_anchor_skips_a_heading_with_the_same_first_64_characters() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let prefix = "a".repeat(64);
        let first = format!("[Go](#{prefix}z)\n# {prefix}x\n");
        let text = format!("{first}# {prefix}Z\n{}", "Body\n".repeat(24));
        let id = put(&mut store, "Index", &text);
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(62, 135), 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Searching);
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert_eq!(reader.progress().byte_offset as usize, first.len());
        reader
            .input(Input::Back, 800, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.progress().byte_offset, 0);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn cancelling_a_link_while_opening_preserves_target_progress() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let index = put(&mut store, "Index", "[Book](book.md#end)");
        let text = format!("{}# End\n", "Body text\n".repeat(600));
        let book = put(&mut store, "Book.md", &text);
        store.set_markdown(index, true).unwrap();
        store.set_markdown(book, true).unwrap();
        let mut saved = store.progress(book).unwrap();
        saved.byte_offset = 140;
        store.save_progress(book, &saved).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(88, 136), 400, &mut store, &mut server)
            .unwrap();
        for _ in 0..100 {
            reader.prepare(&mut store, engine, 1).unwrap();
            if reader.screen() == Screen::Reading {
                break;
            }
        }
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(!reader.ready());
        reader.turn_time(&mut store, 16, 2000).unwrap();
        assert_eq!(reader.progress(), saved);
        reader
            .input(Input::Tap(230, 340), 2400, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.progress().byte_offset, 0);
        assert_eq!(store.progress(book).unwrap(), saved);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn double_back_restores_the_original_reading_state_before_reflow() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let text = format!("[End](#end)\n{}# End\n", "Body text\n".repeat(60));
        let id = put(&mut store, "Index", &text);
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(88, 136), 400, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        reader.turn_time(&mut store, 16, 2000).unwrap();
        assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
        reader
            .input(Input::Back, 2100, &mut store, &mut server)
            .unwrap();
        assert!(!reader.ready());
        reader
            .input(Input::Back, 2200, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
        assert_eq!(store.progress(id).unwrap().byte_offset, 0);
        assert_eq!(store.reading_state(id), Ok(ReadingState::Reading));
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn expanding_a_final_link_to_plain_text_keeps_the_end_in_view() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let body = "Body text\n".repeat(30);
        let text = format!("{body}[Site](https://site.org/{})\n", "a".repeat(510));
        let id = put(&mut store, "Index", &text);
        store.set_markdown(id, true).unwrap();
        let mut saved = store.progress(id).unwrap();
        saved.byte_offset = text.len() as u32 - 1;
        store.save_progress(id, &saved).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let mut now = 1500;
        reader.turn_time(&mut store, 16, now).unwrap();
        assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
        for event in [
            Input::Tap(27, 233),
            Input::Turn(1),
            Input::Tap(193, 365),
            Input::Turn(2),
            Input::Tap(193, 249),
            Input::Back,
        ] {
            now += 400;
            reader.input(event, now, &mut store, &mut server).unwrap();
            settle(&mut reader, &mut store, &mut now);
        }
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(!store.markdown(id).unwrap());
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Back, now + 400, &mut store, &mut server)
            .unwrap();
        assert!(store.progress(id).unwrap().byte_offset as usize > body.len());
        assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn an_unreadable_title_makes_even_one_match_require_confirmation() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Index", "[Book](book.md)");
        store.set_markdown(id, true).unwrap();
        put(&mut store, "Book.md", "Go here");
        let damaged = put(&mut store, "Other", "Unreadable title");
        let mut raw = store.into_backend();
        let prefix = format!("t{damaged:08x}");
        raw.files.retain(|name, _| !name.starts_with(&prefix));
        let mut store = Store::open(raw, &mut data).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(88, 136), 400, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::ChooseTarget);
        frame(&mut reader, &mut store, &server, engine, "link-incomplete");
        reader
            .input(Input::Tap(193, 249), 800, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn a_task_toggles_the_overlay_and_restores_uppercase_source() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let text = "- [X] Read\n- [ ] Buy milk\n\nOne\nTwo\nThree\nFour\nFive\nSix";
        let id = put(&mut store, "Tasks", text);
        store.set_markdown(id, true).unwrap();
        let initial = store.snapshot(id).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let before = frame(&mut reader, &mut store, &server, engine, "tasks-before");
        let mut byte = [0];
        reader
            .input(Input::Turn(1), 100, &mut store, &mut server)
            .unwrap();
        assert!(reader.moving());
        reader
            .input(Input::Tap(75, 141), 200, &mut store, &mut server)
            .unwrap();
        assert!(!reader.moving());
        assert_eq!(store.snapshot(id).unwrap(), initial);
        for (now, value) in [(400, b' '), (800, b'X')] {
            reader
                .input(Input::Tap(75, 141), now, &mut store, &mut server)
                .unwrap();
            store.read_at(id, 3, &mut byte).unwrap();
            assert_eq!(byte[0], value);
            assert_eq!(reader.screen(), Screen::Reading);
            assert!(reader.ready());
            if now == 400 {
                assert!(frame(&mut reader, &mut store, &server, engine, "tasks-after") != before);
            }
        }
        assert_eq!(store.snapshot(id).unwrap(), initial);
        assert!(frame(&mut reader, &mut store, &server, engine, "tasks-restored") == before);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn failed_anchor_scan_can_retry_without_losing_the_reading_position() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let source = format!("[Find](#section)\n{}# Section\n", "Body text\n".repeat(300));
        let id = put(&mut store, "Index", &source);
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let origin = reader.progress();
        reader
            .input(Input::Tap(88, 136), 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Searching);
        let original = store.into_backend();
        let mut missing = original.clone();
        missing.files.clear();
        let mut store = Store::open(missing, &mut data).unwrap();
        reader.prepare(&mut store, engine, 1).unwrap();
        assert_eq!(reader.screen(), Screen::SearchError);
        assert!(!reader.pending());
        assert_eq!(reader.progress(), origin);
        frame(&mut reader, &mut store, &server, engine, "link-retry");
        let mut restored = Store::open(original, &mut data).unwrap();
        reader
            .input(Input::Tap(314, 318), 800, &mut restored, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Searching);
        reader
            .input(Input::Pause, 810, &mut restored, &mut server)
            .unwrap();
        reader
            .input(Input::Resume, 840, &mut restored, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Paused);
        frame(&mut reader, &mut restored, &server, engine, "link-paused");
        reader
            .input(Input::Tap(314, 318), 1200, &mut restored, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Searching);
        prepare(&mut reader, &mut restored, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(reader.progress().byte_offset > 0);
        reader
            .input(Input::Back, 1600, &mut restored, &mut server)
            .unwrap();
        prepare(&mut reader, &mut restored, engine);
        assert_eq!(reader.progress(), origin);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn busy_deletion_preserves_the_document_and_returns_to_the_library() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let old = put(&mut store, "Old", "Being removed");
        let remaining = put(&mut store, "New", "Keep this document");
        store
            .delete_deferred(old, store.meta(old).unwrap().version)
            .unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(27, 233), 400, &mut store, &mut server)
            .unwrap();
        let mut now = 800;
        reader
            .input(Input::Turn(5), now, &mut store, &mut server)
            .unwrap();
        settle(&mut reader, &mut store, &mut now);
        reader
            .input(Input::Tap(193, 365), now, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::ConfirmDelete);
        reader
            .input(Input::Tap(233, 223), now + 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Error(fmc_reader::locale::BUSY));
        frame(&mut reader, &mut store, &server, engine, "delete-busy");
        assert_eq!(reader.progress(), store.progress(remaining).unwrap());
        reader
            .input(Input::Back, now + 800, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
        while !store.gc_step().unwrap() {}
        assert_eq!(store.len(), 1);
        assert_eq!(store.at(0).unwrap().id, remaining);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn local_links_scan_one_title_per_step_and_return_to_the_source() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Index", "[Book](my%20book.md#first-steps)");
        let target = put(
            &mut store,
            "My Book",
            &format!("{}# First steps\n", "Body\n".repeat(24)),
        );
        store.set_markdown(id, true).unwrap();
        store.set_markdown(target, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let original = frame(&mut reader, &mut store, &server, engine, "link-source");
        reader
            .input(Input::Tap(88, 136), 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Resolving);
        reader.prepare(&mut store, engine, 1).unwrap();
        assert_eq!(reader.screen(), Screen::Resolving);
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(reader.progress().byte_offset > 0);
        reader
            .input(Input::Back, 800, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert!(original == frame(&mut reader, &mut store, &server, engine, "link-return"));
        put(&mut store, "MY BOOK", "Duplicate");
        reader
            .input(Input::Tap(88, 136), 1200, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::ChooseTarget);
        frame(&mut reader, &mut store, &server, engine, "link-ambiguous");
        reader
            .input(Input::Tap(193, 191), 1600, &mut store, &mut server)
            .unwrap();
        prepare(&mut reader, &mut store, engine);
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(reader.progress().byte_offset > 0);
    });
}
