use crate::layout::Placement;
use crate::metrics::Raster;
use crate::style::{Runs, Style, runs};
use crate::{Engine, Error, LineMetrics, ReadAt, scale};

/// One reusable packed line. Each slot owns its key (including exact UTF-8
/// bytes), so the font and its glyph cache may be released after composition.
pub struct CachedLine<'a> {
    data: &'a mut [u8],
    font_id: u32,
    px: u16,
    style_len: u16,
    text_len: usize,
    bounds: LineMetrics,
    ink: LineMetrics,
}

impl<'a> CachedLine<'a> {
    pub fn new(data: &'a mut [u8]) -> Self {
        Self {
            data,
            font_id: 0,
            px: 0,
            style_len: 0,
            text_len: 0,
            bounds: LineMetrics::default(),
            ink: LineMetrics::default(),
        }
    }

    /// Bounds of nonzero samples after quantization, relative to the baseline.
    pub fn ink(&self) -> LineMetrics {
        self.ink
    }

    pub fn metrics(&self) -> LineMetrics {
        self.bounds
    }

    /// A valid empty line is distinct from an unused or interrupted slot.
    pub fn is_valid(&self) -> bool {
        self.px != 0
    }

    /// Exact slot size for a plain measured line. For styled text, add
    /// [`Runs::bytes_used`]. The key precedes one continuous A2 bitstream.
    pub fn required_bytes(text: &str, metrics: LineMetrics) -> Result<usize, Error> {
        let mask = scale::bytes(metrics.width, metrics.height);
        text.len().checked_add(mask).ok_or(Error::NoSpace)
    }

    pub fn bytes_used(&self) -> usize {
        self.text_len
            + usize::from(self.style_len)
            + scale::bytes(self.bounds.width, self.bounds.height)
    }

    pub fn mask(&self) -> &[u8] {
        &self.data[self.text_len + usize::from(self.style_len)..self.bytes_used()]
    }

    pub(crate) fn size(&self) -> u16 {
        self.px
    }
    pub(crate) fn styles(&self) -> &[u8] {
        &self.data[self.text_len..self.text_len + usize::from(self.style_len)]
    }

    /// The caller checks vertical placement. x is relative to the line pen.
    pub fn link_at(&self, x: i32) -> Option<(u32, u16)> {
        runs(self.styles())
            .find(|r| r.style().contains(Style::LINK) && (r.left()..r.right()).contains(&x))
            .map(|r| r.target())
            .filter(|t| t.1 != 0)
    }

    /// Keep a prepared line when its original storage is about to be reused.
    /// An invalid source or a short destination leaves this slot untouched.
    pub fn copy_from(&mut self, source: &CachedLine<'_>) -> Result<(), Error> {
        if !source.is_valid() {
            return Err(Error::InconsistentMetrics);
        }
        let len = source.bytes_used();
        self.data
            .get_mut(..len)
            .ok_or(Error::NoSpace)?
            .copy_from_slice(&source.data[..len]);
        self.font_id = source.font_id;
        self.px = source.px;
        self.style_len = source.style_len;
        self.text_len = source.text_len;
        self.bounds = source.bounds;
        self.ink = source.ink;
        Ok(())
    }

    /// Return true on an exact cache hit, without consulting the font.
    /// Preflight failures preserve the previous line. After writes begin any
    /// error leaves an invalid slot with empty metrics and an empty mask.
    pub fn prepare(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
    ) -> Result<bool, Error> {
        self.compose(engine, text, px, None)
    }

    /// Reuse geometry from measure() or a cursor for this exact prefix.
    /// Skips preflight layout. Geometry is checked during composition, so a
    /// mismatch or font error discovered then invalidates the slot.
    pub fn prepare_measured(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
        metrics: LineMetrics,
    ) -> Result<bool, Error> {
        self.compose(engine, text, px, Some(metrics))
    }

    fn compose(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
        measured: Option<LineMetrics>,
    ) -> Result<bool, Error> {
        let Some(mut pending) = self.begin(engine, text, px, measured, &[])? else {
            return Ok(true);
        };
        let result = pending.step(engine, usize::MAX);
        *self = pending.into_line();
        result.map(|_| false)
    }

