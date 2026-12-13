use crate::{Backend, Error, Meta, Result, Store, digest, format::*, transaction::Upload};

// The root remembers a retired version until all its files have been reclaimed.
// Never remove a page while it may still be needed to find unreferenced blocks.
pub(crate) const RECLAIM: u8 = 1;
const REMOVE_FILES: u8 = 2;
const DISCARD: u8 = 3;
const REMOVE_STAGE: u8 = 4;
const TITLE_ONLY: u8 = 5;

/// One bit per retired serial. Re-read its manifest page after yielding so no
/// array of serials has to live alongside an in-flight upload.
#[derive(Default)]
pub(crate) struct Cursor {
    retired: u32,
    live_doc: usize,
    live_page: u32,
    protected: u32,
}

const _: () = assert!(PAGE <= u32::BITS);

impl<B: Backend> Store<'_, B> {
    pub(crate) fn discarding(&self) -> bool {
        matches!(self.root[PHASE], DISCARD | REMOVE_STAGE)
    }

    /// Recover unfinished cleanup. An upload that can still be resumed is a live root.
    pub fn gc(&mut self) -> Result<u32> {
        let mut removed = 0;
        while !self.collect(&mut removed)? {}
        Ok(removed)
    }

    /// One retired page, at most three live-page reads or block deletions.
    /// Only phase changes need persistent writes: after a restart scans replay
    /// from page zero and deletions are idempotent.
    pub fn gc_step(&mut self) -> Result<bool> {
        self.collect(&mut 0)
    }

    fn collect(&mut self, removed: &mut u32) -> Result<bool> {
        self.ensure_valid()?;
        let phase = self.root[PHASE];
        if phase == 0 {
            return Ok(true);
        }
        let staged = self.discarding();
        let doc = Header::read(self.root, if staged { PENDING } else { RETIRED });
        doc.validate()?;
        if matches!(phase, RECLAIM | DISCARD) {
            if self.cleanup.retired < doc.pages() {
                match self.reclaim_page(&doc, staged, removed) {
                    Ok(false) => return Ok(false),
                    Ok(true) => {}
                    // A damaged manifest cannot prove these blocks are unreferenced.
                    // Keep them. Transient I/O errors still leave the journal for retry.
                    Err(Error::Corrupt | Error::Missing) => {}
                    Err(error) => return Err(error),
                }
                self.cleanup = Cursor {
                    retired: self.cleanup.retired + 1,
                    ..Cursor::default()
                };
                if self.cleanup.retired < doc.pages() {
                    return Ok(false);
                }
            }
            self.cleanup.retired = 0;
            self.root[PHASE] = if staged { REMOVE_STAGE } else { REMOVE_FILES };
            self.persist()?;
            return Ok(false);
        }
        if phase != TITLE_ONLY {
            if self.cleanup.retired < doc.pages() {
                self.backend
                    .delete(doc.page(self.cleanup.retired).as_str())?;
                self.cleanup.retired += 1;
                // Leave the final step for the two overlay banks, title,
                // optional library marker and atomic catalogue save.
                return Ok(false);
            }
            // Both names are deterministic, including an unpublished inactive bank
            // left behind if power was lost between writing and switching the root.
            if !staged
                && !self
                    .locate(doc.meta.id)
                    .is_ok_and(|at| self.root[at + DOC_FLAGS] & OVERLAY != 0)
            {
                self.remove_overlays(doc.meta.id, 0)?;
            }
        }
        self.backend.delete(doc.title().as_str())?;
        self.cleanup = Cursor::default();
        self.hints.fill(0);
        self.root[PHASE] = 0;
        self.root[RETIRED..RETIRED + 88].fill(0);
        if staged {
            self.clear_stage();
        }
        self.page_key = None;
        self.persist()?;
        Ok(true)
    }

    /// Compare at most one page of retired serials with one live page at a time.
    /// No scan of the filesystem (limited to 96 names by the SDK) is needed.
    fn reclaim_page(&mut self, doc: &Header, staged: bool, removed: &mut u32) -> Result<bool> {
        let mut budget = 3;
        let mut serials = [0; PAGE as usize];
        let entries = self.page(doc, self.cleanup.retired, staged)?;
        for (dst, bytes) in serials.iter_mut().zip(entries.chunks_exact(ENTRY)) {
            *dst = Record::read(bytes)?.serial;
        }

        let n = self.len();
        let protect_stage = !staged && word(self.root, PENDING) != 0;
        while self.cleanup.live_doc < n + usize::from(protect_stage) {
            let index = self.cleanup.live_doc;
            let pending = index == n;
            let active = Header::read(self.root, if pending { PENDING } else { slot(index) });
            while self.cleanup.live_page < active.pages() {
                if budget == 0 {
                    return Ok(false);
                }
                budget -= 1;
                let mut protected = self.cleanup.protected;
                let entries = self.page(&active, self.cleanup.live_page, pending)?;
                for bytes in entries.chunks_exact(ENTRY) {
                    let serial = Record::read(bytes)?.serial;
                    for (i, &candidate) in serials.iter().enumerate() {
                        if candidate == serial {
                            protected |= 1 << i;
                        }
                    }
                }
                self.cleanup.protected = protected;
                self.cleanup.live_page += 1;
            }
            self.cleanup.live_page = 0;
            self.cleanup.live_doc += 1;
        }

        for (i, &serial) in serials.iter().enumerate() {
            if serial != 0
                && self.cleanup.protected & (1 << i) == 0
                && !serials[..i].contains(&serial)
            {
                if budget == 0 {
                    return Ok(false);
                }
                budget -= 1;
                self.backend.delete(Name::data(serial).as_str())?;
                self.cleanup.protected |= 1 << i;
                *removed += 1;
            }
        }
        Ok(true)
    }

    pub(crate) fn clear_stage(&mut self) {
        self.upload = Upload::default();
        self.root[POLICY..LAST_TX].fill(0);
        self.root[EXPECT_PATCH..=EXPECT_FORMAT].fill(0);
        self.root[TAIL..CHECK].fill(0);
        put(self.root, END, 0);
        self.root[UNFINISHED] = 0;
    }

    pub fn abort(&mut self) -> Result<()> {
        self.gc()?;
        self.abort_deferred()?;
        self.gc()?;
        Ok(())
    }

    /// Durably cancel the stage without scanning its blocks. Use gc_step before
    /// beginning a new transaction. Repeating an interrupted abort is harmless.
    pub fn abort_deferred(&mut self) -> Result<()> {
        self.ensure_valid()?;
        if word(self.root, PENDING) == 0 || self.discarding() {
            return Ok(());
        }
        if self.root[PHASE] != 0 {
            return Err(Error::Busy);
        }
        self.upload = Upload::default();
        self.root[PHASE] = DISCARD;
        if let Err(error) = self.persist() {
            self.ensure_valid()?;
            if self.root[PHASE] != 0 || !matches!(error, Error::NoSpace | Error::Io) {
                return Err(error);
            }
            // A full filesystem may lack space even for the temporary root
            // used by save. Undo just the private writes made after the last
            // successful save. The active files are never candidates.
            self.release_private_files()?;
            self.root[PHASE] = DISCARD;
            self.persist()?;
        }
        Ok(())
    }

    fn release_private_files(&mut self) -> Result<()> {
        let doc = Header::read(self.root, PENDING);
        doc.validate()?;
        if self.root[UNFINISHED] == 1 && doc.meta.blocks > 0 {
            let last = self.record(&doc, doc.meta.blocks - 1, true)?;
            if last.serial.checked_add(1) != Some(word(self.root, NEXT_SERIAL)) {
                return Err(Error::Corrupt);
            }
            self.backend.delete(Name::data(last.serial).as_str())?;
        }
        if doc.pages() > 0 {
            self.backend.delete(doc.page(doc.pages() - 1).as_str())?;
        }
        self.backend.delete(doc.title().as_str())
    }

    /// Cleanup finishes automatically. A resumable upload needs a client decision.
    pub fn has_pending_update(&self, id: u32) -> bool {
        id != 0 && word(self.root, PENDING) == id && !self.discarding()
    }

    pub(crate) fn prepare_edit(&self, id: u32) -> Result<()> {
        // A pending update already owns the inactive title and manifest banks.
        if self.root[PHASE] != 0 || self.has_pending_update(id) {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub fn delete(&mut self, id: u32, version: u32) -> Result<()> {
        self.gc()?;
        self.delete_deferred(id, version)?;
        // The atomic switch has succeeded. Replaying a failed cleanup is safe.
        let _ = self.gc();
        Ok(())
    }

    /// Publish the deletion now. Use gc_step to reclaim files during idle frames.
    pub fn delete_deferred(&mut self, id: u32, version: u32) -> Result<()> {
        let doc = self.checked(id, version)?;
        self.prepare_edit(id)?;
        let at = self.locate(id)?;
        let n = self.len() - 1;
        self.root.copy_within(at + REC..slot(n + 1), at);
        self.root[slot(n)..slot(n + 1)].fill(0);
        put(self.root, COUNT, n as u32);
        doc.write(self.root, RETIRED);
        self.root[PHASE] = RECLAIM;
        self.persist()
    }

    pub fn rename(&mut self, id: u32, version: u32, title: &str) -> Result<Meta> {
        let old = self.checked(id, version)?;
        crate::validate_title(title)?;
        let mut next = old;
        next.title_bank ^= 1;
        next.meta.title_bytes = title.len() as u16;
        next.title_hash = digest(title.as_bytes());
        next.meta.version = version.checked_add(1).ok_or(Error::Conflict)?;

        self.prepare_edit(id)?;
        // Journal the replacement before creating it, then retire the previous title.
        let at = self.locate(id)?;
        next.write(self.root, RETIRED);
        self.root[PHASE] = TITLE_ONLY;
        self.persist()?;
        self.write_title(&next, title)?;
        next.write(self.root, at);
        old.write(self.root, RETIRED);
        self.persist()?;
        let _ = self.gc();
        Ok(next.meta)
    }
}
