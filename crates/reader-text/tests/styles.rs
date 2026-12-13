mod common;

use reader_text::{
    CachedLine, Engine, Error, GlyphCache, LineMetrics, Q16, ReadAt, Runs, Style, Surface,
    TextPalette,
};

fn with_engine(test: impl FnOnce(&mut Engine<'_, &[u8]>)) {
    let font = common::fixture();
    let mut source = font.as_slice();
    let mut storage = [0; 512];
    let mut scratch = [0; 4];
    let cache = GlyphCache::new(&mut storage, 4).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    test(&mut engine);
}

fn measure(
    engine: &mut Engine<impl ReadAt>,
    text: &str,
    styles: &[Style],
    target: (u32, u16),
) -> (LineMetrics, Runs) {
    let mut cursor = engine.cursor(16).unwrap();
    let mut runs = Runs::default();
    for ((start, ch), &style) in text.char_indices().zip(styles) {
        let end = start + ch.len_utf8();
        let before = cursor.metrics().advance;
        let after = cursor.push_styled(ch, style).unwrap().advance;
        if style.contains(Style::LINK) {
            runs.push_link(start, end, style, before, after, target)
                .unwrap();
        } else {
            runs.push(start, end, style, before, after).unwrap();
        }
    }
    (cursor.metrics(), runs)
}

#[test]
fn mixed_unicode_styles_survive_steps_and_rollbacks() {
    with_engine(|engine| {
        let text = "AC\u{10000}ACA";
        let styles = [
            Style::BOLD,
            Style::ITALIC,
            Style::ITALIC | Style::BOLD,
            Style::STRIKE | Style::UNDERLINE,
            Style::SUP,
            Style::SUB,
        ];
        let (metrics, ranges) = measure(engine, text, &styles, (0, 0));
        assert_eq!(engine.stats().decompressions, 0);
        let mut cursor = engine.cursor(16).unwrap();
        cursor.push_styled('A', Style::CODE).unwrap();
        let saved = cursor.checkpoint();
        let second = cursor.push_styled('C', Style::CODE).unwrap();
        assert_eq!(second.advance, Q16::pixels(24)); // 2 × 9 plus one pair of 3 px insets.
        cursor.push_styled('C', Style::ITALIC).unwrap();
        cursor.restore(saved).unwrap();
        assert_eq!(cursor.push_styled('C', Style::CODE), Ok(second));

        let bytes = CachedLine::required_bytes(text, metrics).unwrap() + ranges.bytes_used();
        let mut results = Vec::new();
        for budget in [1, 2, usize::MAX] {
            let mut data = vec![0; bytes];
            let mut line = CachedLine::new(&mut data);
            let mut job = line
                .begin_styled(engine, text, 16, metrics, &ranges)
                .unwrap()
                .unwrap();
            while !job.step(engine, budget).unwrap() {}
            line = job.into_line();
            assert_eq!(line.metrics(), metrics);
            assert_eq!(line.bytes_used(), bytes);
            results.push((line.mask().to_vec(), line.ink()));
        }
        assert!(results.windows(2).all(|p| p[0] == p[1]));
    });
}

#[test]
fn cached_links_keep_source_ranges_and_invalidate_on_target_change() {
    with_engine(|engine| {
        let mut storage = [0; 256];
        let mut line = CachedLine::new(&mut storage);
        let text = "A\u{10000}C";
        let styles = [Style::LINK; 3];
        let target = (12345, 27);
        let (metrics, ranges) = measure(engine, text, &styles, target);
        assert_eq!(ranges.bytes_used(), 14);
        let mut job = line
            .begin_styled(engine, text, 16, metrics, &ranges)
            .unwrap()
            .unwrap();
        assert!(!job.step(engine, 1).unwrap());
        assert_eq!(line.link_at(0), None);
        assert!(job.step(engine, 8).unwrap());
        line = job.into_line();
        assert!(
            line.begin_styled(engine, text, 16, metrics, &ranges)
                .unwrap()
                .is_none()
        );

        let mut saved = [0; 256];
        let mut copy = CachedLine::new(&mut saved);
        copy.copy_from(&line).unwrap();
        assert_eq!(copy.link_at(-1), None);
        for x in 0..metrics.advance.round() {
            assert_eq!(copy.link_at(x), Some(target));
        }
        assert_eq!(copy.link_at(metrics.advance.round()), None);

        let (_, changed) = measure(engine, text, &styles, (12000, 27));
        let cancelled = line
            .begin_styled(engine, text, 16, metrics, &changed)
            .unwrap()
            .unwrap();
        line = cancelled.into_line();
        assert!(!line.is_valid());
        assert_eq!(line.link_at(0), None);
        assert_eq!(line.bytes_used(), 0);
        assert!(line.mask().is_empty());
        assert_eq!(copy.link_at(0), Some(target));
        assert!(!copy.prepare(engine, text, 16).unwrap());
        assert_eq!(copy.link_at(0), None);
    });
}

#[test]
fn invalid_ranges_and_short_slots_are_preflight_errors() {
    with_engine(|engine| {
        let mut storage = [0; 12];
        let mut line = CachedLine::new(&mut storage);
        line.prepare(engine, "A", 16).unwrap();
        let old = line.mask().to_vec();
        let (metrics, ranges) = measure(engine, "AC", &[Style::CODE; 2], (0, 0));
        assert!(matches!(
            line.begin_styled(engine, "AC", 16, metrics, &ranges),
            Err(Error::NoSpace)
        ));
        let mut invalid = Runs::default();
        invalid
            .push(0, 1, Style::BOLD, Q16::default(), Q16::pixels(1))
            .unwrap();
        assert!(matches!(
            line.begin_styled(engine, "\u{10000}", 16, metrics, &invalid),
            Err(Error::Bounds)
        ));
        assert!(line.prepare(engine, "A", 16).unwrap());
        assert_eq!(line.mask(), old);
    });
}

#[test]
fn styled_ink_uses_the_same_original_mask() {
    with_engine(|engine| {
        let mut storage = [0; 128];
        let mut line = CachedLine::new(&mut storage);
        let mut masks = Vec::new();
        for style in [
            Style::default(),
            Style::BOLD,
            Style::ITALIC,
            Style::BOLD | Style::ITALIC,
        ] {
            let (metrics, ranges) = measure(engine, "A", &[style], (0, 0));
            let mut job = line
                .begin_styled(engine, "A", 16, metrics, &ranges)
                .unwrap()
                .unwrap();
            assert!(job.step(engine, 1).unwrap());
            line = job.into_line();
            for previous in &masks {
                assert_ne!(line.mask(), previous);
            }
            masks.push(line.mask().to_vec());
            assert_eq!(
                line.metrics().advance.0,
                (23 << 12)
                    + if style.contains(Style::BOLD) {
                        1 << 16
                    } else {
                        0
                    }
            );
        }
        assert_eq!(engine.stats().decompressions, 1);
        assert_eq!(engine.stats().scales, 0);
    });
}

#[test]
fn decoration_palettes_match_blending_and_clip_at_the_edges() {
    static COLORS: TextPalette = TextPalette::new(0, 0xffff).with_accents(0xf800, 0x07e0, 0x001f);
    with_engine(|engine| {
        let text = "AAAAAC";
        let styles = [
            Style::CODE,
            Style::MARK,
            Style::MARK,
            Style::LINK,
            Style::LINK,
            Style::default(),
        ];
        let (metrics, ranges) = measure(engine, text, &styles, (12, 2));
        let mut storage = [0; 512];
        let mut line = CachedLine::new(&mut storage);
        let mut job = line
            .begin_styled(engine, text, 16, metrics, &ranges)
            .unwrap()
            .unwrap();
        assert!(job.step(engine, 6).unwrap());
        line = job.into_line();
        let frame = |dirty: bool, pen: i16, baseline: i16| {
            let mut frame = vec![0; 64 * 64];
            let mut surface = Surface::with_palette(&mut frame, 64, 64, true, &COLORS).unwrap();
            surface.clear(0);
            if dirty {
                surface.fill_rect(0, 0, 64, 64, 0);
            }
            surface.draw_reading(&line, Q16::pixels(pen), Q16::pixels(baseline));
            frame
        };
        let full = frame(false, 12, 32);
        for color in [0xf800, 0x07e0, 0x001f] {
            assert!(full.contains(&color));
        }
        for (x, y) in [(-7, 12), (12, 32), (48, 57), (0, 72)] {
            assert_eq!(frame(false, x, y), frame(true, x, y));
        }
    });
}
