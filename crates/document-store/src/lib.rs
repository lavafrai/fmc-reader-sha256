#![no_std]
#![forbid(unsafe_code)]
//! A bounded, single-writer content-addressed store on top of a small atomic root.
//! The root format lives in `format` and per-document block lists in `manifest`.

#[cfg(any(test, all(feature = "std", not(target_os = "none"))))]
extern crate std;

mod backend;
mod chunk;
mod format;
mod gc;
mod manifest;
mod overlay;
mod transaction;
mod verify;

pub use backend::Backend;
#[cfg(any(test, all(feature = "std", not(target_os = "none"))))]
pub use backend::memory::Ram;
pub use chunk::{MAX_BLOCK, MIN_BLOCK, TARGET_BLOCK, chunks, digest};
pub use manifest::Document;
pub use overlay::{MAX_PATCHES, Snapshot};
pub use transaction::{OverlayPolicy, TxStatus, WriteRequest};
pub use verify::crc32;

use format::*;
use transaction::Upload;

#[cfg(test)]
#[path = "../tests/host/mod.rs"]
mod tests;

pub const MAX_DOCS: usize = 16;
pub const BOOKMARKS: usize = 16;
pub const TITLE_MAX: usize = 1024;
const WORK_BYTES: usize = 2048;
const MARKER: &str = "library";
pub const STORE_BYTES: usize = ROOT_LEN + 2 * WORK_BYTES;
/// Two additional KiB cache negative membership checks for manifest pages.
pub const FAST_STORE_BYTES: usize = STORE_BYTES + 2048;

pub type Result<T> = core::result::Result<T, Error>;

/// Apply the same title rules on the sender and when committing a new name.
pub fn validate_title(title: &str) -> Result<()> {
    if title.len() > TITLE_MAX || title.trim().is_empty() || title.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Io,
    NoSpace,
    PatchLimit,
    Corrupt,
    Invalid,
    Missing,
    Conflict,
    Busy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub id: u32,
    pub version: u32,
    pub len: u32,
    pub blocks: u32,
    pub title_bytes: u16,
    /// SHA-256 of the entire original document (including its BOM, if any).
    pub hash: [u8; 32],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub len: u32,
    pub hash: [u8; 32],
}

/// Display state saved together with the local reading position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ReadingState {
    #[default]
    New = 1,
    Reading = 2,
    Finished = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub byte_offset: u32,
    /// An earlier line boundary for restoring this viewport at the same text size.
    pub restart: u32,
    /// Raw signed Q16.16 local vertical displacement.
    pub offset_y: i32,
    pub px: u16,
    pub count: u8,
    pub bookmarks: [u32; BOOKMARKS],
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            byte_offset: 0,
            restart: 0,
            offset_y: 0,
            px: 32,
            count: 0,
            bookmarks: [0; BOOKMARKS],
        }
    }
}

#[derive(PartialEq, Eq)]
enum Catalogue {
    New,
    Stored,
    DeferMarker,
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CacheKey {
    Page(u32, u32, u32),
    Overlay(u32, usize),
}

pub struct Store<'a, B> {
    backend: B,
    root: &'a mut [u8; ROOT_LEN],
    scratch: &'a mut [u8; WORK_BYTES],
    buffer: &'a mut [u8; WORK_BYTES],
    hints: &'a mut [u8],
    upload: Upload,
    // Preserve sequential SDK reads across small client requests.
    current: Option<(u32, u32, u32, Record)>,
    page_key: Option<CacheKey>,
    cleanup: gc::Cursor,
    catalogue: Catalogue,
}

impl<'a, B: Backend> Store<'a, B> {
    pub fn open(backend: B, memory: &'a mut [u8]) -> Result<Self> {
        let (memory, extra) = memory
            .split_at_mut_checked(STORE_BYTES)
            .ok_or(Error::NoSpace)?;
        let hint_bytes = extra.len().min(2048) / 32 * 32;
        let hints = &mut extra[..hint_bytes];
        // The size check above covers all three arrays. Keeping their lengths
        // static also avoids repeating bounds checks on fixed root offsets.
        let (root, work) = memory.split_first_chunk_mut::<ROOT_LEN>().unwrap();
        let (scratch, buffer) = work.split_first_chunk_mut::<WORK_BYTES>().unwrap();
        let buffer = buffer.first_chunk_mut::<WORK_BYTES>().unwrap();
        let mut store = Self {
            backend,
            root,
            scratch,
            buffer,
            hints,
            upload: Upload::default(),
            current: None,
            page_key: None,
            cleanup: gc::Cursor::default(),
            catalogue: Catalogue::New,
        };
        store.reload()?;
        Ok(store)
    }

