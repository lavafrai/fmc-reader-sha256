mod common;

use common::{fixture, table};
use reader_text::{CachedLine, Engine, Error, GlyphCache, LineMetrics, Q16};

const NATIVE: u16 = 16;
const ADVANCE: i32 = 23 << 12;

fn kerned_font() -> Vec<u8> {
    let mut font = fixture();
    font[12] = 4;

    // Sorted glyph pairs AC, A + U+10000, CA. Adjustments are in sixteenths.
    table(&mut font, 28, b"kern", 0);
    font.extend(3_u32.to_le_bytes());
    font.extend([1, 2, 1, 4, 2, 1]);
    font.extend([(-8_i8) as u8, (-21_i8) as u8, 8, 0, 0, 0]);
    font
}

fn with_engine<T>(font_id: u32, test: impl FnOnce(&mut Engine<'_, &[u8]>) -> T) -> T {
    let data = kerned_font();
    let mut source = data.as_slice();
    let mut storage = [0; 128];
    let mut scratch = [0; 4];
    let cache = GlyphCache::new(&mut storage, 1).unwrap();
    let mut engine = Engine::open(font_id, &mut source, cache, &mut scratch).unwrap();
    test(&mut engine)
}

#[test]
fn each_prefix_matches_measure_without_rasterizing() {
    let text = "ACA\u{10000}\u{11002}CA";
    with_engine(1, |engine| {
        for px in [1, 7, 13, NATIVE] {
            let empty = engine.measure("", px).unwrap();
            assert_eq!(empty, LineMetrics::default());
            let expected: Vec<_> = text
                .char_indices()
                .map(|(start, ch)| engine.measure(&text[..start + ch.len_utf8()], px).unwrap())
                .collect();

            let mut cursor = engine.cursor(px).unwrap();
            assert_eq!(cursor.metrics(), empty);
            for (ch, prefix) in text.chars().zip(expected) {
                assert_eq!(cursor.push(ch), Ok(prefix));
                assert_eq!(cursor.metrics(), prefix);
            }
        }

        let stats = engine.stats();
        assert_eq!(stats.decompressions, 0);
        assert_eq!(stats.scales, 0);
        assert_eq!(stats.entries, 0);
    });
}

#[test]
fn signed_kerning_updates_the_fractional_pen_and_raster_bounds() {
    with_engine(1, |engine| {
        let mut cursor = engine.cursor(NATIVE).unwrap();
        let first = cursor.push('A').unwrap();
        assert_eq!(first.advance, Q16(ADVANCE));
        assert_eq!((first.left, first.top, first.width, first.height), (-1, 1, 4, 1));

        let second = cursor.push('C').unwrap();
        assert_eq!(second.advance, Q16(2 * ADVANCE - (8 << 12)));
        assert_eq!(second.width, 5);

        let third = cursor.push('A').unwrap();
        assert_eq!(third.advance, Q16(3 * ADVANCE));
        assert_eq!(third.width, 7);
    });
}

#[test]
fn checkpoint_restores_the_break_position_and_kerning_after_lru_eviction() {
    with_engine(1, |engine| {
        let mut storage = [0; 64];
        let mut line = CachedLine::new(&mut storage);
        line.prepare(engine, "A", NATIVE).unwrap();

        let (checkpoint, prefix) = {
            let mut cursor = engine.cursor(NATIVE).unwrap();
            let prefix = cursor.push('A').unwrap();
            let checkpoint = cursor.checkpoint();
            let overflow = cursor.push('C').unwrap();
            assert!(overflow.advance > Q16::pixels(2));
            (checkpoint, prefix)
        };

        // A single-slot cache forces both of the following glyphs to evict a mask.
        line.prepare(engine, "C", NATIVE).unwrap();
        line.prepare(engine, "\u{11002}", NATIVE).unwrap();
        assert!(engine.stats().evictions >= 2);

        let mut cursor = engine.cursor(NATIVE).unwrap();
        cursor.restore(checkpoint).unwrap();
        assert_eq!(cursor.metrics(), prefix);
        assert_eq!(cursor.push('C').unwrap().advance, Q16(38 << 12));
        cursor.restore(checkpoint).unwrap();
        assert_eq!(cursor.push('\u{10000}').unwrap().advance, Q16(25 << 12));
    });
}

#[test]
fn invalid_sizes_and_incompatible_checkpoints_leave_the_cursor_unchanged() {
    let checkpoint = with_engine(1, |engine| {
        for size in [0, NATIVE * 5 / 4 + 1, u16::MAX] {
            assert!(matches!(engine.cursor(size), Err(Error::InvalidSize)));
        }

        let mut cursor = engine.cursor(NATIVE).unwrap();
        cursor.push('A').unwrap();
        cursor.checkpoint()
    });

    for (font_id, px) in [(1, NATIVE / 2), (2, NATIVE)] {
        with_engine(font_id, |engine| {
            let mut cursor = engine.cursor(px).unwrap();
            let before = cursor.push('C').unwrap();
            assert_eq!(cursor.restore(checkpoint), Err(Error::InvalidCheckpoint));
            assert_eq!(cursor.metrics(), before);
            let expected = Q16(54 << 12).scaled(px, NATIVE).unwrap();
            assert_eq!(cursor.push('A').unwrap().advance, expected);
        });
    }
}

#[test]
fn an_invalid_glyph_preserves_the_previous_pair_and_bounds() {
    let mut data = kerned_font();
    // Point glyph 4 into the glyf header while keeping A and C intact.
    data[160..162].fill(0);
    let mut source = data.as_slice();
    let mut storage = [0; 128];
    let cache = GlyphCache::new(&mut storage, 1).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut []).unwrap();

    let mut cursor = engine.cursor(NATIVE).unwrap();
    let before = cursor.push('A').unwrap();
    assert_eq!(cursor.push('\u{10000}'), Err(Error::InvalidFont));
    assert_eq!(cursor.metrics(), before);
    assert_eq!(cursor.push('C').unwrap().advance, Q16(38 << 12));
}

