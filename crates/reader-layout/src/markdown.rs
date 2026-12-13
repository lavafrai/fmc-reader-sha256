//! Streaming Markdown. Document offsets always refer to the unmodified source.
//! A visual line owns the exact visible key and styling needed by CachedLine.
mod blocks;
mod inline;
mod search;
pub use search::{Search, SearchStep, fold};

use blocks::Blocks;
pub use blocks::{Decoration, Marker};
use inline::Inline;
use reader_text::{Engine, Error, LineMetrics, Q16, ReadAt, Runs, Style, scale};

use crate::{KEY_BYTES, Line, TextLayout, can_break, joined};

const LOOKAHEAD: usize = 384;
// Hidden destinations can be much longer than their visible labels. Yield
// between links instead of scanning an entire page of images in one step.
const SOURCE_BUDGET: u32 = 2048;

struct Input {
    bytes: [u8; LOOKAHEAD],
    base: u32,
    len: usize,
    scan: Scan,
}

#[derive(Default)]
struct Scan {
    read: usize,
    no_close_until: u32,
    ended_by_space: bool,
}

impl Input {
    fn new() -> Self {
        Self {
            bytes: [0; LOOKAHEAD],
            base: 0,
            len: 0,
            scan: Scan::default(),
        }
    }

    fn at(&mut self, source: &mut dyn ReadAt, pos: u32) -> Result<&[u8], Error> {
        Ok(self.window(source, pos, true)?.0)
    }

    // Both search and layout must see exactly the same lookahead from an
    // opening delimiter or a block prefix, regardless of earlier soft wraps.
    // An ordinary scalar needs at most four bytes. A hard break ends a span.
    fn window(
        &mut self,
        source: &mut dyn ReadAt,
        pos: u32,
        prefix: bool,
    ) -> Result<(&[u8], &mut Scan), Error> {
        let left = source.len().checked_sub(pos).ok_or(Error::Bounds)? as usize;
        let offset = pos.wrapping_sub(self.base) as usize;
        let tail = self.bytes[..self.len].get(offset..).unwrap_or_default();
        let wanted = left.min(LOOKAHEAD);
        if tail.len() < wanted
            && (tail.len() < 4
                || (prefix || inline::delimiter(tail[0]))
                    && !tail.iter().any(|b| matches!(b, b'\r' | b'\n')))
        {
            let keep = tail.len();
            if keep != 0 {
                self.bytes.copy_within(offset..self.len, 0);
            }
            self.base = pos;
            self.len = wanted;
            source.read_at(pos + keep as u32, &mut self.bytes[keep..wanted])?;
            self.scan.read += wanted - keep;
        }
        let start = if left == 0 {
            self.len
        } else {
            (pos - self.base) as usize
        };
        Ok((&self.bytes[start..self.len], &mut self.scan))
    }
}

fn physical(bytes: &[u8]) -> (&[u8], u32) {
    let stop = bytes
        .iter()
        .position(|b| matches!(b, b'\r' | b'\n'))
        .unwrap_or(bytes.len());
    let separator = match &bytes[stop..] {
        [] => 0,
        [b'\r', b'\n', ..] => 2,
        _ => 1,
    };
    (&bytes[..stop], separator)
}

fn bom(offset: u32, line: &[u8]) -> usize {
    if offset == 0 && line.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    }
}

#[derive(Default, Clone, Copy)]
pub struct Markdown {
    pub(crate) offset: u32,
    scan: u32,
    blocks: Blocks,
    inline: Inline,
}

pub struct StyledLine<'a> {
    pub line: Line,
    pub text: &'a str,
    pub px: u16,
    pub runs: Runs,
    pub decoration: Decoration,
    pub highlight: (i16, i16),
}

#[derive(Clone, Copy, Default)]
struct Prefix {
    metrics: LineMetrics,
    runs: Runs,
    bytes: usize,
    offset: u32,
    inline: Inline,
}

impl Markdown {
    pub fn offset(&self) -> u32 {
        self.offset
    }

    /// A long paragraph is scanned once for a hard break and then laid out
    /// if it contains the target. Give each pass half of that byte range.
    pub fn progress_offset(&self, target: u32) -> u32 {
        let scanned = if self.blocks.continuation.is_some() {
            target
        } else {
            self.scan
        };
        self.offset + scanned.saturating_sub(self.offset) / 2
    }

    // Only checkpoint between spans. A soft wrap with open delimiters can
    // always replay from the preceding safe checkpoint.
    pub(crate) fn checkpoint(&self) -> Option<[u32; 4]> {
        if !self.inline.empty() || self.inline.in_word {
            return None;
        }
        let b = &self.blocks;
        let layout =
            u32::from_le_bytes([b.fence, b.quotes, b.heading, b.continuation.unwrap_or(255)]);
        Some([self.offset, b.numbers[0], b.numbers[1], layout])
    }

