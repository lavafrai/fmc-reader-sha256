use super::reader::{FailingStorage, frame, prepare, put, run_reader, settle};
use document_store::{MAX_PATCHES, Ram, Store, digest};
use fmc_reader::reader::{Input, Screen};

#[test]
#[ignore = "requires SANS32_FONT"]
fn retry_after_a_scroll_replays_the_checkbox_not_just_the_position() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Tasks", &"- [ ] Task\n".repeat(12));
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Turn(1), 100, &mut store, &mut server)
            .unwrap();
        let mut now = 100;
        settle(&mut reader, &mut store, &mut now);
        assert!(reader.saving());

        // The row is cached and still visible when its source becomes unavailable.
        let original = store.into_backend();
        let mut offline = original.clone();
        offline.files.clear();
        let mut store = Store::open(offline, &mut data).unwrap();
        reader
            .input(Input::Tap(120, 183), now, &mut store, &mut server)
            .unwrap();
        let Screen::TaskError { offset, value: b'x', full: false } = reader.screen() else {
            panic!("expected retry, got {:?}", reader.screen());
        };
        let dialog = frame(&mut reader, &mut store, &server, engine, "retry-task");
        // The position timer and system pause can both try to save while
        // the user is still deciding whether to retry the task.
        let retry = reader.screen();
        let mut full = Store::open(FailingStorage::full(original.clone()), &mut data).unwrap();
        now += 1_500;
        reader.turn_time(&mut full, 100, now).unwrap();
        reader
            .input(Input::Pause, now, &mut full, &mut server)
            .unwrap();
        reader
            .input(Input::Resume, now + 100, &mut full, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), retry);
        assert!(!reader.saving());
        assert!(dialog == frame(&mut reader, &mut full, &server, engine, "retry-resumed"));
        let mut store = Store::open(original, &mut data).unwrap();
        reader
            .input(Input::Tap(304, 316), now + 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        let mut byte = [0];
        store.read_at(id, offset, &mut byte).unwrap();
        assert_eq!(byte, [b'x']);
        assert_eq!(store.overlay(id).unwrap().len(), 5);
        reader
            .input(Input::Pause, now + 800, &mut store, &mut server)
            .unwrap();
        assert_eq!(store.progress(id).unwrap(), reader.progress());
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn cancelling_a_checkbox_retry_resumes_position_saving() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Tasks", &"- [ ] Task\n".repeat(12));
        store.set_markdown(id, true).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let mut now = 100;
        reader
            .input(Input::Turn(1), now, &mut store, &mut server)
            .unwrap();
        settle(&mut reader, &mut store, &mut now);

        let original = store.into_backend();
        let mut full = Store::open(FailingStorage::full(original.clone()), &mut data).unwrap();
        reader
            .input(Input::Tap(120, 183), now, &mut full, &mut server)
            .unwrap();
        assert!(matches!(reader.screen(), Screen::TaskError { .. }));
        now += 1_500;
        reader.turn_time(&mut full, 100, now).unwrap();
        reader
            .input(Input::Tap(140, 316), now, &mut full, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        assert!(reader.saving());

        let mut store = Store::open(original, &mut data).unwrap();
        assert_ne!(store.progress(id).unwrap(), reader.progress());
        reader.turn_time(&mut store, 16, now + 16).unwrap();
        assert_eq!(store.progress(id).unwrap(), reader.progress());
        assert!(store.overlay(id).unwrap().is_empty());
        assert!(!reader.saving());
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn checkbox_uses_the_published_value_when_save_reports_a_late_error() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Tasks", "- [ ] Task");
        store.set_markdown(id, true).unwrap();
        let mut store =
            Store::open(FailingStorage::after_save(store.into_backend()), &mut data).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        let original = frame(&mut reader, &mut store, &server, engine, "late-save-before");
        for (now, value) in [(400, b'x'), (800, b' ')] {
            reader
                .input(Input::Tap(96, 147), now, &mut store, &mut server)
                .unwrap();
            assert_eq!(reader.screen(), Screen::Reading);
            let mut byte = [0];
            store.read_at(id, 3, &mut byte).unwrap();
            assert_eq!(byte, [value]);
            let current = frame(&mut reader, &mut store, &server, engine, "late-save-after");
            assert_eq!(current == original, value == b' ');
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn full_patch_bank_keeps_reading_and_allows_undo() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let line = "- [ ] Task\n";
        let id = put(&mut store, "Tasks", &line.repeat(MAX_PATCHES + 1));
        store.set_markdown(id, true).unwrap();
        for i in 1..=MAX_PATCHES {
            store
                .patch_task(id, (i * line.len() + 3) as u32, b'x')
                .unwrap();
        }
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(90, 150), 400, &mut store, &mut server)
            .unwrap();
        assert!(matches!(reader.screen(), Screen::TaskError { full: true, .. }));
        frame(&mut reader, &mut store, &server, engine, "task-limit");
        reader
            .input(Input::Tap(233, 294), 800, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Reading);
        reader
            .input(Input::Tap(90, 222), 1200, &mut store, &mut server)
            .unwrap();
        assert_eq!(store.overlay(id).unwrap().len(), (MAX_PATCHES - 1) * 5);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn corrupt_edits_offer_a_way_to_export_the_intact_original() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Tasks", "- [ ] Friday");
        store.patch_task(id, 3, b'x').unwrap();
        let mut ram = store.into_backend();
        ram.files.retain(|name, _| !name.starts_with('o'));
        let mut store = Store::open(ram, &mut data).unwrap();
        reader.open(&store, 0).unwrap();
        reader.prepare(&mut store, engine, 1).unwrap();
        assert_eq!(reader.screen(), Screen::DamagedEdits);
        assert!(!reader.pending());
        frame(&mut reader, &mut store, &server, engine, "damaged-edits");
        reader
            .input(Input::Tap(230, 340), 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn interrupted_update_is_distinct_from_an_ongoing_cleanup() {
    run_reader(|engine, mut reader, mut server| {
        let mut data = [0; 10240];
        let mut store = Store::open(Ram::default(), &mut data).unwrap();
        let id = put(&mut store, "Tasks", "Old");
        let version = store.meta(id).unwrap().version;
        store
            .begin(id, version, "Tasks", 3, digest(b"New"))
            .unwrap();
        let mut store = Store::open(store.into_backend(), &mut data).unwrap();
        reader.open(&store, 0).unwrap();
        prepare(&mut reader, &mut store, engine);
        reader
            .input(Input::Tap(27, 233), 400, &mut store, &mut server)
            .unwrap();
        reader
            .input(Input::Turn(5), 800, &mut store, &mut server)
            .unwrap();
        let mut now = 800;
        settle(&mut reader, &mut store, &mut now);
        reader
            .input(Input::Tap(193, 365), now, &mut store, &mut server)
            .unwrap();
        reader
            .input(Input::Tap(233, 223), now + 400, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::PendingUpdate);
        frame(&mut reader, &mut store, &server, engine, "pending-update");
        reader
            .input(Input::Back, now + 800, &mut store, &mut server)
            .unwrap();
        assert_eq!(reader.screen(), Screen::Library);
        assert!(store.has_pending_update(id));
    });
}
