use crate::{
    Backend, Block, Catalogue, Error, MAX_BLOCK, MAX_DOCS, Meta, Progress, ReadingState, Result,
    Snapshot, Store, backend::FILE_CHUNK, digest, format::*, gc::RECLAIM, verify::Verifier,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum OverlayPolicy {
    /// Keep edits on a same-base repair. Reject a different base with pending edits.
    #[default]
    Preserve = 0,
    /// The sender has verified the new bytes are exactly the effective document.
    /// Keep byte anchors, discard the now redundant overlay.
    Materialize = 1,
    /// Explicitly discard edits when publishing the replacement.
    Replace = 2,
}

#[derive(Clone, Copy, Debug)]
pub struct WriteRequest<'a> {
    pub tx: u64,
    pub expected: Snapshot,
    pub title: &'a str,
    pub len: u32,
    pub hash: [u8; 32],
    pub policy: OverlayPolicy,
    pub markdown: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxStatus {
    Unknown,
    Staged(u32),
    Committed(u32),
    Conflict,
}

fn tx_id(root: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(root[at..at + 8].try_into().unwrap())
}

#[derive(Default)]
pub(crate) struct Upload {
    resuming: bool,
    started: bool,
    completed: u32,
    position: u32,
    incoming: Option<Record>,
    received: usize,
    verifier: Verifier,
}

impl<B: Backend> Store<'_, B> {
    pub(crate) fn write_title(&mut self, doc: &Header, title: &str) -> Result<()> {
        self.backend
            .write(doc.title().as_str(), title.as_bytes(), false)?;
        self.load_title(doc)?;
        Ok(())
    }

    /// Blocking local helper. Sync clients should use begin_write and resume_step.
    pub fn begin(
        &mut self,
        id: u32,
        version: u32,
        title: &str,
        len: u32,
        hash: [u8; 32],
    ) -> Result<u32> {
        let expected = if id == 0 && version == 0 {
            Snapshot::default()
        } else {
            self.checked(id, version)?;
            self.snapshot(id)?
        };
        let req = WriteRequest {
            tx: 0,
            expected,
            title,
            len,
            hash,
            policy: OverlayPolicy::Preserve,
            markdown: None,
        };
        let assigned = self.stage(req)?;
        loop {
            match self.resume_step() {
                Ok(true) => return Ok(assigned),
                Ok(false) => {}
                Err(Error::Missing | Error::Corrupt | Error::Invalid) => {
                    self.abort()?;
                    let fresh = self.stage(req)?;
                    self.resume_step()?;
                    return Ok(fresh);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Start or reopen a request. Updates use the published title; renaming is
    /// a separate edit. Call resume_step until it returns true before offer.
    /// Busy means cleanup must finish or another request needs explicit abort.
    pub fn begin_write(&mut self, req: WriteRequest<'_>) -> Result<u32> {
        self.ensure_valid()?;
        if req.tx == 0 {
            return Err(Error::Invalid);
        }
        if tx_id(self.root, LAST_TX) == req.tx {
            return Err(Error::Conflict);
        }
        self.stage(req)
    }

    fn stage(&mut self, req: WriteRequest<'_>) -> Result<u32> {
        let WriteRequest {
            tx,
            expected,
            title,
            len,
            hash,
            policy,
            markdown,
        } = req;
        crate::validate_title(title)?;
        // Opening an empty library and the first sync can be minutes apart.
        // A legacy root that was unreadable at boot must never be replaced.
        if self.catalogue == Catalogue::New {
            self.reload()?;
            if self.catalogue != Catalogue::New {
                return Err(Error::Conflict);
            }
        }
        if tx == 0 {
            self.gc()?;
        } else if self.root[PHASE] != 0 {
            return Err(Error::Busy);
        }
        let id = expected.id;
        let title_hash = digest(title.as_bytes());
        let old = if id == 0 {
            if expected != Snapshot::default() || policy == OverlayPolicy::Materialize {
                return Err(Error::Invalid);
            }
            if self.len() >= MAX_DOCS {
                return Err(Error::NoSpace);
            }
            Header::default()
        } else {
            let old = self.header(id)?;
            if self.snapshot(id)? != expected || (tx != 0 && old.title_hash != title_hash) {
                return Err(Error::Conflict);
            }
            if policy == OverlayPolicy::Preserve
                && expected.overlay_hash.is_some()
                && hash != expected.base_hash
            {
                return Err(Error::Conflict);
            }
            if policy == OverlayPolicy::Materialize
                && (len != old.meta.len
                    || expected.overlay_hash.is_none()
                    || hash == expected.base_hash)
            {
                return Err(Error::Invalid);
            }
            old
        };
        let pending = Header::read(self.root, PENDING);
        let next_version = old.meta.version.checked_add(1).ok_or(Error::Conflict)?;
        let format = markdown.map_or(0, |enabled| 1 + u8::from(enabled));
        let expected_format = id != 0 && format != 0 && self.markdown(id)?;
        let same_tx = pending.meta.id != 0 && tx_id(self.root, PENDING_TX) == tx;
        let next = if same_tx
            && (pending.meta.id == id || id == 0)
            && pending.meta.version == next_version
            && pending.meta.len == len
            && pending.meta.hash == hash
            && pending.title_hash == title_hash
            && self.root[POLICY] == policy as u8
            && self.root[FORMAT] == format
            && self.matches_stage(expected)
        {
            pending
        } else {
            if pending.meta.id != 0 {
                if tx != 0 || tx_id(self.root, PENDING_TX) != 0 {
                    return Err(if same_tx {
                        Error::Conflict
                    } else {
                        Error::Busy
                    });
                }
                self.abort()?;
            }
            let id = if id == 0 {
                let serial = word(self.root, NEXT_ID);
                let next = serial.checked_add(1).ok_or(Error::NoSpace)?;
                put(self.root, NEXT_ID, next);
                serial
            } else {
                id
            };
            let next = Header {
                meta: Meta {
                    id,
                    version: next_version,
                    len,
                    blocks: 0,
                    title_bytes: title.len() as u16,
                    hash,
                },
                title_hash,
                title_bank: old.title_bank ^ 1,
                manifest_bank: old.manifest_bank ^ 1,
            };
            next.write(self.root, PENDING);
            self.root[PENDING_TX..PENDING_TX + 8].copy_from_slice(&tx.to_le_bytes());
            self.root[POLICY] = policy as u8;
            self.root[FORMAT] = format;
            self.root[EXPECT_FORMAT] = u8::from(expected_format);
            self.root[EXPECT_BASE..EXPECT_BASE + 32].copy_from_slice(&expected.base_hash);
            self.root[HAS_PATCH] = u8::from(expected.overlay_hash.is_some());
            if let Some(hash) = expected.overlay_hash {
                self.root[EXPECT_PATCH..EXPECT_PATCH + 32].copy_from_slice(&hash);
            }
            self.persist()?;
            next
        };

        self.upload = Upload::default();
        self.write_title(&next, title)?;
        self.upload.resuming = true;
        Ok(next.meta.id)
    }

    fn matches_stage(&self, snapshot: Snapshot) -> bool {
        self.root[EXPECT_BASE..EXPECT_BASE + 32] == snapshot.base_hash
            && (snapshot.id == 0
                || self.root[FORMAT] == 0
                || self.markdown(snapshot.id) == Ok(self.root[EXPECT_FORMAT] != 0))
            && match snapshot.overlay_hash {
                None => self.root[HAS_PATCH] == 0,
                Some(hash) => {
                    self.root[HAS_PATCH] == 1 && self.root[EXPECT_PATCH..EXPECT_PATCH + 32] == hash
                }
            }
    }

    fn check_stage(&mut self, doc: &Header) -> Result<()> {
        if doc.meta.version != 1 {
            let snapshot = self.snapshot(doc.meta.id)?;
            if !self.matches_stage(snapshot) {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }

    /// The active stage and most recent successful commit survive restart.
    pub fn tx_status(&mut self, tx: u64) -> Result<TxStatus> {
        self.ensure_valid()?;
        if tx == 0 {
            return Err(Error::Invalid);
        }
        if tx_id(self.root, LAST_TX) == tx {
            return Ok(TxStatus::Committed(word(self.root, LAST_ID)));
        }
        if tx_id(self.root, PENDING_TX) != tx || self.discarding() {
            return Ok(TxStatus::Unknown);
        }
        let doc = Header::read(self.root, PENDING);
        match self.check_stage(&doc) {
            Ok(()) => Ok(TxStatus::Staged(doc.meta.id)),
            Err(Error::Conflict) => Ok(TxStatus::Conflict),
            Err(error) => Err(error),
        }
    }

    /// Verify at most one stored block per call. The private tail may have
    /// been interrupted and can be requested again without trusting its bytes.
    pub fn resume_step(&mut self) -> Result<bool> {
        self.ensure_valid()?;
        if !self.upload.resuming || self.root[PHASE] != 0 {
            return Err(Error::Busy);
        }
        let doc = Header::read(self.root, PENDING);
        let i = self.upload.completed;
        if i < doc.meta.blocks {
            let entry = self.record(&doc, i, true)?;
            if entry.start != self.upload.position || entry.end() > doc.meta.len {
                return Err(Error::Corrupt);
            }
            match self.accept(entry) {
                Ok(()) if i + 1 < doc.meta.blocks => return Ok(false),
                Ok(()) => {}
                Err(Error::Missing | Error::Corrupt | Error::Invalid)
                    if i + 1 == doc.meta.blocks && self.root[UNFINISHED] == 1 => {}
                Err(error) => return Err(error),
            }
        }
        // Individually valid blocks may belong to a changed source file.
        if self.upload.completed == doc.meta.blocks && doc.meta.blocks != 0 {
            if self.upload.position != word(self.root, END) {
                return Err(Error::Corrupt);
            }
            if self.upload.position == doc.meta.len {
                self.upload.verifier.finish(&doc.meta.hash)?;
            }
        }
        self.check_stage(&doc)?;
        self.upload.resuming = false;
        self.upload.started = true;
        Ok(true)
    }

    pub fn staged(&self) -> u32 {
        self.upload.completed
    }

    pub fn staged_len(&self) -> u32 {
        self.upload.position
    }

    fn pending(&self) -> Result<Header> {
        self.ensure_valid()?;
        if !self.upload.started || self.root[PHASE] != 0 {
            return Err(Error::Busy);
        }
        Ok(Header::read(self.root, PENDING))
    }

    fn reuse_block(&mut self, pending: &Header, block: Block) -> Result<Option<u32>> {
        let n = self.len();
        let start = self.upload.position;
        for index in 0..=n {
            let staged = index == n;
            let doc = if staged {
                *pending
            } else {
                Header::read(self.root, slot(index))
            };
            'pages: for number in 0..doc.pages() {
                let immutable = !staged || number + 1 < doc.pages();
                let key = number | (u32::from(doc.manifest_bank) << 31);
                let hinted = immutable && !self.hints.is_empty();
                let slot = if hinted {
                    let index = doc.meta.id.wrapping_mul(37).wrapping_add(number);
                    let index = index.wrapping_add(u32::from(doc.manifest_bank) * 31);
                    let base = index as usize % (self.hints.len() / 32) * 32;
                    let hint = &self.hints[base..base + 32];
                    if word(hint, 0) == doc.meta.id
                        && word(hint, 4) == key
                        && !may_contain(hint, &block.hash)
                    {
                        continue;
                    }
                    base
                } else {
                    0
                };
                let entries = match self.page(&doc, number, staged) {
                    Ok(entries) => entries,
                    Err(Error::Corrupt | Error::Missing) if !staged => continue,
                    Err(error) => return Err(error),
                };
                let mut hint = [0; 32];
                for bytes in entries.chunks_exact(ENTRY) {
                    if word(bytes, 8) == block.len && bytes[12..] == block.hash {
                        let serial = Record::read(bytes)?.serial;
                        // Verify before journaling the reference. A damaged shared
                        // file stays untouched, even when repairing its owner.
                        match self.accept(Record { start, serial, block }) {
                            Ok(()) => return Ok(Some(serial)),
                            Err(Error::Corrupt | Error::Missing | Error::Invalid) if !staged => {
                                continue 'pages;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    if hinted {
                        mark(&mut hint, &bytes[12..]);
                    }
                }
                if hinted {
                    put(&mut hint, 0, doc.meta.id);
                    put(&mut hint, 4, key);
                    self.hints[slot..slot + 32].copy_from_slice(&hint);
                }
            }
        }
        Ok(None)
    }

    /// Returns true if an existing block was verified and appended to the manifest.
    /// For false, supply exactly block.len bytes using write.
    pub fn offer(&mut self, block: Block) -> Result<bool> {
        let mut doc = self.pending()?;
        if self.upload.incoming.is_some() {
            return Err(Error::Busy);
        }
        let start = self.upload.position;
        if block.len == 0 || block.len as usize > MAX_BLOCK || block.len > doc.meta.len - start {
            return Err(Error::Invalid);
        }
        if self.staged() != doc.meta.blocks {
            // Recover only the last *private* serial. Never rewrite a shared block.
            let entry = self.record(&doc, self.staged(), true)?;
            if self.root[UNFINISHED] != 1
                || entry.block != block
                || entry.start != start
                || entry.serial.checked_add(1) != Some(word(self.root, NEXT_SERIAL))
            {
                return Err(Error::Conflict);
            }
            self.upload.incoming = Some(entry);
            return Ok(false);
        }

        if doc.meta.blocks.is_multiple_of(PAGE) {
            self.flush_tail(&doc)?;
        }
        let found = self.reuse_block(&doc, block)?;
        let serial = found.unwrap_or_else(|| word(self.root, NEXT_SERIAL));
        let entry = Record { start, serial, block };
        if found.is_none() {
            let next = serial.checked_add(1).ok_or(Error::NoSpace)?;
            put(self.root, NEXT_SERIAL, next);
        }
        let i = (doc.meta.blocks % PAGE) as usize;
        if i == 0 {
            self.root[TAIL..CHECK].fill(0);
        }
        entry.write(&mut self.root[TAIL + i * ENTRY..]);
        doc.meta.blocks += 1;
        doc.write(self.root, PENDING);
        put(self.root, END, entry.end());
        self.root[UNFINISHED] = u8::from(found.is_none());
        self.persist()?;

        if found.is_none() {
            self.upload.incoming = Some(entry);
        }
        Ok(found.is_some())
    }

    /// The caller can supply single BLE packets or multi-packet requests. The
    /// writer combines them into full SDK-sized chunks except at block boundaries.
    pub fn write(&mut self, mut bytes: &[u8]) -> Result<()> {
        self.pending()?;
        let entry = self.upload.incoming.ok_or(Error::Invalid)?;
        if bytes.is_empty() || bytes.len() > entry.block.len as usize - self.upload.received {
            return Err(Error::Invalid);
        }
        while !bytes.is_empty() {
            let used = self.upload.received % FILE_CHUNK;
            let count = bytes.len().min(FILE_CHUNK - used);
            self.buffer[used..used + count].copy_from_slice(&bytes[..count]);
            self.upload.received += count;
            bytes = &bytes[count..];
            let last = self.upload.received == entry.block.len as usize;
            if used + count == FILE_CHUNK || last {
                let append = self.upload.received > FILE_CHUNK;
                let data = &self.buffer[..used + count];
                if let Err(e) = self
                    .backend
                    .write(Name::data(entry.serial).as_str(), data, append)
                {
                    self.upload.started = false;
                    return Err(e);
                }
            }
            if last && let Err(e) = self.accept(entry) {
                self.upload.started = false;
                return Err(e);
            }
        }
        Ok(())
    }

    fn accept(&mut self, entry: Record) -> Result<()> {
        self.page_key = None;
        self.upload
            .verifier
            .accept(&mut self.backend, entry, self.scratch)?;
        self.upload.position = entry.end();
        self.upload.completed += 1;
        self.upload.incoming = None;
        self.upload.received = 0;
        Ok(())
    }

    pub fn commit(&mut self) -> Result<Meta> {
        self.commit_with_markdown(None)
    }

    /// Publish content and rendering mode atomically. An unspecified mode
    /// preserves an existing document setting and defaults to plain for new IDs.
    pub fn commit_with_markdown(&mut self, markdown: Option<bool>) -> Result<Meta> {
        let next = self.pending()?;
        self.check_stage(&next)?;
        let tx = tx_id(self.root, PENDING_TX);
        let markdown = if tx == 0 {
            markdown
        } else {
            if markdown.is_some() {
                return Err(Error::Invalid);
            }
            match self.root[FORMAT] {
                0 => None,
                1 => Some(false),
                2 => Some(true),
                _ => return Err(Error::Corrupt),
            }
        };
        let materialize = self.root[POLICY] == OverlayPolicy::Materialize as u8;
        if self.staged_len() != next.meta.len || self.staged() != next.meta.blocks {
            return Err(Error::Invalid);
        }
        let crc = self.upload.verifier.finish(&next.meta.hash)?;
        self.load_title(&next)?;
        self.flush_tail(&next)?;

        let (at, progress, unchanged) = if next.meta.version == 1 {
            let index = self.len();
            if index >= MAX_DOCS {
                return Err(Error::NoSpace);
            }
            put(self.root, COUNT, index as u32 + 1);
            (slot(index), Progress::default(), false)
        } else {
            let old = self.checked(next.meta.id, next.meta.version - 1)?;
            let at = self.locate(next.meta.id)?;
            let progress = if materialize {
                Progress::read(self.root, at)
            } else {
                self.remap(&old, &next, at)?
            };
            old.write(self.root, RETIRED);
            self.root[PHASE] = RECLAIM;
            (at, progress, materialize || old.meta.hash == next.meta.hash)
        };
        next.write(self.root, at);
        progress.write(self.root, at);
        // A different version may retain a remapped position, but the previous
        // end is no evidence that the new text has been read to the end.
        if next.meta.version == 1 {
            self.root[at + DOC_FLAGS] = 0;
        } else if !unchanged {
            self.root[at + DOC_FLAGS] &= MARKDOWN;
        }
        if self.root[POLICY] != OverlayPolicy::Preserve as u8 {
            self.root[at + DOC_FLAGS] &= !OVERLAY;
        }
        if let Some(enabled) = markdown {
            change_markdown(self.root, at, enabled);
        }
        self.root[at + DOC_FLAGS] |= HAS_CRC;
        put(self.root, at + DOC_CRC, crc);
        if tx != 0 {
            self.root[LAST_TX..LAST_TX + 8].copy_from_slice(&tx.to_le_bytes());
            put(self.root, LAST_ID, next.meta.id);
        }
        self.clear_stage();
        self.persist()?;
        // Local blocking writes clean up here. Sync callers drive gc_step.
        if tx == 0 {
            let _ = self.gc();
        }
        Ok(next.meta)
    }

    fn remap(&mut self, old: &Header, next: &Header, at: usize) -> Result<Progress> {
        let mut progress = Progress::read(self.root, at);
        if old.meta.hash == next.meta.hash {
            return Ok(progress);
        }
        progress.restart = 0;
        // An unopened document has no reading anchor to follow into the new text.
        let position = if ReadingState::read(self.root, at) == ReadingState::New {
            None
        } else {
            self.translate(old, next, progress.byte_offset)?
        };
        progress.byte_offset = position.unwrap_or(0);
        if position.is_none() {
            progress.offset_y = 0;
        }
        let mut kept = 0;
        for i in 0..progress.count as usize {
            if let Some(offset) = self.translate(old, next, progress.bookmarks[i])?
                && !progress.bookmarks[..kept].contains(&offset)
            {
                progress.bookmarks[kept] = offset;
                kept += 1;
            }
        }
        progress.bookmarks[kept..].fill(0);
        progress.count = kept as u8;
        Ok(progress)
    }

    fn translate(&mut self, old: &Header, next: &Header, offset: u32) -> Result<Option<u32>> {
        if offset == old.meta.len {
            return Ok((offset != 0).then_some(next.meta.len));
        }
        let source = self.containing(old, offset)?;
        let mut found = None;
        for i in 0..next.meta.blocks {
            let entry = self.record(next, i, true)?;
            if entry.serial == source.serial {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(entry.start + (offset - source.start));
            }
        }
        Ok(found)
    }
}

// Each immutable page has at most 24 keys. The Bloom filter can only rule
// a page out. Every positive result still requires an exact SHA-256 match.
fn mark(hint: &mut [u8], hash: &[u8]) {
    for &byte in &hash[..3] {
        hint[8 + (byte as usize / 8) % 24] |= 1 << (byte & 7);
    }
}

fn may_contain(hint: &[u8], hash: &[u8]) -> bool {
    hash[..3]
        .iter()
        .all(|&b| hint[8 + (b as usize / 8) % 24] & (1 << (b & 7)) != 0)
}
