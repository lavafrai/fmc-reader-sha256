use super::unpack;
use crate::{Error, Glyph};

fn decode(mut data: &[u8], mode: u8, width: u16, dst: &mut [u8]) -> Result<(), Error> {
    let glyph = Glyph {
        end: data.len() as u32,
        width,
        height: dst.len() as u16 / width,
        ..Glyph::default()
    };

    unpack(&mut data, &glyph, mode, dst)
}

#[test]
fn xor_uses_previous_decoded_row() {
    let stream = [0x1b, 0x0d, 0x92];
    let mut dst = [0; 12];

    decode(&stream, 2, 4, &mut dst).unwrap();
    assert_eq!(dst, [0, 1, 2, 3, 0, 0, 0, 0, 3, 0, 2, 1]);

    decode(&stream, 1, 4, &mut dst).unwrap();
    assert_eq!(dst, [0, 1, 2, 3, 0, 1, 2, 3, 3, 1, 0, 2]);
}

#[test]
fn unary_extended_and_split_runs() {
    let mut out = [0; 77];

    decode(&[0xff, 0xf8], 2, 11, &mut out[..11]).unwrap();
    assert_eq!(out[..11], [3; 11]);

    decode(&[0xff, 0xfe, 0], 2, 12, &mut out[..12]).unwrap();
    assert_eq!(out[..12], [3; 12]);

    decode(&[0xff, 0xff, 0xfe, 0x80], 2, 77, &mut out).unwrap();
    assert_eq!(out[..76], [3; 76]);
    assert_eq!(out[76], 1);
}

#[test]
fn rejects_truncated_counter_and_excess_run() {
    for data in [&[0xff, 0xfe][..], &[0xff, 0xfe, 8]] {
        let mut out = [0; 12];
        assert_eq!(decode(data, 2, 12, &mut out), Err(Error::InvalidFont));
    }
}
