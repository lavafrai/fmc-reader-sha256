use reader_text::{Error as TextError, ReadAt};
use sha2::{Digest, Sha256};

use crate::{Backend, Block, CacheKey, Error, Result, Store, WORK_BYTES, format::*};

pub struct Document<'s, 'a, B> {
    store: &'s mut Store<'a, B>,
    id: u32,
    len: u32,
}

impl<B: Backend> ReadAt for Document<'_, '_, B> {
    fn len(&self) -> u32 {
        self.len
    }

    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> core::result::Result<(), TextError> {
        self.store
            .read_at(self.id, offset, dst)
            .map_err(|error| match error {
                Error::Invalid => TextError::Bounds,
                _ => TextError::Io,
            })
    }
}

pub(crate) fn file_hash(name: &Name, base: &[u8], data: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(name.as_str())
        .chain_update(base)
        .chain_update(data)
        .finalize()
        .into()
}

fn data_size(doc: &Header, number: u32) -> Result<usize> {
    if number >= doc.pages() {
        return Err(Error::Corrupt);
    }
    Ok((doc.meta.blocks - number * PAGE).min(PAGE) as usize * ENTRY)
}

impl<'a, B: Backend> Store<'a, B> {
    pub fn document(&mut self, id: u32) -> Result<Document<'_, 'a, B>> {
        let len = self.meta(id)?.len;
        Ok(Document { store: self, id, len })
    }

    /// The last, possibly partial, journal page stays in the root. All published
    /// pages are immutable. Repeated adjacent requests share the scratch page.
    pub(crate) fn page(&mut self, doc: &Header, number: u32, staged: bool) -> Result<&[u8]> {
        let n = data_size(doc, number)?;
        if staged && number + 1 == doc.pages() {
            return Ok(&self.root[TAIL..TAIL + n]);
        }
        let key = CacheKey::Page(doc.meta.id, doc.meta.version, number);
        if self.page_key != Some(key) {
            self.page_key = None;
            let name = doc.page(number);
            let got = self.backend.read(name.as_str(), 0, self.scratch)?;
            // The loader may return a prefix on an I/O fault. GC must keep
            // the journal if the rest of the manifest is still on disk.
            if got < n + 32 && self.backend.file_len(name.as_str())? == n + 32 {
                return Err(Error::Io);
            }
            if got != n + 32 || file_hash(&name, &[], &self.scratch[..n]) != self.scratch[n..n + 32]
            {
                return Err(Error::Corrupt);
            }
            self.page_key = Some(key);
        }
        Ok(&self.scratch[..n])
    }

    pub(crate) fn flush_tail(&mut self, doc: &Header) -> Result<()> {
        if doc.meta.blocks == 0 {
            return Ok(());
        }
        self.page_key = None;
        let number = doc.pages() - 1;
        let name = doc.page(number);
        let n = data_size(doc, number)?;
        let tail = &self.root[TAIL..TAIL + n];
        let hash = file_hash(&name, &[], tail);
        self.scratch[..n].copy_from_slice(tail);
        self.scratch[n..n + 32].copy_from_slice(&hash);
        self.backend
            .write(name.as_str(), &self.scratch[..n + 32], false)?;
        self.page(doc, number, false)?;
        if self.scratch[..n] != self.root[TAIL..TAIL + n] {
            return Err(Error::Corrupt);
        }
        Ok(())
    }

    pub(crate) fn record(&mut self, doc: &Header, index: u32, staged: bool) -> Result<Record> {
        if index >= doc.meta.blocks {
            return Err(Error::Invalid);
        }
        let entries = self.page(doc, index / PAGE, staged)?;
        Record::read(&entries[(index % PAGE) as usize * ENTRY..])
    }

    pub fn block(&mut self, id: u32, index: u32) -> Result<Block> {
        let doc = self.header(id)?;
        Ok(self.record(&doc, index, false)?.block)
    }

    /// Binary search by prefix length. No full-document offset table is allocated.
    pub(crate) fn containing(&mut self, doc: &Header, offset: u32) -> Result<Record> {
        let mut low = 0;
        let mut high = doc.meta.blocks;
        let meta = doc.meta;
        if let Some((id, version, i, entry)) = self.current
            && id == meta.id
            && version == meta.version
        {
            if entry.contains(offset) {
                return Ok(entry);
            }
            if offset == entry.end() {
                low = i + 1;
                high = low.saturating_add(1).min(high);
            }
        }
        while low < high {
            let i = low + (high - low) / 2;
            let entry = self.record(doc, i, false)?;
            if offset < entry.start {
                high = i;
            } else if offset >= entry.end() {
                low = i + 1;
            } else {
                self.current = Some((meta.id, meta.version, i, entry));
                return Ok(entry);
            }
        }
        Err(Error::Corrupt)
    }

    /// Read immutable source bytes, matching Meta::hash and the block manifest.
    pub fn read_base_at(&mut self, id: u32, mut offset: u32, mut out: &mut [u8]) -> Result<()> {
        let doc = self.header(id)?;
        if offset > doc.meta.len || out.len() > (doc.meta.len - offset) as usize {
            return Err(Error::Invalid);
        }
        while !out.is_empty() {
            let entry = self.containing(&doc, offset)?;
            let remaining = (entry.end() - offset) as usize;
            let n = out.len().min(remaining);
            let (part, rest) = out.split_at_mut(n);
            let name = Name::data(entry.serial);
            let skip = offset - entry.start;
            // The loader skips in chunks the size of the read. Give checkbox
            // probes and short block tails a whole page. Keep ordinary reads
            // exact so the loader can continue streaming from the same file.
            if skip != 0 && n < WORK_BYTES && (n == 1 || n == remaining) {
                self.page_key = None;
                if self.backend.read(name.as_str(), skip, self.scratch)? < n {
                    return Err(Error::Corrupt);
                }
                part.copy_from_slice(&self.scratch[..n]);
            } else if self.backend.read(name.as_str(), skip, part)? != n {
                return Err(Error::Corrupt);
            }
            offset += n as u32;
            out = rest;
        }
        Ok(())
    }
}
