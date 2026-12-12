//! Fade each finished line by its vertical center, preserving the original A2 mask.

use super::Surface;
use crate::{CachedLine, Q16};

impl Surface<'_> {
    /// White reading column on black.
    pub fn draw_reading(&mut self, line: &CachedLine, pen: Q16, baseline: Q16) {
        self.draw_reading_colored(line, pen, baseline, 0xffff);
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
        let height = i32::from(self.height);
        let distance = middle.min(2 * height - middle);
        let t = (distance * 512 / height).clamp(0, 256);
        if t == 0 {
            return;
        }

        let foreground = if t == 256 {
            color
        } else {
            let light = 256 - ((256 - t) * (256 - t) + 128) / 256;
            dim(color, light as u32)
        };
        self.draw(line, pen, baseline, foreground);
    }
}

fn dim(color: u16, level: u32) -> u16 {
    let channel = |shift: u32, mask: u32| -> u32 {
        let value = (u32::from(color) >> shift) & mask;
        ((value * level + 128) >> 8) << shift
    };
    (channel(11, 31) | channel(5, 63) | channel(0, 31)) as u16
}

#[cfg(test)]
#[path = "../../tests/unit/edges.rs"]
mod tests;
