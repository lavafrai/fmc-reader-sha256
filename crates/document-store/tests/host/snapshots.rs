use super::*;

pub(super) fn write_request(tx: u64, expected: Snapshot, bytes: &[u8]) -> WriteRequest<'static> {
    WriteRequest {
        tx,
        expected,
        title: "Глава 二",
        len: bytes.len() as u32,
        hash: digest(bytes),
        policy: OverlayPolicy::Preserve,
        markdown: Some(true),
    }
}

#[test]
fn fmr3_045_library_opens_in_place_and_legacy_stage_requires_explicit_abort() {
    // Independent 0.4.5 fixture. Do not construct it with the current writer.
    let text = b"- [ ]";
    let mut ram = Ram::default();
    let root = &mut ram.root;
    root.resize(4096, 0);
    root[..4].copy_from_slice(b"FMR3");
    root[4] = 1; // count
    root[8] = 2; // next id
    root[12] = 2; // next block
    let doc = &mut root[320..488];
    doc[0] = 1;
    doc[4] = 1;
    doc[8] = 5;
    doc[12] = 1;
    doc[16] = 4;
    doc[18] = 1;
    doc[19] = 1;
    doc[20..52].copy_from_slice(&digest(text));
    doc[52..84].copy_from_slice(&digest(b"Book"));
    doc[84..88].copy_from_slice(&0xbff6_7b2cu32.to_le_bytes());
    doc[88] = 3; // position
    doc[96] = 28;
    doc[98] = 1; // bookmark count
    doc[99] = 8 | 4 | 2; // Markdown, CRC, reading
    doc[100] = 2; // bookmark
    doc[164] = 1; // restart
    root.copy_within(320..404, 64); // pending update, no blocks yet
    root[64 + 4] = 2;
    root[64 + 12] = 0;
    root[64 + 18] = 0;
    root[64 + 19] = 0;
    let check = digest(&root[..4064]);
    root[4064..].copy_from_slice(&check);
    let page = "m00000001100000000";
    let mut manifest = std::vec![0; 44];
    manifest[4] = 1;
    manifest[8] = 5;
    manifest[12..].copy_from_slice(&digest(text));
    manifest.extend(digest(&[page.as_bytes(), &manifest].concat()));
    ram.files.insert(page.into(), manifest);
    ram.files
        .insert("t00000001100000000".into(), b"Book".to_vec());
    ram.files
        .insert("t00000001000000000".into(), b"Book".to_vec());
    ram.files.insert("b00000001000000000".into(), text.to_vec());

    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(ram.clone(), &mut memory).unwrap();
    assert_eq!(get(&mut store, 1), text);
    assert_eq!(store.title(1, &mut [0; 8]), Ok("Book"));
    assert_eq!(store.markdown(1), Ok(true));
    assert_eq!(store.crc32(1), Ok(Some(0xbff6_7b2c)));
    let progress = store.progress(1).unwrap();
    assert_eq!((progress.px, progress.byte_offset, progress.restart), (28, 3, 1));
    assert_eq!(progress.bookmarks[0], 2);
    assert_eq!(store.reading_state(1), Ok(ReadingState::Reading));
    let request = WriteRequest {
        title: "Book",
        ..write_request(1, store.snapshot(1).unwrap(), text)
    };
    assert_eq!(store.begin_write(request), Err(Error::Busy));
    assert_eq!(store.backend.root, ram.root);
    assert_eq!(store.backend.files, ram.files);
    store.patch_task(1, 3, b'x').unwrap();
    store.abort().unwrap();
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    assert_eq!(get(&mut store, 1), b"- [x]");
    assert_eq!(store.progress(1), Ok(progress));
    assert_eq!(store.begin_write(request), Err(Error::Conflict));
    store.patch_task(1, 3, b' ').unwrap();
    assert_eq!(store.begin_write(request), Ok(1));
}

