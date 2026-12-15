use crate::{ffi::*, from_hex, invoke, link};
use document_store::{MAX_BLOCK, chunks, digest};
use document_sync::{BATCH, MAX_DECODED, RECORD_BYTES};

#[path = "../../../crates/document-sync/src/lz4.rs"]
mod watch_lz4;

#[test]
fn sdk_key_command_and_frame_boundaries() {
    let key = [42; 16];
    let mut input = key.to_vec();
    assert!(invoke(2, &input).is_err());
    assert!(invoke(3, &input[..15]).is_err());
    input.extend(link::EVENT.to_le_bytes());
    input.extend(b"payload");
    let frame = invoke(2, &input).unwrap();
    assert_eq!(frame, link::encode(&key, link::EVENT, b"payload"));
    let mut packet = key.to_vec();
    packet.extend(frame);
    assert_eq!(invoke(3, &packet).unwrap(), input[16..]);
    assert!(invoke(3, &packet[..packet.len() - 1]).unwrap().is_empty());
    packet[0] ^= 1;
    assert!(invoke(3, &packet).unwrap().is_empty());
    packet[0] ^= 1;
    packet.push(0);
    assert!(invoke(3, &packet).unwrap().is_empty());
    let mut ping = key.to_vec();
    ping.extend(link::encode(&key, link::PING, &[0]));
    assert!(invoke(3, &ping).unwrap().is_empty());
    assert!(invoke(2, &[0; 18 + 4092]).is_err());
}

#[test]
fn compressed_batch_is_complete_and_decodable_without_prefix() {
    let input = vec![b'a'; MAX_DECODED];
    let batch = invoke(4, &input).unwrap();
    assert!(batch.len() <= BATCH);
    assert_eq!(batch[..2], (MAX_DECODED as u16).to_le_bytes());
    let mut restored = vec![0; MAX_DECODED];
    watch_lz4::decode(&batch[2..], &mut restored, 0).unwrap();
    assert_eq!(input, restored);
    assert!(invoke(4, b"short").unwrap().is_empty());
    assert!(invoke(4, &[0; MAX_DECODED + 1]).is_err());
    // The CLI could return a compressed prefix. The bridge must not.
    let mut mixed = vec![0; 1024];
    for i in 0u32..94 {
        mixed.extend(digest(&i.to_le_bytes()));
    }
    assert!(invoke(4, &mixed).unwrap().is_empty());
}

#[test]
fn checkbox_edits_use_byte_offsets_and_require_canonical_order() {
    let base = "Я [ ] [X]".as_bytes();
    let mut input = (base.len() as u32).to_le_bytes().to_vec();
    input.extend(base);
    input.extend([4, 0, 0, 0, b'x', 8, 0, 0, 0, b' ']);
    assert_eq!(invoke(5, &input).unwrap(), "Я [x] [ ]".as_bytes());
    assert!(invoke(5, &input[..5]).is_err());
    assert!(invoke(5, &input[..input.len() - 1]).is_err());
    for invalid in [0, 3, 4, 10, 255] {
        input[19] = invalid;
        assert!(invoke(5, &input).is_err());
    }
    input[19] = 8;
    input[23] = b'y';
    assert!(invoke(5, &input).is_err());
}

#[test]
fn manifest_matches_watch_blocks_and_hashes() {
    let text = vec![b'x'; MAX_BLOCK * 2 + 23];
    let manifest = invoke(6, &text).unwrap();
    let mut records = manifest.chunks(RECORD_BYTES);
    for block in chunks(&text) {
        let entry = records.next().unwrap();
        assert_eq!(entry[..4], (block.len() as u32).to_le_bytes());
        assert_eq!(entry[4..], invoke(1, block).unwrap());
    }
    assert!(records.next().is_none());
    assert!(invoke(6, &[]).unwrap().is_empty());
}

#[test]
fn abi_owns_separate_buffers_and_distinguishes_empty_from_error() {
    // SAFETY: all buffers are read within their size, and freed exactly once.
    unsafe {
        let input = fmc_alloc(3);
        input.copy_from_nonoverlapping(b"abc".as_ptr(), 3);
        let result = fmc_invoke(1, input, 3);
        fmc_free(input, 3);
        assert!(!result.is_null());
        let data = std::slice::from_raw_parts(result, 36);
        assert_eq!(data[..4], 32u32.to_le_bytes());
        assert_eq!(
            data[4..],
            from_hex(b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap()
        );
        fmc_free(result, 36);
        let empty = fmc_invoke(4, std::ptr::null(), 0);
        assert!(!empty.is_null());
        assert_eq!(std::slice::from_raw_parts(empty, 4), &[0; 4]);
        fmc_free(empty, 4);
        assert!(fmc_invoke(0, std::ptr::null(), 0).is_null());
        assert!(fmc_invoke(1, std::ptr::null(), 1).is_null());
    }
}
