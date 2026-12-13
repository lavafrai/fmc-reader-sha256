use super::super::from_hex;
use super::*;

const KEY: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

fn hex(text: &str) -> Vec<u8> {
    from_hex(text.as_bytes()).unwrap()
}

#[test]
fn matches_sdk_frames_with_test_key() {
    let ping = hex("f50010ffff0001000190a7d7a03ccf08ff2d1d1569f9684f3d6223");
    assert_eq!(encode(&KEY, PING, &[0]), ping);
    let hello = hex(
        "f50020ffff0001000190a56f125374cf9a0c3fe38330f2b820539cf7985a1317135c78ab41e3a3c9ddd66b",
    );
    assert_eq!(encode(&KEY, MESSAGE, &hex("035203010004030201000000000001")), hello);
}

#[test]
fn reassembles_notifications_and_skips_unrelated_frames() {
    let event = hex(
        "f50020ffff00010001b0a6b88444e62a02cca71c088368791081faa38647a092309f17d654de88c2de92a3",
    );
    for cut in 0..event.len() {
        let mut frames = Frames::default();
        frames.push(&[1, 2, 3]);
        frames.push(&encode(&[10; 16], EVENT, &[0, 3, 1]));
        frames.push(&event[..cut]);
        assert!(frames.next(&KEY).is_none());
        frames.push(&event[cut..]);
        frames.push(&encode(&KEY, ACK, &[0]));
        assert_eq!(
            frames.next(&KEY),
            Some((EVENT, hex("00035203810104030201000000000001")))
        );
        assert_eq!(frames.next(&KEY), Some((ACK, vec![0])));
        assert!(frames.next(&KEY).is_none());
    }
}
