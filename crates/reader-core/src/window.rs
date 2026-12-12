use reader_layout::{Index, KEY_BYTES, Line, Seek, TextLayout};
use reader_text::{CachedLine, Engine, Error, LinePreparation, Q16, ReadAt, Surface};

use crate::ScrollPosition;

pub const MAX_ROWS: usize = 36;
const ANCHOR: i32 = 116;
const BOTTOM: i32 = 466 - ANCHOR;
const INSET: i32 = 85;
const END_SPAN: i32 = BOTTOM - INSET;
const SINGLE_SCREEN: i32 = 466 - 2 * INSET;

pub struct Slot<'a> {
    info: Line,
    raster: CachedLine<'a>,
}

impl Default for Slot<'_> {
    fn default() -> Self {
        Self {
            info: Line::default(),
            raster: CachedLine::new(&mut []),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Seek,
    Measure,
    Raster,
    Published,
    Idle,
}

struct Pending<'a> {
    work: LinePreparation<'a>,
    index: usize,
    before: bool,
}

// Only inspect the end of the file when encountering a potentially empty
// suffix. Ordinary pages must not cause a second, distant NAND read on open.
enum Tail {
    Unknown,
    Checking(u32),
    Done,
}

pub struct LineWindow<'a> {
    rows: &'a mut [Slot<'a>],
    head: usize,
    count: usize,
    anchor: usize,
    position: ScrollPosition,
    layout: TextLayout,
    length: u32,
    tail: Tail,
    index: Index<'a>,
    seek: Option<Seek>,
    pending: Option<Pending<'a>>,
    stride: usize,
    direction: i32,
}

impl<'a> LineWindow<'a> {
    /// Storage per row, including overhangs, a full-height CJK mark and the UTF-8 key.
    pub const fn slot_bytes(px: u16) -> Option<usize> {
        match px {
            20 => Some(3584),
            24 => Some(4352),
            28 => Some(5376),
            32 => Some(6656),
            _ => None,
        }
    }

    fn check_rows(layout: TextLayout, count: usize) -> Result<(), Error> {
        if !(1..=466).contains(&layout.width) || !(0..=32).contains(&layout.gap) {
            return Err(Error::InvalidSize);
        }
        // At the four supported sizes sans32's 31 px ascent and 8 px
        // descent scale to floor(39 * px / 32). Reserve both edge rows.
        let height = usize::from(layout.px) * 39 / 32 + layout.gap as usize;
        if count < 466usize.div_ceil(height) + 2 {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    pub fn new(
        slots: &'a mut [Slot<'a>],
        masks: &'a mut [u8],
        words: &'a mut [u32],
        layout: TextLayout,
        length: u32,
        mut position: ScrollPosition,
    ) -> Result<Self, Error> {
        let stride = Self::slot_bytes(layout.px).ok_or(Error::InvalidSize)?;
        let count = (masks.len() / stride).min(slots.len()).min(MAX_ROWS);
        Self::check_rows(layout, count)?;
        let rows = &mut slots[..count];
        for (row, memory) in rows.iter_mut().zip(masks.chunks_exact_mut(stride)) {
            row.raster = CachedLine::new(memory);
        }
        let index = Index::new(words, length)?;
        position.byte_offset = position.byte_offset.min(length.saturating_sub(1));
        let seek = (position.byte_offset != 0).then(|| index.seek(position.byte_offset));
        Ok(Self {
            rows,
            head: 0,
            count: 0,
            anchor: 0,
            position,
            layout,
            length,
            tail: Tail::Unknown,
            index,
            seek,
            pending: None,
            stride,
            direction: 1,
        })
    }

    fn slot(&self, n: usize) -> usize {
        (self.head + n) % self.rows.len()
    }

    /// Reuse the same backing slices when opening a different document or
    /// changing size. A 32 px pool also fits all smaller Reader sizes.
    pub fn reset(
        &mut self,
        layout: TextLayout,
        length: u32,
        position: ScrollPosition,
    ) -> Result<(), Error> {
        if Self::slot_bytes(layout.px).is_none_or(|required| required > self.stride) {
            return Err(Error::NoSpace);
        }
        Self::check_rows(layout, self.capacity())?;
        self.index.reset(length);
        self.layout = layout;
        self.length = length;
        self.tail = Tail::Unknown;
        self.seek_to(position, 0);
        Ok(())
    }

    /// Cancel any outstanding preparation and release the current document.
    pub fn close(&mut self) {
        self.length = 0;
        self.index.reset(0);
        self.tail = Tail::Unknown;
        self.seek_to(ScrollPosition::default(), 0);
    }

    /// Reuse a line buffer between documents. A live text window never lends
    /// its rows, including partially prepared rows at the edge of the viewport.
    pub fn idle_line(&mut self, index: usize) -> Option<&mut CachedLine<'a>> {
        if self.length != 0 || self.count != 0 || self.pending.is_some() {
            return None;
        }
        self.rows.get_mut(index).map(|row| &mut row.raster)
    }

