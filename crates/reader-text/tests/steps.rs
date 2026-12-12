mod common;

use reader_text::{CachedLine, Engine, GlyphCache};

#[test]
fn yielding_between_glyphs_never_publishes_partial_pixels() {
    let font = common::fixture();
    let mut source = font.as_slice();
    let mut storage = [0; 128];
    let mut scratch = [0; 4];
    let cache = GlyphCache::new(&mut storage, 1).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    let text = "AC\u{10000}A";
    let metrics = engine.measure(text, 13).unwrap();
    let mut memory = [0; 64];
    let mut line = CachedLine::new(&mut memory);
    let mut job = line
        .begin_measured(&mut engine, text, 13, metrics)
        .unwrap()
        .unwrap();
    for (count, offset) in [0, 1, 2, 6, 7].into_iter().enumerate() {
        assert_eq!(job.step(&mut engine, usize::from(count > 0)).unwrap(), count == 4);
        assert_eq!(job.bytes_done(), offset);
        assert!(!line.is_valid());
        assert_eq!(engine.stats().decompressions, count as u32);
    }
    line = job.into_line();
    assert!(
        line.begin_measured(&mut engine, text, 13, metrics)
            .unwrap()
            .is_none()
    );
    let mut reference = [0; 64];
    let mut other = CachedLine::new(&mut reference);
    other.prepare(&mut engine, text, 13).unwrap();
    assert_eq!(line.ink(), other.ink());
    assert_eq!(line.mask(), other.mask());
    let mut cancelled = line
        .begin_measured(&mut engine, "C", 13, metrics)
        .unwrap()
        .unwrap();
    assert!(!cancelled.step(&mut engine, 0).unwrap());
    line = cancelled.into_line();
    assert!(!line.is_valid());
    assert!(!line.prepare(&mut engine, text, 13).unwrap());
}