    /// On a miss, temporarily transfer the backing slice to the job. Call
    /// into_line on completion, failure or cancellation to recover that slice.
    /// On a hit no work or transfer is needed.
    pub fn begin_measured(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
        metrics: LineMetrics,
    ) -> Result<Option<LinePreparation<'a>>, Error> {
        self.begin(engine, text, px, Some(metrics), &[])
    }

    /// Styled counterpart of begin_measured. The job owns a copy of the style
    /// key and hit regions, so the caller may immediately reuse the scratch.
    pub fn begin_styled(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
        metrics: LineMetrics,
        styles: &Runs,
    ) -> Result<Option<LinePreparation<'a>>, Error> {
        self.begin(engine, text, px, Some(metrics), styles.bytes())
    }

    fn begin(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        text: &str,
        px: u16,
        measured: Option<LineMetrics>,
        styles: &[u8],
    ) -> Result<Option<LinePreparation<'a>>, Error> {
        let hit = self.matches(engine.font_id, text, px) && self.styles() == styles;
        engine.record_line_lookup(hit);
        if hit {
            return Ok(None);
        }
        let position = engine.cursor(px)?.checkpoint();
        if text.len() > self.data.len() {
            return Err(Error::NoSpace);
        }
        let bounds = match measured {
            Some(metrics) => metrics,
            None => {
                let mut probe = position;
                engine.walk_from(text, &mut probe, &[], 0, |_, _, _| Ok(()))?
            }
        };
        let required = Self::required_bytes(text, bounds)?
            .checked_add(styles.len())
            .ok_or(Error::NoSpace)?;
        if runs(styles).any(|r| {
            !text.is_char_boundary(r.start() as usize) || !text.is_char_boundary(r.end() as usize)
        }) {
            return Err(Error::Bounds);
        }
        let data = self.data.get_mut(..required).ok_or(Error::NoSpace)?;
        let (key, mask) = data.split_at_mut(text.len());
        key.copy_from_slice(text.as_bytes());
        let (ranges, mask) = mask.split_at_mut(styles.len());
        ranges.copy_from_slice(styles);
        mask.fill(0);
        let data = core::mem::take(&mut self.data);
        *self = Self::new(&mut []);
        Ok(Some(LinePreparation {
            line: Self::new(data),
            style_len: styles.len() as u16,
            px,
            bounds,
            text_len: text.len(),
            offset: 0,
            position,
            ink: LineMetrics {
                advance: bounds.advance,
                ..LineMetrics::default()
            },
            failed: false,
        }))
    }

    fn matches(&self, font_id: u32, text: &str, px: u16) -> bool {
        self.is_valid()
            && self.px == px
            && self.font_id == font_id
            && self.data[..self.text_len] == *text.as_bytes()
    }
}

/// Owns the sole mask under construction. No text or LRU entry is borrowed.
#[must_use = "recover the slot with into_line even after cancellation"]
pub struct LinePreparation<'a> {
    line: CachedLine<'a>,
    style_len: u16,
    px: u16,
    bounds: LineMetrics,
    text_len: usize,
    offset: usize,
    position: crate::Checkpoint,
    ink: LineMetrics,
    failed: bool,
}

impl<'a> LinePreparation<'a> {
    pub fn bytes_done(&self) -> usize {
        self.offset
    }

    pub fn into_line(self) -> CachedLine<'a> {
        self.line
    }

    /// Returns true only after validating the complete raster. A failed
    /// operation is terminal. A synchronous glyph read cannot be preempted.
    pub fn step(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        max_glyphs: usize,
    ) -> Result<bool, Error> {
        if self.failed {
            return Err(Error::InvalidCheckpoint);
        }
        if self.line.is_valid() {
            return Ok(true);
        }
        self.failed = true;
        let (key, mask) = self.line.data.split_at_mut(self.text_len);
        let (styles, mask) = mask.split_at_mut(usize::from(self.style_len));
        let remaining = &key[self.offset..];
        let mut limit = max_glyphs.saturating_mul(4).min(remaining.len());
        while limit > 0 && remaining.get(limit).is_some_and(|byte| byte & 0xc0 == 0x80) {
            limit -= 1;
        }
        let rest = core::str::from_utf8(&remaining[..limit]).map_err(|_| Error::Io)?;
        let end = if max_glyphs >= rest.len() {
            rest.len()
        } else {
            rest.char_indices()
                .nth(max_glyphs)
                .map_or(rest.len(), |(i, _)| i)
        };
        let mut line = LineMask {
            data: mask,
            bounds: self.bounds,
            ink: self.ink,
        };
        let actual = engine.walk_from(
            rest.get(..end).ok_or(Error::Io)?,
            &mut self.position,
            styles,
            self.offset,
            |at, glyph, mask| line.draw_glyph(at, glyph, mask),
        )?;
        self.ink = line.ink;
        self.offset += end;
        let done = self.offset == self.text_len;
        if done {
            if actual != self.bounds {
                return Err(Error::InconsistentMetrics);
            }
            self.line.font_id = engine.font_id;
            self.line.px = self.px;
            self.line.style_len = self.style_len;
            self.line.text_len = self.text_len;
            self.line.bounds = self.bounds;
            self.line.ink = self.ink;
        }
        self.failed = false;
        Ok(done)
    }
}

