use super::*;
use reader_text::ReadAt;

#[test]
fn concurrent_library_edits_keep_the_staged_manifest_live() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let data = sample(1024 * 1024);
    let first = put(&mut store, 0, 0, &data).unwrap().0;
    let other = put(&mut store, 0, 0, b"second").unwrap().0;
    let id = store
        .begin(0, 0, "title", data.len() as u32, digest(&data))
        .unwrap();
    assert_eq!(feed(&mut store, &data), Ok(0));
    store.delete(first.id, 1).unwrap();
    store.rename(other.id, 1, "renamed").unwrap();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.begin(0, 0, "title", data.len() as u32, digest(&data)), Ok(id));
    assert_eq!(store.staged_len(), data.len() as u32);
    store.commit().unwrap();
    assert_eq!(get(&mut store, id), data);
    store.delete(other.id, 2).unwrap();
    store.delete(id, 1).unwrap();
    assert!(ram.files.is_empty());
}

#[test]
fn even_one_colliding_filter_slot_cannot_change_deduplication() {
    let data = sample(64 * 1024);
    for size in [STORE_BYTES, STORE_BYTES + 32, FAST_STORE_BYTES] {
        let mut memory = std::vec![0xff;size];
        let mut store = Store::open(Ram::default(), &mut memory).unwrap();
        for copy in 0..3 {
            let id = store
                .begin(0, 0, "title", data.len() as u32, digest(&data))
                .unwrap();
            for part in data.chunks(512) {
                let reused = store.offer(block(part)).unwrap();
                assert_eq!(reused, copy > 0);
                if !reused {
                    store.write(part).unwrap();
                }
            }
            store.commit().unwrap();
            assert_eq!(get(&mut store, id), data);
        }
        for id in 1..=3 {
            store.delete(id, 1).unwrap();
        }
        assert!(store.into_backend().files.is_empty());
    }
}

#[test]
fn empty_documents_long_titles_capacity_and_versions() {
    let mut memory = [0; STORE_BYTES];
    assert!(matches!(
        Store::open(Ram::default(), &mut memory[1..]),
        Err(Error::NoSpace)
    ));
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let title = "🚀".repeat(TITLE_MAX / 4);
    let id = store.begin(0, 0, &title, 0, digest(b"")).unwrap();
    let meta = store.commit().unwrap();
    assert_eq!(meta.id, id);
    assert_eq!(store.document(id).unwrap().len(), 0);
    assert_eq!(store.title(id, &mut [0; TITLE_MAX]).unwrap(), title);
    assert_eq!(store.title(id, &mut [0; 7]).unwrap(), "🚀");
    assert_eq!(store.rename(id, 0, "no"), Err(Error::Conflict));
    assert_eq!(store.rename(id, 1, ""), Err(Error::Invalid));
    assert_eq!(store.rename(id, 1, &(title + "x")), Err(Error::Invalid));
    assert_eq!(store.rename(id, 1, "改名").unwrap().version, 2);
    assert_eq!(store.delete(id, 1), Err(Error::Conflict));
    assert_eq!(store.begin(id, 1, "x", 0, digest(b"")), Err(Error::Conflict));
    for _ in 1..MAX_DOCS {
        put(&mut store, 0, 0, b"").unwrap();
    }
    assert_eq!(put(&mut store, 0, 0, b""), Err(Error::NoSpace));
    store.delete(id, 2).unwrap();
    assert!(put(&mut store, 0, 0, b"").unwrap().0.id > MAX_DOCS as u32);
    assert_eq!(store.len(), MAX_DOCS);
    assert_eq!(store.meta(id), Err(Error::Missing));
}

#[test]
fn utf8_spans_blocks_and_scratch_boundaries_without_normalization() {
    let mut text = std::vec![b'a'; 2047];
    text.extend_from_slice("边🙂\r\nрусский\r\n한국어\n\u{feff}e\u{301}".as_bytes());
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = store
        .begin(0, 0, "Book", text.len() as u32, digest(&text))
        .unwrap();
    for data in core::iter::once(&text[..2051]).chain(text[2051..].chunks(1)) {
        if !store.offer(block(data)).unwrap() {
            store.write(data).unwrap();
        }
    }
    let meta = store.commit().unwrap();
    assert!(meta.blocks > PAGE);
    assert_eq!(get(&mut store, id), text);
    let mut file = store.document(id).unwrap();
    let mut sample = [0; 15];
    file.read_at(2045, &mut sample).unwrap();
    assert_eq!(sample, &text[2045..2060]);
    assert!(file.read_at(u32::MAX, &mut sample).is_err());
    assert_eq!(put(&mut store, id, 1, b"bad\xC0\x80"), Err(Error::Invalid));
    assert_eq!(put(&mut store, id, 1, b"truncated\xE3\x81"), Err(Error::Invalid));
    assert_eq!(get(&mut store, id), text);
}

