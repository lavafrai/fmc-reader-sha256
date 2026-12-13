use super::*;

#[test]
fn round_display_clips_at_pixel_centers() {
    let mut pixels = [0; 100];
    let surface = Surface::new(&mut pixels, 10, 10, true).unwrap();

    for y in 0..10 {
        let (left, right) = surface.span(y);

        for x in 0..10_i32 {
            let squared = (2 * x - 9).pow(2) + (2 * y - 9).pow(2);
            assert_eq!((left..right).contains(&x), squared <= 100);
        }
    }
}

#[test]
fn rgb565_blending_preserves_endpoints_and_rounds_each_channel() {
    assert_eq!(blend(0xabcd, 0xffff, 0), 0xabcd);
    assert_eq!(blend(0, 0xffff, 1), 0x52aa);
    assert_eq!(blend(0, 0xffff, 2), 0xad55);
    assert_eq!(blend(0, 0xffff, 3), 0xffff);
}

#[test]
fn mirrored_spans_match_the_generic_circle() {
    for y in 0..466 {
        assert_eq!(i32::from(INSETS[y.min(465 - y) as usize]), circle_inset(466, y));
    }
}

#[test]
fn packed_output_matches_the_scalar_path_at_every_byte_alignment() {
    for byte in 0..=u8::MAX {
        let mask = [byte.rotate_left(2), byte, !byte, byte.rotate_right(2)];
        for offset in 0..4 {
            for length in 1..=16 - offset {
                for (bg, fg) in [(0, 0xffff), (0x1234, 0xabcd)] {
                    let mut pixels = [0x4444; 16];
                    paint_row(
                        &mut pixels[..length],
                        &mask,
                        offset,
                        palette(bg, fg),
                        (bg == 0).then_some(&WHITE),
                    );
                    for (i, &color) in pixels.iter().enumerate() {
                        let expected = if i < length {
                            blend(bg, fg, scale::get(&mask, offset + i))
                        } else {
                            0x4444
                        };
                        assert_eq!(color, expected);
                    }
                }
            }
        }
    }
}

#[test]
fn cropped_and_overlapping_rows_match_rgb565_source_over() {
    const SIDE: usize = 19;
    let mask: [u8; 100] = core::array::from_fn(|i| (i * 37 + 13) as u8);
    for round in [true, false] {
        for clear in [None, Some(0), Some(0xaadb)] {
            let mut actual = core::array::from_fn::<_, { SIDE * SIDE }, _>(|i| (i * 83) as u16);
            let mut expected = actual;
            let mut display = Surface::new(&mut actual, SIDE as u16, SIDE as u16, round).unwrap();
            if let Some(color) = clear {
                display.clear(color);
                expected.fill(color);
            }
            for (left, top, width, height, fg) in [
                (3, 5, 11, 6, 0xffff),
                (-2, -4, 19, 10, 0xffff),
                (7, 9, 21, 14, 0xcafe),
                (10, 8, 2, 1, 0x1234),
                (8, 8, 7, 3, 0xffff),
                (12, 4, 4, 5, 0),
            ] {
                display.draw_mask(&mask, (left, top), (width, height), fg, None, None);
                for (i, dst) in expected.iter_mut().enumerate() {
                    let (x, y) = ((i % SIDE) as i32, (i / SIDE) as i32);
                    if round && (2 * x - 18).pow(2) + (2 * y - 18).pow(2) > 19 * 19 {
                        continue;
                    }
                    let (sx, sy) = (x - left, y - top);
                    if (0..i32::from(width)).contains(&sx) && (0..i32::from(height)).contains(&sy) {
                        let index = sy as usize * usize::from(width) + sx as usize;
                        *dst = blend(*dst, fg, scale::get(&mask, index));
                    }
                }
                assert_eq!(display.pixels, expected);
            }
        }
    }
}

#[test]
fn solid_fill_and_custom_palette_agree_with_blending_on_rounded_edges() {
    static FAST: TextPalette = TextPalette::new(0x1921, 0xf7bd);
    let mask: [u8; 100] = core::array::from_fn(|i| (i * 13 + 19) as u8);
    for (bg, fg) in [(0x1921, 0xf7bd), (0, 0x9efe), (0, 0xffff)] {
        let mut actual = [bg; 19 * 19];
        let mut expected = actual;
        let mut surface = Surface::new(&mut actual, 19, 19, true).unwrap();
        surface.set_palette(&FAST);
        surface.draw_mask(&mask, (-1, 3), (20, 16), fg, Some(bg), None);
        Surface::new(&mut expected, 19, 19, true)
            .unwrap()
            .draw_mask(&mask, (-1, 3), (20, 16), fg, None, None);
        assert_eq!(actual, expected);
    }
}

#[test]
fn palette_at_creation_matches_switching_on_first_draw() {
    static READING: TextPalette = TextPalette::new(0, 0xf7bd);
    let mask: [u8; 256] = core::array::from_fn(|i| i as u8);
    for fg in [0xf7bd, 0xffff, 0x9efe] {
        let mut actual = [0; 32 * 32];
        let mut expected = actual;
        let mut direct = Surface::with_palette(&mut actual, 32, 32, true, &READING).unwrap();
        let mut switched = Surface::new(&mut expected, 32, 32, true).unwrap();
        switched.set_palette(&READING);
        for surface in [&mut direct, &mut switched] {
            surface.clear(0);
            surface.draw_mask(&mask, (0, 0), (32, 32), fg, Some(0), None);
        }
        assert_eq!(actual, expected);
    }
}

#[test]
fn rectangles_clip_without_overflow_at_extreme_origins() {
    let mut pixels = [0; 9 * 9];
    let mut display = Surface::new(&mut pixels, 9, 9, true).unwrap();
    for x in [i32::MIN, i32::MAX] {
        display.fill_rect(x, 0, 9, 9, 4);
        display.fill_rect(0, x, 9, 9, 4);
    }
    assert!(display.pixels.iter().all(|&x| x == 0));
    display.fill_rect(-5, -5, u16::MAX, u16::MAX, 1);
    for y in 0..9 {
        let (left, right) = display.span(y);
        for x in 0..9 {
            assert_eq!(display.pixels[(y * 9 + x) as usize] == 1, (left..right).contains(&x));
        }
    }
}
