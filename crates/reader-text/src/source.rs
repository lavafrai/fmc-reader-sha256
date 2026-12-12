use crate::Error;

/// An immutable file. A successful read must fill the entire destination.
pub trait ReadAt {
    fn len(&self) -> u32;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error>;
}

impl ReadAt for &[u8] {
    fn len(&self) -> u32 {
        <[u8]>::len(self).min(u32::MAX as usize) as u32
    }

    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
        let start = offset as usize;
        let end = start.checked_add(dst.len()).ok_or(Error::Bounds)?;
        dst.copy_from_slice(self.get(start..end).ok_or(Error::Bounds)?);
        Ok(())
    }
}

const PAGE_BYTES: usize = 512;
const PAGE_COUNT: usize = 16;
const EMPTY: u32 = u32::MAX;

/// Saturating totals for the lifetime of a paged source. A single request
/// spanning several pages contributes one hit or miss per page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageStats {
    pub hits: u32,
    pub misses: u32,
    /// Calls to the underlying source, including failed attempts.
    pub reads: u32,
    /// Bytes returned by successful reads, including any read-ahead.
    pub bytes_read: u32,
}

/// Read-through cache. Retain the hot cmap and loca pages alongside glyf data.
pub struct Paged<'a, R> {
    source: &'a mut R,
    storage: &'a mut [u8],
    tags: [u32; PAGE_COUNT],
    order: [u8; PAGE_COUNT],
    stats: PageStats,
}

impl<'a, R: ReadAt> Paged<'a, R> {
    pub const BYTES: usize = PAGE_COUNT * PAGE_BYTES;

    pub fn new(source: &'a mut R, storage: &'a mut [u8]) -> Result<Self, Error> {
        Ok(Self {
            source,
            storage: storage.get_mut(..Self::BYTES).ok_or(Error::NoSpace)?,
            tags: [EMPTY; PAGE_COUNT],
            order: core::array::from_fn(|i| i as u8),
            stats: PageStats::default(),
        })
    }

    pub fn stats(&self) -> PageStats {
        self.stats
    }

    fn page(&mut self, base: u32) -> Result<&[u8], Error> {
        let hit = self
            .order
            .iter()
            .position(|&i| self.tags[i as usize] == base);
        let position = hit.unwrap_or(PAGE_COUNT - 1);
        let slot = self.order[position] as usize;
        let start = slot * PAGE_BYTES;
        let size = PAGE_BYTES.min((self.source.len() - base) as usize);
        let page = &mut self.storage[start..start + size];

        if hit.is_some() {
            self.stats.hits = self.stats.hits.saturating_add(1);
        } else {
            self.stats.misses = self.stats.misses.saturating_add(1);

            // Invalidate before reading, so a failed read cannot corrupt a cached page.
            self.tags[slot] = EMPTY;
            self.stats.reads = self.stats.reads.saturating_add(1);
            self.source.read_at(base, page)?;
            self.stats.bytes_read = self.stats.bytes_read.saturating_add(size as u32);
            self.tags[slot] = base;
        }

        self.order.copy_within(..position, 1);
        self.order[0] = slot as u8;
        Ok(page)
    }
}

impl<R: ReadAt> ReadAt for Paged<'_, R> {
    fn len(&self) -> u32 {
        self.source.len()
    }

    fn read_at(&mut self, mut offset: u32, mut dst: &mut [u8]) -> Result<(), Error> {
        if offset > self.len() || dst.len() > (self.len() - offset) as usize {
            return Err(Error::Bounds);
        }

        while !dst.is_empty() {
            let within = offset as usize % PAGE_BYTES;
            let page = self.page(offset - within as u32)?;
            let count = dst.len().min(page.len() - within);

            dst[..count].copy_from_slice(&page[within..within + count]);
            offset += count as u32;
            dst = &mut dst[count..];
        }

        Ok(())
    }
}