#[test]
fn dedup_update_and_gc_keep_shared_files_and_semantic_anchors() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let bytes = sample(512 * 1024);
    let (a, sent) = put(&mut store, 0, 0, &bytes).unwrap();
    assert_eq!(sent, bytes.len());
    let (b, sent) = put(&mut store, 0, 0, &bytes).unwrap();
    assert_eq!(sent, 0);
    let mut progress = Progress {
        byte_offset: 350_000,
        restart: 349_200,
        offset_y: 512,
        count: 2,
        px: 24,
        ..Progress::default()
    };
    progress.bookmarks[..2].copy_from_slice(&[50, 330_000]);
    store.save_progress(a.id, &progress).unwrap();
    assert_eq!(store.progress(a.id).unwrap(), progress);
    let mut updated = b"New intro\r\n".to_vec();
    let prefix = updated.len();
    updated.extend_from_slice(&bytes);
    let (c, sent) = put(&mut store, a.id, 1, &updated).unwrap();
    assert!(sent <= MAX_BLOCK);
    let moved = store.progress(c.id).unwrap();
    assert_eq!(moved.byte_offset, progress.byte_offset + prefix as u32);
    assert_eq!(moved.restart, 0);
    assert_eq!(moved.offset_y, 512);
    assert_eq!(moved.px, 24);
    assert_eq!(moved.count, 1);
    assert_eq!(moved.bookmarks[0], 330_000 + prefix as u32);
    store.delete(b.id, 1).unwrap();
    let renamed = store.rename(c.id, c.version, "После").unwrap();
    assert_eq!(get(&mut store, c.id), updated);
    assert_eq!(store.progress(c.id).unwrap(), moved);
    let (d, _) = put(&mut store, c.id, renamed.version, b"Completely different").unwrap();
    let reset = store.progress(c.id).unwrap();
    assert_eq!((reset.byte_offset, reset.offset_y, reset.count), (0, 0, 0));
    store.delete(d.id, d.version).unwrap();
    assert!(store.into_backend().files.is_empty());
}

#[test]
fn merged_blocks_do_not_duplicate_bookmarks() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let block = std::vec![b'A'; MAX_BLOCK];
    let book = put(&mut store, 0, 0, &block.repeat(2)).unwrap().0;
    let mut marks = Progress { count: 3, ..Progress::default() };
    marks.bookmarks[..3].copy_from_slice(&[15, 20, MAX_BLOCK as u32 + 15]);
    store.save_progress(book.id, &marks).unwrap();

    put(&mut store, book.id, book.version, &block).unwrap();
    let updated = store.progress(book.id).unwrap();
    assert_eq!(&updated.bookmarks[..updated.count as usize], &[15, 20]);
}

#[test]
fn create_and_rename_reject_blank_or_control_character_titles() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let book = put(&mut store, 0, 0, b"abc").unwrap().0;
    for name in ["", "　 ", "a\nb", "a\0b"] {
        assert_eq!(store.begin(0, 0, name, 0, digest(b"")), Err(Error::Invalid));
        assert_eq!(store.rename(book.id, book.version, name), Err(Error::Invalid));
    }
    assert_eq!(store.meta(book.id), Ok(book));
}

#[test]
fn prepending_a_block_keeps_an_unopened_document_at_the_beginning() {
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let book = put(&mut store, 0, 0, b"tail").unwrap().0;

    let mut updated = std::vec![b'A'; MAX_BLOCK];
    updated.extend_from_slice(b"tail");
    let (_, sent) = put(&mut store, book.id, book.version, &updated).unwrap();
    assert_eq!(sent, MAX_BLOCK); // The former first block was reused.

    let store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.progress(book.id).unwrap(), Progress::default());
    assert_eq!(store.reading_state(book.id), Ok(ReadingState::New));
}

