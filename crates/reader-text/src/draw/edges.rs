//! Fade each finished line by its vertical center, preserving the original A2 mask.

use super::Surface;
use crate::{CachedLine, Q16};

impl Surface<'_> {
    /// Constrain edge fading to the space between fixed controls. This affects
    /// reading colors only. Normal UI labels still use the full surface.
    pub fn set_reading_area(&mut self, top: u16, bottom: u16) {
        self.reading_top = top.min(self.height);
        self.reading_bottom = bottom.clamp(self.reading_top, self.height);
    }

    /// White reading column on black.
    pub fn draw_reading(&mut self, line: &CachedLine, pen: Q16, baseline: Q16) {
        self.draw_reading_colored(line, pen, baseline, 0xffff);
    }

    /// Fade margin decorations by the same rule as the text they accompany.
    pub fn reading_color(&self, color: u16, center_y: i32) -> u16 {
        dim(color, self.reading_light(center_y.clamp(0, i32::from(self.height)) * 2))
    }

    fn reading_light(&self, middle: i32) -> u32 {
        let height = i32::from(self.reading_bottom - self.reading_top).max(1);
        let middle = middle - i32::from(self.reading_top) * 2;
        let distance = middle.min(2 * height - middle);
        let t = (distance * 512 / height).clamp(0, 256);
        (256 - ((256 - t) * (256 - t) + 128) / 256) as u32
    }

    /// Keep the middle half at full brightness and fade towards either edge.
    pub fn draw_reading_colored(&mut self, line: &CachedLine, pen: Q16, baseline: Q16, color: u16) {
        let bounds = line.metrics();
        if !line.is_valid() || bounds.width == 0 || bounds.height == 0 {
            return;
        }

        // Twice the distance to the closer edge preserves half-pixel centers.
        let top = baseline.round() + i32::from(bounds.top);
        let middle = 2 * top + i32::from(bounds.height);
        let light = self.reading_light(middle);
        if light > 0 {
            self.composite(line, pen, baseline, dim(color, light), None, light);
        }
    }
}

pub(super) fn dim(color: u16, level: u32) -> u16 {
    let channel = |shift: u32, mask: u32| -> u32 {
        let value = (u32::from(color) >> shift) & mask;
        ((value * level + 128) >> 8) << shift
    };
    (channel(11, 31) | channel(5, 63) | channel(0, 31)) as u16
}

#[cfg(test)]
#[path = "../../tests/unit/edges.rs"]
mod tests;
