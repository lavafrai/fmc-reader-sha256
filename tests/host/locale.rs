use crate::engine::run;
use fmc_reader::locale::*;

#[test]
#[ignore = "requires SANS32_FONT"]
fn translations_fit_next_to_icons_and_inside_buttons() {
    run(|engine| {
        let mut check = |text: &str, px, limit| {
            let width = engine.measure(text, px).unwrap().width;
            assert!(width <= limit, "{text:?} needs {width} px, available {limit} px");
        };

        // The text is centered 112 px to the right of a 28 px icon.
        // Allow at least 11 px of clear space between icon and label.
        for label in [
            LIBRARY,
            ADD,
            BOOKMARKED,
            BOOKMARK_LIMIT,
            NO_TEXT,
            BOOKMARKS,
            GO_TO_START,
            DOCUMENT_INFO,
            DELETE,
        ] {
            check(label, 24, 174);
        }
        for label in [BOOKMARK, DOCUMENT] {
            check(label, 21, 174);
        }

        // Two buttons share the same row. Keep 12 px on each side.
        for (label, width) in [
            (CANCEL, 150),
            (DISCARD, 150),
            (ALLOW, 180),
            (RETRY, 180),
            (BACK, 135),
            (REMOVE, 153),
        ] {
            check(label, 24, width - 24);
        }
        for label in [
            CONFIRM_DELETE,
            CONFIRM_START,
            CONFIRM_REMOVE,
            CONFIRM_DISCONNECT,
        ] {
            check(label, 26, 286);
        }
        for note in [CANNOT_UNDO, KEEP_BOOKMARKS] {
            check(&format!("{note}FFFFFFFF"), 20, 380);
        }
    });
}
