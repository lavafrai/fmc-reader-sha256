use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::lz4::Window;
use anyhow::{Context, Result, bail, ensure};
use document_store::{Block, MAX_BLOCK, OverlayPolicy, TITLE_MAX, chunks, digest};
use document_sync::{BATCH, HISTORY, SNAPSHOT_BYTES, op};
use sha2::{Digest, Sha256};

use crate::client::{Client, Document, word, words};

pub fn title_valid(title: &str) -> Result<()> {
    ensure!(
        document_store::validate_title(title).is_ok(),
        "Title must be nonblank, at most {TITLE_MAX} UTF-8 bytes and contain no control characters"
    );
    Ok(())
}

#[derive(Default, Debug)]
pub struct Stats {
    pub metadata_match: bool,
    pub transferred: u32,
    pub payload: u64,
    pub effective_hash: [u8; 32],
    pub reused: u32,
    pub reused_blocks: u32,
    pub resumed_blocks: u32,
    pub elapsed: Duration,
    pub sent: u64,
    pub received: u64,
}

impl Stats {
    fn reused(&mut self, n: u32, resumed: bool) {
        self.reused += n;
        self.reused_blocks += 1;
        self.resumed_blocks += u32::from(resumed);
    }

    pub fn report(&self) {
        if self.metadata_match {
            eprintln!("Metadata matches. Use reader-cli verify to check the stored bytes.");
            return;
        }
        let total = self.transferred + self.reused;
        let saved = u64::from(total).saturating_sub(self.payload);
        let percent = 100 * saved / u64::from(total.max(1));
        eprintln!(
            "{} B logical, {} B data payload in {:.3} s ({:.0} B/s), {} blocks reused ({} resumed), {} B payload saved ({}%). App packets {} B sent, {} B received",
            self.transferred,
            self.payload,
            self.elapsed.as_secs_f64(),
            self.transferred as f64 / self.elapsed.as_secs_f64().max(1e-6),
            self.reused_blocks,
            self.resumed_blocks,
            saved,
            percent,
            self.sent,
            self.received
        );
    }
}

struct Progress {
    start: Instant,
    last: Instant,
    bytes: (u64, u64),
    stats: Stats,
}

impl Progress {
    fn new(client: &Client<'_>) -> Self {
        Self {
            start: Instant::now(),
            last: Instant::now(),
            bytes: (client.sent, client.received),
            stats: Stats::default(),
        }
    }

    fn update(&mut self, total: u32) {
        if self.last.elapsed() >= Duration::from_secs(1) {
            let bytes = self.stats.transferred;
            let position = bytes + self.stats.reused;
            eprintln!(
                "{position}/{total} B, {:.0} B/s",
                bytes as f64 / self.start.elapsed().as_secs_f64()
            );
            self.last = Instant::now();
        }
    }

    fn finish(mut self, client: &Client<'_>) -> Stats {
        self.stats.elapsed = self.start.elapsed();
        self.stats.sent = client.sent - self.bytes.0;
        self.stats.received = client.received - self.bytes.1;
        self.stats
    }
}

pub struct Source {
    file: File,
    len: u32,
    hash: [u8; 32],
    blocks: Vec<Block>,
    markdown_extension: bool,
    markdown: Option<bool>,
    compress: bool,
    policy: OverlayPolicy,
}

