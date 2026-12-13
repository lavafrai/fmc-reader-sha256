use watch_keyboard::{Action, Cap, Key, Keyboard, Layout, PREVIEW_RADIUS, Palette, Row};

const RU: &[Layout] = &[Layout::RUSSIAN, Layout::ENGLISH, Layout::NUMERIC];
const EN: &[Layout] = &[Layout::ENGLISH, Layout::NUMERIC];

fn cap(board: &Keyboard<'_>, key: Key) -> Cap {
    board.keys().find(|c| c.key == key).unwrap()
}

fn tap(board: &mut Keyboard<'_>, key: Key) -> Action {
    let c = cap(board, key);
    board.tap(c.x, c.y)
}

#[test]
fn supplied_layouts_cycle_in_order_and_keep_the_query() {
    let mut buffer = [0; 64];
    let mut board = Keyboard::new(&mut buffer, RU).unwrap();
    assert_eq!(board.layout(), Layout::RUSSIAN);
    assert_eq!(board.next_layout().label(), "ABC");
    let mut letters: Vec<_> = board
        .keys()
        .filter_map(|c| match c.key {
            Key::Character(ch) => Some(ch),
            _ => None,
        })
        .collect();
    letters.sort_unstable();
    assert_eq!(
        letters.into_iter().collect::<String>(),
        "ЁАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ"
    );
    for ch in "ЁЛКА".chars() {
        assert_eq!(tap(&mut board, Key::Character(ch)), Action::Changed);
    }
    tap(&mut board, Key::Space);
    tap(&mut board, Key::Switch);
    assert_eq!(board.layout(), Layout::ENGLISH);
    tap(&mut board, Key::Character('A'));
    tap(&mut board, Key::Switch);
    assert_eq!(board.layout(), Layout::NUMERIC);
    tap(&mut board, Key::Character('3'));
    assert_eq!(board.text(), "ёлка a3");
    assert_eq!(tap(&mut board, Key::Submit), Action::Submit);
    assert_eq!(board.next_layout(), Layout::RUSSIAN);
    board.reset();
    assert_eq!(board.layout(), Layout::RUSSIAN);
    assert!(board.text().is_empty());

    let mut board = Keyboard::new(&mut buffer, EN).unwrap();
    assert_eq!(board.next_layout(), Layout::NUMERIC);
    tap(&mut board, Key::Switch);
    assert_eq!(board.next_layout(), Layout::ENGLISH);
    tap(&mut board, Key::Switch);
    assert_eq!(board.layout(), Layout::ENGLISH);
}

#[test]
fn single_layout_needs_no_switch_and_empty_actions_are_safe() {
    assert!(Keyboard::new(&mut [], &[]).is_none());
    let mut board = Keyboard::new(&mut [], &[Layout::ENGLISH]).unwrap();
    assert!(board.keys().all(|c| c.key != Key::Switch));
    for key in [Key::Submit, Key::Delete, Key::Space] {
        assert_eq!(tap(&mut board, key), Action::None);
    }
    assert_eq!(tap(&mut board, Key::Character('A')), Action::Full);
    assert!(board.text().is_empty());
}

#[test]
fn byte_capacity_and_character_limit_are_independent() {
    const CUSTOM: Layout = Layout::new("Custom", &[Row::new("🙂Ж!", 165, 64, 70)]);
    let mut buffer = [0; 5];
    let mut board = Keyboard::new(&mut buffer, &[CUSTOM]).unwrap();
    assert_eq!(tap(&mut board, Key::Character('🙂')), Action::Changed);
    assert_eq!(tap(&mut board, Key::Character('Ж')), Action::Full);
    assert_eq!(board.text(), "🙂");
    assert!(!board.is_full());
    tap(&mut board, Key::Character('!'));
    assert!(board.is_full());
    tap(&mut board, Key::Delete);
    assert_eq!(board.text(), "🙂");
    tap(&mut board, Key::Delete);
    assert!(board.text().is_empty());

    board.set_max_chars(2);
    tap(&mut board, Key::Character('Ж'));
    tap(&mut board, Key::Character('!'));
    assert!(board.is_full());
    assert_eq!(tap(&mut board, Key::Space), Action::Full);
    assert_eq!(board.text(), "ж!");
    tap(&mut board, Key::Delete);
    assert!(!board.is_full());
    assert_eq!(tap(&mut board, Key::Character('Ж')), Action::Changed);
    assert_eq!(board.text(), "жж");
}

