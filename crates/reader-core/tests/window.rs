#[path = "../../../tests/host/file_font.rs"]
mod file_font;

use reader_core::{LineWindow, MAX_ROWS, ScrollPosition, Slot, Step};
use reader_layout::TextLayout;
use reader_text::{CachedLine, Engine, Error, GlyphCache, Paged, Q16, ReadAt, Surface};

#[test]
fn reset_preserves_the_document_when_rows_are_too_small() {
    let rows = || std::array::from_fn::<_, 20, _>(|_| Slot::default());
    let mut masks = vec![0; 20 * LineWindow::slot_bytes(20).unwrap()];
    let mut words = [0; 4];
    let layout = TextLayout { px: 20, width: 360, gap: 3 };
    let position = ScrollPosition {
        byte_offset: 17,
        offset_y: Q16::pixels(3),
    };
    let dense = TextLayout { gap: 0, ..layout };
    assert!(matches!(
        LineWindow::new(&mut rows(), &mut masks, &mut words, dense, 64, position),
        Err(Error::NoSpace)
    ));
    let mut slots = rows();
    let mut window =
        LineWindow::new(&mut slots, &mut masks, &mut words, layout, 64, position).unwrap();

    let larger = TextLayout { px: 32, ..layout };
    assert_eq!(window.reset(larger, 0, ScrollPosition::default()), Err(Error::NoSpace));
    assert_eq!(window.reset(dense, 0, ScrollPosition::default()), Err(Error::NoSpace));
    assert_eq!(window.position(), position);
    assert!(window.idle_line(0).is_none());
}

fn with_window(
    text: &str,
    px: u16,
    start: u32,
    test: impl FnOnce(&mut LineWindow, &mut Engine<Paged<file_font::FileFont>>),
) {
    let mut font = file_font::FileFont::open().unwrap();
    let mut pages = [0; 8192];
    let mut source = Paged::new(&mut font, &mut pages).unwrap();
    let mut storage = [0; 48 * 1024];
    let mut scratch = [0; 4096];
    let cache = GlyphCache::new(&mut storage, 256).unwrap();
    let mut engine = Engine::open(1, &mut source, cache, &mut scratch).unwrap();
    let mut slots = std::array::from_fn::<_, MAX_ROWS, _>(|_| Slot::default());
    let mut masks = vec![0x99; 144 * 1024];
    let mut words = [0; 1024];
    let layout = TextLayout { px, width: 360, gap: 3 };
    let mut window = LineWindow::new(
        &mut slots,
        &mut masks,
        &mut words,
        layout,
        text.len() as u32,
        ScrollPosition { byte_offset: start, offset_y: Q16(0) },
    )
    .unwrap();
    test(&mut window, &mut engine);
}