    /// Keep known breaks on jumps within a document. The optional saved
    /// start must come from the same document, font, width and size.
    pub fn seek_to(&mut self, mut position: ScrollPosition, restart: u32) {
        if let Some(pending) = self.pending.take() {
            self.rows[pending.index].raster = pending.work.into_line();
        }
        if restart != 0 && restart < position.byte_offset {
            self.index.remember(restart);
        }
        self.count = 0;
        self.head = 0;
        self.anchor = 0;
        self.direction = 1;
        position.byte_offset = position.byte_offset.min(self.length.saturating_sub(1));
        self.position = position;
        self.seek = (position.byte_offset != 0).then(|| self.index.seek(position.byte_offset));
    }

    pub fn at_end(&self) -> bool {
        self.last() && self.position.offset_y.0 >= self.end_offset() << 16
    }

    /// Once ready, a one-screen document needs neither movement nor a rail.
    pub fn scrollable(&self) -> bool {
        self.length != 0
            && !(self.first() && self.last() && self.height(0..self.count) <= SINGLE_SCREEN)
    }

    /// Bookmarks only persist a byte offset. A target on the final line
    /// reproduces the bottom-aligned viewport even after changing text size.
    pub fn bookmark_offset(&self) -> u32 {
        if self.at_end() && self.scrollable() {
            self.rows[self.slot(self.count - 1)].info.start
        } else {
            self.position.byte_offset
        }
    }

    /// Approximate track position for the visible viewport. Both edges move
    /// through the source, so reaching EOF does not cause a final jump.
    pub fn scroll_progress(&self, max: u16) -> u16 {
        if !self.scrollable() || self.count == 0 {
            return 0;
        }
        let above = self.byte_at(0);
        let below = (u64::from(self.length) << 8) - self.byte_at(END_SPAN);
        if below == 0 {
            return max;
        }
        ((above * u64::from(max)) / (above + below)) as u16
    }

    /// Share of the document in the reading area. An empty or single-screen
    /// document fills the track, and a pending seek has no visible bytes yet.
    pub fn viewport_fraction(&self, max: u16) -> u16 {
        if !self.scrollable() {
            return max;
        }
        if self.count == 0 {
            return 0;
        }
        let visible = self.byte_at(END_SPAN).saturating_sub(self.byte_at(0));
        let total = u64::from(self.length) << 8;
        ((visible * u64::from(max) + total / 2) / total) as u16
    }

    // Interpolate bytes with eight fractional bits even for one-letter lines.
    // Each line covers at most KEY_BYTES + BOM + CRLF, excluding the trimmed tail.
    fn byte_at(&self, distance: i32) -> u64 {
        let mut y = (distance << 8) + (self.position.offset_y.0 >> 8);
        for i in self.anchor..self.count {
            let line = &self.rows[self.slot(i)].info;
            let h = i32::from(line.height);
            if y < h << 8 {
                let bytes = line.next.min(self.length) - line.start;
                let fraction = bytes * y as u32 / h as u32;
                return (u64::from(line.start) << 8) + u64::from(fraction);
            }
            y -= h << 8;
        }
        u64::from(self.length) << 8
    }

    pub fn row(&self, n: usize) -> Option<Line> {
        (n < self.count).then(|| self.rows[self.slot(n)].info)
    }

    pub fn count(&self) -> usize {
        self.count
    }
    pub fn capacity(&self) -> usize {
        self.rows.len()
    }
    pub fn position(&self) -> ScrollPosition {
        self.position
    }

    pub fn bytes_used(&self) -> usize {
        (0..self.count)
            .map(|i| self.rows[self.slot(i)].raster.bytes_used())
            .sum()
    }

    fn height(&self, range: core::ops::Range<usize>) -> i32 {
        range
            .map(|n| i32::from(self.rows[self.slot(n)].info.height))
            .sum()
    }

