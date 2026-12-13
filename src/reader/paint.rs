//! Opaque RGB565 primitives. Arc and capsule profiles are built at compile time.
use super::{Surface, controls::*};

const fn rgb(hex: u32) -> u16 {
    (((hex >> 8) & 0xf800) | ((hex >> 5) & 0x07e0) | ((hex >> 3) & 0x001f)) as u16
}

pub const TILE: u16 = rgb(0x191c21);
pub const RAISED: u16 = rgb(0x292d31);
pub const PAPER: u16 = rgb(0xf7f7ef);
pub const SUB: u16 = rgb(0xb5bac5);
pub const LIME: u16 = rgb(0xd6fb73);
pub const INK: u16 = rgb(0x192008);
pub const LILAC: u16 = rgb(0xc5beff);
pub const BERRY: u16 = rgb(0x291c42);
pub const MOSS: u16 = rgb(0x313921);
pub const CORAL: u16 = rgb(0xffaa94);

pub fn faded(color: u16, light: i32) -> u16 {
    let v = u32::from(color);
    let factor = light.clamp(0, 256) as u32;
    // Fractional red must not spill into the low blue bits.
    let channel = |mask: u32| (((v & mask) * factor) >> 8) & mask;
    (channel(0xf800) | channel(0x07e0) | channel(0x001f)) as u16
}

const fn profile<const N: usize>() -> [u8; N] {
    let mut inset = [0; N];
    let d = 2 * N;
    let mut i = 0;
    while i < N {
        let dy = d - 2 * i - 1;
        inset[i] = ((d - (d * d - dy * dy).isqrt()) / 2) as u8;
        i += 1;
    }
    inset
}

pub fn pill(surface: &mut Surface, rect: Rect, color: u16) {
    let Rect { x, y, w, h, r } = rect;
    let insets: &[u8] = match r {
        53 => const { &profile::<53>() },
        46 => const { &profile::<46>() },
        43 => const { &profile::<43>() },
        38 => const { &profile::<38>() },
        20 => const { &profile::<20>() },
        14 => const { &profile::<14>() },
        12 => const { &profile::<12>() },
        4 => const { &profile::<4>() },
        _ => &[],
    };
    let mid = insets.len() as i32;
    surface.fill_rect(x, y + mid, w as u16, (h - 2 * mid) as u16, color);
    for (dy, &inset) in insets.iter().enumerate() {
        let inset = i32::from(inset);
        let width = (w - 2 * inset) as u16;
        surface.fill_rect(x + inset, y + dy as i32, width, 1, color);
        surface.fill_rect(x + inset, y + h - 1 - dy as i32, width, 1, color);
    }
}

pub const RAIL: i32 = 158;
const TRACK: [u8; 80] = {
    let mut a = [0; 80];
    let mut i = 0;
    while i < 80 {
        a[i] = (223usize * 223 - i * i).isqrt() as u8;
        i += 1;
    }
    a
};

pub fn arc(s: &mut Surface, start: i32, length: i32) {
    let begin = start - RAIL / 2;
    let end = begin + length;
    for y in -RAIL / 2..=RAIL / 2 {
        let x = CENTER + i32::from(TRACK[y.unsigned_abs() as usize]);
        s.fill_rect(
            x - 3,
            CENTER + y,
            6,
            1,
            if (begin..=end).contains(&y) {
                LIME
            } else {
                RAISED
            },
        );
    }
    for y in [begin, end] {
        let x = CENTER + i32::from(TRACK[y.unsigned_abs() as usize]);
        s.fill_rect(x - 2, CENTER + y - 2, 4, 5, LIME);
        s.fill_rect(x - 1, CENTER + y - 3, 2, 7, LIME);
    }
}

pub fn meter(s: &mut Surface, y: i32, limit: i32) {
    if limit > 0 {
        let len = (RAIL * 466 / (466 + limit)).max(18);
        arc(s, y.clamp(0, limit) * (RAIL - len) / limit, len);
    }
}

pub fn menu_tab(s: &mut Surface) {
    pill(s, Rect::new(5, 173, 40, 120, 20), MOSS);
    for y in [223, 231, 239] {
        s.fill_rect(14, y, 22, 4, LIME);
    }
}

pub fn back(s: &mut Surface) {
    pill(s, Rect::new(345, 190, 86, 86, 43), BERRY);
    icon(s, Icon::Back, 388, 233, LILAC);
}

#[derive(Clone, Copy)]
pub enum Icon {
    Document,
    Heart,
    Bluetooth,
    Back,
    Layers,
    Check,
    Bookmark,
    List,
    Start,
    Info,
    Close,
    Search,
    Space,
    Up,
    Down,
}

