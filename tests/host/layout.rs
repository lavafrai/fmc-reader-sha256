use super::engine::*;
use reader_layout::{Index, KEY_BYTES};
use reader_text::{Paged, ReadAt};

#[test]
#[ignore = "requires SANS32_FONT"]
fn exact_coverage_and_paragraph_separators() {
    run(|engine| {
        assert!(read_lines(engine, "", 32).is_empty());
        let lines = read_lines(engine, "\u{feff}A\r\n\n\rB\tC\rD", 32);
        assert_eq!(
            lines
                .iter()
                .map(|l| (l.start, l.end, l.next))
                .collect::<Vec<_>>(),
            [(0, 4, 6), (6, 6, 7), (7, 7, 8), (8, 11, 12), (12, 13, 13)]
        );
        let outliers = read_lines(engine, "ABC\nобычный\nAg\n〱〲\nтя", 32);
        assert_eq!(outliers[0].height, outliers[2].height);
        assert_eq!(outliers[1].height, outliers[4].height);
        assert_eq!(outliers[3].height, 64);
        let sample = "Скоро будет светло. 한국어 日本語。漢字\nHello 冬天 まとめ\n".repeat(12);
        for size in [20, 24, 28, 32] {
            let rows = read_lines(engine, &sample, size);
            assert!(rows.iter().all(|l| l.metrics.advance.round() <= 360));
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn cjk_punctuation_stays_with_its_neighbor_at_a_line_break() {
    run(|engine| {
        for (prefix, next, expected) in [
            ("日本", "語", "日本"),
            ("日「", "本", "日"),
            ("日(", "本", "日"),
            ("日本", "。", "日"),
            ("日本", "!", "日"),
        ] {
            let mut row = layout(32);
            let width = engine.measure(prefix, 32).unwrap().advance;
            row.width = (width.0 as u32).div_ceil(1 << 16) as i16;
            let text = format!("{prefix}{next}");
            let mut buffer = [0; KEY_BYTES];
            let (line, visible) = row
                .line(engine, &mut text.as_bytes(), 0, &mut buffer)
                .unwrap()
                .unwrap();
            assert_eq!(visible, expected, "{text}");
            assert_eq!(line.next as usize, expected.len());
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn reverse_matches_forward_across_pages_and_long_unbroken_paragraphs() {
    run(|engine| {
        let input = "i".repeat(511) + &"一я漢字".repeat(1100) + "\r\nend";
        let rows = read_lines(engine, &input, 32);
        let mut bytes = input.as_bytes();
        let mut pages = [0; 8192];
        let mut file = Paged::new(&mut bytes, &mut pages).unwrap();
        let mut words = [0; 256];
        let mut index = Index::new(&mut words, file.len()).unwrap();
        let mut key = [0; KEY_BYTES];
        for line in rows.iter().rev() {
            let mut seek = index.seek(line.next - 1);
            let start = loop {
                if let Some(position) = seek
                    .step(&mut index, layout(32), engine, &mut file, &mut key)
                    .unwrap()
                {
                    break position;
                }
            };
            assert_eq!(start, line.start);
        }
        assert!(file.stats().reads > 16);
    });
}

#[test]
#[cfg(feature = "missing-glyph-box")]
#[ignore = "requires SANS32_FONT"]
fn supplementary_scalars_and_combining_marks_stay_with_their_base() {
    run(|engine| {
        let sample = "abc \u{1f642}e\u{301}".repeat(64);
        for row in read_lines(engine, &sample, 32) {
            assert!(!sample[row.start as usize..].starts_with('\u{301}'));
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn exact_width_word_uses_overflowing_space_as_separator() {
    run(|engine| {
        let mut layout = layout(32);
        let text = "one two";
        let length = engine.measure(text, 32).unwrap().advance.0;
        layout.width = ((length + 65535) >> 16) as i16;
        let mut source = "one two \r\nnext".as_bytes();
        let mut key = [0; KEY_BYTES];
        let (row, shown) = layout
            .line(engine, &mut source, 0, &mut key)
            .unwrap()
            .unwrap();
        assert_eq!(shown, text);
        assert_eq!(row.next, 10);
        let (_, next) = layout
            .line(engine, &mut source, row.next, &mut key)
            .unwrap()
            .unwrap();
        assert_eq!(next, "next");
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn saved_restart_in_a_large_paragraph_limits_replay() {
    run(|engine| {
        let mut words = [0; 1024];
        let text = "A".repeat(1_200_000);
        let mut source = text.as_bytes();
        let mut index = Index::new(&mut words, source.len() as u32).unwrap();
        let mut key = [0; KEY_BYTES];
        // Every complete row is identical because there is one repeated
        // scalar and wrapping resets the kerning state.
        let (first, _) = layout(32)
            .line(engine, &mut source, 0, &mut key)
            .unwrap()
            .unwrap();
        let restart = (1_000_000 / first.next) * first.next;
        let mut target = restart;
        for _ in 0..10 {
            let (line, _) = layout(32)
                .line(engine, &mut source, target, &mut key)
                .unwrap()
                .unwrap();
            target = line.next;
        }
        index.remember(restart);
        let mut seek = index.seek(target);
        for _ in 0..16 {
            if let Some(result) = seek
                .step(&mut index, layout(32), engine, &mut source, &mut key)
                .unwrap()
            {
                assert_eq!(result, target);
                return;
            }
        }
        panic!("lost restart checkpoint");
    });
}
