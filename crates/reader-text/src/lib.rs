#![no_std]

//! Fixed-point layout and cached alpha masks for RGB565 text.
//! Enable `missing-glyph-box` to substitute a crossed square during layout.

mod cache;
mod decode;
mod draw;
mod font;
mod layout;
mod line;
mod metrics;
#[cfg(feature = "missing-glyph-box")]
mod placeholder;
pub mod scale;
mod source;
mod style;

pub use cache::{CacheStats, GlyphCache};
pub use draw::{Surface, TextPalette};
pub use font::Font;
pub use layout::{Checkpoint, Cursor, Engine};
pub use line::{CachedLine, LinePreparation};
pub use metrics::{LineMetrics, Q16};
pub use source::{PageStats, Paged, ReadAt};
pub use style::{Runs, Style};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Io,
    InvalidFont,
    Unsupported,
    MissingGlyph,
    NoSpace,
    InvalidSize,
    InvalidCheckpoint,
    InconsistentMetrics,
    Bounds,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontMetrics {
    pub px: u16,
    pub ascent: i16,
    pub descent: i16,
    pub typo_ascent: i16,
    pub typo_descent: i16,
    pub line_gap: i16,
}

/// Native coordinates, positive Y up. Advance is in Q16.16 pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Glyph {
    pub id: u32,
    pub advance: i32,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub offset: u32,
    pub end: u32,
    pub bit_offset: u8,
}