// Coordinates around the glyph centre. Horizontal/vertical strokes are single fills.
pub fn icon(s: &mut Surface, icon: Icon, x: i32, y: i32, color: u16) {
    let segments: &[(i8, i8, i8, i8)] = match icon {
        // The system font has no heart. Use the same strokes as the other icons.
        Icon::Heart => &[
            (-5, -5, -3, -5),
            (3, -5, 5, -5),
            (-6, -4, -2, -4),
            (2, -4, 6, -4),
            (-7, -3, 7, -3),
            (-7, -2, 7, -2),
            (-6, -1, 0, 5),
            (0, 5, 6, -1),
            (-4, 0, 4, 0),
            (-2, 2, 2, 2),
        ],
        Icon::Document => &[
            (-14, -19, 4, -19),
            (4, -19, 14, -9),
            (14, -9, 14, 19),
            (14, 19, -14, 19),
            (-14, 19, -14, -19),
            (4, -19, 4, -9),
            (4, -9, 14, -9),
            (-7, -8, -3, -8),
            (-7, 1, 7, 1),
            (-7, 9, 7, 9),
        ],
        Icon::Bluetooth => &[
            (-10, -10, 10, 10),
            (10, 10, 0, 20),
            (0, 20, 0, -20),
            (0, -20, 10, -10),
            (10, -10, -10, 10),
        ],
        Icon::Back => &[(11, 0, -11, 0), (-11, 0, 0, -11), (-11, 0, 0, 11)],
        Icon::Layers => &[
            (-11, -5, 0, -11),
            (0, -11, 11, -5),
            (11, -5, 0, 1),
            (0, 1, -11, -5),
            (-11, 0, 0, 6),
            (0, 6, 11, 0),
            (-11, 5, 0, 11),
            (0, 11, 11, 5),
        ],
        Icon::Check => &[(-9, 0, -3, 6), (-3, 6, 10, -7)],
        Icon::Bookmark => &[
            (-8, 10, -8, -10),
            (-8, -10, 8, -10),
            (8, -10, 8, 10),
            (8, 10, 0, 4),
            (0, 4, -8, 10),
        ],
        Icon::List => &[
            (-10, -7, -10, -7),
            (-10, 0, -10, 0),
            (-10, 7, -10, 7),
            (-4, -7, 10, -7),
            (-4, 0, 10, 0),
            (-4, 7, 10, 7),
        ],
        Icon::Start => &[
            (-12, -9, -12, -2),
            (-12, -2, -5, -2),
            (-12, -2, -5, -9),
            (-5, -9, 4, -9),
            (4, -9, 10, -4),
            (10, -4, 10, 4),
            (10, 4, 4, 10),
            (4, 10, -5, 10),
            (-5, 10, -9, 6),
        ],
        Icon::Info => &[(0, 0, 0, 5), (0, -5, 0, -5)],
        Icon::Close => &[(-7, -7, 7, 7), (-7, 7, 7, -7)],
        Icon::Search => &[(7, 7, 17, 17)],
        Icon::Space => &[(-14, -4, -14, 4), (-14, 4, 14, 4), (14, 4, 14, -4)],
        Icon::Up => &[(0, 14, 0, -14), (0, -14, -13, -1), (0, -14, 13, -1)],
        Icon::Down => &[(0, -14, 0, 14), (0, 14, -13, 1), (0, 14, 13, 1)],
    };
    if matches!(icon, Icon::Info | Icon::Search) {
        for i in -11i32..=11 {
            let outer = ((144 - i * i) as u32).isqrt() as i32;
            let inner = ((100 - i * i).max(0) as u32).isqrt() as i32;
            s.fill_rect(x - outer, y + i, (outer - inner + 1) as u16, 1, color);
            s.fill_rect(x + inner, y + i, (outer - inner + 1) as u16, 1, color);
        }
    }
    for &(ax, ay, bx, by) in segments {
        let mut a = x + i32::from(ax);
        let mut b = y + i32::from(ay);
        let dx = i32::from(bx - ax);
        let dy = i32::from(by - ay);
        if dx == 0 || dy == 0 {
            s.fill_rect(
                a + dx.min(0) - 1,
                b + dy.min(0) - 1,
                dx.unsigned_abs() as u16 + 3,
                dy.unsigned_abs() as u16 + 3,
                color,
            );
            continue;
        }
        let mut error = dx.abs() - dy.abs();
        loop {
            s.fill_rect(a - 1, b - 1, 3, 3, color);
            if a == x + i32::from(bx) && b == y + i32::from(by) {
                break;
            }
            let diff = error * 2;
            if diff > -dy.abs() {
                error -= dy.abs();
                a += dx.signum();
            }
            if diff < dx.abs() {
                error += dx.abs();
                b += dy.signum();
            }
        }
    }
}