impl Source {
    /// Validate before asking for watch access. Record block hashes here so a
    /// local edit can never put a different block into a resumable transaction.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "Expected an ordinary UTF-8 file");
        let len = u32::try_from(metadata.len()).context("Document exceeds 4 GiB - 1")?;
        let mut hash = Sha256::new();
        let mut blocks = Vec::new();
        let mut bytes = vec![0; MAX_BLOCK + 3];
        let mut remaining = len as usize;
        let mut buffered = 0;
        let mut carry = 0;
        while remaining != 0 {
            let end = carry + remaining.min(MAX_BLOCK);
            file.read_exact(&mut bytes[buffered..end])?;
            let chunk = chunks(&bytes[carry..end]).next().context("Empty block")?;
            hash.update(chunk);
            blocks.push(Block {
                len: chunk.len() as u32,
                hash: digest(chunk),
            });
            remaining -= chunk.len();

            // Preserve a partial UTF-8 scalar (up to three bytes) and the
            // unused lookahead. Only the lookahead belongs to the next hash.
            let used = carry + chunk.len();
            let valid = match std::str::from_utf8(&bytes[..used]) {
                Ok(_) => used,
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                Err(_) => bail!("Document is not valid UTF-8"),
            };
            carry = used - valid;
            buffered = end - valid;
            bytes.copy_within(valid..end, 0);
        }
        ensure!(carry == 0, "Incomplete UTF-8 at end of document");
        ensure!(
            file.metadata()?.len() == u64::from(len),
            "Document changed during validation"
        );
        Ok(Self {
            file,
            len,
            hash: hash.finalize().into(),
            blocks,
            markdown_extension: path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
            }),
            markdown: None,
            compress: true,
            policy: OverlayPolicy::Preserve,
        })
    }

    /// An explicit choice also applies to an existing, byte-identical document.
    pub fn with_markdown(mut self, enabled: bool) -> Self {
        self.markdown = Some(enabled);
        self
    }

    pub fn compression(mut self, enabled: bool) -> Self {
        self.compress = enabled;
        self
    }
    pub fn overlay_policy(mut self, policy: OverlayPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn upload(
        mut self,
        client: &mut Client<'_>,
        title: &str,
        previous: Option<&Document>,
    ) -> Result<(Document, Stats)> {
        title_valid(title)?;
        if let Some(doc) = previous {
            doc.require_edits()?;
            match self.policy {
                OverlayPolicy::Preserve if doc.overlay_hash.is_some() => ensure!(
                    self.hash == doc.hash,
                    "Watch has checkbox edits. Get the effective file, then use --materialize or explicitly --replace to discard edits"
                ),
                OverlayPolicy::Materialize => self.check_materialization(client, doc)?,
                _ => {}
            }
        }
        let mut progress = Progress::new(client);
        let candidates = if let Some(doc) = previous {
            vec![doc.clone()]
        } else {
            client.list()?
        };
        for mut doc in candidates {
            if (doc.overlay_hash.is_none() || self.policy == OverlayPolicy::Preserve)
                && doc.title == title
                && doc.len == self.len
                && doc.hash == self.hash
            {
                doc.require_edits()?;
                // Approval can take a minute. Check the local file again
                // even when we can skip the entire BLE transfer.
                self.file.rewind()?;
                let mut hash = Sha256::new();
                io::copy(&mut self.file, &mut hash)?;
                ensure!(hash.finalize()[..] == self.hash, "Document changed before upload");
                ensure!(
                    client.meta(doc.id)?.snapshot() == doc.snapshot(),
                    "Content changed during upload"
                );
                if let Some(enabled) = self.markdown {
                    let mut request = words(&[doc.id]);
                    request.push(u8::from(doc.markdown));
                    request.push(u8::from(enabled));
                    client.call(op::SET_FORMAT, &request)?;
                    doc.markdown = enabled;
                }
                progress.stats.metadata_match = true;
                progress.stats.reused_blocks = doc.blocks;
                progress.stats.reused = doc.len;
                return Ok((doc, progress.finish(client)));
            }
        }
        self.send(client, title, previous, progress)
    }

    fn check_materialization(&mut self, client: &mut Client<'_>, doc: &Document) -> Result<()> {
        ensure!(self.len == doc.len, "Materialization cannot change document length");
        eprintln!("Checking downloaded text against the watch manifest and checkbox edits");
        let check = read_document(client, doc, ReadTarget::Materialize(&mut self.file))?;
        ensure!(
            self.hash == check.effective_hash,
            "Materialization requires the exact effective document from reader-cli get"
        );
        eprintln!(
            "Verified {} B in {:.3} s, {} B read from watch, {} B reused locally. App packets {} B sent, {} B received",
            doc.len,
            check.elapsed.as_secs_f64(),
            check.transferred,
            check.reused,
            check.sent,
            check.received
        );
        Ok(())
    }

    pub fn repair(self, client: &mut Client<'_>, doc: &Document) -> Result<(Document, Stats)> {
        doc.require_edits()?;
        title_valid(&doc.title)?;
        ensure!(
            self.len == doc.len && self.hash == doc.hash,
            "Repair requires the original file with matching SHA-256"
        );
        self.send(client, &doc.title, Some(doc), Progress::new(client))
    }

    fn send(
        mut self,
        client: &mut Client<'_>,
        title: &str,
        previous: Option<&Document>,
        mut progress: Progress,
    ) -> Result<(Document, Stats)> {
        let id = previous.map_or(0, |d| d.id);
        let mut begin = vec![0; 8];
        if let Some(doc) = previous {
            begin.extend(doc.snapshot());
        } else {
            begin.resize(8 + SNAPSHOT_BYTES, 0);
        }
        begin.extend(self.len.to_le_bytes());
        begin.extend(self.hash);
        begin.push(self.policy as u8);
        let mode = self
            .markdown
            .or_else(|| (id == 0 && self.markdown_extension).then_some(true));
        begin.push(mode.map_or(0, |m| 1 + u8::from(m)));
        begin.push(u8::from(mode.is_some() && previous.is_some_and(|d| d.markdown)));
        begin.extend(title.as_bytes());
        // Stable across reconnects. A repeat repair of an already committed
        // request is a new transaction, even if its payload is identical.
        let mut tx = u64::from_le_bytes(digest(&begin)[..8].try_into()?).max(1);
        match client.tx_status(tx)?.0 {
            2 => tx = tx.wrapping_add(1).max(1),
            3 => {
                bail!("Staged content changed. Inspect the document before aborting the old upload")
            }
            _ => {}
        }
        begin[..8].copy_from_slice(&tx.to_le_bytes());
        eprintln!("Transaction {tx}");
        let mut reply = client.call(op::BEGIN, &begin)?;
        loop {
            ensure!(reply.len() == 16, "Invalid transaction response");
            if word(&reply, 3) == 1 {
                break;
            }
            ensure!(
                word(&reply, 3) == 0 && word(&reply, 2) <= self.len,
                "Invalid staged data"
            );
            if progress.last.elapsed() >= Duration::from_secs(1) {
                eprintln!("Checking staged blocks, {} / {} B", word(&reply, 2), self.len);
                progress.last = Instant::now();
            }
            reply = client.call(op::RESUME, &[])?;
        }
        let (assigned, staged, staged_len) = (word(&reply, 0), word(&reply, 1), word(&reply, 2));
        ensure!(assigned != 0 && (id == 0 || assigned == id), "Wrong transaction ID");

        let mut buffer = vec![0; MAX_BLOCK];
        self.file.rewind()?;
        let mut offset = 0;
        let mut index = 0;
        for block in &self.blocks {
            let size = block.len;
            let chunk = &mut buffer[..size as usize];
            match self.file.read_exact(chunk) {
                Ok(()) if digest(chunk) == block.hash => {}
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(error) => return Err(error.into()),
            }

            if index < staged {
                progress.stats.reused(size, true);
            } else {
                if index == staged {
                    ensure!(offset == staged_len, "Resume offset differs. Use reader-cli abort");
                }
                let mut offer = words(&[index, size]);
                offer.extend_from_slice(&block.hash);
                match client.call(op::OFFER, &offer)?.as_slice() {
                    [1] => progress.stats.reused(size, false),
                    [0] => {
                        for bytes in chunk.chunks(HISTORY) {
                            let mut window = Window::new(bytes, self.compress);
                            let mut pos = 0;
                            while pos < bytes.len() {
                                let (op, n, data) = window.batch(pos);
                                client.call(op, data)?;
                                progress.stats.transferred += n as u32;
                                progress.stats.payload += data.len() as u64;
                                progress.update(self.len);
                                pos += n;
                            }
                        }
                    }
                    _ => bail!("Invalid block response"),
                }
            }
            offset += size;
            index += 1;
            progress.update(self.len);
        }

        if offset != self.len || self.file.metadata()?.len() != u64::from(self.len) {
            client
                .call(op::ABORT, &[])
                .context("Document changed. Run reader-cli abort before retrying")?;
            bail!("Document changed during upload. Retry with a stable file");
        }
        ensure!(
            staged <= index && (staged < index || staged_len == self.len),
            "Invalid resume state. Use reader-cli abort"
        );
        let mut doc = Document::from_wire(&client.call(op::COMMIT, &[])?)?;
        ensure!(
            doc.id == assigned
                && doc.len == self.len
                && doc.blocks == index
                && doc.hash == self.hash,
            "Unexpected document after commit. Check reader-cli list"
        );
        doc.title = title.to_owned();
        Ok((doc, progress.finish(client)))
    }
}

