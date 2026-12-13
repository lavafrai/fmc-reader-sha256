use crate::metrics::Raster;
use crate::{Error, scale};

/// Live storage usage and saturating event counters for one engine.
/// Glyph hits and misses count raster requests. Metric probes are tracked
/// separately because they never change the LRU order or populate a mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: usize,
    pub capacity: usize,
    /// Reserved entry table, excluding any initial alignment padding.
    pub metadata_bytes: usize,
    pub mask_bytes: usize,
    pub peak_mask_bytes: usize,
    pub mask_capacity: usize,
    pub peak_scratch_bytes: usize,
    pub metric_hits: u32,
    pub metric_misses: u32,
    pub hits: u32,
    pub misses: u32,
    pub evictions: u32,
    pub decompressions: u32,
    pub scales: u32,
    pub line_hits: u32,
    pub line_misses: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct GlyphKey {
    pub font_id: u32,
    pub codepoint: u32,
    pub px: u32,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Entry {
    last_use: u64,
    key: GlyphKey,
    raster: Raster,
    offset: u32,
    len: u32,
}

const _: () = assert!(size_of::<Entry>() == 8 + 12 + 20 + 4 + 4);

/// Bounded by entry count and by bytes. Entries stay in address order.
/// Eviction only moves metadata. Compact live masks when the tail runs out.
pub struct GlyphCache<'a> {
    entries: &'a mut [Entry],
    masks: &'a mut [u8],
    tail: usize,
    clock: u64,
    stats: CacheStats,
}

impl<'a> GlyphCache<'a> {
    pub const fn metadata_bytes(count: usize) -> usize {
        count.saturating_mul(size_of::<Entry>())
    }

    pub fn new(storage: &'a mut [u8], count: usize) -> Result<Self, Error> {
        if count == 0 || count > storage.len() / size_of::<Entry>() {
            return Err(Error::NoSpace);
        }

        let padding = storage.as_ptr().align_offset(align_of::<Entry>());
        let aligned = storage.get_mut(padding..).ok_or(Error::NoSpace)?;
        let (metadata, masks) = aligned
            .split_at_mut_checked(Self::metadata_bytes(count))
            .ok_or(Error::NoSpace)?;

        if masks.len() > u32::MAX as usize {
            return Err(Error::Bounds);
        }

        // SAFETY: this exclusive slice is aligned and exactly count entries
        // long. Every field is an integer or a transparent integer wrapper.
        // Every bit pattern is valid and the size assertion excludes padding.
        let entries = unsafe {
            core::slice::from_raw_parts_mut(metadata.as_mut_ptr().cast::<Entry>(), count)
        };

        let stats = CacheStats {
            capacity: count,
            metadata_bytes: size_of_val(entries),
            mask_capacity: masks.len(),
            ..CacheStats::default()
        };

        Ok(Self {
            entries,
            masks,
            tail: 0,
            clock: 0,
            stats,
        })
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    pub(crate) fn record_decompression(&mut self) {
        self.stats.decompressions = self.stats.decompressions.saturating_add(1);
    }

    pub(crate) fn record_scratch(&mut self, bytes: usize) {
        self.stats.peak_scratch_bytes = self.stats.peak_scratch_bytes.max(bytes);
    }

    pub(crate) fn record_scale(&mut self) {
        self.stats.scales = self.stats.scales.saturating_add(1);
    }

    pub(crate) fn record_line_hit(&mut self) {
        self.stats.line_hits = self.stats.line_hits.saturating_add(1);
    }

    pub(crate) fn record_line_miss(&mut self) {
        self.stats.line_misses = self.stats.line_misses.saturating_add(1);
    }

    fn index_of(&self, key: GlyphKey) -> Option<usize> {
        self.entries[..self.stats.entries]
            .iter()
            .rposition(|entry| entry.key == key)
    }

    pub(crate) fn peek(&mut self, key: GlyphKey) -> Option<Raster> {
        if let Some(index) = self.index_of(key) {
            self.stats.metric_hits = self.stats.metric_hits.saturating_add(1);
            Some(self.entries[index].raster)
        } else {
            self.stats.metric_misses = self.stats.metric_misses.saturating_add(1);
            None
        }
    }

    pub(crate) fn find(&mut self, key: GlyphKey) -> Option<usize> {
        let index = self.index_of(key);

        if let Some(index) = index {
            self.entries[index].last_use = self.tick();
            self.stats.hits = self.stats.hits.saturating_add(1);
        } else {
            self.stats.misses = self.stats.misses.saturating_add(1);
        }

        index
    }

    pub(crate) fn get(&self, index: usize) -> (Raster, &[u8]) {
        let entry = &self.entries[index];
        let start = entry.offset as usize;
        let end = start + entry.len as usize;

        (entry.raster, &self.masks[start..end])
    }

    pub(crate) fn insert(
        &mut self,
        key: GlyphKey,
        raster: Raster,
        fill: impl FnOnce(&mut [u8]) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        let size = scale::bytes(raster.width, raster.height);
        self.reserve(size)?;
        fill(&mut self.masks[self.tail..self.tail + size])?;

        let index = self.stats.entries;
        self.entries[index] = Entry {
            last_use: self.tick(),
            key,
            raster,
            offset: self.tail as u32,
            len: size as u32,
        };

        self.stats.entries += 1;
        self.stats.mask_bytes += size;
        self.stats.peak_mask_bytes = self.stats.peak_mask_bytes.max(self.stats.mask_bytes);
        self.tail += size;

        Ok(index)
    }

    fn tick(&mut self) -> u64 {
        if self.clock == u64::MAX {
            // Replace timestamps with their ranks without reordering entries.
            // All unranked timestamps are distinct and at least the next rank.
            let active = &mut self.entries[..self.stats.entries];
            for rank in 1..=active.len() as u64 {
                let oldest = active
                    .iter_mut()
                    .filter(|entry| entry.last_use >= rank)
                    .min_by_key(|entry| entry.last_use)
                    .unwrap();
                oldest.last_use = rank;
            }
            self.clock = active.len() as u64;
        }

        self.clock += 1;
        self.clock
    }

    fn reserve(&mut self, size: usize) -> Result<(), Error> {
        if size > self.masks.len() {
            return Err(Error::NoSpace);
        }

        while self.stats.entries == self.entries.len()
            || size > self.masks.len() - self.stats.mask_bytes
        {
            self.evict_oldest();
        }

        if size > self.masks.len() - self.tail {
            self.compact();
        }

        Ok(())
    }

    fn evict_oldest(&mut self) {
        let active = &mut self.entries[..self.stats.entries];
        let mut oldest = 0;

        for index in 1..active.len() {
            if active[index].last_use < active[oldest].last_use {
                oldest = index;
            }
        }

        self.stats.mask_bytes -= active[oldest].len as usize;
        active.copy_within(oldest + 1.., oldest);
        self.stats.entries -= 1;
        self.stats.evictions = self.stats.evictions.saturating_add(1);
    }

    fn compact(&mut self) {
        self.tail = 0;

        for entry in &mut self.entries[..self.stats.entries] {
            let start = entry.offset as usize;
            let size = entry.len as usize;

            if start != self.tail {
                self.masks.copy_within(start..start + size, self.tail);
                entry.offset = self.tail as u32;
            }

            self.tail += size;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/cache.rs"]
mod tests;
