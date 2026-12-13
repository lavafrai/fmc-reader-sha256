#![no_std]

//! One bounded, forward line break at a time. Offsets always refer to the
//! original document, even when the displayed text expands a tab or skips a BOM.

mod index;
mod markdown;
pub use markdown::{
    Decoration, Markdown, Marker, Search, SearchStep, StyledLine, fold, preview_markdown,
};

pub use index::{Index, Seek};

use reader_text::{Checkpoint, Engine, Error, FontMetrics, LineMetrics, Q16, ReadAt, scale};

pub const KEY_BYTES: usize = 192;
// Look ahead across a complete scalar and a possible CRLF after the prefix.
const READ_BYTES: usize = KEY_BYTES + 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub start: u32,
    pub end: u32,
    pub next: u32,
    pub metrics: LineMetrics,
    pub baseline: i16,
    pub height: i16,
}

#[derive(Clone, Copy, Debug)]
pub struct TextLayout {
    pub px: u16,
    pub width: i16,
    pub gap: i16,
}

#[derive(Clone, Copy)]
struct Break {
    position: Checkpoint,
    bytes: usize,
    end: u32,
}

impl TextLayout {
    /// Returns None at EOF. Hard separators belong to [end,next). Visual
    /// wrapping never consumes part of a scalar or silently drops a word.
    pub fn line<'a>(
        self,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        start: u32,
        buffer: &'a mut [u8; KEY_BYTES],
    ) -> Result<Option<(Line, &'a str)>, Error> {
        self.line_in(engine, source, start, buffer, usize::MAX)
    }

    /// Also constrain the packed mask and its displayed UTF-8 key to one slot.
    /// A single scalar that cannot fit is an error, never an empty line.
    pub fn line_in<'a>(
        self,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        start: u32,
        buffer: &'a mut [u8; KEY_BYTES],
        slot_bytes: usize,
    ) -> Result<Option<(Line, &'a str)>, Error> {
        if self.width <= 0 || self.gap < 0 {
            return Err(Error::InvalidSize);
        }
        let count = source.len().checked_sub(start).ok_or(Error::Bounds)?;
        if count == 0 {
            return Ok(None);
        }

        let mut raw = [0; READ_BYTES];
        let raw = &mut raw[..(count as usize).min(READ_BYTES)];
        source.read_at(start, raw)?;
        let prefix = match core::str::from_utf8(raw) {
            Ok(valid) => valid,
            Err(error) if error.error_len().is_none() && count as usize > raw.len() => {
                core::str::from_utf8(&raw[..error.valid_up_to()]).map_err(|_| Error::Io)?
            }
            Err(_) => return Err(Error::Io),
        };
        let text = if start == 0 {
            prefix.strip_prefix('\u{feff}').unwrap_or(prefix)
        } else {
            prefix
        };
        let font = engine.font_metrics();
        let mut cursor = engine.cursor(self.px)?;
        let mut previous = None;
        let mut last_word = None;
        let mut cluster = None;
        let mut size = 0;
        let mut end = start + (prefix.len() - text.len()) as u32;
        let mut separator = 0;

        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                let crlf = ch == '\r' && raw.get((end - start + 1) as usize) == Some(&b'\n');
                separator = if crlf { 2 } else { 1 };
                break;
            }

            let before = Break {
                position: cursor.checkpoint(),
                bytes: size,
                end,
            };
            if let Some(prev) = previous
                && !joined(prev, ch)
            {
                cluster = Some(before);
                if can_break(prev, ch) {
                    last_word = Some(before);
                }
            }

            let mut utf8 = [0; 4];
            let display = match ch {
                '\t' => "    ",
                _ => ch.encode_utf8(&mut utf8),
            };
            for character in display.chars() {
                cursor.push(character)?;
            }

            let metrics = cursor.metrics();
            let next_size = size + display.len();
            let full = next_size > KEY_BYTES
                || next_size + scale::bytes(metrics.width, metrics.height) > slot_bytes;
            if full || (size != 0 && metrics.advance > Q16::pixels(self.width)) {
                if size == 0 {
                    return Err(Error::NoSpace);
                }
                // A word that fits exactly must stay here even if the single
                // following space overflows. Treat that space as the break.
                if ch == ' ' {
                    cursor.restore(before.position)?;
                    separator = 1;
                    let tail = &raw[(end - start + 1) as usize..];
                    if tail.starts_with(b"\r\n") {
                        separator += 2;
                    } else if matches!(tail.first(), Some(b'\r' | b'\n')) {
                        separator += 1;
                    }
                    break;
                }
                // In a pathological cluster longer than a slot keep at least
                // one scalar. Otherwise move the whole cluster to the next row.
                let at = last_word.or(cluster).unwrap_or(before);
                cursor.restore(at.position)?;
                size = at.bytes;
                end = at.end;
                break;
            }

            buffer[size..next_size].copy_from_slice(display.as_bytes());
            size = next_size;
            end += ch.len_utf8() as u32;
            previous = Some(ch);
        }

        let line = self.finish(start, end, end + separator, cursor.metrics(), font)?;
        let text = core::str::from_utf8(&buffer[..size]).map_err(|_| Error::Io)?;
        Ok(Some((line, text)))
    }

    fn finish(
        self,
        start: u32,
        end: u32,
        next: u32,
        metrics: LineMetrics,
        font: FontMetrics,
    ) -> Result<Line, Error> {
        let scale = |v| Q16::pixels(v).scaled(self.px, font.px).map(|p| p.round());
        // Keep a constant typographic box. Expand only for genuine outliers.
        let ascent = scale(font.typo_ascent)?.max(-i32::from(metrics.top));
        let descent =
            (-scale(font.typo_descent)?).max(i32::from(metrics.top) + i32::from(metrics.height));
        let baseline = i16::try_from(ascent).map_err(|_| Error::Bounds)?;
        let height = i16::try_from(ascent + descent + i32::from(self.gap) + scale(font.line_gap)?)
            .map_err(|_| Error::Bounds)?;
        if height <= 0 || next <= start {
            return Err(Error::InvalidSize);
        }

        let line = Line {
            start,
            end,
            next,
            metrics,
            baseline,
            height,
        };
        Ok(line)
    }
}

fn joined(prev: char, ch: char) -> bool {
    prev == '\u{200d}'
        || matches!(ch as u32,
        0x300..=0x36f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200d |
        0x20d0..=0x20ff | 0x3099..=0x309a | 0xfe00..=0xfe0f |
        0xfe20..=0xfe2f | 0x1f3fb..=0x1f3ff | 0xe0100..=0xe01ef)
}

fn cjk(ch: char) -> bool {
    matches!(ch as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff |
        0xff01..=0xffef | 0x20000..=0x323af)
}

fn opening_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '（' | '〔' | '［' | '【' | '「' | '『' | '〈' | '《' | '(' | '[' | '{'
    )
}

fn closing_punctuation(ch: char) -> bool {
    matches!(ch, '、' | '。' | '）' | '」' | '』' | '】' | '〉' | '》')
        || matches!(ch, '！' | '？' | '：' | '；' | '，' | '．')
        || matches!(ch, ',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '}')
}

fn can_break(prev: char, ch: char) -> bool {
    matches!(prev, ' ' | '\t' | '-' | '‐' | '　')
        || ((cjk(prev) || cjk(ch)) && !opening_punctuation(prev) && !closing_punctuation(ch))
}
