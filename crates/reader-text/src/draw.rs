use crate::{CachedLine, Error, Q16, scale};

mod decorations;
mod edges;
use decorations::{Decorations, Row};

/// Row-major RGB565. A newly acquired framebuffer has unknown contents.
/// After a clear, rows outside the union of previous writes are uniform.
pub struct Surface<'a> {
    pixels: &'a mut [u16],
    width: u16,
    height: u16,
    round: bool,
    background: u16,
    dirty_top: u16,
    dirty_bottom: u16,
    reading_top: u16,
    reading_bottom: u16,
    fast: &'static TextPalette,
}

impl<'a> Surface<'a> {
    pub fn new(pixels: &'a mut [u16], width: u16, height: u16, round: bool) -> Result<Self, Error> {
        Self::with_palette(pixels, width, height, round, &WHITE)
    }

    /// Use the caller's fast color pair from the first draw. A binary that
    /// uses only this constructor can omit the default white lookup table.
    pub fn with_palette(
        pixels: &'a mut [u16],
        width: u16,
        height: u16,
        round: bool,
        fast: &'static TextPalette,
    ) -> Result<Self, Error> {
        let size = usize::from(width) * usize::from(height);
        if size == 0 || (round && width != height) {
            return Err(Error::InvalidSize);
        }

        let pixels = pixels.get_mut(..size).ok_or(Error::Bounds)?;
        Ok(Self {
            pixels,
            width,
            height,
            round,
            background: 0,
            dirty_top: 0,
            dirty_bottom: height,
            reading_top: 0,
            reading_bottom: height,
            fast,
        })
    }

    /// Accelerate the most common background/foreground pair on this surface.
    pub fn set_palette(&mut self, palette: &'static TextPalette) {
        self.fast = palette;
    }

    pub fn clear(&mut self, color: u16) {
        self.pixels.fill(color);
        self.background = color;
        self.dirty_top = self.height;
        self.dirty_bottom = 0;
    }

    /// Draw an opaque rectangle with the same viewport and circular clipping as text.
    pub fn fill_rect(&mut self, x: i32, y: i32, width: u16, height: u16, color: u16) {
        let first = y.max(0);
        let bottom = y
            .saturating_add(i32::from(height))
            .min(i32::from(self.height));
        if first >= bottom || width == 0 {
            return;
        }

        let right = x.saturating_add(i32::from(width));
        for row in first..bottom {
            let (left_clip, right_clip) = self.span(row);
            let start = left_clip.max(x);
            let end = right_clip.min(right);
            if start < end {
                let offset = row as usize * usize::from(self.width);
                self.pixels[offset + start as usize..offset + end as usize].fill(color);
            }
        }

        self.mark_rows(first, bottom);
    }

    fn mark_rows(&mut self, top: i32, bottom: i32) {
        self.dirty_top = self.dirty_top.min(top as u16);
        self.dirty_bottom = self.dirty_bottom.max(bottom as u16);
    }

    /// The baseline and pen origin may lie outside the viewport.
    pub fn draw(&mut self, line: &CachedLine, pen: Q16, baseline: Q16, color: u16) {
        self.composite(line, pen, baseline, color, None, 256);
    }

    /// Paint the entire mask rectangle against a known solid background.
    /// This also overwrites transparent samples, so use only inside a solid fill.
    pub fn draw_on(&mut self, line: &CachedLine, pen: Q16, baseline: Q16, color: u16, bg: u16) {
        self.composite(line, pen, baseline, color, Some(bg), 256);
    }

    /// Center an isolated symbol by its raster box on a solid fill.
    /// This borrows the glyph mask directly, without composing a one-letter line.
    pub fn draw_symbol(
        &mut self,
        engine: &mut crate::Engine<impl crate::ReadAt>,
        ch: char,
        px: u16,
        center: (i16, i16),
        color: u16,
        bg: u16,
    ) -> Result<(), Error> {
        let (glyph, mask) = engine.symbol(ch, px)?;
        let left = i32::from(center.0) - i32::from(glyph.width / 2);
        let top = i32::from(center.1) - i32::from(glyph.height / 2);
        self.draw_mask(mask, (left, top), (glyph.width, glyph.height), color, Some(bg), None);
        Ok(())
    }

    fn composite(
        &mut self,
        line: &CachedLine,
        pen: Q16,
        baseline: Q16,
        color: u16,
        bg: Option<u16>,
        light: u32,
    ) {
        if line.is_valid() {
            let bounds = line.metrics();
            let accents = Decorations::new(
                line,
                pen.round(),
                baseline.round(),
                color,
                bg.unwrap_or(self.background),
                light,
                self.fast,
            );
            self.draw_mask(
                line.mask(),
                (
                    pen.round() + i32::from(bounds.left),
                    baseline.round() + i32::from(bounds.top),
                ),
                (bounds.width, bounds.height),
                color,
                bg,
                accents.as_ref(),
            );
        }
    }