struct LineMask<'a> {
    data: &'a mut [u8],
    bounds: LineMetrics,
    ink: LineMetrics,
}

impl LineMask<'_> {
    fn draw_glyph(&mut self, at: Placement, glyph: Raster, mask: &[u8]) -> Result<(), Error> {
        let stride = usize::from(self.bounds.width);
        for (x, y, w, h) in at.rules() {
            let start = self.start(x, y, w, h)?;
            for row in 0..h {
                let base = start + usize::from(row) * stride;
                for column in 0..w {
                    scale::set(self.data, base + usize::from(column), scale::MAX_ALPHA);
                }
            }
            self.ink.include(x, y, w, h)?;
        }

        let (w, h) = (glyph.width, glyph.height);
        if w == 0 || h == 0 {
            return Ok(());
        }

        let bold = at.style.contains(Style::BOLD);
        let width = w + u16::from(bold);
        let height = h + u16::from(bold);
        let (mut left, mut right) = (i32::MAX, i32::MIN);
        let (mut top, mut bottom) = (i32::MAX, i32::MIN);

        for row in 0..height {
            let source = usize::from(row) * usize::from(w);
            let y = at.y + i32::from(row);
            let skew = at.style.shear(y);
            let x = at.x + (skew >> 5);
            let fraction = (skew & 31) as u16;
            let count = width
                .checked_add(u16::from(fraction != 0))
                .ok_or(Error::Bounds)?;
            let target = self.start(x, y, count, 1)?;

            // Dilate first, then interpolate from neighbours. One extra
            // sample flushes fractional coverage past the right edge.
            let mut last_source = 0;
            let mut last_bold = 0;
            for column in 0..count {
                let i = source + usize::from(column);
                let mut a = if column < w && row < h {
                    scale::get(mask, i)
                } else {
                    0
                };
                if bold {
                    let original = a;
                    a = a.max(last_source);
                    last_source = original;
                    if row > 0 && column < w {
                        let above = scale::get(mask, i - usize::from(w));
                        a = a.max((2 * above + 1) / 3);
                    }
                }
                if fraction != 0 {
                    let mixed = (32 - fraction) * u16::from(a) + fraction * last_bold;
                    last_bold = u16::from(a);
                    a = ((mixed + 16) >> 5) as u8;
                }
                if a == 0 {
                    continue;
                }
                let edge = x + i32::from(column);
                self.overlay(target + usize::from(column), a);
                left = left.min(edge);
                right = right.max(edge + 1);
                top = top.min(y);
                bottom = bottom.max(y + 1);
            }
        }
        if right > left {
            self.ink
                .include(left, top, (right - left) as u16, (bottom - top) as u16)?;
        }
        Ok(())
    }

    fn start(&self, x: i32, y: i32, width: u16, height: u16) -> Result<usize, Error> {
        let left = x - i32::from(self.bounds.left);
        let top = y - i32::from(self.bounds.top);

        if left < 0
            || top < 0
            || left + i32::from(width) > i32::from(self.bounds.width)
            || top + i32::from(height) > i32::from(self.bounds.height)
        {
            return Err(Error::InconsistentMetrics);
        }

        Ok(top as usize * usize::from(self.bounds.width) + left as usize)
    }

    /// Source-over coverage for overlapping bearings and combining marks.
    fn overlay(&mut self, index: usize, alpha: u8) {
        let max = scale::MAX_ALPHA;
        let previous = scale::get(self.data, index);
        let added = ((max - previous) * alpha + max / 2) / max;

        scale::set(self.data, index, previous + added);
    }
}