    pub fn into_backend(self) -> B {
        self.backend
    }

    fn reload(&mut self) -> Result<()> {
        let fresh = self.catalogue == Catalogue::New;
        self.catalogue = Catalogue::Invalid;
        self.hints.fill(0);
        self.current = None;
        self.page_key = None;
        self.cleanup = gc::Cursor::default();
        self.upload = Upload::default();
        self.root.fill(0);
        let n = self.backend.load(self.root)?;
        // A missing root after a failed save must never reset live IDs to one.
        if n == 0 && fresh {
            // Confirm the backend's empty-slot result before assigning IDs.
            if self.backend.load(self.root)? != 0 {
                return Err(Error::Corrupt);
            }
            self.root[..4].copy_from_slice(MAGIC);
            put(self.root, NEXT_ID, 1);
            put(self.root, NEXT_SERIAL, 1);
            self.catalogue = Catalogue::New;
            return Ok(());
        }
        if n != ROOT_LEN
            || &self.root[..4] != MAGIC
            || digest(&self.root[..CHECK]) != self.root[CHECK..ROOT_LEN]
            || word(self.root, COUNT) as usize > MAX_DOCS
            || word(self.root, NEXT_ID) == 0
            || word(self.root, NEXT_SERIAL) == 0
        {
            return Err(Error::Corrupt);
        }
        for i in 0..word(self.root, COUNT) as usize {
            let at = slot(i);
            let doc = Header::read(self.root, at);
            doc.validate()?;
            if self.root[at + DOC_FLAGS] & OVERLAY == OVERLAY {
                return Err(Error::Corrupt);
            }
            Progress::read(self.root, at)
                .validate(doc.meta.len)
                .map_err(|_| Error::Corrupt)?;
        }
        for at in [PENDING, RETIRED] {
            if word(self.root, at) != 0 {
                Header::read(self.root, at).validate()?;
            }
        }
        self.catalogue = Catalogue::Stored;
        Ok(())
    }

    /// The caller has already made its changes in the arena. Never continue with a
    /// speculative root if a save fails, even if the failure occurred after publication.
    fn persist(&mut self) -> Result<()> {
        self.ensure_valid()?;
        if let Err(e) = self.write_catalogue() {
            self.reload()?;
            self.reclaim_inactive_overlays();
            // A new marker can take the last directory entry needed by the
            // temporary catalogue. Retry without it only if publication failed.
            if self.catalogue == Catalogue::Stored && self.root[HAS_MARKER] == 0 {
                let _ = self.backend.delete(MARKER);
                self.catalogue = Catalogue::DeferMarker;
            }
            return Err(e);
        }
        self.catalogue = Catalogue::Stored;
        Ok(())
    }

    fn write_catalogue(&mut self) -> Result<()> {
        // The first save only reserves an upload ID. Wait for that journal
        // to exist before creating any files, so an interrupted first save
        // cannot leave an orphan marker. Legacy roots migrate on first write.
        if self.is_empty() && word(self.root, PENDING) == 0 && self.root[PHASE] == 0 {
            self.backend.delete(MARKER)?;
            self.root[HAS_MARKER] = 0;
        } else if self.catalogue == Catalogue::Stored
            && self.root[HAS_MARKER] == 0
            && self.root[PHASE] == 0
        {
            // Presence alone is enough. Never spend the last data block on
            // migration. A full directory may still need room for a new entry.
            match self.backend.write(MARKER, &[], false) {
                Ok(()) => self.root[HAS_MARKER] = 1,
                Err(Error::NoSpace) => {} // Retry after cleanup on a later save.
                Err(error) => return Err(error),
            }
        }
        let hash = digest(&self.root[..CHECK]);
        self.root[CHECK..ROOT_LEN].copy_from_slice(&hash);
        self.backend.save(self.root)
    }

    fn ensure_valid(&self) -> Result<()> {
        if self.catalogue == Catalogue::Invalid {
            Err(Error::Io)
        } else {
            Ok(())
        }
    }