/// Read into a sibling temporary file and publish only after verifying the
/// complete content. Previously verified blocks can survive a disconnected CLI.
pub fn download(
    client: &mut Client<'_>,
    doc: &Document,
    path: &Path,
    force: bool,
) -> Result<Stats> {
    doc.require_edits()?;
    download_file(client, doc, path, force, false)
}

pub fn download_base(
    client: &mut Client<'_>,
    doc: &Document,
    path: &Path,
    force: bool,
) -> Result<Stats> {
    download_file(client, doc, path, force, true)
}

// Protect one resumable path, not its contents. resume_file replaces the
// underlying file, so a lock on the data handle would not follow its name.
struct DownloadLock {
    path: PathBuf,
    file: Option<File>,
}

impl DownloadLock {
    fn acquire(part: &Path) -> Result<Self> {
        let path = part.with_added_extension("lock");
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let file = options
            .open(&path)
            .context("Cannot reserve download. Check for another active download")?;
        #[cfg(not(windows))]
        file.try_lock().context("Download already in progress")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // A finishing process may have unlinked this inode between
            // open and try_lock. Never proceed under an obsolete lock.
            let held = file.metadata()?;
            let named = path.metadata()?;
            ensure!(
                (held.dev(), held.ino()) == (named.dev(), named.ino()),
                "Download lock replaced. Retry"
            );
        }
        ensure!(
            file.metadata()?.len() == 0 && path.symlink_metadata()?.is_file(),
            "Unexpected download lock file"
        );
        Ok(Self { path, file: Some(file) })
    }
}

