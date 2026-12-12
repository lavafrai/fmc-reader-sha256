mod common;

use common::fixture;
use reader_text::{CachedLine, Engine, Error, GlyphCache, LineMetrics, Q16, ReadAt, Surface};

fn with_engine<R: ReadAt>(mut source: R, test: impl FnOnce(&mut Engine<'_, R>)) {
    let mut storage = [0; 128];
    let mut scratch = [0; 4];
    let cache = GlyphCache::new(&mut storage, 1).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    test(&mut engine);
}

#[test]
fn reading_fades_symmetrically_without_changing_the_mask_or_round_clipping() {
    with_engine(fixture().as_slice(), |engine| {
        let mut slot = [0; 8];
        let mut line = CachedLine::new(&mut slot);
        line.prepare(engine, "A", 16).unwrap();
        let bounds = line.metrics();
        assert_eq!((bounds.width, bounds.height), (4, 1));
        assert_eq!(line.mask(), &[0x1b]); // A2 samples 0, 1, 2, 3

        // The centers of the first two rows are 0.5 and 1.5 px from the edge.
        // Their brightness is 60/256 and 156/256 respectively.
        for (row, color) in [(0, 0x39c7), (1, 0x94b2), (4, 0xf7bd), (7, 0xf7bd)] {
            for y in [row, 15 - row] {
                for left in [3, 6, 8] {
                    let pen = Q16::pixels(left - bounds.left);
                    let baseline = Q16::pixels(y - bounds.top);
                    let mut pixels = [0x1234; 16 * 16];
                    let mut expected = pixels;
                    Surface::new(&mut pixels, 16, 16, true)
                        .unwrap()
                        .draw_reading_colored(&line, pen, baseline, 0xf7bd);
                    Surface::new(&mut expected, 16, 16, true)
                        .unwrap()
                        .draw(&line, pen, baseline, color);
                    assert_eq!(pixels, expected, "left={left} y={y}");
                }
            }
        }
        assert_eq!(line.mask(), &[0x1b]);
    });
}

#[test]
fn measured_line_has_the_same_mask_and_needs_only_one_pass() {
    with_engine(fixture().as_slice(), |engine| {
        let text = "AC\u{10000}";
        let mut cursor = engine.cursor(13).unwrap();
        for ch in text.chars() {
            cursor.push(ch).unwrap();
        }
        let metrics = cursor.metrics();
        let size = CachedLine::required_bytes(text, metrics).unwrap();
        assert_eq!(size, text.len() + usize::from(metrics.width).div_ceil(4));
        assert_eq!(engine.stats().entries, 0);

        let mut storage = vec![0xff; size + 1];
        // An odd start address is legal, even for an unaligned key length.
        let mut line = CachedLine::new(&mut storage[1..]);
        assert!(!line.prepare_measured(engine, text, 13, metrics).unwrap());
        assert_eq!(line.bytes_used(), size);
        assert!(line.is_valid());
        let stats = engine.stats();
        assert_eq!((stats.misses, stats.decompressions, stats.scales), (3, 3, 3));
        assert_eq!(stats.evictions, 2);

        let mut reference = [0; 64];
        let mut other = CachedLine::new(&mut reference);
        other.prepare(engine, text, 13).unwrap();
        assert_eq!(line.mask(), other.mask());
        assert_eq!(line.ink(), other.ink());
        assert_eq!(line.metrics(), other.metrics());
        assert_eq!(storage[0], 0xff);
    });
}

#[test]
fn retaining_a_prepared_line_copies_the_mask_and_key_without_font_access() {
    with_engine(fixture().as_slice(), |engine| {
        let mut a = [0; 8];
        let mut b = [0; 4];
        let mut source = CachedLine::new(&mut a);
        let mut saved = CachedLine::new(&mut b);
        source.prepare(engine, "AC", 16).unwrap();
        saved.copy_from(&source).unwrap();
        assert_eq!(saved.mask(), source.mask());
        assert_eq!(saved.ink(), source.ink());
        source.prepare(engine, "ACAC", 16).unwrap();
        assert_eq!(saved.copy_from(&source), Err(Error::NoSpace));
        assert_eq!(
            saved.copy_from(&CachedLine::new(&mut [])),
            Err(Error::InconsistentMetrics)
        );
        assert!(saved.prepare(engine, "AC", 16).unwrap());
    });
}

#[test]
fn preflight_errors_preserve_the_old_key_geometry_and_pixels() {
    with_engine(fixture().as_slice(), |engine| {
        let mut slot = [0; 3];
        let mut line = CachedLine::new(&mut slot);
        line.prepare(engine, "A", 16).unwrap();
        let old = (line.metrics(), line.ink(), line.mask().to_vec());

        let bounds = engine.measure("AC", 16).unwrap();
        assert_eq!(CachedLine::required_bytes("AC", bounds), Ok(4));
        assert_eq!(line.prepare_measured(engine, "AC", 16, bounds), Err(Error::NoSpace));
        assert_eq!(line.prepare(engine, "AC", 16), Err(Error::NoSpace));
        assert_eq!(line.prepare(engine, "A", 17), Err(Error::InvalidSize));
        assert_eq!(line.prepare_measured(engine, "C", 0, bounds), Err(Error::InvalidSize));
        #[cfg(not(feature = "missing-glyph-box"))]
        assert_eq!(line.prepare(engine, "B", 16), Err(Error::MissingGlyph));

        assert!(line.is_valid());
        assert_eq!((line.metrics(), line.ink(), line.mask().to_vec()), old);
        assert!(line.prepare(engine, "A", 16).unwrap());
    });
}

struct FailOnBitmap<'a> {
    bytes: &'a [u8],
    remaining_reads: usize,
}