    // Distances from the viewport edges to the ends of the ready span.
    fn margin(&self) -> (i32, i32) {
        let offset = self.position.offset_y.round();
        (
            self.height(0..self.anchor) + offset - ANCHOR,
            self.height(self.anchor..self.count) - offset - BOTTOM,
        )
    }

    fn first(&self) -> bool {
        self.count != 0 && self.rows[self.head].info.start == 0
    }

    fn last(&self) -> bool {
        self.count != 0 && self.rows[self.slot(self.count - 1)].info.next >= self.length
    }

    // Maximum displacement relative to the current anchor, in local pixels.
    fn end_offset(&self) -> i32 {
        if !self.scrollable() {
            return -self.height(0..self.anchor);
        }
        self.height(self.anchor..self.count) - END_SPAN
    }

    // A seek or reflow may land below the last legal scroll position. Bring
    // earlier rows into view before announcing readiness to the renderer.
    fn align_end(&mut self) {
        if self.last() {
            let end = self.end_offset() << 16;
            if self.position.offset_y.0 > end {
                self.move_anchor(end);
            }
        }
    }

    pub fn ready(&self) -> bool {
        let (above, below) = self.margin();
        self.length == 0 || ((self.first() || above >= 0) && (self.last() || below >= 0))
    }

    /// Select visible gaps first, then bias the spare rows towards motion.
    fn demand(&self) -> Option<bool> {
        if self.count == 0 {
            return (self.length > 0).then_some(false);
        }
        let (above, below) = self.margin();
        let backward = !self.first();
        let forward = !self.last();
        if !backward && !forward {
            return None;
        }
        let before = backward
            && (!forward || above < 0 || (below >= 0 && above + self.direction * 80 < below));
        if self.count == self.capacity() {
            let (own, opposite, remove) = if before {
                (above, below, self.count - 1)
            } else {
                (below, above, 0)
            };
            let removed = i32::from(self.rows[self.slot(remove)].info.height);
            let bias = if before {
                -self.direction
            } else {
                self.direction
            };
            // Hysteresis prevents replacing the same two lines while idle.
            if opposite < removed + 2 || own + removed + 24 >= opposite + bias * 80 {
                return None;
            }
        }
        Some(before)
    }

    fn publish(&mut self, before: bool, slot: usize) {
        if before {
            self.head = slot;
            self.anchor += 1;
        }
        let line = self.rows[slot].info;
        self.index.remember(line.start);
        if self.count == 0 {
            self.position.byte_offset = line.start;
            self.position.offset_y.0 = self
                .position
                .offset_y
                .0
                .clamp(0, (i32::from(line.height) << 16) - 1);
        }
        self.count += 1;
        self.align_end();
    }

    // One bounded, UTF-8-aligned backward read per step, once per layout.
    // Trailing whitespace belongs to the last row's separator, while blank
    // paragraphs inside the document retain their normal height.
    fn trim_tail(
        &mut self,
        source: &mut impl ReadAt,
        end: u32,
        key: &mut [u8; KEY_BYTES],
    ) -> Result<(), Error> {
        let from = end.saturating_sub(KEY_BYTES as u32);
        let raw = &mut key[..(end - from) as usize];
        source.read_at(from, raw)?;
        let skip = raw.iter().take_while(|&&b| b & 0xC0 == 0x80).count();
        if skip > 3 || from == 0 && skip != 0 {
            return Err(Error::Io);
        }
        let text = core::str::from_utf8(&raw[skip..]).map_err(|_| Error::Io)?;
        let content = text.trim_end();
        let next = from + skip as u32 + content.len() as u32;
        if content.is_empty() && next != 0 {
            self.tail = Tail::Checking(next);
            return Ok(());
        }
        // Keep one logical row even when every scalar is whitespace.
        self.length = next.max(1);
        self.tail = Tail::Done;
        if self.count == 0 {
            self.seek_to(self.position, 0);
        } else if self.last() {
            let last = self.slot(self.count - 1);
            self.rows[last].info.next = source.len();
            self.align_end();
        }
        Ok(())
    }

