//! Block prefixes are consumed only at physical line boundaries. The counters
//! and fence survive a hard break. Visual wrapping keeps the current body.
use reader_text::{Engine, Error, ReadAt};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Marker {
    #[default]
    None,
    Bullet,
    Unchecked,
    Checked,
    Rule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decoration {
    pub indent: u8,
    pub quotes: u8,
    pub marker: Marker,
    pub task: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Blocks {
    // The top bit records whether the delimiter was ')' rather than '.'.
    pub numbers: [u32; 2],
    // The high bit selects '~'. Zero means outside a fenced code block.
    pub fence: u8,
    pub quotes: u8,
    pub heading: u8,
    pub continuation: Option<u8>,
}

#[derive(Default)]
pub(super) struct Prefix {
    pub consumed: usize,
    pub task: u16,
    pub quotes: u8,
    pub marker: Marker,
    pub depth: usize,
    pub number: Option<u32>,
}

const PAREN: u32 = 1 << 31;
const LIMIT: u32 = 999_999_999;

fn numeral(bytes: &[u8]) -> Option<(usize, u32)> {
    let mut value = 0;
    let mut n = 0;
    for &b in bytes.iter().take(9) {
        if !b.is_ascii_digit() {
            break;
        }
        n += 1;
        value = value * 10 + u32::from(b - b'0');
    }
    if n == 0 || !matches!(bytes.get(n..), Some([b'.' | b')', b' ' | b'\t', ..])) {
        return None;
    }
    Some((n + 2, value + if bytes[n] == b')' { PAREN } else { 0 }))
}

fn spaces(b: &[u8]) -> usize {
    b.iter().take_while(|&&c| c == b' ' || c == b'\t').count()
}

fn rule(b: &[u8]) -> bool {
    let Some(symbol @ (b'*' | b'-' | b'_')) = b.first().copied() else {
        return false;
    };
    b.iter().filter(|&&c| c == symbol).count() >= 3
        && b.iter().all(|&c| c == symbol || c == b' ' || c == b'\t')
}

impl Blocks {
    /// A bounded prefix also suffices to advance the block state on cold seeks.
    pub fn parse(&mut self, raw: &[u8], complete: bool) -> Prefix {
        self.continuation = None;
        self.heading = 0;
        self.quotes = 0;
        let mut p = Prefix::default();
        let mut pos = spaces(raw);
        let mut text = &raw[pos..];
        if pos <= 3 && matches!(text.first(), Some(b'~' | b'`')) {
            let length = text.iter().take_while(|&&c| c == text[0]).count();
            let kind = if text[0] == b'~' { 128 } else { 0 };
            let closes = self.fence != 0
                && self.fence & 128 == kind
                && length >= usize::from(self.fence & 127)
                && spaces(&text[length..]) == text.len() - length;
            if complete && (3..=127).contains(&length) && (self.fence == 0 || closes) {
                self.fence = if closes { 0 } else { kind | length as u8 };
                self.numbers = [0; 2];
                p.marker = Marker::Rule;
                p.consumed = raw.len();
                return p;
            }
        }
        if self.fence != 0 {
            return p;
        }
        while text.first() == Some(&b'>') {
            self.quotes = (self.quotes + 1).min(2);
            pos += 1 + usize::from(matches!(text.get(1), Some(b' ' | b'\t')));
            text = &raw[pos..];
            p.consumed = pos;
        }
        p.quotes = self.quotes;
        if self.quotes > 0 {
            let padding = spaces(text);
            pos += padding;
            text = &raw[pos..];
        }
        if complete && rule(text) {
            p.consumed = raw.len();
            p.marker = Marker::Rule;
            self.numbers = [0; 2];
            return p;
        }

        let depth = usize::from(self.quotes == 0 && (pos >= 2 || raw.first() == Some(&b'\t')));
        if matches!(text, [b'-' | b'*' | b'+', b' ' | b'\t', ..]) {
            self.numbers[depth..].fill(0);
            p.marker = Marker::Bullet;
            pos += 2;
            if let [b'[', mark @ (b' ' | b'x' | b'X'), b']', rest @ ..] = &raw[pos..]
                && (rest.is_empty() || spaces(rest) > 0)
            {
                p.marker = if *mark == b' ' {
                    Marker::Unchecked
                } else {
                    Marker::Checked
                };
                p.task = (pos + 1) as u16;
                pos += 3;
            }
        } else if let Some((n, ordinal)) = numeral(text) {
            let next = self.numbers[depth];
            let number = if next == 0 || (next ^ ordinal) & PAREN != 0 {
                ordinal
            } else {
                next
            };
            self.numbers[depth] = if number & !PAREN < LIMIT {
                number + 1
            } else {
                0
            };
            self.numbers[depth + 1..].fill(0);
            p.number = Some(number);
            pos += n;
        } else {
            self.numbers = [0; 2];
            let level = text.iter().take_while(|&&c| c == b'#').count();
            if (1..=6).contains(&level) && (text.len() == level || spaces(&text[level..]) > 0) {
                self.heading = level as u8;
                p.consumed = pos + level + spaces(&text[level..]);
            }
            return p;
        }
        p.depth = depth;
        p.consumed = pos + spaces(&raw[pos..]);
        p
    }
}

impl Prefix {
    pub fn place(
        &self,
        px: u16,
        engine: &mut Engine<impl ReadAt>,
        out: &mut [u8],
    ) -> Result<(Decoration, u8, usize), Error> {
        let scale = |v: u16| ((v * px + 16) / 32) as u8;
        let mut indent = scale(18 * u16::from(self.quotes) + 24 * self.depth as u16);
        let mut body = indent;
        let mut count = 0;
        if let Some(number) = self.number {
            let mut n = number & !PAREN;
            loop {
                out[count] = b'0' + (n % 10) as u8;
                count += 1;
                n /= 10;
                if n == 0 {
                    break;
                }
            }
            out[..count].reverse();
            out[count] = if number & PAREN != 0 { b')' } else { b'.' };
            out[count + 1] = b' ';
            count += 2;
            let tag = core::str::from_utf8(&out[..count]).map_err(|_| Error::Io)?;
            let width = engine.measure(tag, px)?.advance.round().clamp(0, 200) as u8;
            body = indent.saturating_add(width.max(scale(56)));
            indent = body.saturating_sub(width);
        } else if matches!(self.marker, Marker::Bullet | Marker::Checked | Marker::Unchecked) {
            indent += if self.marker == Marker::Bullet {
                scale(26)
            } else {
                42
            };
            body = indent;
        }
        Ok((
            Decoration {
                indent,
                marker: self.marker,
                task: self.task,
                quotes: self.quotes,
            },
            body,
            count,
        ))
    }
}
