use crate::file_font::FileFont;
use reader_text::{Engine, GlyphCache, Paged, ReadAt};

pub fn run(test: impl FnOnce(&mut Engine<Paged<FileFont>>)) {
    let mut file = FileFont::open().unwrap();
    let mut pages = [0; 8192];
    let mut source = Paged::new(&mut file, &mut pages).unwrap();
    let mut storage = [0; 48 * 1024];
    let mut scratch = [0; 3 * 1024];
    let cache = GlyphCache::new(&mut storage, 256).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    test(&mut engine);
}

pub fn layout(px: u16) -> reader_layout::TextLayout {
    reader_layout::TextLayout { px, width: 360, gap: 3 }
}

pub fn read_lines(
    engine: &mut Engine<impl ReadAt>,
    text: &str,
    px: u16,
) -> Vec<reader_layout::Line> {
    let mut document = text.as_bytes();
    let mut display = [0; reader_layout::KEY_BYTES];
    let mut offset = 0;
    let mut lines = vec![];
    while let Some((line, key)) = layout(px)
        .line(engine, &mut document, offset, &mut display)
        .unwrap()
    {
        assert_eq!(line.metrics, engine.measure(key, px).unwrap());
        assert!(line.next > offset);
        assert_eq!(line.start, offset);
        assert_eq!(
            key,
            text[line.start as usize..line.end as usize]
                .trim_start_matches('\u{feff}')
                .replace('\t', "    ")
        );
        offset = line.next;
        lines.push(line);
    }
    assert_eq!(offset as usize, text.len());
    lines
}