impl ReadAt for FailOnBitmap<'_> {
    fn len(&self) -> u32 {
        self.bytes.len() as u32
    }

    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
        // C's header starts at 184. Its bitmap starts four bits into byte 186.
        if offset == 186 {
            if self.remaining_reads == 0 {
                return Err(Error::Io);
            }
            self.remaining_reads -= 1;
        }
        self.bytes.read_at(offset, dst)
    }
}

fn assert_not_drawable(line: &CachedLine<'_>) {
    assert!(!line.is_valid());
    assert_eq!(line.bytes_used(), 0);
    assert_eq!(line.metrics(), LineMetrics::default());
    assert_eq!(line.ink(), LineMetrics::default());
    assert!(line.mask().is_empty());
    let mut frame = [0x1234; 64];
    let mut surface = Surface::new(&mut frame, 8, 8, false).unwrap();
    surface.draw(line, Q16::pixels(2), Q16::pixels(2), 0xffff);
    surface.draw_reading(line, Q16::pixels(2), Q16::pixels(2));
    assert_eq!(frame, [0x1234; 64]);
}

#[test]
fn io_failure_before_and_during_replacement_has_distinct_guarantees() {
    let bytes = fixture();
    for remaining_reads in [0, 1] {
        let source = FailOnBitmap { bytes: &bytes, remaining_reads };
        with_engine(source, |engine| {
            let mut slot = [0; 64];
            let mut line = CachedLine::new(&mut slot);
            assert_not_drawable(&line);
            line.prepare(engine, "A", 16).unwrap();
            let saved = line.mask().to_vec();

            // The one-entry cache forces a second read of C after writing A.
            assert_eq!(line.prepare(engine, "AC", 16), Err(Error::Io));
            if remaining_reads == 0 {
                assert!(line.is_valid());
                assert_eq!(line.mask(), saved);
            } else {
                assert_not_drawable(&line);
            }

            assert_eq!(line.prepare(engine, "A", 16), Ok(remaining_reads == 0));
            assert_eq!(line.mask(), saved);
            assert!(line.is_valid());
            assert_eq!(line.prepare(engine, "AC", 16), Err(Error::Io));
        });
    }
}

#[test]
fn truncated_bitmap_is_only_detected_when_decoding() {
    let mut bytes = fixture();
    // Truncate the last byte of C without cutting off its header.
    bytes[158..160].copy_from_slice(&15_u16.to_le_bytes());
    with_engine(bytes.as_slice(), |engine| {
        let mut slot = [0; 64];
        let mut line = CachedLine::new(&mut slot);
        line.prepare(engine, "A", 16).unwrap();

        let metrics = engine.measure("AC", 16).unwrap();
        assert_eq!(line.prepare(engine, "AC", 16), Err(Error::InvalidFont));
        assert!(line.prepare(engine, "A", 16).unwrap());

        assert_eq!(
            line.prepare_measured(engine, "AC", 16, metrics),
            Err(Error::InvalidFont)
        );
        assert_not_drawable(&line);
        assert_eq!(line.prepare(engine, "A", 16), Ok(false));
    });
}

#[test]
fn wrong_metrics_are_never_published_and_a_valid_empty_line_can_hit() {
    with_engine(fixture().as_slice(), |engine| {
        let mut slot = [0; 64];
        let mut line = CachedLine::new(&mut slot);
        let mut metrics = engine.measure("A", 16).unwrap();
        metrics.advance = Q16::default();
        assert_eq!(
            line.prepare_measured(engine, "A", 16, metrics),
            Err(Error::InconsistentMetrics)
        );
        assert_not_drawable(&line);
        metrics.width = 0;
        assert_eq!(
            line.prepare_measured(engine, "A", 16, metrics),
            Err(Error::InconsistentMetrics)
        );
        assert_not_drawable(&line);

        assert!(!line.prepare(engine, "", 16).unwrap());
        assert!(line.is_valid());
        assert_eq!(line.bytes_used(), 0);
        assert!(line.prepare(engine, "", 16).unwrap());
    });
}
