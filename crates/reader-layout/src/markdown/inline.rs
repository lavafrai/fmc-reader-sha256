//! Matched delimiters only. Absolute closing offsets make soft wraps independent
//! of the size and lifetime of the input buffer.
use reader_text::{Error, ReadAt, Style};

use super::{Input, Scan};

#[derive(Clone, Copy, Default)]
struct End {
    at: u32,
    skip: u16,
    style: Style,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Inline {
    ends: [End; 4],
    depth: u8,
    link: Option<(u32, u16)>,
    pub in_word: bool,
}

pub(super) struct Symbol {
    pub ch: char,
    pub style: Style,
    pub target: Option<(u32, u16)>,
}

pub(super) fn delimiter(first: u8) -> bool {
    matches!(first, b'*' | b'_' | b'=' | b'~' | b'`' | b'<' | b'[' | b'!')
}

impl Inline {
    pub fn empty(&self) -> bool {
        self.depth == 0
    }

    pub fn next(
        &mut self,
        input: &mut Input,
        source: &mut dyn ReadAt,
        pos: &mut u32,
        base: Style,
    ) -> Result<Option<Symbol>, Error> {
        loop {
            let outer = self
                .ends
                .get(..self.depth as usize)
                .and_then(|s| s.last())
                .copied();
            if let Some(end) = outer
                && *pos == end.at
            {
                self.depth -= 1;
                *pos += u32::from(end.skip);
                if end.style.contains(Style::LINK) {
                    self.link = None
                }
                continue;
            }
            let (bytes, scan) = input.window(source, *pos, false)?;
            let Some(&first) = bytes.first() else {
                return Ok(None);
            };
            if matches!(first, b'\r' | b'\n') {
                return Ok(None);
            }
            let mut style = base;
            for e in &self.ends[..self.depth as usize] {
                style |= e.style;
            }
            let limit = outer.map_or(source.len(), |e| e.at);
            let bytes = &bytes[..bytes.len().min(limit.saturating_sub(*pos) as usize)];
            // Inside <https://...> the displayed text is the address itself.
            let literal = style.contains(Style::CODE)
                || outer.is_some_and(|e| e.style == Style::LINK && e.skip == 1);
            if !literal
                && first == b'\\'
                && let Some(&b) = bytes.get(1)
                && b.is_ascii_punctuation()
            {
                *pos += 2;
                self.in_word = false;
                return Ok(Some(Symbol {
                    ch: b as char,
                    style,
                    target: self.link,
                }));
            }
            if !literal && (self.depth as usize) < self.ends.len() && delimiter(first) {
                let span = if self.link.is_none() && matches!(first, b'[' | b'!' | b'<') {
                    link(source, *pos, bytes, limit, scan)?
                } else {
                    None
                };
                if let Some((n, end, target)) = span {
                    self.link = target;
                    self.open(pos, n, end);
                    continue;
                }
                if let Some((n, end)) = emphasis(*pos, bytes, self.in_word) {
                    self.open(pos, n, end);
                    continue;
                }
            }
            let len = match first {
                0..=127 => 1,
                192..=223 => 2,
                224..=239 => 3,
                240..=244 => 4,
                _ => return Err(Error::Io),
            };
            let ch = core::str::from_utf8(bytes.get(..len).ok_or(Error::Io)?)
                .map_err(|_| Error::Io)?
                .chars()
                .next()
                .ok_or(Error::Io)?;
            // Only '_' depends on the preceding visible scalar. Keep that
            // context across a soft wrap or a span ending at the buffer edge.
            self.in_word = bytes.get(len).is_none_or(|&b| b == b'_') && word_char(ch);
            *pos += len as u32;
            return Ok(Some(Symbol { ch, style, target: self.link }));
        }
    }

