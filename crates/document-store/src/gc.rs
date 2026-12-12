use crate::{Backend, Error, Meta, Result, Store, digest, format::*, transaction::Upload};

// The root remembers a retired version until all its files have been reclaimed.
// Never remove a page while it may still be needed to find unreferenced blocks.
pub(crate) const RECLAIM: u8 = 1;
const REMOVE_FILES: u8 = 2;
const DISCARD: u8 = 3;
const REMOVE_STAGE: u8 = 4;
const TITLE_ONLY: u8 = 5;

impl<B: Backend> Store<'_, B> {
    /// Recover unfinished cleanup. An upload that can still be resumed is a live root.
    pub fn gc(&mut self) -> Result<u32> {
        self.ensure_valid()?;
        let phase = self.root[PHASE];
        if phase == 0 {
            return Ok(0);
        }
        self.hints.fill(0);
        let staged = matches!(phase, DISCARD | REMOVE_STAGE);
        let doc = Header::read(self.root, if staged { PENDING } else { RETIRED });
        doc.validate()?;
        let mut removed = 0;
        if matches!(phase, RECLAIM | DISCARD) {
            for number in 0..doc.pages() {
                match self.reclaim_page(&doc, number, staged) {
                    Ok(n) => removed += n,
                    // A damaged manifest cannot prove these blocks are unreferenced.
                    // Keep them. Transient I/O errors still leave the journal for retry.
                    Err(Error::Corrupt | Error::Missing) => continue,
                    Err(error) => return Err(error),
                }
            }
            self.root[PHASE] = if staged { REMOVE_STAGE } else { REMOVE_FILES };
            self.persist()?;
        }
        if phase != TITLE_ONLY {
            for number in 0..doc.pages() {
                self.backend.delete(doc.page(number).as_str())?;
            }
        }
        self.backend.delete(doc.title().as_str())?;
        self.root[PHASE] = 0;
        self.root[RETIRED..RETIRED + 88].fill(0);
        if staged {
            self.clear_stage();
        }
        self.page_key = None;
        self.persist()?;
        Ok(removed)
    }

    /// Compare at most one page of retired serials with one live page at a time.
    /// No scan of the filesystem (limited to 96 names by the SDK) is needed.
    fn reclaim_page(&mut self, doc: &Header, number: u32, staged: bool) -> Result<u32> {
        let mut serials = [0; PAGE as usize];
        let entries = self.page(doc, number, staged)?;
        for (dst, bytes) in serials.iter_mut().zip(entries.chunks_exact(ENTRY)) {
            *dst = Record::read(bytes)?.serial;
        }

        let n = self.len();
        let protect_stage = !staged && word(self.root, PENDING) != 0;
        for index in 0..n + usize::from(protect_stage) {
            let pending = index == n;
            let active = Header::read(self.root, if pending { PENDING } else { slot(index) });
            for page in 0..active.pages() {
                let entries = self.page(&active, page, pending)?;
                for bytes in entries.chunks_exact(ENTRY) {
                    let serial = Record::read(bytes)?.serial;
                    for candidate in &mut serials {
                        if *candidate == serial {
                            *candidate = 0;
                        }
                    }
                }
            }
        }

        let mut deleted = 0;
        for (i, &serial) in serials.iter().enumerate() {
            if serial != 0 && !serials[..i].contains(&serial) {
                self.backend.delete(Name::data(serial).as_str())?;
                deleted += 1;
            }
        }
        Ok(deleted)
    }

    pub(crate) fn clear_stage(&mut self) {
        self.upload = Upload::default();
        self.root[PENDING..PENDING + 88].fill(0);
        self.root[TAIL..CHECK].fill(0);
        put(self.root, END, 0);
        self.root[UNFINISHED] = 0;
    }

    pub fn abort(&mut self) -> Result<()> {
        self.gc()?;
        if word(self.root, PENDING) != 0 {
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
            self.gc()?;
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

    fn prepare_edit(&mut self, id: u32) -> Result<()> {
        self.gc()?;
        if word(self.root, PENDING) == id {
            self.abort()?;
        }
        Ok(())
    }

    pub fn delete(&mut self, id: u32, version: u32) -> Result<()> {
        let doc = self.checked(id, version)?;
        self.prepare_edit(id)?;
        let at = self.locate(id)?;
        let n = self.len() - 1;
        self.root.copy_within(at + REC..slot(n + 1), at);
        self.root[slot(n)..slot(n + 1)].fill(0);
        put(self.root, COUNT, n as u32);
        doc.write(self.root, RETIRED);
        self.root[PHASE] = RECLAIM;
        self.persist()?;
        // The atomic switch has succeeded. Replaying a failed cleanup is safe.
        let _ = self.gc();
        Ok(())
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
