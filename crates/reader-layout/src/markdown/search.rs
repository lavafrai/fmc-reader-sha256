//! Streaming matcher. Offsets always refer to the unmodified UTF-8 bytes.
use super::{Blocks, Error, Inline, Input, ReadAt, Style, bom, physical};

const MAX: usize = 64;
const BUDGET: u32 = 1536;
// Only yield between symbols. Leave room for one more complete link,
// including its label, destination and a possible input window refill.
const READ_BUDGET: usize = 2048;

pub fn fold(ch: char) -> char {
    match ch {
        'А'..='Я' => char::from_u32(ch as u32 + 32).unwrap_or(ch),
        'Ё' => 'ё',
        '\t' | '\n' | '\r' => ' ',
        _ => ch.to_ascii_lowercase(),
    }
}

fn anchor_len(anchor: &str) -> usize {
    anchor
        .as_bytes()
        .iter()
        .rposition(|&b| !matches!(b, b' ' | b'-' | b'\t' | b'\r' | b'\n'))
        .map_or(0, |i| i + 1)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchStep {
    Pending,
    Found { start: u32, end: u32 },
    Missing,
}

pub struct Search {
    pattern: [char; MAX],
    failure: [u8; MAX],
    starts: [u32; MAX],
    // Scalar counts for substring search, UTF-8 byte offsets for a borrowed anchor.
    len: usize,
    matched: usize,
    write: usize,
    from: u32,
    pos: u32,
    limit: u32,
    backward: bool,
    markdown: bool,
    heading: bool,
    duplicate: u32,
    slug: usize,
    separator: bool,
    first: bool,
    blocks: Blocks,
    inline: Inline,
    found: SearchStep,
}

impl Search {
    /// The caller retains the decoded anchor and passes it to each
    /// `step_heading`. Only the byte offset into that anchor survives a yield.
    pub fn heading(fragment: &str) -> Result<Self, Error> {
        Self::compile(fragment, 0, false, true, true)
    }

    /// Find a substring in plain text or visible Markdown, starting at a UTF-8 byte offset.
    pub fn new(query: &str, from: u32, backward: bool, markdown: bool) -> Result<Self, Error> {
        Self::compile(query, from, backward, markdown, false)
    }

    // Build the large fixed-size tables in one place to avoid an extra stack copy.
    fn compile(
        query: &str,
        from: u32,
        backward: bool,
        markdown: bool,
        heading: bool,
    ) -> Result<Self, Error> {
        let mut pattern = [' '; MAX];
        let mut failure = [0; MAX];
        let mut len = 0;
        let mut slug = 0;
        let mut duplicate = 0;
        if heading {
            len = anchor_len(query);
            if let Some((base, suffix)) = query.rsplit_once('-')
                && let Ok(i @ 1..) = suffix.parse::<u32>()
            {
                slug = anchor_len(base);
                duplicate = i;
            }
        } else {
            for ch in query.chars().map(fold) {
                *pattern.get_mut(len).ok_or(Error::NoSpace)? = ch;
                len += 1;
            }
            // Plain text can run in either direction. Markdown must replay
            // forwards to distinguish a heading from text inside a code fence.
            if backward && !markdown {
                pattern[..len].reverse();
            }
            for i in 1..len {
                let mut k = failure[i - 1] as usize;
                while k > 0 && pattern[k] != pattern[i] {
                    k = failure[k - 1] as usize;
                }
                failure[i] = (k + usize::from(pattern[k] == pattern[i])) as u8;
            }
        }
        if len == 0 {
            return Err(Error::InvalidSize);
        }
        Ok(Self {
            pattern,
            failure,
            starts: [0; MAX],
            len,
            matched: 0,
            write: 0,
            from,
            pos: if backward || markdown { 0 } else { from },
            limit: 0,
            backward,
            markdown,
            heading,
            duplicate,
            slug,
            separator: false,
            first: true,
            blocks: Blocks::default(),
            inline: Inline::default(),
            found: SearchStep::Missing,
        })
    }

    /// Reuse a validated layout checkpoint from this same document.
    pub fn start_at(&mut self, checkpoint: super::Markdown) {
        if self.markdown && !self.backward && checkpoint.offset <= self.from && self.pos == 0 {
            self.pos = checkpoint.offset;
            self.blocks = checkpoint.blocks;
            self.first = self.blocks.continuation.is_none();
        }
    }

    pub fn progress(&self) -> u8 {
        (u64::from(self.pos.min(self.limit)) * 100 / u64::from(self.limit.max(1))) as u8
    }

    fn heading_matches(&mut self) -> bool {
        if self.matched == self.len {
            return true;
        }
        if self.matched == self.slug && self.slug != 0 {
            if self.duplicate == 0 {
                return true;
            }
            self.duplicate -= 1;
        }
        false
    }

    // A heading must match from its first visible character to its end.
    // Keep an offset into the original UTF-8 fragment, never a truncated key.
    fn accept_heading(&mut self, anchor: &str, ch: char, at: u32) {
        if self.blocks.heading == 0 || self.matched > self.len {
            return;
        }
        if matches!(ch, ' ' | '-') {
            self.separator = self.matched != 0;
            return;
        }
        if self.matched == 0 {
            self.starts[0] = at;
        }
        let mut offset = self.matched;
        if let Some(tail) = anchor.get(offset..) {
            for next in tail.chars() {
                let expected = fold(next);
                if matches!(expected, ' ' | '-') {
                    offset += next.len_utf8();
                    continue;
                }
                let separated = self.matched != 0 && offset != self.matched;
                if expected == ch && self.separator == separated {
                    self.matched = offset + next.len_utf8();
                    self.separator = false;
                    return;
                }
                break;
            }
        }
        self.matched = self.len + 1;
    }

    fn accept(&mut self, ch: char, at: u32) -> bool {
        self.starts[self.write] = at;
        self.write = (self.write + 1) % MAX;
        while self.matched > 0 && self.pattern[self.matched] != ch {
            self.matched = self.failure[self.matched - 1] as usize;
        }
        self.matched += usize::from(self.pattern[self.matched] == ch);
        if self.matched == self.len {
            self.matched = self.failure[self.len - 1] as usize;
            let start = self.starts[(self.write + MAX - self.len) % MAX];
            if self.backward && !self.markdown {
                self.found = SearchStep::Found {
                    start: self.limit - self.pos,
                    end: start,
                };
                return true;
            }
            self.found = SearchStep::Found { start, end: self.pos };
            return !self.backward;
        }
        false
    }

    fn reverse(&mut self, source: &mut impl ReadAt, buf: &mut [u8]) -> Result<SearchStep, Error> {
        let end = self.limit.checked_sub(self.pos).ok_or(Error::Bounds)?;
        let begin = end.saturating_sub(buf.len() as u32);
        let chunk = &mut buf[..(end - begin) as usize];
        source.read_at(begin, chunk)?;
        let skip = chunk
            .iter()
            .take(3)
            .take_while(|&&b| b & 0xc0 == 0x80)
            .count();
        // Leave an initial LF for the next chunk so that CRLF is always
        // consumed together, even exactly at a backwards read boundary.
        let skip = skip + usize::from(begin > 0 && chunk.first() == Some(&b'\n'));
        let text = core::str::from_utf8(&chunk[skip..]).map_err(|_| Error::Io)?;
        if text.is_empty() && end > 0 {
            return Err(Error::Io);
        }
        let mut chars = text.chars().rev().peekable();
        while let Some(ch) = chars.next() {
            let at = self.limit - self.pos;
            self.pos += ch.len_utf8() as u32;
            if ch == '\n' && chars.next_if_eq(&'\r').is_some() {
                self.pos += 1;
            }
            if !(self.pos == self.limit && ch == '\u{feff}') && self.accept(fold(ch), at) {
                return Ok(self.found);
            }
        }
        Ok(if begin == 0 {
            SearchStep::Missing
        } else {
            SearchStep::Pending
        })
    }

    /// One bounded pass over visible scalars. Dropping this value cancels the scan.
    pub fn step(&mut self, source: &mut impl ReadAt) -> Result<SearchStep, Error> {
        if self.heading {
            return Err(Error::InvalidSize);
        }
        self.advance(source, None)
    }

    /// Continue with the same decoded fragment supplied to `Search::heading`.
    pub fn step_heading(
        &mut self,
        source: &mut impl ReadAt,
        fragment: &str,
    ) -> Result<SearchStep, Error> {
        if !self.heading || fragment.len() < self.len {
            return Err(Error::InvalidSize);
        }
        self.advance(source, Some(fragment))
    }

    fn advance(
        &mut self,
        source: &mut impl ReadAt,
        anchor: Option<&str>,
    ) -> Result<SearchStep, Error> {
        let length = source.len();
        self.limit = if self.backward {
            self.from.min(length)
        } else {
            length
        };
        let until = self.pos.saturating_add(BUDGET);
        let mut input = Input::new();
        if self.backward && !self.markdown {
            return self.reverse(source, &mut input.bytes);
        }
        while self.pos < self.limit && self.pos < until && input.scan.read < READ_BUDGET {
            if self.first {
                let bytes = input.at(source, self.pos)?;
                let skip = bom(self.pos, bytes);
                if self.markdown {
                    let (line, sep) = physical(bytes);
                    let prefix = self
                        .blocks
                        .parse(&line[skip..], sep != 0 || bytes.len() as u32 == length - self.pos);
                    self.pos += prefix.consumed as u32;
                } else if self.pos != 0 {
                    self.pos += bytes
                        .iter()
                        .take(3)
                        .take_while(|&&b| b & 0xc0 == 0x80)
                        .count() as u32;
                }
                self.pos += skip as u32;
                self.first = false;
            }
            let style = if !self.markdown || self.blocks.fence != 0 {
                Style::CODE
            } else {
                Style::default()
            };
            if let Some(token) = self.inline.next(&mut input, source, &mut self.pos, style)? {
                let at = self.pos - token.ch.len_utf8() as u32;
                if let Some(anchor) = anchor {
                    self.accept_heading(anchor, fold(token.ch), at);
                } else if self.pos <= self.limit
                    && (self.backward || at >= self.from)
                    && self.accept(fold(token.ch), at)
                {
                    return Ok(self.found);
                }
            } else {
                if self.heading && self.heading_matches() {
                    return Ok(SearchStep::Found { start: self.starts[0], end: self.pos });
                }
                if self.heading {
                    self.matched = 0;
                }
                if self.pos >= self.limit {
                    break;
                }
                let at = self.pos;
                self.pos += if input.at(source, at)?.starts_with(b"\r\n") {
                    2
                } else {
                    1
                };
                if self.heading {
                    self.separator = false;
                } else if (self.backward || at >= self.from) && self.accept(' ', at) {
                    return Ok(self.found);
                }
                self.inline = Inline::default();
                self.first = true;
            }
        }
        if self.heading && self.pos == length && self.heading_matches() {
            return Ok(SearchStep::Found { start: self.starts[0], end: self.pos });
        }
        Ok(if self.pos >= self.limit {
            self.found
        } else {
            SearchStep::Pending
        })
    }
}