    /// A failed save followed by a failed reload leaves the catalogue
    /// unavailable until reopen. Never publish that state as an empty list.
    pub fn try_len(&self) -> Result<usize> {
        self.ensure_valid()?;
        Ok(word(self.root, COUNT) as usize)
    }

    /// Number of accessible rows for iteration. Use try_len for user-visible counts.
    pub fn len(&self) -> usize {
        self.try_len().unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn at(&self, index: usize) -> Result<Meta> {
        if index >= self.try_len()? {
            return Err(Error::Missing);
        }
        Ok(Header::read(self.root, slot(index)).meta)
    }

    fn locate(&self, id: u32) -> Result<usize> {
        (0..self.try_len()?)
            .map(slot)
            .find(|&at| word(self.root, at) == id)
            .ok_or(Error::Missing)
    }

    fn header(&self, id: u32) -> Result<Header> {
        Ok(Header::read(self.root, self.locate(id)?))
    }

    pub fn meta(&self, id: u32) -> Result<Meta> {
        Ok(self.header(id)?.meta)
    }

    pub fn title_hash(&self, id: u32) -> Result<[u8; 32]> {
        Ok(self.header(id)?.title_hash)
    }

    fn checked(&self, id: u32, version: u32) -> Result<Header> {
        let doc = self.header(id)?;
        if doc.meta.version != version {
            return Err(Error::Conflict);
        }
        Ok(doc)
    }

    fn load_title(&mut self, doc: &Header) -> Result<&str> {
        self.page_key = None;
        let len = doc.meta.title_bytes as usize;
        let got = self.backend.read(doc.title().as_str(), 0, self.scratch)?;
        if got != len || digest(&self.scratch[..len]) != doc.title_hash {
            return Err(Error::Corrupt);
        }
        core::str::from_utf8(&self.scratch[..len]).map_err(|_| Error::Corrupt)
    }

    /// Short buffers get the longest complete UTF-8 prefix that fits.
    pub fn title<'b>(&mut self, id: u32, out: &'b mut [u8]) -> Result<&'b str> {
        let title = self.load_title(&self.header(id)?)?;
        let n = title.floor_char_boundary(out.len());
        out[..n].copy_from_slice(&title.as_bytes()[..n]);
        core::str::from_utf8(&out[..n]).map_err(|_| Error::Corrupt)
    }

    pub fn progress(&self, id: u32) -> Result<Progress> {
        Ok(Progress::read(self.root, self.locate(id)?))
    }

    /// CRC-32/ISO-HDLC over the original file. Older documents have no stored CRC.
    /// This reads only the in-memory catalogue, including for large documents.
    pub fn crc32(&self, id: u32) -> Result<Option<u32>> {
        let at = self.locate(id)?;
        Ok((self.root[at + DOC_FLAGS] & HAS_CRC != 0).then(|| word(self.root, at + DOC_CRC)))
    }

    pub fn reading_state(&self, id: u32) -> Result<ReadingState> {
        Ok(ReadingState::read(self.root, self.locate(id)?))
    }

    /// Old FMR3 documents default to plain text. The display mode is independent
    /// of the document title, revision, content hash and bookmarks.
    pub fn markdown(&self, id: u32) -> Result<bool> {
        Ok(self.root[self.locate(id)? + DOC_FLAGS] & MARKDOWN != 0)
    }

    pub fn set_markdown(&mut self, id: u32, enabled: bool) -> Result<()> {
        let at = self.locate(id)?;
        if change_markdown(self.root, at, enabled) {
            self.persist()?;
        }
        Ok(())
    }

    pub fn save_progress(&mut self, id: u32, progress: &Progress) -> Result<()> {
        if self.progress(id)? == *progress {
            return Ok(());
        }
        self.save_reading(id, progress, ReadingState::Reading)
    }

    /// Publish position, bookmarks and display state in one atomic root save.
    pub fn save_reading(
        &mut self,
        id: u32,
        progress: &Progress,
        state: ReadingState,
    ) -> Result<()> {
        let at = self.locate(id)?;
        progress.validate(word(self.root, at + 8))?;
        if Progress::read(self.root, at) == *progress && ReadingState::read(self.root, at) == state
        {
            return Ok(());
        }
        progress.write(self.root, at);
        state.write(self.root, at);
        self.persist()
    }
}
