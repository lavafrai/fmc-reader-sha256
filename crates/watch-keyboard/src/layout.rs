use crate::{FONT_PX, GAP, Key, RADIUS};

/// One centred row of scalar values. Dimensions include the space between keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    letters: &'static str,
    count: i16,
    y: i16,
    pitch: i16,
    height: i16,
}

impl Row {
    /// Validated once for static layouts. Rows occupy the space above the toolbar.
    pub const fn new(letters: &'static str, y: i16, pitch: i16, height: i16) -> Self {
        assert!(pitch >= 10 && height >= 10 && pitch <= 466 && height <= 350);
        assert!(y >= height / 2 && y <= 350 - (height + 1) / 2);
        let bytes = letters.as_bytes();
        let mut count = 0;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] & 0xc0 != 0x80 {
                count += 1;
            }
            i += 1;
        }
        assert!(count > 0 && count <= 466 / pitch as usize);
        Self {
            letters,
            count: count as i16,
            y,
            pitch,
            height,
        }
    }
}

/// Kept as data so a build links only the layouts in the caller's list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    label: &'static str,
    rows: &'static [Row],
}

impl Layout {
    pub const ENGLISH: Self = Self::new(
        "ABC",
        &[
            Row::new("QWERTYUIOP", 165, 41, 72),
            Row::new("ASDFGHJKL", 237, 46, 72),
            Row::new("ZXCVBNM", 309, 54, 72),
        ],
    );

    pub const RUSSIAN: Self = Self::new(
        "АБВ",
        &[
            Row::new("ЙЦУКЕНГШЩЗХЪ", 165, 34, 72),
            Row::new("ФЫВАПРОЛДЖЭ", 237, 39, 72),
            Row::new("ЯЧСМИТЬБЮЁ", 309, 39, 72),
        ],
    );

    pub const NUMERIC: Self = Self::new(
        "123",
        &[
            Row::new("12345", 140, 62, 60),
            Row::new("67890", 200, 62, 60),
            Row::new("-+.,?!", 260, 62, 60),
            Row::new(":;#@_/", 320, 62, 60),
        ],
    );

    pub const fn new(label: &'static str, rows: &'static [Row]) -> Self {
        assert!(!label.is_empty() && !rows.is_empty());
        Self { label, rows }
    }

    pub const fn label(self) -> &'static str {
        self.label
    }
}

#[derive(Clone, Copy)]
pub struct Geometry {
    pub radius: i16,
    pub gap: i16,
    pub font_px: u16,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            radius: RADIUS,
            gap: GAP,
            font_px: FONT_PX,
        }
    }
}

/// The host chooses a colour type or a (background, foreground) pair.
pub struct Palette<T> {
    pub letter: T,
    pub control: T,
    pub switch: T,
    pub submit: T,
    pub pressed: T,
}

impl<T> Palette<T> {
    pub fn color(&self, cap: &Cap) -> &T {
        if cap.pressed {
            return &self.pressed;
        }
        match cap.key {
            Key::Character(_) => &self.letter,
            Key::Space | Key::Delete => &self.control,
            Key::Switch => &self.switch,
            Key::Submit => &self.submit,
        }
    }
}

/// Centre and visual dimensions. Touch cells extend into the gaps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cap {
    pub key: Key,
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
    pub pressed: bool,
}

impl Cap {
    pub(crate) fn contains(self, x: i16, y: i16, gap: i16) -> bool {
        let gap = gap.clamp(0, 9);
        let w = self.w + gap;
        let h = self.h + gap;
        (0..w).contains(&(x - self.x + w / 2)) && (0..h).contains(&(y - self.y + h / 2))
    }
}

/// The same iterator drives painting and hit testing.
pub struct Keys {
    rows: &'static [Row],
    chars: core::str::Chars<'static>,
    column: i16,
    footer: i16,
    gap: i16,
    pressed: Option<Key>,
}

impl Keys {
    pub(crate) fn new(layout: Layout, switch: bool, style: Geometry, pressed: Option<Key>) -> Self {
        Self {
            rows: layout.rows,
            chars: layout.rows[0].letters.chars(),
            column: 0,
            footer: if switch { 4 } else { 3 },
            gap: style.gap.clamp(0, 9),
            pressed,
        }
    }

    fn cap(&self, key: Key, count: i16, y: i16, pitch: i16, height: i16) -> Cap {
        Cap {
            key,
            x: 233 - count * pitch / 2 + self.column * pitch + pitch / 2,
            y,
            w: pitch - self.gap,
            h: height - self.gap,
            pressed: self.pressed == Some(key),
        }
    }
}

impl Iterator for Keys {
    type Item = Cap;

    #[inline(never)]
    fn next(&mut self) -> Option<Cap> {
        let cap = if let Some(row) = self.rows.first() {
            let key = Key::Character(self.chars.next()?);
            self.cap(key, row.count, row.y, row.pitch, row.height)
        } else {
            let key = match self.footer - self.column {
                4 => Key::Switch,
                3 => Key::Space,
                2 => Key::Delete,
                1 => Key::Submit,
                _ => return None,
            };
            self.cap(key, self.footer, 385, if self.footer == 4 { 74 } else { 96 }, 70)
        };
        self.column += 1;
        if let Some(row) = self.rows.first()
            && self.column == row.count
        {
            self.rows = &self.rows[1..];
            self.column = 0;
            if let Some(next) = self.rows.first() {
                self.chars = next.letters.chars();
            }
        }
        Some(cap)
    }
}
