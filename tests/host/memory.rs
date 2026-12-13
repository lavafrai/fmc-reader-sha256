use reader_text::{CachedLine, Engine, Error, GlyphCache, Paged, Q16};

use super::corpus::SAMPLES;
use crate::file_font::FileFont;

#[test]
fn watch_window_reuses_its_rows_across_all_reader_sizes() {
    use fmc_reader::reader::LINE_SLOTS;
    use reader_core::{LineWindow, ScrollPosition, Slot};

    let mut slots: [_; LINE_SLOTS] = core::array::from_fn(|_| Slot::default());
    let mut masks = vec![0; LINE_SLOTS * LineWindow::slot_bytes(32).unwrap()];
    let mut words = [0; 1024];
    let mut window = LineWindow::new(
        &mut slots,
        &mut masks,
        &mut words,
        super::engine::layout(32),
        0,
        ScrollPosition::default(),
    )
    .unwrap();
    for px in [20, 24, 28, 32] {
        window
            .reset(super::engine::layout(px), 0, ScrollPosition::default())
            .unwrap();
        assert_eq!(window.capacity(), LINE_SLOTS);
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn twenty_four_slots_match_measured_geometry_on_the_multilingual_corpus() {
    let mut font = FileFont::open().unwrap();
    let mut pages = [0; 8192];
    let mut source = Paged::new(&mut font, &mut pages).unwrap();
    let mut pool = vec![0; 48 * 1024];
    let mut scratch = [0; 4096];
    let cache = GlyphCache::new(&mut pool, 256).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();

    let mut slots = vec![0; 24 * 5120];
    let mut lines: Vec<_> = slots.chunks_exact_mut(5120).map(CachedLine::new).collect();
    for (line, (_, text)) in lines.iter_mut().zip(SAMPLES.into_iter().cycle()) {
        let mut cursor = engine.cursor(32).unwrap();
        for ch in text.chars() {
            cursor.push(ch).unwrap();
        }
        let metrics = cursor.metrics();
        assert_eq!(metrics, engine.measure(text, 32).unwrap());
        assert!((360..=400).contains(&metrics.width));
        let bytes = CachedLine::required_bytes(text, metrics).unwrap();
        assert!(bytes <= 4096);
        assert!(
            !line
                .prepare_measured(&mut engine, text, 32, metrics)
                .unwrap()
        );
        assert_eq!(line.metrics(), metrics);
        assert_eq!(line.bytes_used(), bytes);
    }

    let pages_before = engine.page_stats();
    for (line, (_, text)) in lines.iter_mut().zip(SAMPLES.into_iter().cycle()) {
        assert!(line.prepare(&mut engine, text, 32).unwrap());
    }
    let stats = engine.stats();
    assert_eq!(stats.scales, 0);
    assert_eq!(stats.evictions, 0);
    assert_eq!((stats.line_hits, stats.line_misses), (24, 24));
    assert_eq!(engine.page_stats(), pages_before);
    let used = lines.iter().map(CachedLine::bytes_used).sum::<usize>();
    println!("{used} bytes in 24 lines, {stats:?}, {pages_before:?}");
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn tall_native_lines_need_both_mask_and_key_space() {
    let mut font = FileFont::open().unwrap();
    let mut pool = [0; 8192];
    let mut scratch = [0; 4096];
    let cache = GlyphCache::new(&mut pool, 32).unwrap();
    let mut engine = Engine::open(1, &mut font, cache, &mut scratch).unwrap();

    // U+3031 and U+3032 span the full vertical range of sans32.font.
    // Eleven narrow U+2044 fraction slashes bring the second line to 400 px.
    let stress = format!("日本語の繰り返し記号〱{}", "\u{2044}".repeat(11));
    let cases = [
        ("日本語の繰り返し記号〱〲", 375, 5719, 5755),
        (stress.as_str(), 400, 6100, 6166),
    ];

    for (text, width, mask_bytes, expected) in cases {
        let metrics = engine.measure(text, 32).unwrap();
        assert_eq!((metrics.width, metrics.top, metrics.height), (width, -43, 61));
        assert!(metrics.advance <= Q16::pixels(400));

        let required = CachedLine::required_bytes(text, metrics).unwrap();
        assert_eq!(required, expected);
        assert_eq!(required, text.len() + mask_bytes);

        let mut storage = [0; 6166];
        for capacity in [4096, 5120, 6144, required - 1, required] {
            let mut line = CachedLine::new(&mut storage[..capacity]);
            let result = line.prepare_measured(&mut engine, text, 32, metrics);
            if capacity < required {
                assert_eq!(result, Err(Error::NoSpace));
                assert!(line.mask().is_empty());
                continue;
            }

            assert_eq!(result, Ok(false));
            assert_eq!(line.metrics(), metrics);
            assert_eq!(line.ink().height, 60);
            assert_eq!(line.mask().len(), mask_bytes);
            assert_eq!(line.bytes_used(), required);
        }
    }
}