impl Drop for DownloadLock {
    fn drop(&mut self) {
        // Windows denies unlink while any process holds the exclusive
        // handle. Unix requires unlinking before unlocking instead.
        if cfg!(windows) {
            drop(self.file.take());
        }
        let _ = fs::remove_file(&self.path);
    }
}

// A previous part may alias a published output. It is only a source of
// candidate blocks, and concurrent downloads may replace its name at any time.
fn resume_file(part: &Path, len: u32) -> Result<File> {
    let mut create = OpenOptions::new();
    create.create_new(true).read(true).write(true);
    match create.open(part) {
        Ok(file) => return Ok(file),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    ensure!(part.symlink_metadata()?.is_file(), "Unsafe partial file");
    let mut previous = File::open(part)?.take(u64::from(len));
    let work = part.with_added_extension(format!("{:016x}", rand::random::<u64>()));
    let mut file = create.open(&work)?;
    let copy = io::copy(&mut previous, &mut file);
    drop(previous);
    if let Err(e) = copy.and_then(|_| fs::rename(&work, part)) {
        drop(file);
        let _ = fs::remove_file(work);
        return Err(e.into());
    }
    Ok(file)
}

fn download_file(
    client: &mut Client<'_>,
    doc: &Document,
    path: &Path,
    force: bool,
    base_only: bool,
) -> Result<Stats> {
    ensure!(
        force || !path.try_exists()?,
        "Output exists. Choose a new name or pass --force"
    );
    let tag = u64::from_be_bytes(doc.hash[..8].try_into()?);
    let mode = if base_only { ".base" } else { "" };
    let part = path.with_added_extension(format!("reader-{}-{tag:016x}{mode}.part", doc.id));
    let _lock = DownloadLock::acquire(&part)?;
    let mut file = resume_file(&part, doc.len)?;
    let target = if base_only {
        ReadTarget::Base(&mut file)
    } else {
        ReadTarget::Download(&mut file)
    };
    let result = read_document(client, doc, target)?;
    file.set_len(u64::from(doc.len))?;
    file.sync_all()?;
    // Keep the resumable file throughout the transfer. Its path may now
    // belong to another session, so publish bytes from our verified handle.
    file.rewind()?;
    let work = part.with_added_extension(format!("{:016x}", rand::random::<u64>()));
    let mut output = File::create_new(&work)?;
    let publish_verified = || -> Result<()> {
        // Another local writer can even mutate the same handle's contents
        // between the last block check and the final META response.
        let mut hash = Sha256::new();
        let mut buffer = vec![0; MAX_BLOCK];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            output.write_all(&buffer[..n])?;
            hash.update(&buffer[..n]);
        }
        ensure!(
            hash.finalize()[..] == result.effective_hash,
            "Local copy failed SHA-256 verification"
        );
        output.sync_all()?;
        drop(output);
        publish(&work, path, force)
    };
    if let Err(error) = publish_verified() {
        let _ = fs::remove_file(work);
        return Err(error);
    }
    drop(file);
    let _ = fs::remove_file(part);
    Ok(result)
}

