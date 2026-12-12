use reader_text::{CachedLine, Engine, Font, Glyph, GlyphCache, scale};

use crate::file_font::FileFont;

const NATIVE: u16 = 32;
const PIXEL_AREA: u32 = NATIVE as u32 * NATIVE as u32;
const FULL_COVERAGE: u32 = 3 * PIXEL_AREA;

#[test]
#[ignore = "requires SANS32_FONT"]
fn native_line_preserves_original_samples_without_resampling() {
    let mut reference = FileFont::open().unwrap();
    let font = Font::open(&mut reference).unwrap();
    let mut original = [0; 4096];

    let mut source = FileFont::open().unwrap();
    let mut pool = [0; 8192];
    let mut scratch = [0; 4096];
    let mut slot = [0; 5120];
    let cache = GlyphCache::new(&mut pool, 32).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    let mut line = CachedLine::new(&mut slot);

    // Isolate each glyph so kerning and overlaps cannot change the reference.
    for character in "Привет/Hello".chars() {
        let glyph = font.glyph(&mut reference, character as u32).unwrap();
        font.decode(&mut reference, &glyph, &mut original).unwrap();

        let mut utf8 = [0; 4];
        let text = character.encode_utf8(&mut utf8);
        line.prepare(&mut engine, text, NATIVE).unwrap();
        let bounds = line.metrics();
        assert_eq!((bounds.width, bounds.height), (glyph.width, glyph.height));

        let count = usize::from(glyph.width) * usize::from(glyph.height);
        let packed = line.mask();
        assert_eq!(packed.len(), count.div_ceil(4));
        for (index, &expected) in original[..count].iter().enumerate() {
            let alpha = (packed[index / 4] >> (6 - 2 * (index % 4))) & 3;
            assert_eq!(alpha, expected, "{character} at sample {index}");
        }
    }

    assert_eq!(engine.stats().scales, 0);
}

// Scatter each source sample over size × size unit squares. One output pixel
// covers NATIVE × NATIVE squares, so the reference needs no floating point.
fn reference_areas(mask: &[u8], glyph: &Glyph, size: u16, width: u16, height: u16) -> Vec<u32> {
    let mut areas = vec![0; width as usize * height as usize];

    for y in 0..glyph.height * size {
        for x in 0..glyph.width * size {
            let source = (y / size) * glyph.width + x / size;
            let target = (y / NATIVE) * width + x / NATIVE;

            areas[target as usize] += u32::from(mask[source as usize]);
        }
    }

    areas
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn coverage_error_on_original_masks() {
    let mut source = FileFont::open().unwrap();
    let font = Font::open(&mut source).unwrap();
    let mut mask = [0; 3072];
    let mut total_error = 0u64;
    let mut count = 0u64;

    // Keep checking all reductions even when the preview draws only native text.
    for size in (16..NATIVE).step_by(2).rev() {
        for character in format!("{size} Привет/Hello").chars() {
            let glyph = font.glyph(&mut source, character as u32).unwrap();
            font.decode(&mut source, &glyph, &mut mask).unwrap();

            let width = (glyph.width * size).div_ceil(NATIVE);
            let height = (glyph.height * size).div_ceil(NATIVE);
            let mut scaled = vec![0; scale::bytes(width, height)];
            scale::scale(&mask, glyph.width, glyph.height, size, NATIVE, &mut scaled).unwrap();

            let areas = reference_areas(&mask, &glyph, size, width, height);

            for (index, area) in areas.into_iter().enumerate() {
                let alpha = u32::from(scale::get(&scaled, index));
                let expected = (area + PIXEL_AREA / 2) / PIXEL_AREA;
                assert_eq!(alpha, expected);

                // Only partially covered pixels contribute to the mean error.
                if area > 0 && area < FULL_COVERAGE {
                    let error = (alpha * PIXEL_AREA).abs_diff(area);
                    total_error += u64::from(error);
                    count += 1;
                }
            }
        }
    }

    assert!(count > 0);
    let denominator = count * u64::from(FULL_COVERAGE);
    let ppm = (total_error * 1_000_000 + denominator / 2) / denominator;

    println!("A2, {count} partially covered samples, mean absolute alpha error {ppm} ppm");
}
