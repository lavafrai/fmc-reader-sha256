use reader_layout::{Search, SearchStep};
use reader_text::{Error, ReadAt};

fn find(
    text: &str,
    query: &str,
    from: u32,
    backward: bool,
    markdown: bool,
    heading: bool,
) -> Option<(u32, u32)> {
    let mut source = text.as_bytes();
    let mut search = if heading {
        Search::heading(query)
    } else {
        Search::new(query, from, backward, markdown)
    }
    .unwrap();
    let mut previous = 0;
    for _ in 0..=text.len() / 256 + 2 {
        let result = if heading {
            search.step_heading(&mut source, query)
        } else {
            search.step(&mut source)
        };
        match result.unwrap() {
            SearchStep::Pending => {
                assert!(search.progress() >= previous);
                previous = search.progress();
            }
            SearchStep::Missing => return None,
            SearchStep::Found { start, end } => return Some((start, end)),
        }
    }
    panic!("no progress");
}

#[test]
fn visible_labels_and_cross_style_matches_keep_source_offsets() {
    let text = "\u{feff}> - [x] По**зыв**ной [Ве*га*](https://hidden.tld)\r\n# Мир";
    let (a, b) = find(text, "ПОЗЫВНОЙ вега мир", 0, false, true, false).unwrap();
    assert_eq!(
        &text[a as usize..b as usize],
        "По**зыв**ной [Ве*га*](https://hidden.tld)\r\n# Мир"
    );
    assert!(find(text, "hidden", 0, false, true, false).is_none());
    assert!(find(text, "hidden", 0, false, false, false).is_some());
    assert!(find(text, "[x]", 0, false, true, false).is_none());
}

#[test]
fn duplicates_fences_and_real_numeric_headings() {
    let text = "```\n# Ёлка\n```\n# Ёлка плюс\n# **Ёлка**\n## Ёлка\n# Часть 2";
    let pos = |query| find(text, query, 0, false, true, true).map(|p| p.0 as usize);
    assert_eq!(pos("ёлка"), text.find("Ёлка**"));
    assert_eq!(pos("ёлка-1"), text.rfind("Ёлка"));
    assert_eq!(pos("ёлка-2"), None);
    assert_eq!(pos("часть-2"), text.find("Часть"));
    assert!(find("# Ёлка", "ёлка-1", 0, false, true, true).is_none());
}

#[test]
fn borrowed_heading_checks_every_scalar_across_a_yield() {
    let prefix = "Ж".repeat(510);
    let fragment = format!("{prefix}-Я");
    assert_eq!(fragment.len(), 1023);
    let wrong = format!("# {prefix} Ю\n");
    let wanted = format!("## {} **я**\n", prefix.to_lowercase());
    let text = wrong.clone() + &wanted + &wanted;
    let pos = |query: &str| find(&text, query, 0, false, true, true).map(|p| p.0 as usize);
    assert_eq!(pos(&fragment), Some(wrong.len() + 3));
    assert_eq!(pos(&format!("{fragment}-1")), Some(wrong.len() + wanted.len() + 3));
    assert_eq!(pos(&format!("{fragment}-2")), None);
    assert_eq!(pos(&prefix), None);
    assert_eq!(pos(&format!("{fragment}x")), None);
    assert!(Search::heading(" --- ").is_err());
}

#[test]
fn crlf_offsets_are_identical_even_at_reverse_chunk_boundary() {
    let text = format!("a\r\nb{}", "x".repeat(382));
    let end = text.len() as u32;
    assert_eq!(find(&text, " b", end, true, false, false), Some((1, 4)));
    assert_eq!(find(&text, " b", 0, false, false, false), Some((1, 4)));
    assert_eq!(find(&text, "a ", end, true, false, false), Some((0, 3)));
}