    fn open(&mut self, pos: &mut u32, n: usize, end: End) {
        self.ends[self.depth as usize] = end;
        self.depth += 1;
        *pos += n as u32;
    }
}

fn word_char(c: char) -> bool {
    !(c.is_whitespace()
        || c.is_ascii_punctuation()
        || crate::opening_punctuation(c)
        || crate::closing_punctuation(c)
        || matches!(c, '«' | '»' | '‐'..='‟'))
}

fn emphasis(pos: u32, bytes: &[u8], in_word: bool) -> Option<(usize, End)> {
    if bytes.first() == Some(&b'_') && in_word {
        return None;
    }
    let (n, close, style): (usize, &[u8], Style) = match bytes {
        [b'*', b'*', b'*', ..] | [b'_', b'_', b'_', ..] => {
            (3, &bytes[..3], Style::BOLD | Style::ITALIC)
        }
        [b'*', b'*', ..] | [b'_', b'_', ..] => (2, &bytes[..2], Style::BOLD),
        [b'*' | b'_', ..] => (1, &bytes[..1], Style::ITALIC),
        [b'~', b'~', ..] => (2, b"~~", Style::STRIKE),
        [b'=', b'=', ..] => (2, b"==", Style::MARK),
        [b'`', b'`', ..] => (2, b"``", Style::CODE),
        [b'`', ..] => (1, b"`", Style::CODE),
        _ if bytes.starts_with(b"<ins>") => (5, b"</ins>", Style::UNDERLINE),
        _ if bytes.starts_with(b"<sup>") => (5, b"</sup>", Style::SUP),
        _ if bytes.starts_with(b"<sub>") => (5, b"</sub>", Style::SUB),
        _ => return None,
    };
    if style != Style::CODE && bytes.get(n)?.is_ascii_whitespace() {
        return None;
    }
    let mut i = n;
    while i < bytes.len() {
        if matches!(bytes[i], b'\r' | b'\n') {
            break;
        }
        if style != Style::CODE
            && bytes[i] == b'\\'
            && bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation)
        {
            i += 2;
            continue;
        }
        // Literal spans may contain the delimiter we're looking for.
        if style != Style::CODE && bytes[i] == b'`' {
            let ticks = if bytes.get(i + 1) == Some(&b'`') {
                2
            } else {
                1
            };
            let tail = &bytes[i + ticks..];
            if let Some(end) = tail.windows(ticks).position(|s| s == &bytes[i..i + ticks])
                && !tail[..end].iter().any(|b| matches!(b, b'\r' | b'\n'))
            {
                i += end + 2 * ticks;
                continue;
            }
        }
        // In *one **two** three* neither end of the inner pair closes the
        // outer span. A final triple can close both spans from the inside out.
        if matches!(bytes[0], b'*' | b'_') && bytes[i] == bytes[0] {
            let run = bytes[i..].iter().take_while(|&&b| b == bytes[0]).count();
            if run == 3 && !bytes[i - 1].is_ascii_whitespace() {
                i += run - n;
            } else if run != n {
                i += run;
                continue;
            }
        }
        if i > n
            && bytes[i..].starts_with(close)
            && (style == Style::CODE || !bytes[i - 1].is_ascii_whitespace())
        {
            if bytes[0] == b'_' && bytes.get(i + n).is_some_and(u8::is_ascii_alphanumeric) {
                i += n;
                continue;
            }
            return Some((
                n,
                End {
                    at: pos + i as u32,
                    skip: close.len() as u16,
                    style,
                },
            ));
        }
        i += 1;
    }
    None
}

type Opening = (usize, End, Option<(u32, u16)>);

fn link(
    source: &mut dyn ReadAt,
    pos: u32,
    bytes: &[u8],
    limit: u32,
    scan: &mut Scan,
) -> Result<Option<Opening>, Error> {
    let auto = bytes.starts_with(b"<https://")
        || bytes.starts_with(b"<http://")
        || bytes.starts_with(b"<mailto:");
    let image = bytes.starts_with(b"![");
    let start = if image { 2 } else { 1 };
    let label_end = if auto {
        0
    } else {
        if !image && !bytes.starts_with(b"[") {
            return Ok(None);
        }
        let mut n = start;
        while let Some(&c) = bytes.get(n) {
            match c {
                b']' => break,
                b'[' | b'\r' | b'\n' => return Ok(None),
                b'\\' if bytes.get(n + 1).is_some_and(u8::is_ascii_punctuation) => n += 2,
                _ => n += 1,
            }
        }
        if n == start || bytes.get(n..n + 2) != Some(b"](") {
            return Ok(None);
        }
        n
    };
    let address = if auto {
        pos + 1
    } else {
        pos + label_end as u32 + 2
    };
    let cached = &bytes[(address - pos) as usize..];
    let Some(length) = destination(source, address, limit, auto, cached, scan)? else {
        return Ok(None);
    };
    let end = if auto {
        address + u32::from(length)
    } else {
        pos + label_end as u32
    };
    let target = (!image).then_some((address, length));
    Ok(Some((
        start,
        End {
            at: end,
            skip: if auto { 1 } else { length + 3 },
            style: if image { Style::default() } else { Style::LINK },
        },
        target,
    )))
}

// The address remains in the source. Cap lookahead independently of label
// width and scan across page boundaries without a URL-sized stack allocation.
fn destination(
    source: &mut dyn ReadAt,
    at: u32,
    limit: u32,
    auto: bool,
    cached: &[u8],
    scan: &mut Scan,
) -> Result<Option<u16>, Error> {
    let n = limit.saturating_sub(at).min(1025);
    let mut chunk = [0; 96];
    // Consecutive malformed links can overlap almost entirely. If the
    // previous range contained no ')', probe just the newly exposed suffix.
    // Any possible closer still requires checking the full nesting depth.
    let skip = scan.no_close_until.saturating_sub(at);
    if !auto && skip != 0 && (scan.ended_by_space || skip >= n) {
        return Ok(None);
    }
    let mut probe = !auto && skip != 0 && n - skip <= chunk.len() as u32;
    let mut i = if probe { skip } else { 0 };
    let mut no_close = !auto;
    let mut depth = 0;
    while i < n {
        let bytes = if i == 0 && !cached.is_empty() {
            cached
        } else {
            let size = (n - i).min(chunk.len() as u32) as usize;
            source.read_at(at + i, &mut chunk[..size])?;
            scan.read += size;
            &chunk[..size]
        };
        if probe {
            if !bytes.contains(&b')') {
                break;
            }
            probe = false;
            i = 0;
            continue;
        }
        for &c in bytes {
            if c <= 32 || c == 127 {
                if no_close {
                    scan.no_close_until = at + i;
                    scan.ended_by_space = true;
                }
                return Ok(None);
            }
            if auto && c == b'>' || !auto && c == b')' && depth == 0 {
                return Ok((i > 0).then_some(i as u16));
            }
            if !auto {
                match c {
                    b'(' => depth += 1,
                    b')' => {
                        no_close = false;
                        depth -= 1;
                    }
                    _ => (),
                }
            }
            i += 1;
        }
    }
    if no_close {
        scan.no_close_until = at + n;
        scan.ended_by_space = false;
    }
    Ok(None)
}