    fn draw_mask(
        &mut self,
        mask: &[u8],
        (left, top): (i32, i32),
        (width, height): (u16, u16),
        color: u16,
        bg: Option<u16>,
        accents: Option<&Decorations<'_>>,
    ) {
        let right = left + i32::from(width);
        let first = top.max(0);
        let bottom = (top + i32::from(height)).min(i32::from(self.height));
        if first >= bottom || right <= 0 || left >= i32::from(self.width) || width == 0 {
            return;
        }

        // The narrowest chord of a vertical interval is at one of its ends.
        let inset = self.span(first).0.max(self.span(bottom - 1).0);
        let fits = left >= inset && right <= i32::from(self.width) - inset;
        let background = bg.unwrap_or(self.background);
        let fast = (background == self.fast.colors[0] && color == self.fast.colors[3])
            .then_some(self.fast);
        let palette = if let Some(table) = fast {
            table.colors
        } else {
            palette(background, color)
        };
        let mut source = (first - top) as usize * usize::from(width);
        let mut row = first as usize * usize::from(self.width);

        for y in first..bottom {
            let (start, end) = if fits {
                (left, right)
            } else {
                let (min, max) = self.span(y);
                (left.max(min), right.min(max))
            };

            if start < end {
                let target = &mut self.pixels[row + start as usize..row + end as usize];
                let index = source + (start - left) as usize;
                let solid = bg.is_some()
                    || y < i32::from(self.dirty_top)
                    || y >= i32::from(self.dirty_bottom);
                let paint = Row {
                    mask,
                    index,
                    solid,
                    colors: palette,
                    fast,
                };
                if let Some(accents) = accents {
                    accents.draw_row(paint, target, start, y);
                } else {
                    paint.draw(target, 0);
                }
            }

            source += usize::from(width);
            row += usize::from(self.width);
        }

        self.mark_rows(first, bottom);
    }

    fn span(&self, y: i32) -> (i32, i32) {
        let width = i32::from(self.width);
        let inset = if !self.round {
            0
        } else if self.width == 466 {
            i32::from(INSETS[y.min(width - 1 - y) as usize])
        } else {
            circle_inset(width, y)
        };
        (inset, width - inset)
    }
}

const fn circle_inset(width: i32, y: i32) -> i32 {
    // Doubled coordinates avoid rounding the center or the radius.
    let diameter = width as u32;
    let dy = (y * 2 + 1 - width).unsigned_abs();
    let chord = (diameter * diameter - dy * dy).isqrt() as i32;
    (width - chord) / 2
}

// Store one side of the common 466px viewport, reflected across both axes.
static INSETS: [u8; 233] = {
    let mut result = [0; 233];
    let mut y = 0;
    while y < result.len() {
        result[y] = circle_inset(466, y as i32) as u8;
        y += 1;
    }
    result
};

/// Compile-time RGB565 pairs. Two lookups expand a byte of A2 without
/// storing all 256 permutations of its high and low nibbles.
pub struct TextPalette {
    colors: [u16; 4],
    pairs: [[u16; 2]; 16],
    code: u16,
    marker: u16,
    link: u16,
}

impl TextPalette {
    pub const fn new(background: u16, foreground: u16) -> Self {
        let colors = palette(background, foreground);
        let mut pairs = [[0; 2]; 16];
        let mut i = 0;
        while i < pairs.len() {
            pairs[i] = [colors[i >> 2], colors[i & 3]];
            i += 1;
        }
        Self {
            colors,
            pairs,
            code: 0x2966,
            marker: 0x31c4,
            link: 0xc5ff,
        }
    }

    /// RGB565 backgrounds for inline code and highlights, and link foreground.
    pub const fn with_accents(mut self, code: u16, marker: u16, link: u16) -> Self {
        self.code = code;
        self.marker = marker;
        self.link = link;
        self
    }
}

static WHITE: TextPalette = TextPalette::new(0, 0xffff);

const fn palette(bg: u16, fg: u16) -> [u16; 4] {
    [bg, blend(bg, fg, 1), blend(bg, fg, 2), fg]
}

#[inline]
const fn expand(colors: [u16; 4], byte: u8) -> [u16; 4] {
    let b = byte as usize;
    [
        colors[b >> 6],
        colors[(b >> 4) & 3],
        colors[(b >> 2) & 3],
        colors[b & 3],
    ]
}

fn paint_row(
    target: &mut [u16],
    mask: &[u8],
    index: usize,
    colors: [u16; 4],
    fast: Option<&TextPalette>,
) {
    // Adjacent rows may share a byte. Never write beyond the clipped extent.
    let head_len = (index.wrapping_neg() & 3).min(target.len());
    let (head, rest) = target.split_at_mut(head_len);
    let (groups, tail) = rest.as_chunks_mut::<4>();
    let start = (index + head_len) / 4;
    let end = start + groups.len();

    for (i, dst) in head.iter_mut().enumerate() {
        *dst = colors[usize::from(scale::get(mask, index + i))];
    }
    let bytes = &mask[start..end];
    if let Some(fast) = fast {
        for (dst, &byte) in groups.iter_mut().zip(bytes) {
            let [a, b] = fast.pairs[usize::from(byte >> 4)];
            let [c, d] = fast.pairs[usize::from(byte & 15)];
            *dst = [a, b, c, d];
        }
    } else {
        for (dst, &byte) in groups.iter_mut().zip(bytes) {
            *dst = expand(colors, byte);
        }
    }
    for (i, dst) in tail.iter_mut().enumerate() {
        *dst = colors[usize::from(scale::get(mask, end * 4 + i))];
    }
}

fn blend_row(target: &mut [u16], mask: &[u8], index: usize, color: u16) {
    for (i, pixel) in target.iter_mut().enumerate() {
        match scale::get(mask, index + i) {
            0 => {}
            3 => *pixel = color,
            alpha => *pixel = blend(*pixel, color, alpha),
        }
    }
}

const fn blend(background: u16, foreground: u16, alpha: u8) -> u16 {
    const fn channel(bg: u16, fg: u16, a: u16, shift: u32, mask: u16) -> u16 {
        let max = scale::MAX_ALPHA as u16;
        let from = (bg >> shift) & mask;
        let to = (fg >> shift) & mask;
        let weighted = from * (max - a) + to * a;
        ((weighted + max / 2) / max) << shift
    }

    let a = alpha as u16;
    channel(background, foreground, a, 11, 31)
        | channel(background, foreground, a, 5, 63)
        | channel(background, foreground, a, 0, 31)
}

#[cfg(test)]
#[path = "../tests/unit/draw.rs"]
mod tests;
