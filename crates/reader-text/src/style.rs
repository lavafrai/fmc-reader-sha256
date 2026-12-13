//! Inline ranges are expressed in byte offsets of the visible UTF-8 string.
use core::ops::{BitOr, BitOrAssign};

use crate::{Error, Q16};

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Style(pub u16);

impl Style {
    pub const BOLD: Self = Self(1);
    pub const ITALIC: Self = Self(2);
    pub const STRIKE: Self = Self(4);
    pub const UNDERLINE: Self = Self(8);
    pub const SUP: Self = Self(16);
    pub const SUB: Self = Self(32);
    pub const CODE: Self = Self(64);
    pub const MARK: Self = Self(128);
    pub const LINK: Self = Self(256);

    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    pub(crate) fn glyph_px(self, px: u16) -> u16 {
        if self.intersects(Self::SUP | Self::SUB) {
            em(px, 22) as u16
        } else if self.contains(Self::CODE) {
            em(px, 28) as u16
        } else {
            px
        }
    }

    /// Horizontal displacement in 1/32 px at the sample centre. All glyphs
    /// shear about their shared baseline by 3/16 (~10.6 degrees).
    pub(crate) fn shear(self, y: i32) -> i32 {
        if self.contains(Self::ITALIC) {
            -3 * (2 * y + 1)
        } else {
            0
        }
    }

    pub(crate) const fn intersects(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }
}

impl BitOr for Style {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Style {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

const SPAN: usize = 8;
const TARGET: usize = 6;
const MAX_SPANS: u8 = 8;
const CAPACITY: usize = SPAN * MAX_SPANS as usize + TARGET * 4;

/// Scratch space for a single measured line. Up to eight styled ranges within
/// the first 255 UTF-8 bytes, subject to the 88-byte budget. Plain text uses
/// no range storage.
/// Each range stores the starting/ending bytes, style bits and pixel interval.
/// A link adds the caller's opaque (offset, length) pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Runs {
    data: [u8; CAPACITY],
    used: u8,
    last: u8,
    count: u8,
}

impl Default for Runs {
    fn default() -> Self {
        Self {
            data: [0; CAPACITY],
            used: 0,
            last: 0,
            count: 0,
        }
    }
}

impl Runs {
    /// Append the measured character or run. Pass the advances immediately
    /// before and after placement. Equal adjacent styles coalesce.
    pub fn push(
        &mut self,
        start: usize,
        end: usize,
        style: Style,
        before: Q16,
        after: Q16,
    ) -> Result<(), Error> {
        self.append(start, end, style, before, after, (0, 0))
    }

    /// Keep the original target when a link is split across multiple lines.
    pub fn push_link(
        &mut self,
        start: usize,
        end: usize,
        style: Style,
        before: Q16,
        after: Q16,
        target: (u32, u16),
    ) -> Result<(), Error> {
        self.append(start, end, style | Style::LINK, before, after, target)
    }

    fn append(
        &mut self,
        start: usize,
        end: usize,
        style: Style,
        before: Q16,
        after: Q16,
        target: (u32, u16),
    ) -> Result<(), Error> {
        if style == Style::default() {
            return Ok(());
        }
        let start = u8::try_from(start).map_err(|_| Error::NoSpace)?;
        let end = u8::try_from(end).map_err(|_| Error::NoSpace)?;
        if start >= end {
            return Err(Error::Bounds);
        }
        let right = u16::try_from(after.round()).map_err(|_| Error::Bounds)?;
        if self.used > 0 {
            let at = self.last as usize;
            let previous = Run(&self.data[at..self.used as usize]);
            if start < previous.end() {
                return Err(Error::Bounds);
            }
            if start == previous.end() && style == previous.style() && previous.target() == target {
                self.data[at + 1] = end;
                self.data[at + 6..at + 8].copy_from_slice(&right.to_le_bytes());
                return Ok(());
            }
        }
        let left = u16::try_from(before.round()).map_err(|_| Error::Bounds)?;
        let size = if style.contains(Style::LINK) {
            SPAN + TARGET
        } else {
            SPAN
        };
        let at = self.used as usize;
        if self.count == MAX_SPANS || at + size > CAPACITY {
            return Err(Error::NoSpace);
        }
        let entry = &mut self.data[at..at + size];
        entry[0] = start;
        entry[1] = end;
        entry[2..4].copy_from_slice(&style.0.to_le_bytes());
        entry[4..6].copy_from_slice(&left.to_le_bytes());
        entry[6..8].copy_from_slice(&right.to_le_bytes());
        if style.contains(Style::LINK) {
            entry[8..12].copy_from_slice(&target.0.to_le_bytes());
            entry[12..14].copy_from_slice(&target.1.to_le_bytes());
        }
        self.count += 1;
        self.last = self.used;
        self.used += size as u8;
        Ok(())
    }

    /// Extra bytes to add to CachedLine::required_bytes for this line's styles.
    pub fn bytes_used(&self) -> usize {
        usize::from(self.used)
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.data[..self.bytes_used()]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Run<'a>(&'a [u8]);

impl Run<'_> {
    pub fn start(self) -> u8 {
        self.0[0]
    }

    pub fn end(self) -> u8 {
        self.0[1]
    }

    pub fn style(self) -> Style {
        Style(u16::from_le_bytes([self.0[2], self.0[3]]))
    }

    pub fn left(self) -> i32 {
        i32::from(u16::from_le_bytes([self.0[4], self.0[5]]))
    }

    pub fn right(self) -> i32 {
        i32::from(u16::from_le_bytes([self.0[6], self.0[7]]))
    }

    pub fn target(self) -> (u32, u16) {
        if self.0.len() == SPAN {
            return (0, 0);
        }
        let d = self.0;
        (
            u32::from_le_bytes([d[8], d[9], d[10], d[11]]),
            u16::from_le_bytes([d[12], d[13]]),
        )
    }
}

/// Only iterates private bytes produced by Runs::append.
pub(crate) fn runs(mut data: &[u8]) -> impl Iterator<Item = Run<'_>> {
    core::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let size = if Run(data).style().contains(Style::LINK) {
            SPAN + TARGET
        } else {
            SPAN
        };
        let (entry, tail) = data.split_at(size);
        data = tail;
        Some(Run(entry))
    })
}

/// Convert a length expressed in 32nds of the em to whole pixels.
pub(crate) fn em(px: u16, units: i32) -> i32 {
    (i32::from(px) * units + 16) / 32
}
