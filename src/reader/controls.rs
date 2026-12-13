//! All drawing and hit testing uses the same 466 px geometry.
use reader_text::Q16;

pub const CENTER: i32 = 233;
pub const PITCH: i32 = 116;
pub const INFO_STEP: i32 = 34;
pub const INFO_TOP: i32 = 108;
pub const SIZES: [u16; 4] = [20, 24, 28, 32];
pub const FORMATS: [&str; 2] = [crate::locale::PLAIN_TEXT, crate::locale::MARKDOWN];
pub const TEXT_OPTIONS: usize = SIZES.len() + FORMATS.len();
pub const LINK_ROWS: usize = 5;

#[derive(Clone, Copy)]
pub enum MenuItem {
    Library,
    AddBookmark,
    Bookmarks,
    Size,
    Search,
    Start,
    Details,
    Delete,
}

// Rendering, hit testing and the scroll limit all follow the same order.
pub const MENU_ITEMS: &[MenuItem] = &[
    MenuItem::Library,
    MenuItem::AddBookmark,
    MenuItem::Bookmarks,
    MenuItem::Size,
    MenuItem::Search,
    MenuItem::Start,
    MenuItem::Details,
    MenuItem::Delete,
];

pub const MENU: Rect = Rect::new(4, 173, 48, 120, 24);
pub const BACK: Rect = Rect::button(335, 180, 106);
pub const LEFT: Rect = Rect::button(62, 265, 150);
pub const RIGHT: Rect = Rect::button(224, 265, 180);
pub const CONFIRM: Rect = Rect::button(88, 170, 290);
pub const CANCEL: Rect = Rect::button(102, 288, 262);
pub const LINK_CLOSE: Rect = Rect::button(102, 296, 262);
pub const QUERY: Rect = Rect::new(135, 38, 196, 76, 38);
pub const PREVIOUS: Rect = Rect::new(70, 318, 86, 86, 43);
pub const NEXT: Rect = Rect::new(310, 318, 86, 86, 43);
pub const SEARCH_ACTION: Rect = Rect::new(165, 318, 136, 86, 43);
pub const RETURN: Rect = Rect::new(414, 173, 48, 120, 20);
pub const DISCONNECT: Rect = Rect::button(91, 284, 284);
pub const NO_MARKS: Rect = Rect::button(100, 275, 266);
pub const GOTO: Rect = Rect::button(60, 170, 346);
pub const MARK_BACK: Rect = Rect::button(83, 287, 135);
pub const REMOVE: Rect = Rect::button(230, 287, 153);
pub const ERROR_BACK: Rect = Rect::button(77, 241, 312);

impl super::Screen {
    /// DOWN selects the target. An irreversible action also requires a
    /// reliable UP inside the same button, including for very fast taps.
    pub fn accepts_release(
        self,
        disconnecting: bool,
        down: (i16, i16),
        up: (i16, i16),
        held_ms: u32,
    ) -> bool {
        if !(0..466).contains(&down.0) || !(0..466).contains(&down.1) {
            return false;
        }
        let valid = (0..466).contains(&up.0) && (0..466).contains(&up.1) && up != (0, 0);
        if (disconnecting
            || matches!(self, Self::ConfirmDelete | Self::ConfirmRemove | Self::ConfirmStart))
            && CONFIRM.hit(down.0.into(), down.1.into())
            && !(valid && CONFIRM.hit(up.0.into(), up.1.into()))
        {
            return false;
        }
        // On ordinary taps the firmware may report a stale release point.
        let dx = i32::from(up.0) - i32::from(down.0);
        let dy = i32::from(up.1) - i32::from(down.1);
        held_ms < 250 || !valid || dx * dx + dy * dy <= 32 * 32
    }
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub r: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32, r: i32) -> Self {
        Self { x, y, w, h, r }
    }

    const fn button(x: i32, y: i32, w: i32) -> Self {
        Self::new(x, y, w, 106, 53)
    }

    pub fn cx(self) -> i32 {
        self.x + self.w / 2
    }
    pub fn cy(self) -> i32 {
        self.y + self.h / 2
    }

    pub fn hit(self, x: i32, y: i32) -> bool {
        let dx = ((x - self.cx()).abs() + self.r - self.w / 2).max(0);
        let dy = ((y - self.cy()).abs() + self.r - self.h / 2).max(0);
        dx * dx + dy * dy <= self.r * self.r
    }

    pub fn fits(self) -> bool {
        let dx = (self.cx() - CENTER).abs() + self.w / 2 - self.r;
        let dy = (self.cy() - CENTER).abs() + self.h / 2 - self.r;
        dx * dx + dy * dy <= (CENTER - self.r).pow(2)
    }
}

pub fn row(library: bool, count: usize, i: usize, offset: i32) -> Rect {
    // Two documents and the credits fill the same three rows as a full page.
    let rows = if library && count == 2 { 3 } else { count };
    let origin = 80 + (3 - rows as i32).max(0) * PITCH / 2;
    Rect::new(
        65,
        origin + i as i32 * PITCH - offset,
        if library { 336 } else { 256 },
        106,
        46,
    )
}

pub fn list_max(count: usize) -> i32 {
    count.saturating_sub(3) as i32 * PITCH
}

// One extra detent reveals the credits without adding a tappable document.
pub fn library_max(count: usize) -> i32 {
    count.saturating_sub(2) as i32 * PITCH
}

// Each crown detent changes the destination, including when several arrive
// between frames. The view settles exactly on the row, without drift.
#[derive(Default)]
pub struct ListScroll {
    position: Q16,
    destination: i32,
}

impl ListScroll {
    pub fn reset(&mut self, y: i32) {
        self.position = Q16(y << 16);
        self.destination = y;
    }

    pub fn y(&self) -> i32 {
        self.position.round()
    }
    pub fn target(&self) -> i32 {
        self.destination
    }
    pub fn moving(&self) -> bool {
        self.position.0 != self.destination << 16
    }

    pub fn turn(&mut self, delta: i16, step: i32, limit: i32) {
        self.destination = (self.destination + i32::from(delta) * step).clamp(0, limit);
    }

    pub fn tick(&mut self, elapsed: u32) -> bool {
        let before = self.y();
        let delta = (self.destination << 16) - self.position.0;
        let dt = elapsed.min(64) as i32;
        // Approximate 1-exp(-dt/65) without floats. Limit motion to 1160 px/s.
        let distance = (delta.abs() / (130 + dt) * (2 * dt)).min(76_021 * dt);
        if delta.abs() < 1 << 15 {
            self.reset(self.destination);
        } else {
            self.position.0 += delta.signum() * distance;
        }
        before != self.y()
    }
}