    pub(crate) fn restore(words: &[u32]) -> Self {
        let [fence, quotes, heading, indent] = words[3].to_le_bytes();
        Self {
            offset: words[0],
            scan: 0,
            blocks: Blocks {
                numbers: [words[1], words[2]],
                fence,
                quotes,
                heading,
                continuation: (indent != 255).then_some(indent),
            },
            inline: Inline::default(),
        }
    }

    /// Skip complete physical lines on the way to a cold bookmark. No glyph
    /// access is needed until we reach the paragraph containing the target.
    pub fn skip_to(&mut self, source: &mut impl ReadAt, target: u32) -> Result<bool, Error> {
        if self.offset >= target || self.blocks.continuation.is_some() {
            return Ok(false);
        }
        let mut bytes = [0; LOOKAHEAD];
        let from = self.scan.max(self.offset);
        if from >= target {
            self.scan = 0;
            return Ok(false);
        }
        let n = source
            .len()
            .checked_sub(from)
            .ok_or(Error::Bounds)?
            .min(LOOKAHEAD as u32) as usize;
        source.read_at(from, &mut bytes[..n])?;
        // A long paragraph can span hundreds of pages. Seek over the body
        // without measuring each word. Process the original prefix only once
        // we know the entire paragraph lies before the target.
        let (body, sep) = physical(&bytes[..n]);
        let take = body.len() + sep as usize;
        let incomplete = sep == 0 || take == n && bytes[n - 1] == b'\r';
        if incomplete && n == LOOKAHEAD && from + (n as u32) < target {
            self.scan = from + (n - 1) as u32;
            return Ok(true);
        }
        if from != self.offset {
            if incomplete || from + take as u32 > target {
                self.scan = 0;
                return Ok(false);
            }
            source.read_at(self.offset, &mut bytes)?;
            self.blocks.parse(&bytes[bom(self.offset, &bytes)..], false);
            self.offset = from + take as u32;
            self.scan = 0;
            return Ok(true);
        }
        let mut tail = &bytes[..n];
        let start = self.offset;
        while !tail.is_empty() {
            let (line, sep) = physical(tail);
            let take = line.len() + sep as usize;
            if sep == 0
                || take == tail.len() && tail.last() == Some(&b'\r')
                || self.offset + take as u32 > target
            {
                break;
            }
            self.blocks.parse(&line[bom(self.offset, line)..], true);
            self.offset += take as u32;
            tail = &tail[take..];
        }
        Ok(self.offset != start)
    }