#[test]
fn restart_is_bounded_and_survives_reopen_and_identical_updates() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let book = put(&mut store, 0, 0, b"0\n1\n2\n").unwrap().0;
    let mut position = Progress {
        byte_offset: 4,
        restart: 5,
        ..Progress::default()
    };
    assert_eq!(store.save_progress(book.id, &position), Err(Error::Invalid));
    position.restart = 2;
    store.save_progress(book.id, &position).unwrap();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.progress(book.id).unwrap(), position);
    put(&mut store, book.id, 1, b"0\n1\n2\n").unwrap();
    assert_eq!(store.progress(book.id).unwrap(), position);
}

#[test]
fn resume_discards_only_partial_private_block_and_reuses_the_rest() {
    let bytes = sample(220_000);
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let id = store
        .begin(0, 0, "title", bytes.len() as u32, digest(&bytes))
        .unwrap();
    let mut parts = chunks(&bytes);
    let first = parts.next().unwrap();
    let second = parts.next().unwrap();
    assert!(!store.offer(block(first)).unwrap());
    store.write(first).unwrap();
    assert!(!store.offer(block(second)).unwrap());
    store.write(&second[..4096]).unwrap();
    assert_eq!(store.commit(), Err(Error::Invalid));
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert!(store.is_empty());
    assert_eq!(store.gc(), Ok(0));
    assert_eq!(store.begin(0, 0, "title", bytes.len() as u32, digest(&bytes)), Ok(id));
    assert_eq!(store.staged(), 1);
    assert_eq!(store.staged_len(), first.len() as u32);
    assert_eq!(feed(&mut store, &bytes).unwrap(), bytes.len() - first.len());
    let meta = store.commit().unwrap();
    assert_eq!(get(&mut store, id), bytes);
    assert_eq!(store.commit(), Err(Error::Busy));
    store.delete(id, meta.version).unwrap();
    assert!(ram.files.is_empty());
}

#[test]
fn bad_hash_cannot_publish_or_overwrite_a_shared_block() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let original = put(&mut store, 0, 0, b"abc").unwrap().0;
    store.begin(original.id, 1, "x", 3, digest(b"xyz")).unwrap();
    assert!(store.offer(block(b"abc")).unwrap());
    assert_eq!(store.write(b"xyz"), Err(Error::Invalid));
    assert_eq!(store.commit(), Err(Error::Corrupt));
    let mut store = Store::open(store.into_backend(), &mut memory).unwrap();
    store.begin(original.id, 1, "x", 3, digest(b"xyz")).unwrap();
    assert_eq!(store.staged_len(), 0);
    assert_eq!(feed(&mut store, b"xyz"), Ok(3));
    store.abort().unwrap();
    store.begin(0, 0, "x", 3, digest(b"xyz")).unwrap();
    assert!(!store.offer(block(b"xyz")).unwrap());
    assert_eq!(store.write(b"bad"), Err(Error::Corrupt));
    store.abort().unwrap();
    assert_eq!(get(&mut store, original.id), b"abc");
}

#[test]
fn cdc_is_streamable_and_resynchronizes_after_edits() {
    let data = sample(1024 * 1024);
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let mut offset = 0;
    for part in chunks(&data) {
        let bound = data.len().min(offset + MAX_BLOCK);
        assert_eq!(chunks(&data[offset..bound]).next(), Some(part));
        offset += part.len();
        if offset != data.len() {
            assert!(part.len() >= MIN_BLOCK);
        }
    }
    assert_eq!(offset, data.len());
    let (first, _) = put(&mut store, 0, 0, &data).unwrap();
    let mut changed = data;
    for version in 1..=4 {
        match version {
            1 => changed[500_001] = b'\n',
            2 => {
                changed.splice(..0, b"intro\n".iter().copied());
            }
            3 => {
                changed.splice(400_000..400_020, b"middle".iter().copied());
            }
            _ => {
                changed.drain(200_000..300_000);
            }
        }
        let (_, sent) = put(&mut store, first.id, version, &changed).unwrap();
        assert!(sent < MAX_BLOCK * 4);
        assert_eq!(get(&mut store, first.id), changed);
    }
    store.delete(first.id, 5).unwrap();
    assert!(store.into_backend().files.is_empty());
}
