use super::*;
use ReadingState::{Finished, New, Reading};

#[test]
fn crc_includes_bom_and_line_endings_and_survives_reuse_and_resume() {
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    // CRC-32/ISO-HDLC check value and independent zlib vectors.
    for (bytes, expected) in [
        (b"".as_slice(), 0),
        (b"123456789", 0xcbf4_3926),
        ("\u{feff}Привет\r\n東京🍎".as_bytes(), 0x5fe9_25f5),
    ] {
        let doc = put(&mut store, 0, 0, bytes).unwrap().0;
        assert_eq!(store.crc32(doc.id), Ok(Some(expected)));
    }

    let mut text = std::vec![b'a'; 2051];
    text.extend_from_slice("𠮷Привет\r\n東京🍎".as_bytes());
    let id = store
        .begin(0, 0, "title", text.len() as u32, digest(&text))
        .unwrap();
    // The first block spans scratch buffers. The split falls inside a UTF-8 scalar.
    let (a, b) = text.split_at(2052);
    assert!(!store.offer(block(a)).unwrap());
    store.write(a).unwrap();
    assert!(!store.offer(block(b)).unwrap());
    store.write(&b[..2]).unwrap();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.begin(0, 0, "title", text.len() as u32, digest(&text)), Ok(id));
    assert_eq!(store.staged(), 1);
    assert!(!store.offer(block(b)).unwrap());
    store.write(b).unwrap();
    store.commit().unwrap();
    assert_eq!(store.crc32(id), Ok(Some(0x4586_61cf)));

    let copy = store
        .begin(0, 0, "copy", text.len() as u32, digest(&text))
        .unwrap();
    assert!(store.offer(block(a)).unwrap());
    assert!(store.offer(block(b)).unwrap());
    store.commit().unwrap();
    assert_eq!(store.crc32(copy), store.crc32(id));
}

#[test]
fn legacy_records_keep_position_marks_and_original_files_without_migration() {
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let book = put(&mut store, 0, 0, b"first").unwrap().0;
    let position = Progress {
        byte_offset: 2,
        restart: 1,
        count: 1,
        ..Progress::default()
    };
    store.save_progress(book.id, &position).unwrap();
    let other = put(&mut store, 0, 0, b"second").unwrap().0;

    // Reconstruct the zero-reserved layout written by Reader 0.3.2.
    for at in [320, 320 + 168] {
        ram.root[at + 84..at + 88].fill(0);
        ram.root[at + 99] = 0;
    }
    let checksum = digest(&ram.root[..4064]);
    ram.root[4064..].copy_from_slice(&checksum);
    let old = ram.clone();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.crc32(book.id), Ok(None));
    assert_eq!(store.markdown(book.id), Ok(false));
    assert_eq!(store.reading_state(book.id), Ok(Reading));
    assert_eq!(store.reading_state(other.id), Ok(New));
    assert_eq!(store.progress(book.id), Ok(position));
    assert_eq!(get(&mut store, book.id), b"first");
    assert_eq!(store.backend.root, old.root);
    store.save_reading(book.id, &position, Finished).unwrap();
    assert_eq!(store.crc32(book.id), Ok(None));
    assert_eq!(store.backend.files, old.files);

    // Old FMR3 checks cover the full root, including the reserved bytes. The
    // original Header and Progress parsers never interpreted the new fields.
    let root = &store.backend.root;
    assert_eq!(root.len(), 4096);
    assert_eq!(&root[..4], b"FMR3");
    assert_eq!(digest(&root[..4064]), &root[4064..]);
    assert_eq!(Header::read(root, 320).meta, book);
    assert_eq!(Progress::read(root, 320), position);

    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.reading_state(book.id), Ok(Finished));
    put(&mut store, book.id, 1, b"first").unwrap();
    assert_eq!(store.crc32(book.id), Ok(Some(0x9271_ee57)));
    assert_eq!(store.reading_state(book.id), Ok(Finished));
    assert_eq!(store.progress(book.id), Ok(position));
}

#[test]
fn markdown_switch_keeps_source_anchors_and_survives_compaction_and_replacement() {
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    let first = put(&mut store, 0, 0, b"other").unwrap().0;
    let book = put(&mut store, 0, 0, b"# Title\nParagraph").unwrap().0;
    let checksum = store.crc32(book.id).unwrap();
    let mut position = Progress {
        byte_offset: 11,
        restart: 8,
        offset_y: 1 << 16,
        px: 24,
        count: 1,
        ..Progress::default()
    };
    position.bookmarks[0] = 9;
    store.save_reading(book.id, &position, Finished).unwrap();
    assert_eq!(store.markdown(book.id), Ok(false));
    store.set_markdown(book.id, true).unwrap();
    assert_eq!(store.meta(book.id), Ok(book));
    assert_eq!(store.crc32(book.id), Ok(checksum));
    assert_eq!(store.reading_state(book.id), Ok(Finished));
    position.restart = 0;
    position.offset_y = 0;
    assert_eq!(store.progress(book.id), Ok(position));
    store.delete(first.id, 1).unwrap();
    store.rename(book.id, 1, "new title").unwrap();

    let mut store = Store::open(&mut ram, &mut memory).unwrap();
    assert_eq!(store.markdown(book.id), Ok(true));
    assert_eq!(store.progress(book.id), Ok(position));
    put(&mut store, book.id, 2, b"changed").unwrap();
    assert_eq!(store.markdown(book.id), Ok(true));
    store.delete(book.id, 3).unwrap();
    assert_eq!(store.markdown(book.id), Err(Error::Missing));
    let next = put(&mut store, 0, 0, b"plain").unwrap().0;
    assert_eq!(store.markdown(next.id), Ok(false));
}

#[test]
fn state_at_byte_zero_survives_rename_and_compaction_but_not_replacement() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let first = put(&mut store, 0, 0, b"first").unwrap().0;
    let second = put(&mut store, 0, 0, b"second").unwrap().0;
    let p = Progress::default();
    assert_eq!(store.reading_state(second.id), Ok(New));
    store.save_reading(second.id, &p, Reading).unwrap();
    assert_eq!(store.reading_state(second.id), Ok(Reading));
    store.save_reading(second.id, &p, Finished).unwrap();
    store.rename(second.id, 1, "renamed").unwrap();
    store.delete(first.id, 1).unwrap();
    assert_eq!(store.reading_state(first.id), Err(Error::Missing));
    assert_eq!(store.crc32(first.id), Err(Error::Missing));
    assert_eq!(store.at(0).unwrap().id, second.id);
    assert_eq!(store.reading_state(second.id), Ok(Finished));
    assert_eq!(store.crc32(second.id), Ok(Some(0xb61f_1169)));
    put(&mut store, second.id, 2, b"changed").unwrap();
    assert_eq!(store.reading_state(second.id), Ok(New));
    assert_eq!(store.crc32(second.id), Ok(Some(0xa3f3_3dfa)));
}
