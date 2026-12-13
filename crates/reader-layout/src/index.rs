use reader_text::{Engine, Error, ReadAt};

use crate::{KEY_BYTES, Line, TextLayout};

/// One landmark per byte interval plus a ring of recent exact line starts.
/// A new layout (including changes of width or size) needs a fresh index.
pub struct Index<'a> {
    sparse: &'a mut [u32],
    recent: &'a mut [u32],
    stride: u32,
    write: usize,
}

impl<'a> Index<'a> {
    pub fn new(storage: &'a mut [u32], length: u32) -> Result<Self, Error> {
        if storage.len() < 4 {
            return Err(Error::NoSpace);
        }
        storage.fill(0);
        let (recent, sparse) = storage.split_at_mut(storage.len() / 4);
        let stride = length.div_ceil(sparse.len() as u32).max(64);
        Ok(Self { sparse, recent, stride, write: 0 })
    }

    pub fn remember(&mut self, start: u32) {
        if let Some(entry) = self.sparse.get_mut((start / self.stride) as usize)
            && (*entry == 0 || start < *entry)
        {
            *entry = start;
        }
        self.recent[self.write] = start;
        self.write = (self.write + 1) % self.recent.len();
    }

    pub fn reset(&mut self, length: u32) {
        self.recent.fill(0);
        self.sparse.fill(0);
        self.write = 0;
        self.stride = length.div_ceil(self.sparse.len() as u32).max(64);
    }

    /// To find the preceding line ask for the byte just before this one.
    pub fn seek(&self, target: u32) -> Seek {
        let recent = self
            .recent
            .iter()
            .copied()
            .filter(|&p| p <= target)
            .max()
            .unwrap_or(0);
        let end = ((target / self.stride) as usize)
            .saturating_add(1)
            .min(self.sparse.len());
        let sparse = self.sparse[..end]
            .iter()
            .rev()
            .copied()
            .find(|&p| p != 0 && p <= target);
        let start = recent.max(sparse.unwrap_or(0));
        Seek { target, start, scan: target }
    }
}

/// A cold seek searches backwards for a paragraph boundary, then replays
/// the exact same forward breaker from there or the nearest indexed start.
#[derive(Clone, Copy)]
pub struct Seek {
    target: u32,
    start: u32,
    scan: u32,
}

impl Seek {
    pub fn offset(&self) -> u32 {
        self.start
    }

    /// Byte-equivalent progress across the backward scan and forward replay.
    pub fn progress_offset(&self) -> u32 {
        self.start + (self.target - self.scan.max(self.start)) / 2
    }

    /// At most one bounded backwards read or one forward line per step.
    pub fn step(
        &mut self,
        index: &mut Index,
        layout: TextLayout,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        key: &mut [u8; KEY_BYTES],
    ) -> Result<Option<u32>, Error> {
        if self.start == self.target && self.target < source.len() {
            return Ok(Some(self.start));
        }
        let row = self.step_line(index, layout, engine, source, key, usize::MAX)?;
        Ok(row.map(|(line, _)| {
            index.remember(line.start);
            line.start
        }))
    }

    /// Replay with the same slot limit as forward layout. The final row is
    /// ready for rasterization without reading and measuring it a second time.
    pub fn step_line<'a>(
        &mut self,
        index: &mut Index,
        layout: TextLayout,
        engine: &mut Engine<impl ReadAt>,
        source: &mut impl ReadAt,
        key: &'a mut [u8; KEY_BYTES],
        slot_bytes: usize,
    ) -> Result<Option<(Line, &'a str)>, Error> {
        if self.target >= source.len() {
            return Err(Error::Bounds);
        }
        if self.scan > self.start {
            let from = self
                .scan
                .saturating_sub(KEY_BYTES as u32 - 1)
                .max(self.start);
            let len = (self.scan - from) as usize;
            source.read_at(from, &mut key[..=len])?;
            for i in (0..len).rev() {
                if key[i] == b'\n' || (key[i] == b'\r' && key[i + 1] != b'\n') {
                    self.start = from + i as u32 + 1;
                    break;
                }
            }
            self.scan = from;
            return Ok(None);
        }

        let (line, text) = layout
            .line_in(engine, source, self.start, key, slot_bytes)?
            .ok_or(Error::Bounds)?;
        if line.next > self.target {
            return Ok(Some((line, text)));
        }
        index.remember(line.start);
        self.start = line.next;
        Ok(None)
    }
}

impl Index<'_> {
    /// In Markdown mode use the same arena for four-word parser checkpoints.
    /// The plain-text index is discarded whenever the caller changes mode.
    pub fn remember_markdown(&mut self, state: &crate::Markdown) {
        let Some(record) = state.checkpoint() else {
            return;
        };
        if state.offset == 0 {
            return;
        }
        let n = self.recent.len() / 4;
        if n > 0 {
            let i = (self.write % n) * 4;
            self.recent[i..i + 4].copy_from_slice(&record);
            self.write = (self.write + 1) % n;
        }
        let i = (state.offset / self.stride / 4) as usize * 4;
        if let Some(slot) = self.sparse.get_mut(i..i + 4)
            && (slot[0] == 0 || slot[0] > state.offset)
        {
            slot.copy_from_slice(&record)
        }
    }

    pub fn markdown(&self, target: u32) -> crate::Markdown {
        self.recent
            .chunks_exact(4)
            .chain(self.sparse.chunks_exact(4))
            .filter(|r| r[0] != 0 && r[0] <= target)
            .max_by_key(|r| r[0])
            .map(crate::Markdown::restore)
            .unwrap_or_default()
    }
}
