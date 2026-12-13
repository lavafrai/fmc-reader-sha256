use crate::{Error, Glyph, scale};

/// Signed Q16.16 pixels. Round only when selecting a destination pixel.
#[repr(transparent)]
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Q16(pub i32);

impl Q16 {
    pub const fn pixels(px: i16) -> Self {
        Self((px as i32) << 16)
    }

    pub const fn round(self) -> i32 {
        (self.0 >> 16) + ((self.0 >> 15) & 1)
    }

    pub fn scaled(self, px: u16, native: u16) -> Result<Self, Error> {
        if !scale::valid_size(px, native) {
            return Err(Error::InvalidSize);
        }

        let numerator = i64::from(self.0) * i64::from(px);
        let denominator = i64::from(native);
        let half = denominator / 2;
        let bias = if numerator < 0 { -half } else { half };

        let scaled = (numerator + bias) / denominator;
        i32::try_from(scaled).map(Self).map_err(|_| Error::Bounds)
    }

    pub fn checked_add(self, other: Self) -> Result<Self, Error> {
        self.0.checked_add(other.0).map(Self).ok_or(Error::Bounds)
    }

    pub fn checked_sub(self, other: Self) -> Result<Self, Error> {
        self.0.checked_sub(other.0).map(Self).ok_or(Error::Bounds)
    }
}

/// Scaled metrics stored alongside the packed mask in the glyph cache.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(crate) struct Raster {
    pub id: u32,
    pub advance: Q16,
    pub left: Q16,
    pub top: Q16,
    pub width: u16,
    pub height: u16,
}

impl Raster {
    pub(crate) fn scaled(glyph: Glyph, px: u16, native: u16) -> Result<Self, Error> {
        // LVGL stores the bottom bearing, whereas masks start at the top.
        let top = -i32::from(glyph.y) - i32::from(glyph.height);
        let top = i16::try_from(top).map_err(|_| Error::InvalidFont)?;

        Ok(Self {
            id: glyph.id,
            advance: Q16(glyph.advance).scaled(px, native)?,
            left: Q16::pixels(glyph.x).scaled(px, native)?,
            top: Q16::pixels(top).scaled(px, native)?,
            width: scale::checked_dimension(glyph.width, px, native)?,
            height: scale::checked_dimension(glyph.height, px, native)?,
        })
    }
}

/// Raster rectangle relative to the pen and baseline. The logical advance
/// includes whitespace and need not equal the width of the covered pixels.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct LineMetrics {
    pub advance: Q16,
    pub left: i16,
    pub top: i16,
    pub width: u16,
    pub height: u16,
}

impl LineMetrics {
    pub(crate) fn include(&mut self, x: i32, y: i32, width: u16, height: u16) -> Result<(), Error> {
        let mut left = x;
        let mut top = y;
        let mut right = x.checked_add(i32::from(width)).ok_or(Error::Bounds)?;
        let mut bottom = y.checked_add(i32::from(height)).ok_or(Error::Bounds)?;

        if self.width > 0 {
            let previous_left = i32::from(self.left);
            let previous_top = i32::from(self.top);

            left = left.min(previous_left);
            top = top.min(previous_top);
            right = right.max(previous_left + i32::from(self.width));
            bottom = bottom.max(previous_top + i32::from(self.height));
        }

        *self = Self {
            advance: self.advance,
            left: left.try_into().map_err(|_| Error::Bounds)?,
            top: top.try_into().map_err(|_| Error::Bounds)?,
            width: u16::try_from(i64::from(right) - i64::from(left)).map_err(|_| Error::Bounds)?,
            height: u16::try_from(i64::from(bottom) - i64::from(top)).map_err(|_| Error::Bounds)?,
        };

        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/metrics.rs"]
mod tests;