    /// Break one visual line. The decoder only advances after successful
    /// measurement, so a failed read can be retried with the same state.
    #[inline(never)]
    pub fn line<'a>(
        &mut self,
        layout: TextLayout,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        key: &'a mut [u8; KEY_BYTES],
        capacity: usize,
    ) -> Result<StyledLine<'a>, Error> {
        self.line_selected(layout, engine, source, key, capacity, (0, 0))
    }

    pub fn line_selected<'a>(
        &mut self,
        layout: TextLayout,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        key: &'a mut [u8; KEY_BYTES],
        capacity: usize,
        selection: (u32, u32),
    ) -> Result<StyledLine<'a>, Error> {
        let mut highlight = (0, 0);
        let start = self.offset;
        if start >= source.len()
            || layout.width <= 0
            || layout.gap < 0
            || !(1..=32).contains(&layout.px)
        {
            return Err(Error::Bounds);
        }
        let mut input = Input::new();
        let mut blocks = self.blocks;
        let mut pos = start;
        let first = blocks.continuation.is_none();
        let (decoration, body, initial) = if let Some(indent) = blocks.continuation {
            (
                Decoration {
                    quotes: blocks.quotes,
                    indent,
                    marker: Marker::None,
                    task: 0,
                },
                indent,
                0,
            )
        } else {
            let raw = input.at(source, pos)?;
            let (part, sep) = physical(raw);
            let skip = bom(pos, part);
            let mut block =
                blocks.parse(&part[skip..], sep != 0 || raw.len() as u32 == source.len() - pos);
            if block.task != 0 {
                block.task += skip as u16;
            }
            pos += (skip + block.consumed) as u32;
            block.place(layout.px, engine, key)?
        };
        let native = engine.font_metrics().px;
        let px = match blocks.heading {
            1 => (layout.px * 5 + 2) / 4,
            2 => (layout.px * 9 + 4) / 8,
            _ => layout.px,
        }
        .min(native.saturating_add(native / 4));
        let width = (layout.width - i16::from(decoration.indent)).max(1);
        let base = if blocks.fence != 0 {
            Style::CODE
        } else if blocks.heading != 0 {
            Style::BOLD
        } else {
            Style::default()
        };
        let mut cursor = engine.cursor(px)?;
        for &c in &key[..initial] {
            cursor.push(c as char)?;
        }
        let mut current = Prefix {
            offset: pos,
            inline: self.inline,
            bytes: initial,
            metrics: cursor.metrics(),
            ..Prefix::default()
        };
        let mut word = None;
        let mut cluster = None;
        let mut previous = None;
        let mut separator = 0;
        let mut keep_code = false;
        loop {
            let mut inline = current.inline;
            let mut end = current.offset;
            let Some(token) = inline.next(&mut input, source, &mut end, base)? else {
                current.offset = end;
                current.inline = inline;
                let remaining = input.at(source, end)?;
                separator = match remaining {
                    [b'\r', b'\n', ..] => 2,
                    [b'\r' | b'\n', ..] => 1,
                    _ => 0,
                };
                break;
            };
            let ch = token.ch;
            let code = token.style.contains(Style::CODE);
            if !code {
                keep_code = false
            }
            if let Some(prev) = previous
                && !joined(prev, ch)
            {
                cluster = Some(current);
                if code && base != Style::CODE && current.inline.empty() {
                    word = Some(current);
                    keep_code = true;
                } else if !keep_code && can_break(prev, ch) {
                    word = Some(current);
                }
            }
            let mut utf8 = [0; 4];
            let display = if ch == '\t' {
                "    "
            } else {
                ch.encode_utf8(&mut utf8)
            };
            let mut runs = current.runs;
            let size = current.bytes + display.len();
            for c in display.chars() {
                cursor.push_styled(c, token.style)?;
            }
            let metrics = cursor.metrics();
            let before = current.metrics.advance;
            let append = if let Some(target) = token.target {
                runs.push_link(current.bytes, size, token.style, before, metrics.advance, target)
            } else {
                runs.push(current.bytes, size, token.style, before, metrics.advance)
            };
            if let Err(e) = append
                && e != Error::NoSpace
            {
                return Err(e);
            }
            let full = append.is_err()
                || size > KEY_BYTES
                || size + runs.bytes_used() + scale::bytes(metrics.width, metrics.height)
                    > capacity;
            let wide = metrics.advance > Q16::pixels(width)
                || i32::from(metrics.left) + i32::from(metrics.width) > i32::from(width);
            let yield_line = end - start > SOURCE_BUDGET && current.bytes > initial;
            if full || yield_line || wide && current.bytes > initial {
                if current.bytes <= initial {
                    return Err(Error::NoSpace);
                }
                if ch == ' ' && !code {
                    current.inline = inline;
                    current.offset = end;
                    let raw = input.at(source, end)?;
                    separator = match raw {
                        [b'\r', b'\n', ..] => 2,
                        [b'\r' | b'\n', ..] => 1,
                        _ => 0,
                    };
                } else {
                    current = word.or(cluster).unwrap_or(current);
                }
                break;
            }
            if end > selection.0 && end <= selection.1 {
                if highlight.1 == 0 {
                    highlight.0 = before.round() as i16;
                }
                highlight.1 = metrics.advance.round() as i16;
            }
            key[current.bytes..size].copy_from_slice(display.as_bytes());
            current = Prefix {
                metrics,
                runs,
                bytes: size,
                offset: end,
                inline,
            };
            previous = Some(ch);
        }
        let next = current.offset + separator;
        let mut line = TextLayout { px, ..layout }.finish(
            start,
            current.offset,
            next,
            current.metrics,
            engine.font_metrics(),
        )?;
        highlight.1 = highlight.1.min(line.metrics.advance.round() as i16);
        if decoration.task != 0 && line.height < 72 {
            line.baseline += (72 - line.height) / 2;
            line.height = 72;
        }
        if first && blocks.heading != 0 && start != 0 {
            line.baseline = line.baseline.checked_add(10).ok_or(Error::Bounds)?;
            line.height = line.height.checked_add(10).ok_or(Error::Bounds)?;
        }
        if blocks.heading != 0 && separator != 0 {
            line.height = line.height.checked_add(4).ok_or(Error::Bounds)?;
        }
        blocks.continuation = (separator == 0 && next < source.len()).then_some(body);
        let text = core::str::from_utf8(&key[..current.bytes]).map_err(|_| Error::Io)?;
        self.offset = next;
        self.scan = 0;
        self.blocks = blocks;
        self.inline = if separator == 0 {
            current.inline
        } else {
            Inline::default()
        };
        Ok(StyledLine {
            line,
            text,
            px,
            runs: current.runs,
            decoration,
            highlight,
        })
    }
}

/// Best-effort plain label from a bookmark snippet. Never read beyond it.
pub fn preview_markdown(bytes: &mut [u8]) -> usize {
    let mut input = Input::new();
    let mut raw = [0; KEY_BYTES];
    let len = bytes.len().min(KEY_BYTES);
    raw[..len].copy_from_slice(&bytes[..len]);
    let mut src = &raw[..len];
    let (line, sep) = physical(src);
    let skip = bom(0, line);
    let p = Blocks::default().parse(&line[skip..], sep != 0 || len == bytes.len());
    let mut pos = (skip + p.consumed) as u32;
    let mut inline = Inline::default();
    let mut count = 0;
    while let Ok(Some(token)) = inline.next(&mut input, &mut src, &mut pos, Style::default()) {
        let n = token.ch.len_utf8();
        token.ch.encode_utf8(&mut bytes[count..count + n]);
        count += n;
    }
    count
}
