use super::*;
use reader_text::{CachedLine, LineMetrics};

/// A short UI string, always truncated on a UTF-8 boundary.
pub struct Caption<const N: usize = 80> {
    data: [u8; N],
    len: usize,
}

impl<const N: usize> Caption<N> {
    pub fn new() -> Self {
        Self { data: [0; N], len: 0 }
    }

    pub fn add(&mut self, text: &str) -> &mut Self {
        let n = text.floor_char_boundary(N - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&text.as_bytes()[..n]);
        self.len += n;
        self
    }

    pub fn text(&self) -> &str {
        // Every appended value ends at a scalar boundary.
        core::str::from_utf8(&self.data[..self.len]).unwrap_or_else(|_| unreachable!())
    }

    pub fn digits(&mut self, mut n: u32, width: usize) -> &mut Self {
        let mut buf = [b'0'; 10];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] += (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let digits = &buf[i.min(10 - width)..];
        self.add(core::str::from_utf8(digits).unwrap_or_else(|_| unreachable!()))
    }

    pub fn number(&mut self, n: u32) -> &mut Self {
        self.digits(n, 1)
    }

    pub fn hex(&mut self, n: u32) -> &mut Self {
        for i in (0..8).rev() {
            if self.len == N {
                break;
            }
            self.data[self.len] = b"0123456789ABCDEF"[((n >> (4 * i)) & 15) as usize];
            self.len += 1;
        }
        self
    }

    pub fn decimal(&mut self, tenths: u32) -> &mut Self {
        self.number(tenths / 10)
            .add(locale::DECIMAL)
            .number(tenths % 10)
    }

    pub fn status(&mut self, p: &Progress, len: u32, state: ReadingState) -> &mut Self {
        if len == 0 {
            return self.add(locale::EMPTY);
        }
        match state {
            ReadingState::New => self.add(locale::NEW),
            ReadingState::Finished => self.add(locale::FINISHED),
            ReadingState::Reading if p.byte_offset == 0 && p.offset_y == 0 => {
                self.add(locale::AT_START)
            }
            ReadingState::Reading => {
                let n = percent(p.byte_offset, len);
                if n == 0 {
                    self.add(locale::BELOW_PERCENT)
                } else {
                    self.number(n).add(locale::PERCENT)
                }
            }
        }
    }

    pub fn bookmark_count(&mut self, count: u8) -> &mut Self {
        self.number(count.into())
            .add(locale::OF)
            .number(document_store::BOOKMARKS as u32)
    }

    pub fn bookmark(&mut self, offset: u32, len: u32) -> &mut Self {
        self.number(percent(offset, len))
            .add(locale::PERCENT_SEPARATOR);
        if offset < 1024 {
            return self.number(offset).add(locale::BYTES);
        }
        let (unit, suffix) = if offset < 1 << 20 {
            (1024, locale::KIB)
        } else {
            (1 << 20, locale::MIB)
        };
        let precision = match offset / unit {
            0..=99 => 100,
            100..=999 => 10,
            _ => 1,
        };
        let scaled = ((offset as u64 * precision + u64::from(unit / 2)) / u64::from(unit)) as u32;
        let mut scale = precision as u32;
        self.number(scaled / scale);
        let mut fract = scaled % scale;
        if fract > 0 {
            while fract.is_multiple_of(10) {
                scale /= 10;
                fract /= 10;
            }
            self.add(locale::DECIMAL)
                .digits(fract, if scale == 100 { 2 } else { 1 });
        }
        self.add(suffix)
    }
}

fn percent(at: u32, len: u32) -> u32 {
    (u64::from(at) * 100 / u64::from(len.max(1))) as u32
}

pub fn code(store: &Store<impl Backend>, doc: &Meta) -> Result<u32> {
    Ok(store
        .crc32(doc.id)?
        .unwrap_or_else(|| u32::from_be_bytes(doc.hash[..4].try_into().unwrap())))
}

/// Form one preview from exactly the bookmarked bytes. Only the final scalar
/// can be incomplete. Never read or allocate the whole document for a list.
pub fn snippet<'a>(
    store: &mut Store<impl Backend>,
    doc: Meta,
    offset: u32,
    buf: &'a mut [u8],
) -> &'a str {
    let len = buf.len().min(doc.len.saturating_sub(offset) as usize);
    let bytes = &mut buf[..len];
    if store.read_at(doc.id, offset, bytes).is_err() {
        return locale::READ_ERROR;
    }
    let valid = core::str::from_utf8(bytes).map_or_else(|e| e.valid_up_to(), str::len);
    let end = if store.markdown(doc.id) == Ok(true) {
        reader_layout::preview_markdown(&mut bytes[..valid])
    } else {
        valid
    };
    let text = core::str::from_utf8(&bytes[..end]).unwrap_or(locale::READ_ERROR);
    let text = text.trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t']);
    let line = text
        .split_once(['\r', '\n', '\t'])
        .map_or(text, |(first, _)| first)
        .trim_end();
    if line.is_empty() {
        locale::BLANK_LINE
    } else {
        line
    }
}

/// Check at most one visible prefix, then balance both ends in a bounded
/// scratch buffer. A 1024-byte title must not be copied onto the app stack.
pub fn fit<'a>(
    engine: &mut Engine<impl ReadAt>,
    text: &'a str,
    px: u16,
    width: i32,
    capacity: usize,
    middle: bool,
    out: &'a mut Caption<192>,
) -> Result<&'a str> {
    // Tall glyphs can fit the available width but overflow the A2 slot.
    let fits = |s: &str, metrics: LineMetrics| -> Result<bool> {
        Ok(metrics.advance.round() <= width && CachedLine::required_bytes(s, metrics)? <= capacity)
    };
    let mut count = 0;
    let mut cursor = engine.cursor(px)?;
    for (i, ch) in text.char_indices() {
        if i + ch.len_utf8() > 188 || cursor.push(ch)?.advance.round() > width {
            break;
        }
        count += 1;
        if i + ch.len_utf8() == text.len() && fits(text, cursor.metrics())? {
            return Ok(text);
        }
    }
    if text.is_empty() {
        return Ok(text);
    }
    let mut low = 0;
    let mut high = if middle { count * 2 + 1 } else { count };
    let mut best = 0;
    while low <= high {
        let n = (low + high) / 2;
        if abbreviate(text, n, middle, out) && fits(out.text(), engine.measure(out.text(), px)?)? {
            best = n;
            low = n + 1;
        } else if n == 0 {
            break;
        } else {
            high = n - 1;
        }
    }
    abbreviate(text, best, middle, out);
    Ok(out.text())
}

fn abbreviate(text: &str, count: usize, middle: bool, out: &mut Caption<192>) -> bool {
    let tail = if middle { count / 2 } else { 0 };
    let left = text
        .char_indices()
        .nth(count - tail)
        .map_or(text.len(), |(i, _)| i);
    let right = if tail == 0 {
        text.len()
    } else {
        text.char_indices()
            .rev()
            .nth(tail - 1)
            .map_or(0, |(i, _)| i)
    };
    if left >= right || left + 3 + text.len() - right > 192 {
        return false;
    }
    let (Some(head), Some(tail)) = (text.get(..left), text.get(right..)) else {
        return false;
    };
    out.len = 0;
    out.add(head.trim_end())
        .add(locale::ELLIPSIS)
        .add(tail.trim_start_matches([' ', '–', '—']));
    true
}