fn publish(work: &Path, path: &Path, force: bool) -> Result<()> {
    if force {
        fs::rename(work, path)?;
    } else if fs::hard_link(work, path).is_ok() {
        let _ = fs::remove_file(work);
    } else {
        // Some removable filesystems cannot hard-link. Reserve the name
        // exclusively before replacing our own empty file with verified data.
        File::create_new(path).context("Cannot reserve output without overwriting")?;
        if let Err(error) = fs::rename(work, path) {
            let _ = fs::remove_file(path);
            return Err(error.into());
        }
    }
    Ok(())
}

pub fn verify(client: &mut Client<'_>, doc: &Document) -> Result<Stats> {
    doc.require_edits()?;
    read_document(client, doc, ReadTarget::Verify).with_context(|| {
        format!(
            "If the stored data are damaged, run reader-cli update {} ORIGINAL --repair",
            doc.id
        )
    })
}

enum ReadTarget<'a> {
    Verify,
    Download(&'a mut File),
    Base(&'a mut File),
    Materialize(&'a mut File),
}

impl ReadTarget<'_> {
    fn output(&mut self) -> Option<&mut File> {
        match self {
            Self::Download(file) | Self::Base(file) => Some(file),
            Self::Verify | Self::Materialize(_) => None,
        }
    }

    fn cached(&mut self, offset: u32, data: &mut [u8], hash: [u8; 32]) -> Result<bool> {
        let file = match self {
            Self::Verify => return Ok(false),
            Self::Download(file) | Self::Base(file) | Self::Materialize(file) => file,
        };
        let start = u64::from(offset);
        if file.metadata()?.len() < start + data.len() as u64 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(data)?;
        Ok(digest(data) == hash)
    }
}

fn read_edits(client: &mut Client<'_>, doc: &Document) -> Result<Vec<u8>> {
    let Some(expected) = doc.overlay_hash else {
        return Ok(Vec::new());
    };
    let bytes = client.call(op::READ_OVERLAY, &doc.snapshot())?;
    ensure!(
        digest(&bytes) == expected && bytes.len().is_multiple_of(5) && !bytes.is_empty(),
        "Bad overlay checksum or length"
    );
    let mut previous = None;
    for patch in bytes.chunks_exact(5) {
        let at = word(patch, 0);
        ensure!(
            at < doc.len
                && previous.is_none_or(|last| last < at)
                && matches!(patch[4], b'x' | b'X' | b' '),
            "Invalid checkbox patch"
        );
        previous = Some(at);
    }
    Ok(bytes)
}

fn read_document(
    client: &mut Client<'_>,
    doc: &Document,
    mut target: ReadTarget<'_>,
) -> Result<Stats> {
    let base_only = matches!(target, ReadTarget::Base(_));
    let materializing = matches!(target, ReadTarget::Materialize(_));
    let mut progress = Progress::new(client);
    let mut index = 0;
    let mut offset = 0u32;
    let patches = if base_only {
        Vec::new()
    } else {
        read_edits(client, doc)?
    };
    let mut edits = patches.chunks_exact(5).peekable();
    let mut effective = Sha256::new();
    let mut hash = Sha256::new();
    let mut buffer = vec![0; MAX_BLOCK];
    while index < doc.blocks {
        for block in client.manifest(doc, index)? {
            let end = offset.checked_add(block.len).context("Invalid manifest")?;
            ensure!(end <= doc.len, "Manifest exceeds document length");
            let data = &mut buffer[..block.len as usize];
            if target.cached(offset, data, block.hash)? {
                progress.stats.reused(block.len, !materializing);
            } else {
                // Only edited blocks may differ from the base during materialization.
                // Fetch those originals to authenticate the exact bytes being replaced.
                ensure!(
                    !materializing || edits.peek().is_some_and(|patch| word(patch, 0) < end),
                    "Unedited block {index} differs from the original"
                );
                let mut pos = offset;
                for destination in data.chunks_mut(BATCH) {
                    let len = destination.len() as u32;
                    let mut request = doc.base();
                    request.extend(words(&[pos, len]));
                    let reply = client.call(op::READ, &request)?;
                    ensure!(reply.len() == destination.len(), "Short block read");
                    destination.copy_from_slice(&reply);
                    progress.stats.transferred += len;
                    progress.stats.payload += u64::from(len);
                    progress.update(doc.len);
                    pos += len;
                }
                ensure!(digest(data) == block.hash, "Block {index} failed SHA-256 verification");
                if let Some(file) = target.output() {
                    file.seek(SeekFrom::Start(u64::from(offset)))?;
                    file.write_all(data)?;
                }
            }
            hash.update(&*data);
            while let Some(&patch) = edits.peek()
                && word(patch, 0) < end
            {
                let at = word(patch, 0);
                let value = &mut data[(at - offset) as usize];
                ensure!(matches!(*value, b'x' | b'X' | b' '), "Invalid patch target");
                *value = patch[4];
                edits.next();
            }
            effective.update(&*data);
            offset = end;
            index += 1;
            progress.update(doc.len);
        }
    }
    let actual: [u8; 32] = hash.finalize().into();
    ensure!(
        offset == doc.len && actual == doc.hash,
        "Document failed SHA-256 verification"
    );
    // Keep the resumable file in its base representation until verified.
    if let Some(file) = target.output() {
        for patch in patches.chunks_exact(5) {
            file.seek(SeekFrom::Start(u64::from(word(patch, 0))))?;
            file.write_all(&patch[4..])?;
        }
    }
    let current = client.inspect(doc.id)?;
    ensure!(
        current.hash == doc.hash && (base_only || current.snapshot() == doc.snapshot()),
        "Document changed during download. Retry to get the new content"
    );
    progress.stats.effective_hash = effective.finalize().into();
    Ok(progress.finish(client))
}