#[test]
fn holding_and_correcting_does_not_commit_until_release() {
    let mut buffer = [0; 64];
    let mut board = Keyboard::new(&mut buffer, EN).unwrap();
    let q = cap(&board, Key::Character('Q'));
    let w = cap(&board, Key::Character('W'));
    assert!(board.press(q.x, q.y));
    assert_eq!(board.preview().unwrap().0, 'Q');
    assert!(!board.drag(q.x + 1, q.y));
    assert!(board.drag(0, 0));
    assert_eq!(board.preview(), None);
    assert!(board.drag(w.x, w.y));
    assert_eq!(board.preview().unwrap().0, 'W');
    assert_eq!(board.text(), "");
    assert_eq!(board.release(w.x, w.y), Action::Changed);
    assert_eq!(board.text(), "w");
    assert_eq!(board.preview(), None);
    assert!(board.keys().all(|c| !c.pressed));
    assert!(!board.drag(q.x, q.y));
    assert_eq!(board.release(q.x, q.y), Action::None);

    board.set_haptics(false);
    assert!(!board.press(q.x, q.y));
    assert!(cap(&board, q.key).pressed);
    board.cancel();
    assert_eq!(board.preview(), None);
    assert_eq!(board.release(q.x, q.y), Action::None);
    assert!(!board.press(10, 10));
    assert_eq!(board.release(q.x, q.y), Action::None);
    assert_eq!(board.text(), "w");
}

#[test]
fn key_faces_and_previews_fit_the_circle_and_gaps_are_tappable() {
    let mut bytes = [0; 64];
    let mut board = Keyboard::new(&mut bytes, RU).unwrap();
    let style = board.geometry;
    assert_eq!((style.radius, style.gap, style.font_px), (12, 3, 26));
    for _ in RU {
        let mut previous: Option<Cap> = None;
        for c in board.keys() {
            assert_eq!(board.hit(c.x, c.y), Some(c));
            let dx = i32::from((233 - c.x).abs() + (c.w + 1) / 2 - style.radius);
            let dy = i32::from((233 - c.y).abs() + (c.h + 1) / 2 - style.radius);
            assert!(dx * dx + dy * dy <= i32::from(233 - style.radius).pow(2), "{c:?}");
            if let Some(p) = previous
                && p.y == c.y
            {
                let gap_start = p.x - p.w / 2 + p.w;
                let gap_end = c.x - c.w / 2;
                assert_eq!(gap_end - gap_start, 3);
                for x in gap_start..gap_end {
                    let hit = board.hit(x, c.y).unwrap();
                    assert!(hit.key == p.key || hit.key == c.key);
                }
            }
            previous = Some(c);
            board.press(c.x, c.y);
            if let Key::Character(ch) = c.key {
                let (preview, x, y) = board.preview().unwrap();
                assert_eq!(preview, ch);
                assert!(y < c.y);
                let distance = i32::from(x - 233).pow(2) + i32::from(y - 233).pow(2);
                assert!(distance <= i32::from(233 - PREVIEW_RADIUS - 6).pow(2));
            } else {
                assert_eq!(board.preview(), None);
            }
            board.cancel();
        }
        tap(&mut board, Key::Switch);
    }
    for (x, y) in [(0, 165), (i16::MIN, 233), (233, i16::MAX)] {
        assert_eq!(board.hit(x, y), None);
    }
}

#[test]
fn host_can_set_spacing_and_colors() {
    let mut buffer = [0; 64];
    let mut board = Keyboard::new(&mut buffer, EN).unwrap();
    let palette = Palette {
        letter: 0,
        control: 1,
        switch: 2,
        submit: 3,
        pressed: 4,
    };
    let first = board.keys().next().unwrap();
    board.geometry.gap = 5;
    let q = cap(&board, first.key);
    assert_eq!(first.w - q.w, 2);
    assert_eq!(*palette.color(&q), 0);
    assert_eq!(*palette.color(&cap(&board, Key::Delete)), 1);
    assert_eq!(*palette.color(&cap(&board, Key::Switch)), 2);
    assert_eq!(*palette.color(&cap(&board, Key::Submit)), 3);
    board.press(q.x, q.y);
    assert_eq!(*palette.color(&cap(&board, q.key)), 4);
}
