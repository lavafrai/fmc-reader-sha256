use crate::{
    Backend, CacheKey, Error, Meta, Result, Store, backend::FILE_CHUNK, digest, format::*,
    manifest::file_hash,
};

const PATCH: usize = 5;
const A: u8 = 0x10;
const B: u8 = 0x20;
/// One SDK write, including the checksum. Entries equal to the base cost nothing.
pub const MAX_PATCHES: usize = (FILE_CHUNK - 32) / PATCH;

/// Content identity, independent of title, display mode and reading position.
/// The default value represents creation of a new document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub id: u32,
    pub base_hash: [u8; 32],
    pub overlay_hash: Option<[u8; 32]>,
}

fn lower_bound(bytes: &[u8], offset: u32) -> usize {
    bytes
        .as_chunks::<PATCH>()
        .0
        .partition_point(|entry| word(entry, 0) < offset)
        * PATCH
}

fn valid_entries(bytes: &[u8], len: u32) -> bool {
    let mut min = 0;
    for entry in bytes.chunks_exact(PATCH) {
        let pos = word(entry, 0);
        if pos < min || pos >= len || !entry[4].is_ascii() {
            return false;
        }
        min = pos + 1;
    }
    true
}

fn verified_size(doc: &Meta, name: &Name, raw: &[u8]) -> Option<usize> {
    let n = raw.len().checked_sub(32)?;
    if n == 0 || !n.is_multiple_of(PATCH) || raw.len() > FILE_CHUNK {
        return None;
    }
    let (entries, checksum) = raw.split_at(n);
    (file_hash(name, &doc.hash, entries) == checksum && valid_entries(entries, doc.len))
        .then_some(n)
}

// The loader can return a prefix on I/O failure. In any longer valid file,
// at least one more entry must fit before the checksum. Even 37 bytes can
// be the start of a 42-byte file. Never discard such a bank on suspicion.
fn possible_prefix(raw: &[u8], len: u32) -> bool {
    if raw.len() < PATCH + 32 {
        return true;
    }
    let next = ((raw.len() - 32) / PATCH + 1) * PATCH;
    next <= MAX_PATCHES * PATCH && valid_entries(&raw[..next], len)
}