#[test]
fn raster_width_can_overflow_before_the_pen() {
    // Keep the original head and use a single glyph with 16-bit box dimensions.
    let mut data = fixture();
    data.truncate(48);
    data[39] = 16;
    table(&mut data, 28, b"cmap", 1);
    data.extend(0_u32.to_le_bytes());
    data.extend(('A' as u32).to_le_bytes());
    data.extend([1, 0, 1, 0, 1, 0, 2, 0]);
    table(&mut data, 16, b"loca", 2);
    data.extend([8, 0, 8, 0]);

    // 46 header bits, then 65 535 two-bit samples on a single row.
    let glyf_bytes = (8 + (46 + 2 * u32::from(u16::MAX)).div_ceil(8)).next_multiple_of(4);
    let end = data.len() + glyf_bytes as usize;
    let header = (23_u64 << 58) | (u64::from(u16::MAX) << 34) | (1 << 18);
    data.extend(glyf_bytes.to_le_bytes());
    data.extend(b"glyf");
    data.extend(header.to_be_bytes());
    data.resize(end, 0);

    let mut source = data.as_slice();
    let mut storage = [0; 128];
    let cache = GlyphCache::new(&mut storage, 1).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut []).unwrap();
    assert_eq!(engine.measure("AA", NATIVE), Err(Error::Bounds));
    let mut cursor = engine.cursor(NATIVE).unwrap();
    let before = cursor.push('A').unwrap();
    assert_eq!(before.width, u16::MAX);
    assert_eq!(before.advance, Q16(ADVANCE));
    assert_eq!(cursor.push('A'), Err(Error::Bounds));
    assert_eq!(cursor.metrics(), before);
}

#[test]
fn pen_overflow_is_reported_without_consuming_the_failed_character() {
    let count = i32::MAX / ADVANCE;
    let too_long = "A".repeat(count as usize + 1);
    with_engine(1, |engine| {
        assert_eq!(engine.measure(&too_long, NATIVE), Err(Error::Bounds));
        let mut cursor = engine.cursor(NATIVE).unwrap();
        for _ in 0..count {
            cursor.push('A').unwrap();
        }

        let before = cursor.metrics();
        let checkpoint = cursor.checkpoint();
        assert_eq!(before.advance, Q16(count * ADVANCE));
        assert_eq!(cursor.push('C'), Err(Error::Bounds));
        assert_eq!(cursor.metrics(), before);

        // Only two sixteenths remain usable. This fits only with A's -21 adjustment.
        let last = cursor.push('\u{10000}').unwrap();
        assert_eq!(last.advance, Q16(count * ADVANCE + (2 << 12)));
        cursor.restore(checkpoint).unwrap();
        assert_eq!(cursor.metrics(), before);
    });
}