    /// One seek slice, one line break, or at most budget glyphs. No drawing or
    /// callbacks during preparation. The ring contains only published masks.
    pub fn step(
        &mut self,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        budget: usize,
    ) -> Result<Step, Error> {
        if let Some(mut pending) = self.pending.take() {
            let result = pending.work.step(engine, budget);
            if result == Ok(false) {
                self.pending = Some(pending);
                return Ok(Step::Raster);
            }
            self.rows[pending.index].raster = pending.work.into_line();
            result?;
            self.publish(pending.before, pending.index);
            return Ok(Step::Published);
        }
        let mut key = [0; KEY_BYTES];
        if let Tail::Checking(end) = self.tail {
            self.trim_tail(source, end, &mut key)?;
            return Ok(Step::Seek);
        }
        let Some(before) = self.demand() else {
            return Ok(Step::Idle);
        };
        if before && self.seek.is_none() {
            self.seek = Some(self.index.seek(self.rows[self.head].info.start - 1));
        } else if !before && self.count != 0 {
            self.seek = None;
        }
        let (mut line, text) = if let Some(seek) = &mut self.seek {
            let Some(row) = seek.step_line(
                &mut self.index,
                self.layout,
                engine,
                source,
                &mut key,
                self.stride,
            )?
            else {
                return Ok(Step::Seek);
            };
            self.seek = None;
            row
        } else {
            let start = if self.count == 0 {
                self.position.byte_offset
            } else {
                self.rows[self.slot(self.count - 1)].info.next
            };
            self.layout
                .line_in(engine, source, start, &mut key, self.stride)?
                .ok_or(Error::Bounds)?
        };
        if line.height > 512 {
            return Err(Error::InvalidSize);
        }
        if before && line.next != self.rows[self.head].info.start {
            return Err(Error::InconsistentMetrics);
        }
        if !before && matches!(self.tail, Tail::Unknown) && text.trim().is_empty() {
            self.tail = Tail::Checking(self.length);
            return Ok(Step::Seek);
        }
        if line.next >= self.length {
            line.next = source.len();
        }
        if self.count == self.capacity() {
            if !before {
                self.head = self.slot(1);
                self.anchor -= 1;
            }
            self.count -= 1;
        }
        let slot = if before {
            self.slot(self.capacity() - 1)
        } else {
            self.slot(self.count)
        };
        let row = &mut self.rows[slot];
        row.info = line;
        if let Some(work) = row
            .raster
            .begin_measured(engine, text, self.layout.px, line.metrics)?
        {
            self.pending = Some(Pending { work, before, index: slot });
            Ok(Step::Measure)
        } else {
            self.publish(before, slot);
            Ok(Step::Published)
        }
    }

    /// Consume only movement covered by complete rows. Discard excess
    /// displacement at an edge, including a temporarily starved prefetch.
    pub fn advance(&mut self, delta: Q16) -> bool {
        if delta.0 == 0 || !self.ready() || self.count == 0 {
            return false;
        }
        self.direction = delta.0.signum();
        let old = self.position;
        let above = self.height(0..self.anchor);
        let below = self.height(self.anchor..self.count);
        let min = if self.first() { -above } else { ANCHOR - above };
        let max = if self.last() {
            self.end_offset()
        } else {
            below - BOTTOM
        };
        let offset = old
            .offset_y
            .0
            .saturating_add(delta.0)
            .clamp(min << 16, max << 16);
        self.move_anchor(offset);
        self.position != old
    }

    fn move_anchor(&mut self, mut offset: i32) {
        while offset < 0 && self.anchor != 0 {
            self.anchor -= 1;
            offset += i32::from(self.rows[self.slot(self.anchor)].info.height) << 16;
        }
        while self.anchor + 1 < self.count {
            let h = i32::from(self.rows[self.slot(self.anchor)].info.height) << 16;
            if offset < h {
                break;
            }
            self.anchor += 1;
            offset -= h;
        }
        self.position = ScrollPosition {
            byte_offset: self.rows[self.slot(self.anchor)].info.start,
            offset_y: Q16(offset.max(0)),
        };
    }

    pub fn draw(&self, surface: &mut Surface) {
        self.draw_colored(surface, 0xffff);
    }

    pub fn draw_colored(&self, surface: &mut Surface, color: u16) {
        let x = Q16::pixels((466 - self.layout.width) / 2);
        let mut top = if self.scrollable() {
            ANCHOR - self.height(0..self.anchor) - self.position.offset_y.round()
        } else {
            ANCHOR.min(466 - INSET - self.height(0..self.count))
        };
        for n in 0..self.count {
            let row = &self.rows[self.slot(n)];
            let bottom = top + i32::from(row.info.height);
            if bottom > 0 && top < 466 {
                let baseline = Q16::pixels((top + i32::from(row.info.baseline)) as i16);
                surface.draw_reading_colored(&row.raster, x, baseline, color);
            }
            top = bottom;
        }
    }
}
