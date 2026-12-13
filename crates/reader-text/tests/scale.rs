use reader_text::Error;
use reader_text::scale::{bytes, dimension, get, scale, set};

#[test]
fn original_coverage_and_packing() {
    let src = [0, 1, 2, 3, 1, 3, 0, 2, 2];
    let mut dst = [0xff; 4];

    scale(&src, 3, 3, 32, 32, &mut dst).unwrap();

    // Four samples per byte, no row padding. The final byte stays untouched.
    assert_eq!(bytes(3, 3), 3);
    assert_eq!(dst, [0x1b, 0x72, 0x80, 0xff]);

    set(&mut dst, 3, 0);
    for (i, &sample) in src.iter().enumerate() {
        assert_eq!(get(&dst, i), if i == 3 { 0 } else { sample });
    }
}

#[test]
fn single_rounding_and_partial_edges() {
    let mut dst = [0; 1];

    // A single low sample contributes 1/4. Rounding each axis would give 1.
    scale(&[1, 0, 0, 0], 2, 2, 16, 32, &mut dst).unwrap();
    assert_eq!(get(&dst, 0), 0);

    scale(&[3; 9], 3, 3, 16, 32, &mut dst).unwrap();
    for (index, expected) in [3, 2, 2, 1].into_iter().enumerate() {
        assert_eq!(get(&dst, index), expected);
    }
}

#[test]
fn every_supported_scale_matches_counting_unit_squares() {
    let src = [1, 1, 0, 2, 3, 1, 3, 2, 0, 1, 2, 2, 1, 1, 3];
    let mut dst = [0; 7];

    for native in [7u16, 32] {
        for px in 1..=native * 5 / 4 {
            scale(&src, 5, 3, px, native, &mut dst).unwrap();
            let output_width = (5 * px).div_ceil(native);
            let output_height = (3 * px).div_ceil(native);
            assert_eq!(dimension(5, px, native), output_width);
            assert_eq!(dimension(3, px, native), output_height);
            let mut sums = [0u32; 28];

            for y in 0..3 * px {
                for x in 0..5 * px {
                    let input = usize::from(y / px * 5 + x / px);
                    let output = usize::from(y / native * output_width + x / native);
                    sums[output] += u32::from(src[input]);
                }
            }

            let area = u32::from(native).pow(2);
            let count = usize::from(output_width * output_height);
            for (i, &sum) in sums[..count].iter().enumerate() {
                assert_eq!(u32::from(get(&dst, i)), (sum + area / 2) / area);
            }
        }
    }
}

#[test]
fn large_scale_factors_do_not_overflow() {
    let mut dst = [0; 1];

    scale(&[3], 1, 1, 65_534, 65_535, &mut dst).unwrap();
    assert_eq!(get(&dst, 0), 3);
    assert_eq!(dimension(65_535, 65_534, 65_535), 65_534);
    assert_eq!(dimension(65_535, 40, 32), 0);
    assert_eq!(scale(&[], 65_535, 0, 40, 32, &mut []), Err(Error::Bounds));
}

#[test]
fn empty_glyphs_and_invalid_input() {
    scale(&[], 0, 0, 16, 32, &mut []).unwrap();

    assert_eq!(scale(&[], 1, 1, 16, 32, &mut []), Err(Error::Bounds));
    assert_eq!(scale(&[0], 1, 1, 16, 32, &mut []), Err(Error::NoSpace));
    assert_eq!(scale(&[4], 1, 1, 16, 32, &mut [0]), Err(Error::InvalidFont));

    for (px, native) in [(0, 32), (41, 32), (1, 0)] {
        assert_eq!(scale(&[], 0, 0, px, native, &mut []), Err(Error::InvalidSize));
    }
}