#[test]
fn create_replays_verified_blocks_one_at_a_time_and_keeps_commit_receipt() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let bytes = sample(256 * 1024);
    let request = write_request(u64::MAX, Snapshot::default(), &bytes);
    assert_eq!(store.tx_status(request.tx), Ok(TxStatus::Unknown));
    let id = store.begin_write(request).unwrap();
    assert_eq!(store.resume_step(), Ok(true));
    feed(&mut store, &bytes).unwrap();
    let total = store.staged();
    assert!(total > 1);
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    assert_eq!(store.tx_status(request.tx), Ok(TxStatus::Staged(id)));
    let changed = WriteRequest { markdown: None, ..request };
    assert_eq!(store.begin_write(changed), Err(Error::Conflict));
    assert_eq!(store.begin_write(request), Ok(id));
    assert_eq!(store.commit(), Err(Error::Busy));
    for i in 1..=total {
        assert_eq!(store.resume_step(), Ok(i == total));
        assert_eq!(store.staged(), i);
    }
    assert_eq!(store.commit().unwrap().id, id);
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    assert_eq!(store.tx_status(request.tx), Ok(TxStatus::Committed(id)));
    assert_eq!(store.begin_write(request), Err(Error::Conflict));
    assert_eq!(store.len(), 1);
    assert_eq!(store.markdown(id), Ok(true));
    assert_eq!(get(&mut store, id), bytes);
}

#[test]
fn concurrent_patch_conflicts_at_resume_and_commit_but_exact_undo_is_allowed() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    let snapshot = store.snapshot(id).unwrap();
    let bytes = sample(5000);
    let req = write_request(7, snapshot, &bytes);
    assert_eq!(store.begin_write(req), Ok(id));
    store.patch_task(id, 1, b'x').unwrap();
    assert_eq!(store.resume_step(), Err(Error::Conflict));
    assert_eq!(store.begin_write(req), Err(Error::Conflict));
    assert_eq!(store.tx_status(7), Ok(TxStatus::Conflict));
    store.patch_task(id, 1, b' ').unwrap();
    assert_eq!(store.resume_step(), Ok(true));
    assert!(!store.offer(block(&bytes)).unwrap());
    store.write(&bytes[..312]).unwrap();
    store.patch_task(id, 1, b'x').unwrap();
    store.write(&bytes[312..]).unwrap();
    assert_eq!(store.commit(), Err(Error::Conflict));
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    assert_eq!(store.tx_status(7), Ok(TxStatus::Conflict));
    let changed = WriteRequest {
        expected: store.snapshot(id).unwrap(),
        policy: OverlayPolicy::Replace,
        ..req
    };
    assert_eq!(store.begin_write(changed), Err(Error::Conflict));
    assert_eq!(get(&mut store, id), b"[x]");
    store.patch_task(id, 1, b' ').unwrap();
    assert_eq!(store.tx_status(7), Ok(TxStatus::Staged(id)));
    assert_eq!(store.begin_write(req), Ok(id));
    assert_eq!(store.resume_step(), Ok(true));
    store.commit().unwrap();
    assert_eq!(get(&mut store, id), bytes);
}