#[test]
fn overlap_and_utf8_boundaries_in_both_directions() {
    for md in [true, false] {
        let text = format!("{}aaab🙂界 Ёё aaab", "ж".repeat(767));
        let end = text.len() as u32;
        assert_eq!(find(&text, "aab", 0, false, md, false), Some((1535, 1538)));
        assert_eq!(find(&text, "aab", end, true, md, false), Some((end - 3, end)));
        assert_eq!(find(&text, "aab", end - 3, true, md, false), Some((1535, 1538)));
        assert_eq!(find(&text, "aab", 1536, false, md, false), Some((end - 3, end)));
        assert_eq!(find(&text, "aab", end, false, md, false), None);
        assert!(find(&text, "🙂界 ёЁ", 0, false, md, false).is_some());
    }
}

#[test]
fn pausing_preserves_state_and_reads_are_bounded() {
    struct Count(usize);
    impl ReadAt for Count {
        fn len(&self) -> u32 {
            100_000
        }
        fn read_at(&mut self, _: u32, dst: &mut [u8]) -> Result<(), Error> {
            assert!(dst.len() <= 384);
            self.0 += dst.len();
            dst.fill(b'a');
            Ok(())
        }
    }
    let mut src = Count(0);
    let mut search = Search::new("other", 0, false, true).unwrap();
    assert_eq!(search.step(&mut src), Ok(SearchStep::Pending));
    assert!(src.0 < 4096);
    let n = src.0;
    for _ in 0..5 {
        assert!(search.progress() < 10);
    }
    assert_eq!(src.0, n);
    assert_eq!(search.step(&mut src), Ok(SearchStep::Pending));
    assert!(src.0 > n);
    assert!(Search::new("", 0, false, false).is_err());
    assert!(Search::new(&"a".repeat(65), 0, false, true).is_err());
    assert_eq!(search.step(&mut &[0xff; 30000][..]), Err(Error::Io));
}

#[test]
fn markdown_lookahead_is_independent_of_previous_input_windows() {
    let label = "b".repeat(220);
    for n in [0, 179, 193, 381, 1534, 8191] {
        let text = format!("{}\n**{label}**\n[{label}](https://hidden.tld)", "a".repeat(n));
        for backward in [false, true] {
            let from = if backward { text.len() as u32 } else { 0 };
            for invisible in ["*", "[", "hidden"] {
                assert_eq!(find(&text, invisible, from, backward, true, false), None);
            }
            assert!(find(&text, "b b", from, backward, true, false).is_some());
        }
    }
}

#[test]
fn invalid_destinations_share_the_step_budget_and_resume_without_skipping_matches() {
    struct Meter<'a> {
        text: &'a [u8],
        bytes: usize,
    }
    impl ReadAt for Meter<'_> {
        fn len(&self) -> u32 {
            self.text.len() as u32
        }
        fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
            self.bytes += dst.len();
            self.text.read_at(offset, dst)
        }
    }

    let text = "[x](".repeat(1000) + "\n[Finish](url)";
    let mut source = Meter { text: text.as_bytes(), bytes: 0 };
    let mut search = Search::new("finish", 0, false, true).unwrap();
    let mut total = 0;
    for _ in 0..16 {
        source.bytes = 0;
        let result = search.step(&mut source).unwrap();
        assert!(source.bytes <= 4096, "{} bytes in one step", source.bytes);
        total += source.bytes;
        if result != SearchStep::Pending {
            assert_eq!(result, SearchStep::Found { start: 4002, end: 4008 });
            assert!(total < 20_000, "{total} bytes for the full input");
            return;
        }
    }
    panic!("search did not finish");
}

#[test]
fn malformed_outer_links_cannot_hide_a_valid_inner_link() {
    // Include a closer just past the first 1025-byte destination window.
    for n in [0, 960, 1008, 1018] {
        let text = format!("[x]([x]([x]([ok](url{})", "z".repeat(n));
        for backward in [false, true] {
            let from = if backward { text.len() as u32 } else { 0 };
            assert_eq!(find(&text, "ok", from, backward, true, false), Some((13, 15)));
            assert_eq!(find(&text, "url", from, backward, true, false), None);
        }
    }
}
