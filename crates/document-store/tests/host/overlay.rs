use super::*;
use reader_text::ReadAt;

#[test]
fn canonical_bytes_survive_restart_and_do_not_mutate_shared_blocks() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let base = "- [ ] Я\n- [X]".as_bytes();
    let book = put(&mut store, 0, 0, base).unwrap().0;
    let id = book.id;
    let copy = put(&mut store, 0, 0, base).unwrap().0;
    let original = store.snapshot(id).unwrap();
    store.patch_task(id, 12, b' ').unwrap();
    store.patch_task(id, 3, b'x').unwrap();
    store.set_markdown(id, true).unwrap();
    store
        .save_reading(id, &Progress::default(), ReadingState::Finished)
        .unwrap();
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    let wire = [3, 0, 0, 0, b'x', 12, 0, 0, 0, b' '];
    assert_eq!(store.overlay(id).unwrap(), wire);
    assert_eq!(store.snapshot(id).unwrap().overlay_hash, Some(digest(&wire)));
    assert_eq!(store.meta(id).unwrap(), book);
    assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
    assert_eq!(store.markdown(id), Ok(true));
    assert_eq!(get(&mut store, id), "- [x] Я\n- [ ]".as_bytes());
    assert_eq!(get(&mut store, copy.id), base);
    let mut raw = [0; 14];
    store.read_base_at(id, 0, &mut raw).unwrap();
    assert_eq!(raw, base);
    let mut doc = store.document(id).unwrap();
    doc.read_at(4, &mut raw[..9]).unwrap();
    assert_eq!(&raw[..9], "] Я\n- [ ".as_bytes());
    store.patch_task(id, 3, b' ').unwrap();
    store.patch_task(id, 12, b'x').unwrap();
    assert_eq!(store.snapshot(id).unwrap(), original);
    assert_eq!(get(&mut store, id), base);
    assert!(store.backend.files.keys().all(|key| !key.starts_with('o')));
}

#[test]
fn patch_keeps_utf8_intact_and_rejects_bad_task_markers() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, "Я *".as_bytes()).unwrap().0.id;
    for offset in [0, 1, 4, u32::MAX] {
        assert_eq!(store.patch_byte(id, offset, b'x'), Err(Error::Invalid));
    }
    assert_eq!(store.patch_byte(id, 2, 0xff), Err(Error::Invalid));
    assert_eq!(store.patch_task(id, 2, b'*'), Err(Error::Invalid));
    assert_eq!(store.patch_task(id, 3, b'x'), Err(Error::Invalid));
    assert!(store.overlay(id).unwrap().is_empty());
}

#[test]
fn full_bank_still_permits_reverting_and_replacing_entries() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, &[b' '; MAX_PATCHES + 1])
        .unwrap()
        .0
        .id;
    for i in (0..MAX_PATCHES as u32).rev() {
        store.patch_byte(id, i, b'x').unwrap();
    }
    let snapshot = store.snapshot(id).unwrap();
    assert_eq!(store.patch_byte(id, MAX_PATCHES as u32, b'x'), Err(Error::PatchLimit));
    assert_eq!(store.patch_task(id, MAX_PATCHES as u32, b'x'), Err(Error::PatchLimit));
    assert_eq!(store.snapshot(id).unwrap(), snapshot);
    store.patch_byte(id, 3, b'X').unwrap();
    store.patch_byte(id, 4, b' ').unwrap();
    store.patch_byte(id, MAX_PATCHES as u32, b'x').unwrap();
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    let mut effective = [b'x'; MAX_PATCHES + 1];
    effective[3] = b'X';
    effective[4] = b' ';
    assert_eq!(get(&mut store, id), effective);
    store.delete(id, 1).unwrap();
    assert!(store.backend.files.is_empty());
}

#[test]
fn a_random_task_probe_uses_a_whole_page_without_overwriting_an_incoming_packet() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let mut page = std::vec![b'a'; MAX_BLOCK];
    let at = MAX_BLOCK - WORK_BYTES;
    page[at] = b' ';
    let id = store
        .begin(0, 0, "book", MAX_BLOCK as u32, digest(&page))
        .unwrap();
    assert!(!store.offer(block(&page)).unwrap());
    store.write(&page).unwrap();
    store.commit().unwrap();

    let data = b"next";
    let next = store
        .begin(0, 0, "next", data.len() as u32, digest(data))
        .unwrap();
    assert!(!store.offer(block(data)).unwrap());
    store.write(&data[..2]).unwrap();
    store.patch_task(id, at as u32, b' ').unwrap();
    assert_eq!(store.scratch[..], page[at..]);
    store.patch_task(id, at as u32, b'x').unwrap();
    store.write(&data[2..]).unwrap();
    store.commit().unwrap();
    assert_eq!(get(&mut store, next), data);
    assert_eq!(get(&mut store, id)[at], b'x');
}

#[test]
fn explicit_recovery_requires_current_base_and_fresh_proof_of_damage() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let doc = put(&mut store, 0, 0, b"[ ]").unwrap().0;
    let id = doc.id;
    store.patch_task(id, 1, b'x').unwrap();
    assert_eq!(store.discard_damaged_overlay(id, doc.hash), Err(Error::Conflict));
    assert_eq!(get(&mut store, id), b"[x]");

    store.begin(id, 1, "new", 3, digest(b"[ ]")).unwrap();
    assert!(store.has_pending_update(id));
    assert_eq!(store.discard_damaged_overlay(id, doc.hash), Err(Error::Busy));
    store.abort_deferred().unwrap();
    assert!(!store.has_pending_update(id));
    store.gc().unwrap();
    let mut broken = store.into_backend();
    let name = Name::overlay(id, 0x10);
    broken.files.get_mut(name.as_str()).unwrap()[0] ^= 1;
    for missing in [false, true] {
        if missing {
            broken.files.remove(name.as_str());
        }
        let mut store = Store::open(broken.clone(), &mut memory).unwrap();
        assert_eq!(
            store.discard_damaged_overlay(id, digest(b"other")),
            Err(Error::Conflict)
        );
        store.discard_damaged_overlay(id, doc.hash).unwrap();
        assert_eq!(store.snapshot(id).unwrap().overlay_hash, None);
        assert_eq!(get(&mut store, id), b"[ ]");
    }
}

#[test]
fn swapped_corrupt_or_unrelated_sidecars_are_never_applied() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let a = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    let b = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    store.patch_task(a, 1, b'x').unwrap();
    store.patch_task(b, 1, b'x').unwrap();
    let ram = store.into_backend();
    for mode in 0..3 {
        let mut bad = ram.clone();
        let key = Name::overlay(a, 0x10);
        match mode {
            0 => bad.files.get_mut(key.as_str()).unwrap()[4] ^= 1,
            1 => {
                let other = bad.files[Name::overlay(b, 0x10).as_str()].clone();
                bad.files.insert(key.as_str().into(), other);
            }
            _ => {
                bad.root[slot(0) + 20] ^= 1;
                let check = digest(&bad.root[..CHECK]);
                bad.root[CHECK..].copy_from_slice(&check);
            }
        }
        let mut store = Store::open(bad, &mut memory).unwrap();
        assert_eq!(store.read_at(a, 0, &mut [0; 3]), Err(Error::Corrupt));
        assert_eq!(store.snapshot(a), Err(Error::Corrupt));
        assert_eq!(get(&mut store, b), b"[x]");
    }
}
