use reader_layout::{Decoration, Index, KEY_BYTES, Line, Markdown, Marker, Seek, TextLayout};
use reader_text::{CachedLine, Engine, Error, LinePreparation, Q16, ReadAt, Runs, Surface};

use crate::ScrollPosition;

pub const MAX_ROWS: usize = 36;
const ANCHOR: i32 = 116;
const BOTTOM: i32 = 466 - ANCHOR;
const INSET: i32 = 85;
const END_SPAN: i32 = BOTTOM - INSET;
const SINGLE_SCREEN: i32 = 466 - 2 * INSET;
// In result mode the bottom controls start at y=317. Leave room for the fade.
const PREVIEW_SPAN: i32 = 300 - ANCHOR;
const TASK_SIZE: i32 = 32;
const TASK_GAP: i32 = 4;

pub struct Slot<'a> {
    info: Line,
    decoration: Decoration,
    highlight: (i16, i16),
    raster: CachedLine<'a>,
}

impl Default for Slot<'_> {
    fn default() -> Self {
        Self {
            info: Line::default(),
            decoration: Decoration::default(),
            highlight: (0, 0),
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
    markdown: Option<Markdown>,
    selection: (u32, u32),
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
            markdown: None,
            selection: (0, 0),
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
        self.selection = (0, 0);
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
        if let Some(state) = &mut self.markdown {
            *state = self.index.markdown(position.byte_offset);
        } else if restart != 0 && restart < position.byte_offset {
            self.index.remember(restart);
        }
        self.count = 0;
        self.head = 0;
        self.anchor = 0;
        self.direction = 1;
        position.byte_offset = position.byte_offset.min(self.length.saturating_sub(1));
        self.position = position;
        self.seek = (self.markdown.is_none() && position.byte_offset != 0)
            .then(|| self.index.seek(position.byte_offset));
    }

    /// Changing format invalidates both the visual breaks and parser landmarks.
    pub fn set_markdown(&mut self, enabled: bool) {
        if enabled == self.markdown.is_some() {
            return;
        }
        self.index.reset(self.length);
        self.markdown = enabled.then(Markdown::default);
        self.seek_to(
            ScrollPosition {
                byte_offset: self.position.byte_offset,
                offset_y: Q16::default(),
            },
            0,
        )
    }

    pub fn at_end(&self) -> bool {
        self.last() && self.position.offset_y.0 >= self.end_offset() << 16
    }

    /// Once ready, a one-screen document needs neither movement nor a rail.
    pub fn scrollable(&self) -> bool {
        self.length != 0
            && !(self.first()
                && self.last()
                && self.height(0..self.count)
                    <= if self.selection.1 > 0 {
                        PREVIEW_SPAN
                    } else {
                        SINGLE_SCREEN
                    })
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
    // Hidden link destinations can span many more bytes than the visible key.
    fn byte_at(&self, distance: i32) -> u64 {
        let mut y = (distance << 8) + (self.position.offset_y.0 >> 8);
        for i in self.anchor..self.count {
            let line = &self.rows[self.slot(i)].info;
            let h = i32::from(line.height);
            if y < h << 8 {
                let bytes = line.next.min(self.length) - line.start;
                let fraction = u64::from(bytes) * y as u64 / h as u64;
                return (u64::from(line.start) << 8) + fraction;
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
        self.height(self.anchor..self.count)
            - if self.selection.1 > 0 {
                PREVIEW_SPAN
            } else {
                END_SPAN
            }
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
        if self.markdown.is_none() {
            self.index.remember(line.start);
        }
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
    #[inline(never)]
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
        if self.markdown.is_none() && before && self.seek.is_none() {
            self.seek = Some(self.index.seek(self.rows[self.head].info.start - 1));
        } else if !before && self.count != 0 {
            self.seek = None;
        }
        let (mut line, text, px, runs, decoration, highlight) =
            if let Some(state) = &mut self.markdown {
                let target = if before {
                    self.rows[self.head].info.start - 1
                } else if self.count == 0 {
                    self.position.byte_offset
                } else {
                    self.rows[(self.head + self.count - 1) % self.rows.len()]
                        .info
                        .next
                };
                if state.offset() != target {
                    let saved = self.index.markdown(target);
                    if state.offset() > target || saved.offset() > state.offset() {
                        *state = saved;
                    }
                }
                if state.skip_to(source, target)? {
                    self.index.remember_markdown(state);
                    return Ok(Step::Seek);
                }
                self.index.remember_markdown(state);
                let result = state.line_selected(
                    self.layout,
                    engine,
                    source,
                    &mut key,
                    self.stride,
                    self.selection,
                )?;
                if result.line.next <= target {
                    return Ok(Step::Seek);
                }
                (
                    result.line,
                    result.text,
                    result.px,
                    result.runs,
                    result.decoration,
                    result.highlight,
                )
            } else {
                let (line, text) = if let Some(seek) = &mut self.seek {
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
                let mut highlight = (0, 0);
                let (start, end) = self.selection;
                if line.start < end && line.end > start {
                    // A tab expands to four cells. Map the original byte offsets
                    // through that expansion only for rows containing a match.
                    let mut raw = [0; KEY_BYTES + 3];
                    let bytes = raw
                        .get_mut(..(line.end - line.start) as usize)
                        .ok_or(Error::Bounds)?;
                    source.read_at(line.start, bytes)?;
                    let mut cursor = engine.cursor(self.layout.px)?;
                    let content = core::str::from_utf8(bytes).map_err(|_| Error::Io)?;
                    for (i, ch) in content.char_indices() {
                        let at = line.start + i as u32;
                        if at >= end {
                            break;
                        }
                        if at == 0 && ch == '\u{feff}' {
                            continue;
                        }
                        if ch == '\t' {
                            for _ in 0..4 {
                                cursor.push(' ')?;
                            }
                        } else {
                            cursor.push(ch)?;
                        }
                        highlight.1 = cursor.metrics().advance.round() as i16;
                        if at < start {
                            highlight.0 = highlight.1;
                        }
                    }
                }
                (
                    line,
                    text,
                    self.layout.px,
                    Runs::default(),
                    Decoration::default(),
                    highlight,
                )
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
        row.highlight = highlight;
        row.decoration = decoration;
        if let Some(work) = row
            .raster
            .begin_styled(engine, text, px, line.metrics, &runs)?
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

    fn first_y(&self) -> i32 {
        if self.scrollable() {
            ANCHOR - self.height(0..self.anchor) - self.position.offset_y.round()
        } else {
            ANCHOR.min(466 - INSET - self.height(0..self.count))
        }
    }

    /// The hit region follows exactly the same line origin as the renderer.
    /// Returned offsets refer to the document, never to the displayed label.
    pub fn link_at(&self, x: i32, y: i32) -> Option<(u32, u16)> {
        if self.markdown.is_none() || !self.ready() {
            return None;
        }
        let mut top = self.first_y();
        for n in 0..self.count {
            let row = &self.rows[self.slot(n)];
            let bottom = top + i32::from(row.info.height);
            if (top..bottom).contains(&y) {
                let left =
                    i32::from((466 - self.layout.width) / 2) + i32::from(row.decoration.indent);
                return row.raster.link_at(x.saturating_sub(left));
            }
            top = bottom;
        }
        None
    }

    pub fn task_at(&self, x: i32, y: i32) -> Option<(u32, u8)> {
        if self.markdown.is_none() || !self.ready() {
            return None;
        }
        let mut top = self.first_y();
        for n in 0..self.count {
            let row = &self.rows[self.slot(n)];
            let bottom = top + i32::from(row.info.height);
            let d = row.decoration;
            if d.task != 0 && top >= 0 && bottom <= 466 && (top..bottom).contains(&y) {
                let left = i32::from((466 - self.layout.width) / 2);
                let (right, center) = self.marker_position(row, top + i32::from(row.info.baseline));
                // Allow the whole row to toggle only when the corner of
                // the checkbox farthest from the face centre is visible.
                let dx = (right - TASK_GAP - TASK_SIZE / 2 - 233).abs() + TASK_SIZE / 2;
                let dy = (center - 233).abs() + TASK_SIZE / 2;
                if dx * dx + dy * dy <= 233 * 233
                    && (left..left + i32::from(self.layout.width)).contains(&x)
                {
                    return Some((
                        row.info.start + u32::from(d.task),
                        if d.marker == Marker::Checked {
                            b' '
                        } else {
                            b'x'
                        },
                    ));
                }
            }
            top = bottom;
        }
        None
    }

    /// Apply the confirmed value to any cached copy, including after a retry.
    pub fn set_task_checked(&mut self, offset: u32, checked: bool) {
        for row in self.rows.iter_mut() {
            let d = &mut row.decoration;
            if d.task != 0 && row.info.start + u32::from(d.task) == offset {
                d.marker = if checked {
                    Marker::Checked
                } else {
                    Marker::Unchecked
                };
            }
        }
    }

    pub fn search(&self, query: &str, from: u32, backward: bool) -> Result<crate::Search, Error> {
        let mut search = crate::Search::new(query, from, backward, self.markdown.is_some())?;
        if !backward && self.markdown.is_some() {
            search.start_at(self.index.markdown(from));
        }
        Ok(search)
    }

    pub fn seek_progress(&self) -> u8 {
        if self.ready() {
            return 100;
        }
        if self.count != 0 {
            return 99;
        }
        let target = self.position.byte_offset;
        let offset = self
            .markdown
            .as_ref()
            .map(|state| state.progress_offset(target))
            .or_else(|| self.seek.as_ref().map(Seek::progress_offset))
            .unwrap_or(target);
        (u64::from(offset) * 100 / u64::from(target.max(1))).min(99) as u8
    }

    pub fn set_highlight(&mut self, start: u32, end: u32) {
        self.selection = (start, end);
        if end == 0 {
            self.align_end();
        }
    }

    pub fn draw_colored(&self, surface: &mut Surface, color: u16) {
        self.draw_highlighted(surface, color, 0, 0);
    }

    pub fn draw_highlighted(&self, surface: &mut Surface, color: u16, start: u32, end: u32) {
        let x = (466 - self.layout.width) / 2;
        let mut top = self.first_y();
        let show = start < end && self.selection == (start, end);
        for n in 0..self.count {
            let row = &self.rows[self.slot(n)];
            let bottom = top + i32::from(row.info.height);
            if bottom > 0 && top < 466 {
                let base = top + i32::from(row.info.baseline);
                let pen = x + i16::from(row.decoration.indent);
                let (l, r) = row.highlight;
                if show && r > l {
                    let tint = surface.reading_color(0x31c4, (top + bottom) / 2);
                    surface.fill_rect(
                        i32::from(pen + l),
                        top,
                        (r - l) as u16,
                        row.info.height as u16,
                        tint,
                    );
                }
                surface.draw_reading_colored(
                    &row.raster,
                    Q16::pixels(pen),
                    Q16::pixels(base as i16),
                    color,
                );
                if row.decoration != Decoration::default() {
                    self.draw_marker(surface, row, top, base, color);
                }
                // Code and Markdown marks have their own opaque backgrounds.
                // The selection remains visible on top of either decoration.
                if show && r > l {
                    let accent = surface.reading_color(0xd7ce, (top + bottom) / 2);
                    surface.fill_rect(i32::from(pen + l), bottom - 2, (r - l) as u16, 2, accent);
                }
            }
            top = bottom;
        }
    }

    fn marker_position(&self, row: &Slot, base: i32) -> (i32, i32) {
        let right = i32::from((466 - self.layout.width) / 2) + i32::from(row.decoration.indent);
        let center = base - (9 * i32::from(self.layout.px) + 16) / 32;
        (right, center)
    }

    fn draw_marker(&self, surface: &mut Surface, row: &Slot, top: i32, base: i32, color: u16) {
        let Decoration { indent, marker, quotes, .. } = row.decoration;
        let px = i32::from(self.layout.px);
        let rel = |v: i32| (v * px + 16) / 32;
        let left = i32::from((466 - self.layout.width) / 2);
        let (right, center) = self.marker_position(row, base);
        let fg = surface.reading_color(color, center);
        let muted = surface.reading_color(0xb5d8, center);
        for n in 0..quotes {
            surface.fill_rect(
                left + rel(i32::from(n) * 18 + 2),
                top,
                rel(4) as u16,
                row.info.height as u16,
                muted,
            );
        }
        match marker {
            Marker::None => (),
            Marker::Rule => surface.fill_rect(
                right,
                center,
                (self.layout.width - i16::from(indent)).max(0) as u16,
                2,
                muted,
            ),
            Marker::Bullet => {
                let r = rel(5);
                for i in 0..r {
                    let cut = if i == 0 { r / 2 } else { (r / 2 - i).max(0) };
                    let x = right - rel(22) + cut;
                    let width = (2 * (r - cut)) as u16;
                    surface.fill_rect(x, center - r + i, width, 1, fg);
                    surface.fill_rect(x, center + r - i - 1, width, 1, fg);
                }
            }
            Marker::Checked | Marker::Unchecked => {
                let side = TASK_SIZE;
                let x = right - side - TASK_GAP;
                let y = center - side / 2;
                let width = rel(3);
                let edge = if marker == Marker::Checked {
                    surface.reading_color(0xd7ce, center)
                } else {
                    muted
                };
                for delta in [0, side - width] {
                    surface.fill_rect(x + delta, y, width as u16, side as u16, edge);
                    surface.fill_rect(x, y + delta, side as u16, width as u16, edge);
                }
                if marker == Marker::Checked {
                    for i in 0..side - width * 2 {
                        for dx in [i, side - width * 2 - 1 - i] {
                            surface.fill_rect(
                                x + width / 2 + dx,
                                y + width + i,
                                width as u16,
                                1,
                                edge,
                            );
                        }
                    }
                }
            }
        }
    }
}