impl<T: Backend> Store<'_, T> {
    pub fn snapshot(&mut self, id: u32) -> Result<Snapshot> {
        let base_hash = self.meta(id)?.hash;
        let bytes = self.overlay(id)?;
        let overlay_hash = (!bytes.is_empty()).then(|| digest(bytes));
        Ok(Snapshot { id, base_hash, overlay_hash })
    }

    /// Canonical wire form: strictly ascending (offset LE32, ASCII byte) pairs.
    /// The private file checksum also binds the bank, document and original base.
    pub fn overlay(&mut self, id: u32) -> Result<&[u8]> {
        let at = self.locate(id)?;
        let bank = self.root[at + DOC_FLAGS] & OVERLAY;
        if bank == 0 {
            return Ok(&[]);
        }
        let n = match self.page_key {
            Some(CacheKey::Overlay(key, n)) if key == id => n,
            _ => self.load_overlay(at, bank)?,
        };
        Ok(&self.scratch[..n])
    }

    fn read_bank(&mut self, name: &Name) -> Result<&[u8]> {
        self.page_key = None;
        let got = self.backend.read(name.as_str(), 0, self.scratch)?;
        self.scratch.get(..got).ok_or(Error::Io)
    }

    fn load_overlay(&mut self, at: usize, bank: u8) -> Result<usize> {
        let doc = Header::read(self.root, at).meta;
        let name = Name::overlay(doc.id, bank);
        let n = verified_size(&doc, &name, self.read_bank(&name)?).ok_or(Error::Corrupt)?;
        self.page_key = Some(CacheKey::Overlay(doc.id, n));
        Ok(n)
    }

    /// Read the effective text, retaining the exact byte offsets of the source.
    pub fn read_at(&mut self, id: u32, offset: u32, out: &mut [u8]) -> Result<()> {
        self.read_base_at(id, offset, out)?;
        let bytes = self.overlay(id)?;
        if bytes.is_empty() {
            return Ok(());
        }
        for entry in bytes[lower_bound(bytes, offset)..].chunks_exact(PATCH) {
            let Some(dst) = out.get_mut((word(entry, 0) - offset) as usize) else {
                break;
            };
            *dst = entry[4];
        }
        Ok(())
    }

    /// Replace one ASCII byte. Writing the original value removes that patch.
    /// Only scratch is borrowed, so an in-flight upload keeps its partial packet.
    pub fn patch_byte(&mut self, id: u32, offset: u32, value: u8) -> Result<()> {
        self.patch(id, offset, value, false)
    }

    /// Restore the exact spelling of an originally checked [X] or [x] task.
    pub fn patch_task(&mut self, id: u32, offset: u32, value: u8) -> Result<()> {
        self.patch(id, offset, value, true)
    }

    /// Explicit recovery only. Recheck the bank on disk under the same base
    /// identity, then publish its removal before reclaiming either file.
    pub fn discard_damaged_overlay(&mut self, id: u32, base_hash: [u8; 32]) -> Result<()> {
        self.prepare_edit(id)?;
        let at = self.locate(id)?;
        let doc = Header::read(self.root, at).meta;
        let bank = self.root[at + DOC_FLAGS] & OVERLAY;
        if bank == 0 || doc.hash != base_hash {
            return Err(Error::Conflict);
        }
        let name = Name::overlay(id, bank);
        match self.read_bank(&name) {
            Ok(raw) if verified_size(&doc, &name, raw).is_some() => return Err(Error::Conflict),
            Ok(raw) if possible_prefix(raw, doc.len) => return Err(Error::Io),
            Ok(_) | Err(Error::Missing) => {}
            Err(error) => return Err(error),
        }
        self.root[at + DOC_FLAGS] &= !OVERLAY;
        self.persist()?;
        let _ = self.remove_overlays(id, 0);
        Ok(())
    }

    fn patch(&mut self, id: u32, offset: u32, mut value: u8, task: bool) -> Result<()> {
        let mut byte = [0];
        self.read_base_at(id, offset, &mut byte)?;
        let [base] = byte;
        if !value.is_ascii() || !base.is_ascii() {
            return Err(Error::Invalid);
        }
        if task {
            if !matches!(base, b' ' | b'x' | b'X') || !matches!(value, b' ' | b'x' | b'X') {
                return Err(Error::Invalid);
            }
            if base != b' ' && value != b' ' {
                value = base;
            }
        }
        let at = self.locate(id)?;
        let bank = self.root[at + DOC_FLAGS] & OVERLAY;
        let bytes = self.overlay(id)?;
        let mut n = bytes.len();
        let pos = lower_bound(bytes, offset);
        let exists = pos < n && word(bytes, pos) == offset;
        let current = if exists { bytes[pos + 4] } else { base };
        if current == value {
            return Ok(());
        }
        self.page_key = None;
        if value == base {
            self.scratch.copy_within(pos + PATCH..n, pos);
            n -= PATCH;
        } else {
            if !exists {
                if n == MAX_PATCHES * PATCH {
                    return Err(Error::PatchLimit);
                }
                self.scratch.copy_within(pos..n, pos + PATCH);
                n += PATCH;
                put(self.scratch, pos, offset);
            }
            self.scratch[pos + 4] = value;
        }

        let next = if n == 0 {
            0
        } else if bank == A {
            B
        } else {
            A
        };
        if next != 0 {
            let name = Name::overlay(id, next);
            let check = file_hash(&name, &self.meta(id)?.hash, &self.scratch[..n]);
            self.scratch[n..n + 32].copy_from_slice(&check);
            // Until publication, even a successful write followed by a failed
            // readback belongs to us. Release it before the next catalogue save.
            let written = self
                .backend
                .write(name.as_str(), &self.scratch[..n + 32], false)
                .and_then(|()| self.load_overlay(at, next));
            if written != Ok(n) || self.scratch[n..n + 32] != check {
                self.page_key = None;
                let _ = self.backend.delete(name.as_str());
                return Err(written.err().unwrap_or(Error::Corrupt));
            }
        }
        self.root[at + DOC_FLAGS] ^= bank ^ next;
        if let Err(error) = self.persist() {
            // A late save error can follow publication. persist() reloaded the
            // catalogue, so its pointer to the verified bank decides the outcome.
            if self.root[self.locate(id)? + DOC_FLAGS] & OVERLAY != next {
                return Err(error);
            }
        }
        if next == 0 {
            let _ = self.remove_overlays(id, 0);
        }
        Ok(())
    }

    // A power cut can leave an unpublished bank on disk. Only sweep after
    // reloading the authoritative catalogue on a failed save.
    pub(crate) fn reclaim_inactive_overlays(&mut self) {
        for i in 0..self.len() {
            let at = slot(i);
            let _ = self.remove_overlays(word(self.root, at), self.root[at + DOC_FLAGS] & OVERLAY);
        }
    }

    pub(crate) fn remove_overlays(&mut self, id: u32, active: u8) -> Result<()> {
        for bank in [A, B] {
            if bank != active {
                self.backend.delete(Name::overlay(id, bank).as_str())?;
            }
        }
        Ok(())
    }
}
