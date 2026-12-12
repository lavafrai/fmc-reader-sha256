use reader_text::{CachedLine, Engine, Error, GlyphCache, Q16, Surface};

use crate::file_font::FileFont;

#[test]
#[ignore = "requires SANS32_FONT"]
fn independent_line_slots_and_fractional_metrics() {
    let mut font = FileFont::open().unwrap();
    let mut pool = [0; 8192];
    let mut scratch = [0; 3072];
    let cache = GlyphCache::new(&mut pool, 32).unwrap();
    let mut engine = Engine::open(42, &mut font, cache, &mut scratch).unwrap();

    let mut slot = [0; 8192];
    let mut line = CachedLine::new(&mut slot);
    let text = "32 Привет/Hello";

    assert!(!line.prepare(&mut engine, text, 32).unwrap());
    assert_eq!(line.metrics().advance, Q16(507 << 15));

    let mut cached = engine.stats();
    assert!(line.prepare(&mut engine, text, 32).unwrap());
    cached.line_hits += 1;
    assert_eq!(engine.stats(), cached);

    assert!(!line.prepare(&mut engine, "Hello", 32).unwrap());
    assert_eq!(engine.stats().misses, cached.misses);

    assert!(!line.prepare(&mut engine, "Hello", 17).unwrap());
    assert!(engine.stats().misses > cached.misses);

    let mut frame = [0u16; 64];
    let mut display = Surface::new(&mut frame, 8, 8, false).unwrap();
    display.draw(&line, Q16::pixels(-2), Q16::pixels(10), 0xffff);
    assert!(frame.iter().any(|&pixel| pixel != 0));

    assert_eq!(engine.measure("р", 16).unwrap().advance, Q16(317 << 11));
    assert_eq!(engine.measure(" ", 24).unwrap().width, 0);
    assert_eq!(engine.measure("", 0), Err(Error::InvalidSize));
    assert_eq!(engine.measure("A", 33), Err(Error::InvalidSize));

    #[cfg(not(feature = "missing-glyph-box"))]
    assert_eq!(engine.measure("\u{10ffff}", 24), Err(Error::MissingGlyph));
}

#[cfg(feature = "missing-glyph-box")]
#[test]
#[ignore = "requires SANS32_FONT"]
fn missing_supplementary_character_preserves_adjacent_text() {
    let mut font = FileFont::open().unwrap();
    let mut pool = [0; 8192];
    let mut scratch = [0; 3072];
    let cache = GlyphCache::new(&mut pool, 32).unwrap();
    let mut engine = Engine::open(42, &mut font, cache, &mut scratch).unwrap();

    let mut slot = [0; 8192];
    let mut line = CachedLine::new(&mut slot);
    let text = "Привет\u{1f642}Hello";

    for px in [32, 24, 16] {
        let left = engine.measure("Привет", px).unwrap();
        let right = engine.measure("Hello", px).unwrap();
        let missing = engine.measure("\u{1f642}", px).unwrap();
        assert_eq!(missing.advance, Q16::pixels(px as i16));
        assert_eq!((missing.width, missing.height), (px * 3 / 4, px * 3 / 4));

        assert!(!line.prepare(&mut engine, text, px).unwrap());
        let expected = left.advance.0 + missing.advance.0 + right.advance.0;
        assert_eq!(line.metrics().advance.0, expected);
        assert!(line.prepare(&mut engine, text, px).unwrap());
    }
}