#[test]
fn preserve_repair_materialize_and_explicit_replacement_are_distinct() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    store.patch_task(id, 1, b'x').unwrap();
    store.set_markdown(id, true).unwrap();
    let mut progress = Progress {
        byte_offset: 2,
        count: 1,
        ..Progress::default()
    };
    progress.bookmarks[0] = 1;
    store
        .save_reading(id, &progress, ReadingState::Finished)
        .unwrap();
    let snapshot = store.snapshot(id).unwrap();
    assert_eq!(
        store.begin_write(write_request(2, snapshot, b"new")),
        Err(Error::Conflict)
    );
    let repair = write_request(2, snapshot, b"[ ]");
    store.backend.files.remove(Name::data(1).as_str());
    store.begin_write(repair).unwrap();
    assert!(store.resume_step().unwrap());
    assert_eq!(feed(&mut store, b"[ ]"), Ok(3));
    store.commit().unwrap();
    while !store.gc_step().unwrap() {}
    assert_eq!(store.snapshot(id).unwrap(), snapshot);
    assert_eq!(get(&mut store, id), b"[x]");
    let materialize = WriteRequest {
        policy: OverlayPolicy::Materialize,
        ..write_request(3, snapshot, b"[x]")
    };
    assert_eq!(
        store.begin_write(WriteRequest { len: 1, ..materialize }),
        Err(Error::Invalid)
    );
    store.begin_write(materialize).unwrap();
    assert!(store.resume_step().unwrap());
    feed(&mut store, b"[x]").unwrap();
    store.commit().unwrap();
    assert_eq!(store.progress(id), Ok(progress));
    assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
    assert_eq!(store.snapshot(id).unwrap().base_hash, digest(b"[x]"));
    assert!(store.overlay(id).unwrap().is_empty());
    store.patch_task(id, 1, b' ').unwrap();
    let replacement = WriteRequest {
        policy: OverlayPolicy::Replace,
        ..write_request(4, store.snapshot(id).unwrap(), b"new")
    };
    assert_eq!(store.begin_write(replacement), Err(Error::Busy));
    while !store.gc_step().unwrap() {}
    store.begin_write(replacement).unwrap();
    assert!(store.resume_step().unwrap());
    feed(&mut store, b"new").unwrap();
    store.commit().unwrap();
    assert!(store.overlay(id).unwrap().is_empty());
    assert_eq!(get(&mut store, id), b"new");
    while !store.gc_step().unwrap() {}
    assert!(store.backend.files.keys().all(|key| !key.starts_with('o')));
}

#[test]
fn explicit_display_changes_are_guarded_but_unrelated_mode_edits_survive() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"old").unwrap().0.id;
    let mut request = write_request(2, store.snapshot(id).unwrap(), b"new");
    request.markdown = Some(false);
    store.begin_write(request).unwrap();
    assert!(store.resume_step().unwrap());
    feed(&mut store, b"new").unwrap();
    store.set_markdown(id, true).unwrap();
    assert_eq!(store.commit(), Err(Error::Conflict));
    assert_eq!(store.begin_write(request), Err(Error::Conflict));
    request.tx += 1;
    request.markdown = None;
    assert_eq!(store.begin_write(request), Err(Error::Busy));
    store.abort().unwrap();
    store.begin_write(request).unwrap();
    assert!(store.resume_step().unwrap());
    store.set_markdown(id, false).unwrap();
    feed(&mut store, b"new").unwrap();
    store.commit().unwrap();
    assert_eq!(store.markdown(id), Ok(false));
}

#[test]
fn title_edit_cannot_be_overwritten_by_stale_writes() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"original").unwrap().0.id;
    let req = write_request(2, store.snapshot(id).unwrap(), b"new");
    store.begin_write(req).unwrap();
    assert!(store.resume_step().unwrap());
    feed(&mut store, b"new").unwrap();
    assert_eq!(store.rename(id, 1, "new title"), Err(Error::Busy));
    assert_eq!(store.delete_deferred(id, 1), Err(Error::Busy));
    assert_eq!(store.tx_status(2), Ok(TxStatus::Staged(id)));
    store.abort().unwrap();
    store.rename(id, 1, "new title").unwrap();
    assert_eq!(store.commit(), Err(Error::Busy));
    assert_eq!(store.begin_write(req), Err(Error::Conflict));
    assert_eq!(store.title_hash(id), Ok(digest(b"new title")));
    assert_eq!(get(&mut store, id), b"original");
}

#[test]
fn deferred_collection_survives_restart_and_keeps_shared_blocks() {
    let mut memory = [0; STORE_BYTES];
    let bytes = sample(2 * 1024 * 1024);
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let doc = put(&mut store, 0, 0, &bytes).unwrap().0;
    let copy = put(&mut store, 0, 0, &bytes).unwrap().0;
    assert!(doc.blocks > PAGE);
    store.delete_deferred(doc.id, 1).unwrap();
    assert!(!store.gc_step().unwrap());
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    let mut steps = 1;
    while !store.gc_step().unwrap() {
        steps += 1;
    }
    assert!(steps >= 2 * doc.blocks.div_ceil(PAGE));
    assert_eq!(get(&mut store, copy.id), bytes);
    store.delete(copy.id, 1).unwrap();
    assert!(store.backend.files.is_empty());
}
