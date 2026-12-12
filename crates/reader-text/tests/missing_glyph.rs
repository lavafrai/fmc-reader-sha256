mod common;

use reader_text::{CachedLine, Engine, Error, GlyphCache, ReadAt};

use common::fixture;

fn with_engine<R: ReadAt>(mut source: R, test: impl FnOnce(&mut Engine<'_, R>)) {
    let mut storage = [0; 2048];
    let mut scratch = [0; 256];
    let cache = GlyphCache::new(&mut storage, 8).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();

    test(&mut engine);
}

#[cfg(not(feature = "missing-glyph-box"))]
#[test]
fn strict_layout_rejects_missing_characters_without_replacing_a_cached_line() {
    with_engine(fixture().as_slice(), |engine| {
        let mut storage = [0; 256];
        let mut line = CachedLine::new(&mut storage);
        line.prepare(engine, "AC", 16).unwrap();

        assert_eq!(engine.measure("B", 16), Err(Error::MissingGlyph));
        assert_eq!(line.prepare(engine, "A\u{10ffff}C", 16), Err(Error::MissingGlyph));
        assert!(line.prepare(engine, "AC", 16).unwrap());
    });
}

#[test]
fn missing_glyph_policy_preserves_errors_from_the_font() {
    struct BrokenCmap<'a>(&'a [u8]);

    impl ReadAt for BrokenCmap<'_> {
        fn len(&self) -> u32 {
            self.0.len() as u32
        }

        fn read_at(&mut self, offset: u32, destination: &mut [u8]) -> Result<(), Error> {
            if (60..140).contains(&offset) {
                return Err(Error::Io);
            }

            self.0.read_at(offset, destination)
        }
    }

    let mut data = fixture();
    with_engine(BrokenCmap(&data), |engine| {
        assert_eq!(engine.measure("B", 16), Err(Error::Io));
        assert_eq!(engine.stats().entries, 0);
    });

    // Redirect the first glyph into the glyf header.
    data[154..156].copy_from_slice(&0_u16.to_le_bytes());
    with_engine(data.as_slice(), |engine| {
        assert_eq!(engine.measure("A", 16), Err(Error::InvalidFont));
        assert_eq!(engine.stats().entries, 0);
    });
}

#[cfg(feature = "missing-glyph-box")]
mod enabled {
    use reader_text::{Q16, Surface, scale};

    use super::*;

    #[test]
    fn draws_a_hollow_square_with_both_diagonals_on_the_baseline() {
        with_engine(fixture().as_slice(), |engine| {
            let mut storage = [0; 256];
            let mut line = CachedLine::new(&mut storage);
            line.prepare(engine, "B", 16).unwrap();

            let bounds = line.ink();
            assert_eq!(bounds, engine.measure("B", 16).unwrap());
            assert_eq!(bounds.advance, Q16::pixels(16));
            assert_eq!((bounds.left, bounds.top), (2, -12));
            assert_eq!((bounds.width, bounds.height), (12, 12));

            let mut pixels = [0; 16 * 16];
            let mut surface = Surface::new(&mut pixels, 16, 16, false).unwrap();
            surface.draw(&line, Q16::default(), Q16::pixels(14), 0xffff);

            for y in 0..16 {
                for x in 0..16 {
                    let inside = (2..14).contains(&x) && (2..14).contains(&y);
                    let border = x == 2 || x == 13 || y == 2 || y == 13;
                    let cross = x == y || x + y == 15;
                    let expected = if inside && (border || cross) {
                        0xffff
                    } else {
                        0
                    };

                    assert_eq!(pixels[y * 16 + x], expected, "pixel ({x}, {y})");
                }
            }
        });
    }

    #[test]
    fn missing_codepoints_use_the_normal_cache_and_scale_independently() {
        with_engine(fixture().as_slice(), |engine| {
            let known = engine.measure("AC", 16).unwrap();
            let text = "AB\u{10ffff}BC";
            let mixed = engine.measure(text, 16).unwrap();
            assert_eq!(mixed.advance.0, known.advance.0 + 3 * Q16::pixels(16).0);
            assert_eq!(engine.stats().misses, 0);

            let size = text.len() + scale::bytes(mixed.width, mixed.height);
            let mut storage = vec![0; size];
            let mut line = CachedLine::new(&mut storage);

            assert!(!line.prepare(engine, text, 16).unwrap());
            assert_eq!(line.metrics(), mixed);
            assert_eq!(line.bytes_used(), size);
            assert_eq!(engine.stats().misses, 4);

            let mut cached = engine.stats();
            assert!(line.prepare(engine, text, 16).unwrap());
            cached.line_hits += 1;
            assert_eq!(engine.stats(), cached);

            line.prepare(engine, "B", 8).unwrap();
            assert_eq!(engine.stats().misses, 5);
            assert_eq!(line.metrics().advance, Q16::pixels(8));
            assert_eq!((line.metrics().width, line.metrics().height), (6, 6));

            // Two of the four native samples on this part of the border are opaque.
            assert_eq!(scale::get(line.mask(), 2), 2);
        });
    }

    #[test]
    fn insufficient_scratch_is_reported_without_caching_a_partial_box() {
        let data = fixture();
        let mut source = data.as_slice();
        let mut storage = [0; 512];
        let cache = GlyphCache::new(&mut storage, 4).unwrap();
        let mut engine = Engine::open(1, &mut source, cache, &mut []).unwrap();

        assert_eq!(engine.measure("B", 16).unwrap().width, 12);
        let mut slot = [0; 128];
        let mut line = CachedLine::new(&mut slot);
        assert_eq!(line.prepare(&mut engine, "B", 16), Err(Error::NoSpace));
        assert!(!line.is_valid());
        assert_eq!(engine.stats().entries, 0);
    }
}
