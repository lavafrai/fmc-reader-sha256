use super::engine::{layout, run};
use reader_core::{LineWindow, ScrollPosition, Slot, Step};
use reader_layout::{KEY_BYTES, Markdown, Marker, preview_markdown};
use reader_text::{CachedLine, Engine, Q16, ReadAt, Surface};

fn preview(text: &str) -> String {
    let mut raw = text.as_bytes().to_vec();
    let valid = preview_markdown(&mut raw);
    String::from_utf8(raw[..valid].to_vec()).unwrap()
}

#[test]
fn snippets_keep_literal_punctuation_and_only_strip_matched_markup() {
    for (input, expected) in [
        ("# Привет **мир**!", "Привет мир!"),
        ("> ***Hello*** ~~world~~", "Hello world"),
        ("- [x] _текст_ и __ещё__", "текст и ещё"),
        ("<ins>а</ins> H<sub>2</sub>O x<sup>2</sup>", "а H2O x2"),
        ("[ссылка](guide.md#help) и ![схема](img.png)", "ссылка и схема"),
        ("<https://reader.example>", "https://reader.example"),
        ("==важно== `**raw**`", "важно **raw**"),
        (r"\*hello\* and x_y_z", "*hello* and x_y_z"),
        ("[link](missing", "[link](missing"),
        ("[plain] [tap](#x)", "[plain] tap"),
        (r"[bad\](#x) tail", "[bad](#x) tail"),
        (r"[a\]b](#here) omitted", "a]b omitted"),
        ("<https://a/*x*> tail", "https://a/*x* tail"),
        ("**bold *inside* here**", "bold inside here"),
        ("*italic **strong** here*", "italic strong here"),
        ("**bold *italic***", "bold italic"),
        ("*italic **strong***", "italic strong"),
        ("*math `x*y` here*", "math x*y here"),
        ("~plain ~text~", "~plain ~text~"),
    ] {
        assert_eq!(preview(input), expected, "{input}");
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn soft_wraps_preserve_the_visible_text_used_by_search() {
    let prefix = "a".repeat(179);
    let body = "b".repeat(220);
    let rich = format!("{prefix}\n[{body}](hidden)\n**{body}**");
    run(|engine| {
        for (text, width, expected) in [
            ("a_value_", 1, "a_value_".to_owned()),
            ("a _value_", 1, "avalue".to_owned()),
            (&rich, 360, format!("{prefix}{body}{body}")),
        ] {
            let mut md = Markdown::default();
            let mut src = text.as_bytes();
            let mut key = [0; KEY_BYTES];
            let mut visible = String::new();
            let mut settings = layout(32);
            settings.width = width;
            while md.offset() < text.len() as u32 {
                let row = md.line(settings, engine, &mut src, &mut key, 6656).unwrap();
                visible.push_str(row.text);
            }
            assert_eq!(visible, expected);
        }
    })
}

#[test]
fn cold_seek_skips_long_paragraphs_and_handles_split_crlf() {
    for n in [382, 383, 384, 385, 766, 767, 768, 769, 16_384] {
        let text = format!("{}\r\n# Target", "a".repeat(n));
        let mut state = Markdown::default();
        let mut src = text.as_bytes();
        let target = n as u32 + 2;
        let mut calls = 0;
        while state.skip_to(&mut src, target).unwrap() {
            calls += 1;
            assert!(calls <= n / 380 + 3);
        }
        assert_eq!(state.offset(), target, "prefix {n}");
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn tap_regions_never_include_neighbouring_punctuation_or_a_broken_label() {
    run(|engine| {
        for (src, expected) in [
            ("[prefix] [ok](#x) tail", Some("#x")),
            (r"[bad\](#x) tail", None),
            ("[ok](other.md#intro) tail", Some("other.md#intro")),
            ("<https://x/a> tail", Some("https://x/a")),
            ("![art](pic.png) tail", None),
        ] {
            let mut raw = src.as_bytes();
            let mut buffer = [0; KEY_BYTES];
            let mut memory = [0; 6656];
            let row = Markdown::default()
                .line(layout(24), engine, &mut raw, &mut buffer, 6656)
                .unwrap();
            assert!(row.text.ends_with("tail"));
            let mut line = CachedLine::new(&mut memory);
            let mut job = line
                .begin_styled(engine, row.text, row.px, row.line.metrics, &row.runs)
                .unwrap()
                .unwrap();
            assert!(job.step(engine, usize::MAX).unwrap());
            line = job.into_line();
            let width = row.line.metrics.advance.round();
            assert_eq!(line.link_at(width - 3), None);
            if src.starts_with("[prefix]") {
                assert_eq!(line.link_at(1), None);
            }
            let addr = (0..width)
                .find_map(|x| line.link_at(x))
                .map(|(at, len)| &src[at as usize..at as usize + len as usize]);
            assert_eq!(addr, expected);
        }
    })
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn malformed_markup_and_dense_runs_always_advance_on_utf8_boundaries() {
    let tokens = [
        "#",
        "**",
        "[",
        "](",
        "\\",
        "🎵",
        "中",
        "Ё",
        "\r",
        "\n",
        ">",
        "~~",
        "==",
        "`",
        " ",
        "_",
        "*",
        "x",
        "<sub>",
        "[b](#c)",
        "![art](x)",
        "a\u{301}",
    ];
    let mut random = 7u32;
    let mut text = "[-](#a)".repeat(90);
    for _ in 0..2048 {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        text.push_str(tokens[(random as usize >> 8) % tokens.len()]);
    }
    run(|engine| {
        for px in [20, 32] {
            let mut md = Markdown::default();
            let mut src = text.as_bytes();
            let mut key = [0; KEY_BYTES];
            let mut storage = vec![0; LineWindow::slot_bytes(px).unwrap()];
            let mut line = CachedLine::new(&mut storage);
            while md.offset() < text.len() as u32 {
                let at = md.offset();
                let row = md
                    .line(
                        layout(px),
                        engine,
                        &mut src,
                        &mut key,
                        LineWindow::slot_bytes(px).unwrap(),
                    )
                    .unwrap();
                assert!(md.offset() > at);
                assert!(text.is_char_boundary(md.offset() as usize));
                if let Some(mut pending) = line
                    .begin_styled(engine, row.text, row.px, row.line.metrics, &row.runs)
                    .unwrap()
                {
                    while !pending.step(engine, 3).unwrap() {}
                    line = pending.into_line();
                }
                assert!(line.is_valid());
            }
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn blocks_share_the_same_metrics_and_source_offsets() {
    let text = "\u{feff}# Reader\r\n## Header\r### Note\n> quote\n>> nested\n---\n- [X] Done\n- [ ] Next\n* Item\n8. First\n1. Second\n1. Third\n~~~rust\n# literal **test**\n~~~\nFinal";
    run(|engine| {
        let mut raw = text.as_bytes();
        let mut state = Markdown::default();
        let mut buf = [0; KEY_BYTES];
        let mut rows = Vec::new();
        while state.offset() < text.len() as u32 {
            let at = state.offset();
            let row = state
                .line(layout(32), engine, &mut raw, &mut buf, 6656)
                .unwrap();
            assert_eq!(row.line.start, at);
            assert!(row.line.next > at);
            rows.push((row.text.to_owned(), row.px, row.decoration));
        }
        assert_eq!(state.offset() as usize, text.len());
        assert_eq!(rows[0].0, "Reader");
        assert_eq!((rows[0].1, rows[1].1, rows[2].1), (40, 36, 32));
        assert_eq!((rows[3].2.quotes, rows[4].2.quotes), (1, 2));
        for (i, marker) in [
            Marker::Rule,
            Marker::Checked,
            Marker::Unchecked,
            Marker::Bullet,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(rows[5 + i].2.marker, marker)
        }
        assert_eq!(
            (&*rows[9].0, &*rows[10].0, &*rows[11].0),
            ("8. First", "9. Second", "10. Third")
        );
        assert_eq!(rows[13].0, "# literal **test**");
        assert_eq!(rows.last().unwrap().0, "Final");
    })
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn a_wrapped_label_keeps_the_same_destination_across_pages_and_evictions() {
    let address = format!("https://example.org/a(b)/{}#Конец", "word/".repeat(170));
    let label = "Длинная подпись ссылки с переносами на несколько строк";
    let text = format!("[{label}]({address})\n**end**");
    let target = (text.find(&address).unwrap() as u32, address.len() as u16);
    run(|engine| {
        for px in [20, 24, 28, 32] {
            let mut raw = text.as_bytes();
            let mut state = Markdown::default();
            let mut buf = [0; KEY_BYTES];
            let mut data = vec![0; LineWindow::slot_bytes(px).unwrap()];
            let mut visible = String::new();
            while state.offset() < text.len() as u32 {
                let row = state
                    .line(layout(px), engine, &mut raw, &mut buf, data.len())
                    .unwrap();
                let mut slot = CachedLine::new(&mut data);
                let mut job = slot
                    .begin_styled(engine, row.text, px, row.line.metrics, &row.runs)
                    .unwrap()
                    .unwrap();
                while !job.step(engine, 1).unwrap() {}
                slot = job.into_line();
                if row.text == "end" {
                    assert_eq!(slot.link_at(1), None);
                    continue;
                }
                visible.push_str(row.text);
                for x in [1, row.line.metrics.advance.round() / 2] {
                    assert_eq!(slot.link_at(x), Some(target));
                }
            }
            assert_eq!(visible.replace(' ', ""), label.replace(' ', ""));
        }
    })
}

fn fill(window: &mut LineWindow, engine: &mut Engine<impl ReadAt>, text: &str) {
    let mut src = text.as_bytes();
    for _ in 0..8000 {
        if window.step(engine, &mut src, 3).unwrap() == Step::Idle {
            assert!(window.ready());
            return;
        }
    }
    panic!("Markdown window did not settle near {:?}", window.position());
}

fn pixels(window: &LineWindow) -> Vec<u16> {
    let mut fb = vec![0; 466 * 466];
    let mut surface = Surface::new(&mut fb, 466, 466, true).unwrap();
    surface.clear(0);
    window.draw(&mut surface);
    fb
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn replay_after_reverse_scroll_and_cold_seek_is_pixel_exact() {
    let text=format!("{}\n{}\n{}\n{}\n\n",
        "# Список\n1. Купить [билеты](test.md) и **закладки для книг**\n1. ==Зарядить== телефон\n> Текст с `inline code` и ссылкой [помощь](#help)\n".repeat(12),
        "~~~\n# Код\n**literal**\n".to_owned()+&"    let hello = 123;\n".repeat(32)+"~~~",
        "- [x] long body ".to_owned()+&"hello world ".repeat(110),
        "9) Start\n1) Continue\n1) End\n".repeat(8)
    );
    run(|engine| {
        let mut slots = std::array::from_fn::<_, 20, _>(|_| Slot::default());
        let mut masks = vec![0; 20 * 6656];
        let mut index = [0; 1008];
        let mut window = LineWindow::new(
            &mut slots,
            &mut masks,
            &mut index,
            layout(32),
            text.len() as u32,
            ScrollPosition::default(),
        )
        .unwrap();
        window.set_markdown(true);
        fill(&mut window, engine, &text);
        let first = pixels(&window);
        let mut frames = Vec::new();
        let mut i = 0;
        while !window.at_end() {
            assert!(window.advance(Q16::pixels(64)));
            fill(&mut window, engine, &text);
            if i % 27 == 5 {
                frames.push((window.position(), pixels(&window)));
            }
            i += 1;
            assert!(i < 1000);
        }
        while window.position() != ScrollPosition::default() {
            assert!(window.advance(Q16::pixels(-64)));
            fill(&mut window, engine, &text);
        }
        assert!(pixels(&window) == first);
        for (at, frame) in frames {
            window.reset(layout(32), text.len() as u32, at).unwrap();
            fill(&mut window, engine, &text);
            assert_eq!(window.position(), at);
            assert!(pixels(&window) == frame, "seek {at:?}");
        }
        window.set_markdown(false);
        window.seek_to(ScrollPosition::default(), 0);
        fill(&mut window, engine, &text);
        assert!(pixels(&window) != first);
        assert_eq!(window.link_at(140, 180), None);
    })
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn active_match_stays_distinct_inside_code_and_existing_marks() {
    run(|engine| {
        let mut slots = std::array::from_fn::<_, 20, _>(|_| Slot::default());
        let mut masks = vec![0; 20 * 6656];
        let mut index = [0; 704];
        let text = "`abc`\n==abc==";
        let mut window = LineWindow::new(
            &mut slots,
            &mut masks,
            &mut index,
            layout(32),
            text.len() as u32,
            ScrollPosition::default(),
        )
        .unwrap();
        window.set_markdown(true);
        for start in [1, 8] {
            let end = start + 3;
            window.set_highlight(start, end);
            window.seek_to(
                ScrollPosition {
                    byte_offset: start,
                    offset_y: Q16::default(),
                },
                0,
            );
            fill(&mut window, engine, text);
            let mut fb = vec![0; 466 * 466];
            let mut surface = Surface::new(&mut fb, 466, 466, true).unwrap();
            surface.clear(0);
            window.draw_highlighted(&mut surface, 0xffff, start, end);
            // The underline survives the inline panel even when its background
            // has the same color as a Markdown mark.
            assert_eq!(
                fb.chunks_exact(466)
                    .filter(|row| row.contains(&0xd7ce))
                    .count(),
                2
            );
            window.set_highlight(0, 0);
            assert!(!pixels(&window).contains(&0xd7ce));
        }
    })
}