fn exercise(text: &str, px: u16, start: u32, repeats: usize) {
    with_window(text, px, start, |window, engine| {
        let mut doc = text.as_bytes();
        let mut frame = vec![0; 466 * 466];
        let mut first = None;
        for pass in 0..repeats {
            let sign = if pass % 2 == 0 { 1 } else { -1 };
            let mut steps = 0;
            loop {
                let mut work = 0;
                while window.step(engine, &mut doc, 3).unwrap() != Step::Idle {
                    work += 1;
                    assert!(work < 5000);
                }
                assert!(window.ready());
                assert!(window.bytes_used() <= 144 * 1024);
                for n in 1..window.count() {
                    assert_eq!(window.row(n - 1).unwrap().next, window.row(n).unwrap().start);
                }
                let old = window.position();
                let progress = window.scroll_progress(4096);
                if pass == 0 && steps == 0 {
                    let row = (0..window.count())
                        .map(|n| window.row(n).unwrap())
                        .find(|r| r.start == old.byte_offset)
                        .unwrap();
                    assert!(row.start <= start && start < row.next);
                }
                if old == ScrollPosition::default() {
                    frame.fill(0x5555);
                    let mut surface = Surface::new(&mut frame, 466, 466, true).unwrap();
                    surface.clear(0);
                    window.draw(&mut surface);
                    assert!(frame.contains(&0xffff));
                    assert_eq!(first.get_or_insert_with(|| frame.clone()), &frame);
                }
                if !window.advance(Q16::pixels(17 * sign)) {
                    break;
                }
                let new = window.position();
                let next_progress = window.scroll_progress(4096);
                assert!((i32::from(next_progress) - i32::from(progress)) * i32::from(sign) >= 0);
                let at = |offset| {
                    let mut y = 0;
                    for i in 0..window.count() {
                        let line = window.row(i).unwrap();
                        if line.start == offset {
                            return y;
                        }
                        y += i32::from(line.height);
                    }
                    panic!("anchor lost")
                };
                let change = at(new.byte_offset) + new.offset_y.round()
                    - at(old.byte_offset)
                    - old.offset_y.round();
                assert!((1..=17).contains(&(change * i32::from(sign))));
                steps += 1;
                assert!(steps < 20000);
            }
            let p = window.position();
            if sign == 1 {
                let last = window.row(window.count() - 1).unwrap();
                assert_eq!(last.next as usize, text.len());
                assert!(window.at_end());
                assert_eq!(window.scroll_progress(4096), 4096);
                assert_eq!(window.bookmark_offset(), last.start);
                let below: i32 = (0..window.count())
                    .map(|n| window.row(n).unwrap())
                    .filter(|row| row.start >= p.byte_offset)
                    .map(|row| i32::from(row.height))
                    .sum();
                assert_eq!(116 + below - p.offset_y.round(), 466 - 85);
            } else {
                assert_eq!(p, ScrollPosition::default());
                assert_eq!(window.scroll_progress(4096), 0);
            }
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn long_continuous_scroll_and_slot_reuse() {
    let chapter =
        "Полдень. Ветер в кронах деревьев.\tHello, world!\r\n風が吹いている。한국어 漢字。🙂\r\n\n";
    exercise(&chapter.repeat(64), 32, 0, 4);
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn consecutive_tall_rows_and_reflow() {
    let text = "日本語の繰り返し〱〲漢\n".repeat(90);
    for px in [20, 24, 28, 32] {
        exercise(&text, px, 911, 2);
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn overhangs_wrap_at_the_same_byte_for_forward_layout_and_seek() {
    let wide = "\u{302a}".repeat(20) + &"〱".repeat(10) + "Ш\u{e57d}";
    let text = "A\n".repeat(12) + &wide + "\n" + &"B\n".repeat(16);
    let start = text.find(&wide).unwrap() as u32;
    with_window(&text, 32, start, |window, engine| {
        let metrics = engine.measure(&wide, 32).unwrap();
        assert!(metrics.advance <= Q16::pixels(360));
        assert_eq!(CachedLine::required_bytes(&wide, metrics).unwrap(), 6668);
        settle(window, engine, &text);
        let rows: Vec<_> = (0..window.count())
            .map(|n| window.row(n).unwrap())
            .collect();
        let n = rows.iter().position(|row| row.start == start).unwrap();
        let (first, second) = (rows[n], rows[n + 1]);
        assert_eq!(first.end, second.start);
        assert_eq!(&text[start as usize..second.end as usize], wide);
        for row in [first, second] {
            let key = &text[row.start as usize..row.end as usize];
            assert_eq!(row.metrics, engine.measure(key, 32).unwrap());
        }

        let layout = TextLayout { px: 32, width: 360, gap: 3 };
        let target = ScrollPosition {
            byte_offset: second.end - 1,
            offset_y: Q16(0),
        };
        window.reset(layout, text.len() as u32, target).unwrap();
        settle(window, engine, &text);
        assert_eq!(window.position().byte_offset, second.start);
    });
}

fn settle(window: &mut LineWindow, engine: &mut Engine<impl ReadAt>, text: &str) {
    let mut doc = text.as_bytes();
    let mut ready = None;
    for _ in 0..5000 {
        let step = window.step(engine, &mut doc, 2).unwrap();
        if window.ready() {
            // Prefetch must not move an already presented viewport.
            assert_eq!(window.position(), *ready.get_or_insert(window.position()));
        }
        if step == Step::Idle {
            assert!(window.ready());
            return;
        }
    }
    panic!("prefetch did not settle");
}

fn frame(window: &LineWindow) -> Vec<u16> {
    let mut pixels = vec![0; 466 * 466];
    let mut surface = Surface::new(&mut pixels, 466, 466, true).unwrap();
    window.draw(&mut surface);
    pixels
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn short_text_uses_safe_margins_without_tiny_scroll_ranges() {
    for (px, height) in [(20, 27), (24, 32), (28, 37), (32, 42)] {
        let count = 296 / height;
        let text = "X\n".repeat(count);
        with_window(&text, px, text.len() as u32 - 1, |window, engine| {
            settle(window, engine, &text);
            assert_eq!(window.count(), count);
            assert_eq!(window.position(), ScrollPosition::default());
            assert!(window.at_end());
            assert!(!window.scrollable());
            assert!(!window.advance(Q16(i32::MAX)));
            assert!(!window.advance(Q16(i32::MIN)));
            assert_eq!(window.scroll_progress(162), 0);
            assert_eq!(window.viewport_fraction(162), 162);
            let first = window.row(0).unwrap();
            assert_eq!(usize::try_from(first.height).unwrap(), height);
            let ink_top = frame(window).iter().position(|&p| p != 0).unwrap() / 466;
            let top = ink_top as i32 - i32::from(first.baseline) - i32::from(first.metrics.top);
            assert_eq!(top + (count * height) as i32, 381);
            assert!((85..=116).contains(&top));
        });
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn rail_uses_visible_byte_fraction_and_reading_color_reaches_the_frame() {
    let text = "X\n".repeat(12);
    with_window(&text, 32, 0, |window, engine| {
        assert_eq!(window.viewport_fraction(162), 0);
        settle(window, engine, &text);
        // Uniform two-byte lines are 42 pixels high. The reading span is 265 px.
        assert_eq!(window.viewport_fraction(504), 265);
        assert_eq!(window.viewport_fraction(0), 0);
        assert!(window.advance(Q16::pixels(35)));
        assert_eq!(window.viewport_fraction(504), 265);
        let mut pixels = vec![0; 466 * 466];
        let mut surface = Surface::new(&mut pixels, 466, 466, true).unwrap();
        surface.clear(0);
        window.draw_colored(&mut surface, 0xf7bd);
        assert!(pixels.contains(&0xf7bd));
        assert!(!pixels.contains(&0xffff));
        let top = &pixels[..116 * 466];
        assert!(top.iter().any(|&color| color != 0));
        assert!(!top.contains(&0xf7bd));
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn trailing_whitespace_seek_bookmark_resize_and_restart_show_the_same_end() {
    let body = "Текст\n\n".repeat(90) + "Конец";
    let text = body.clone() + "\r\n" + &"\t\n \u{3000}\u{2003}".repeat(83);
    let length = text.len() as u32;
    let final_row = body.rfind("Конец").unwrap() as u32;
    with_window(&text, 32, length - 1, |window, engine| {
        for px in [32, 20, 24, 28] {
            let layout = TextLayout { px, width: 360, gap: 3 };
            window
                .reset(
                    layout,
                    length,
                    ScrollPosition {
                        byte_offset: length - 1,
                        offset_y: Q16::default(),
                    },
                )
                .unwrap();
            settle(window, engine, &text);
            assert!(window.scrollable());
            assert!(window.at_end());
            assert_eq!(window.scroll_progress(162), 162);
            assert_eq!(window.bookmark_offset(), final_row);
            assert_eq!(window.row(window.count() - 1).unwrap().next, length);
            assert!(!window.advance(Q16(i32::MAX)));
            let expected = frame(window);
            let position = window.position();
            let restart = window.row(0).unwrap().start;
            assert!(position.byte_offset < final_row);
            assert!(window.advance(Q16(-1)));
            assert!(!window.at_end());
            assert!(window.advance(Q16(1)));
            assert_eq!(window.position(), position);
            window.seek_to(
                ScrollPosition {
                    byte_offset: final_row,
                    offset_y: Q16(0),
                },
                0,
            );
            settle(window, engine, &text);
            assert_eq!(frame(window), expected);
            window
                .reset(layout, length, ScrollPosition::default())
                .unwrap();
            window.seek_to(position, restart);
            settle(window, engine, &text);
            assert_eq!(frame(window), expected);
            assert_eq!(window.position(), position);
            assert!(window.at_end());
        }
    });
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn empty_files_and_interior_blank_lines() {
    for (text, count) in [("", 0), (" \n\t\r\n\u{3000}", 1), ("\n\nX\n\nX\n  \n\t", 5)] {
        with_window(text, 32, 0, |window, engine| {
            settle(window, engine, text);
            assert_eq!(window.count(), count);
            assert!(!window.scrollable());
            assert_eq!(window.viewport_fraction(u16::MAX), u16::MAX);
            assert!(!window.advance(Q16(i32::MAX)));
            assert_eq!(window.bookmark_offset(), 0);
        });
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn only_rows_with_fully_visible_checkboxes_accept_taps() {
    let task = "- [ ] Test 1234567\n";
    let text = task.repeat(40);
    for px in [20, 32] {
        with_window(&text, px, 0, |window, engine| {
            window.set_markdown(true);
            settle(window, engine, &text);
            assert_eq!(window.task_at(233, 141), Some((3, b'x')));
            assert!(window.advance(Q16::pixels(115)));
            settle(window, engine, &text);
            assert_eq!(window.task_at(233, 48), None);
            assert_eq!(window.task_at(233, 399), None);
            assert_eq!(window.task_at(233, 233), Some((3 * task.len() as u32 + 3, b'x')));
        });
    }
}

#[test]
#[ignore = "requires SANS32_FONT"]
fn opening_a_long_paragraph_reports_scan_progress_and_finishes_only_when_ready() {
    let text = "word ".repeat(1200);
    for markdown in [false, true] {
        with_window(&text, 32, 4096, |window, engine| {
            window.set_markdown(markdown);
            let mut source = text.as_bytes();
            let mut progress = 0;
            for i in 0..5000 {
                window.step(engine, &mut source, 8).unwrap();
                let next = window.seek_progress();
                assert!(next >= progress, "{progress} -> {next}");
                assert_eq!(next == 100, window.ready());
                if i == 1 {
                    assert!(next > 0);
                }
                if window.ready() {
                    return;
                }
                progress = next;
            }
            panic!("window did not become ready");
        });
    }
}
