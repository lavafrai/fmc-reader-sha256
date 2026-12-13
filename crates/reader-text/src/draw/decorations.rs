//! Split a row at decoration edges. Background and text are composited in a
//! single pass, retaining the fast path outside coloured intervals.

use super::{TextPalette, blend_row, edges::dim, paint_row, palette};
use crate::{
    CachedLine, Style,
    style::{em, runs},
};

pub(super) struct Decorations<'a> {
    ranges: &'a [u8],
    pen: i32,
    top: i32,
    bottom: i32,
    code: [u16; 4],
    marker: [u16; 4],
    link: [u16; 4],
}

impl<'a> Decorations<'a> {
    pub fn new(
        line: &'a CachedLine<'_>,
        pen: i32,
        baseline: i32,
        foreground: u16,
        background: u16,
        light: u32,
        colors: &TextPalette,
    ) -> Option<Self> {
        let ranges = line.styles();
        if !runs(ranges).any(|run| {
            run.style()
                .intersects(Style::CODE | Style::MARK | Style::LINK)
        }) {
            return None;
        }
        let top = baseline - em(line.size(), 26);
        Some(Self {
            ranges,
            pen,
            top,
            bottom: top + em(line.size(), 35),
            code: palette(dim(colors.code, light), foreground),
            marker: palette(dim(colors.marker, light), foreground),
            link: palette(background, dim(colors.link, light)),
        })
    }

    pub fn draw_row(&self, row: Row<'_>, target: &mut [u16], x: i32, y: i32) {
        let distance = (y - self.top).min(self.bottom - y - 1);
        let mut at = 0;
        for r in runs(self.ranges) {
            let style = r.style();
            let panel = distance >= 0 && style.intersects(Style::MARK | Style::CODE);
            let colors = if panel {
                if style.contains(Style::CODE) {
                    self.code
                } else {
                    self.marker
                }
            } else if style.contains(Style::LINK) {
                self.link
            } else {
                continue;
            };
            let mut left = self.pen + r.left() - x;
            let mut right = self.pen + r.right() - x;
            if panel {
                let inset = [4, 2, 1, 1, 0][distance.min(4) as usize];
                let cut = inset.min((right - left - 1).max(0) / 2);
                left += cut;
                right -= cut;
            }
            let start = left.clamp(at as i32, target.len() as i32) as usize;
            let end = right.clamp(0, target.len() as i32) as usize;
            if end <= start {
                continue;
            }
            row.draw(&mut target[at..start], at);
            if panel || row.solid {
                paint_row(&mut target[start..end], row.mask, row.index + start, colors, None);
            } else {
                blend_row(&mut target[start..end], row.mask, row.index + start, colors[3]);
            }
            at = end;
        }
        row.draw(&mut target[at..], at);
    }
}

pub(super) struct Row<'a> {
    pub mask: &'a [u8],
    pub index: usize,
    pub solid: bool,
    pub colors: [u16; 4],
    pub fast: Option<&'a TextPalette>,
}

impl Row<'_> {
    pub fn draw(&self, target: &mut [u16], offset: usize) {
        if target.is_empty() {
            return;
        }
        if self.solid {
            paint_row(target, self.mask, self.index + offset, self.colors, self.fast);
        } else {
            blend_row(target, self.mask, self.index + offset, self.colors[3]);
        }
    }
}
