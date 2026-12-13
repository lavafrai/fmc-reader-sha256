#![no_std]
#![forbid(unsafe_code)]
//! Touch keyboard for a 466 px round screen. The host owns the text buffer,
//! rendering, and optional haptic motor. All coordinates are in device pixels.
//!
//! ```
//! use watch_keyboard::{Action, Keyboard, Layout};
//! let mut bytes = [0; 96];
//! let mut keys = Keyboard::new(&mut bytes, &[Layout::ENGLISH, Layout::NUMERIC]).unwrap();
//! // The host may play a short haptic tick when press returns true.
//! keys.press(48, 165);
//! assert_eq!(keys.preview().unwrap().0, 'Q');
//! assert_eq!(keys.release(48, 165), Action::Changed);
//! assert_eq!(keys.text(), "q");
//! ```

mod layout;

pub use layout::{Cap, Geometry, Keys, Layout, Palette, Row};

pub const RADIUS: i16 = 12;
pub const GAP: i16 = 3;
pub const FONT_PX: u16 = 26;
pub const PREVIEW_RADIUS: i16 = 38;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Character(char),
    Switch,
    Space,
    Delete,
    Submit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Changed,
    Submit,
    Full,
}

pub struct Keyboard<'a> {
    buffer: &'a mut [u8],
    layouts: &'a [Layout],
    len: usize,
    count: usize,
    max_chars: usize,
    index: usize,
    held: Option<Cap>,
    tracking: bool,
    haptics: bool,
    pub geometry: Geometry,
}

impl<'a> Keyboard<'a> {
    /// The first layout opens initially. A single layout hides the switch key.
    pub fn new(buffer: &'a mut [u8], layouts: &'a [Layout]) -> Option<Self> {
        layouts.first()?;
        Some(Self {
            buffer,
            layouts,
            index: 0,
            len: 0,
            count: 0,
            max_chars: usize::MAX,
            held: None,
            tracking: false,
            haptics: true,
            geometry: Geometry::default(),
        })
    }

    pub fn layout(&self) -> Layout {
        self.layouts[self.index]
    }

    pub fn next_layout(&self) -> Layout {
        self.layouts
            .get(self.index + 1)
            .copied()
            .unwrap_or(self.layouts[0])
    }

    pub fn keys(&self) -> Keys {
        Keys::new(
            self.layout(),
            self.layouts.len() > 1,
            self.geometry,
            self.held.map(|cap| cap.key),
        )
    }

    pub fn text(&self) -> &str {
        // All mutations append a complete scalar or remove the last scalar.
        core::str::from_utf8(&self.buffer[..self.len]).unwrap_or_else(|_| unreachable!())
    }

    pub fn reset(&mut self) {
        self.cancel();
        self.len = 0;
        self.count = 0;
        self.index = 0;
    }

    /// Limit future insertions without truncating the current query.
    pub fn set_max_chars(&mut self, max: usize) {
        self.max_chars = max;
    }

    pub fn is_full(&self) -> bool {
        self.count >= self.max_chars || self.len == self.buffer.len()
    }

    pub fn set_haptics(&mut self, enabled: bool) {
        self.haptics = enabled;
    }

    pub fn hit(&self, x: i16, y: i16) -> Option<Cap> {
        if !(0..466).contains(&x)
            || !(0..466).contains(&y)
            || (i32::from(x) - 233).pow(2) + (i32::from(y) - 233).pow(2) > 233 * 233
        {
            return None;
        }
        self.keys()
            .find(|cap| cap.contains(x, y, self.geometry.gap))
    }

    /// Starts a gesture. The result requests a single optional haptic tick.
    pub fn press(&mut self, x: i16, y: i16) -> bool {
        self.held = self.hit(x, y);
        self.tracking = self.held.is_some();
        self.tracking && self.haptics
    }

    /// A host with move events can update the preview before committing.
    /// Returns true if the preview or key highlight changed.
    pub fn drag(&mut self, x: i16, y: i16) -> bool {
        if !self.tracking {
            return false;
        }
        let next = self.hit(x, y);
        let changed = next.map(|c| c.key) != self.held.map(|c| c.key);
        self.held = next;
        changed
    }

    /// Preview character and centre. Constrain its whole circle to the face.
    pub fn preview(&self) -> Option<(char, i16, i16)> {
        let cap = self.held?;
        let Key::Character(ch) = cap.key else {
            return None;
        };
        let y = (cap.y - 92).max(56);
        let limit = 233 - PREVIEW_RADIUS - 6;
        let chord = (i32::from(limit).pow(2) - (233 - i32::from(y)).pow(2)) as u32;
        let dx = chord.isqrt() as i16;
        Some((ch, cap.x.clamp(233 - dx, 233 + dx), y))
    }

    pub fn cancel(&mut self) {
        self.held = None;
        self.tracking = false;
    }

    /// Commits the final target for devices with reliable release coordinates.
    pub fn release(&mut self, x: i16, y: i16) -> Action {
        if self.tracking {
            self.tap(x, y)
        } else {
            Action::None
        }
    }

    /// Also supports hosts that supply only confirmed taps.
    pub fn tap(&mut self, x: i16, y: i16) -> Action {
        self.cancel();
        let Some(cap) = self.hit(x, y) else {
            return Action::None;
        };
        match cap.key {
            Key::Switch => {
                self.index += 1;
                if self.index == self.layouts.len() {
                    self.index = 0;
                }
            }
            Key::Submit if !self.text().trim().is_empty() => return Action::Submit,
            Key::Delete if self.len > 0 => {
                self.len = self.text().floor_char_boundary(self.len - 1);
                self.count -= 1;
            }
            Key::Character(ch) => return self.append(input(ch)),
            Key::Space if self.len > 0 => return self.append(' '),
            _ => return Action::None,
        }
        Action::Changed
    }

    fn append(&mut self, ch: char) -> Action {
        if self.count >= self.max_chars || self.buffer.len() - self.len < ch.len_utf8() {
            return Action::Full;
        }
        self.len += ch.encode_utf8(&mut self.buffer[self.len..]).len();
        self.count += 1;
        Action::Changed
    }
}

// Avoid linking Unicode case tables for the two built-in alphabets.
fn input(ch: char) -> char {
    match ch {
        'А'..='Я' => char::from_u32(ch as u32 + 32).unwrap(),
        'Ё' => 'ё',
        _ => ch.to_ascii_lowercase(),
    }
}
