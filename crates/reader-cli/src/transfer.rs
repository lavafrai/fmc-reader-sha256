use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use document_store::{MAX_BLOCK, TITLE_MAX, chunks, digest};
use document_sync::{BATCH, op};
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
        let saved = 100 * u64::from(self.reused) / u64::from(total.max(1));
        eprintln!(
            "{} B transferred in {:.3} s ({:.0} B/s), {} blocks reused ({} resumed), {} B payload saved ({}%). App packets {} B sent, {} B received",
            self.transferred,
            self.elapsed.as_secs_f64(),
            self.transferred as f64 / self.elapsed.as_secs_f64().max(1e-6),
            self.reused_blocks,
            self.resumed_blocks,
            self.reused,
            saved,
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
}

impl Source {
    /// Validate before asking the user for watch access. Carry up to three
    /// bytes of an unfinished UTF-8 sequence across reads. Hash only new bytes.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "Expected an ordinary UTF-8 file");
        let len = u32::try_from(metadata.len()).context("Document exceeds 4 GiB - 1")?;
        let mut hash = Sha256::new();
        let mut bytes = vec![0; MAX_BLOCK];
        let mut carry = 0;
        loop {
            let n = file.read(&mut bytes[carry..])?;
            if n == 0 {
                ensure!(carry == 0, "Incomplete UTF-8 at end of document");
                break;
            }
            hash.update(&bytes[carry..carry + n]);
            let used = carry + n;
            match std::str::from_utf8(&bytes[..used]) {
                Ok(_) => carry = 0,
                Err(error) if error.error_len().is_none() => {
                    bytes.copy_within(error.valid_up_to()..used, 0);
                    carry = used - error.valid_up_to();
                }
                Err(_) => bail!("Document is not valid UTF-8"),
            }
        }
        ensure!(
            file.stream_position()? == u64::from(len),
            "Document changed during validation"
        );
        Ok(Self {
            file,
            len,
            hash: hash.finalize().into(),
        })
    }

    pub fn upload(
        mut self,
        client: &mut Client<'_>,
        title: &str,
        previous: Option<&Document>,
    ) -> Result<(Document, Stats)> {
        title_valid(title)?;
        let mut progress = Progress::new(client);
        let candidates = if let Some(doc) = previous {
            vec![doc.clone()]
        } else {
            client.list()?
        };
        for doc in candidates {
            if doc.title == title && doc.len == self.len && doc.hash == self.hash {
                // Approval can take a minute. Check the local file again
                // even when we can skip the entire BLE transfer.
                self.file.rewind()?;
                let mut hash = Sha256::new();
                io::copy(&mut self.file, &mut hash)?;
                ensure!(hash.finalize()[..] == self.hash, "Document changed before upload");
                progress.stats.metadata_match = true;
                progress.stats.reused_blocks = doc.blocks;
                progress.stats.reused = doc.len;
                return Ok((doc, progress.finish(client)));
            }
        }
        self.send(client, title, previous, progress)
    }

    pub fn repair(self, client: &mut Client<'_>, doc: &Document) -> Result<(Document, Stats)> {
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
        let (id, version) = previous.map(|d| (d.id, d.version)).unwrap_or_default();
        let mut begin = words(&[id, version, self.len]);
        begin.extend_from_slice(&self.hash);
        begin.extend_from_slice(title.as_bytes());
        let reply = client.call(op::BEGIN, &begin)?;
        ensure!(reply.len() == 12, "Invalid transaction response");
        let (assigned, staged, staged_len) = (word(&reply, 0), word(&reply, 1), word(&reply, 2));
        ensure!(assigned != 0 && (id == 0 || assigned == id), "Wrong transaction ID");

        let mut buffer = vec![0; MAX_BLOCK];
        let mut hash = Sha256::new();
        let mut offset = 0;
        let mut index = 0;
        while offset < self.len {
            self.file.seek(SeekFrom::Start(u64::from(offset)))?;
            let n = buffer.len().min((self.len - offset) as usize);
            if let Err(error) = self.file.read_exact(&mut buffer[..n]) {
                if error.kind() == io::ErrorKind::UnexpectedEof {
                    break;
                }
                return Err(error.into());
            }
            let chunk = chunks(&buffer[..n]).next().context("Empty block")?;
            hash.update(chunk);
            let size = chunk.len() as u32;

            if index < staged {
                progress.stats.reused(size, true);
            } else {
                if index == staged {
                    ensure!(offset == staged_len, "Resume offset differs. Use reader-cli abort");
                }
                let mut offer = words(&[index, size]);
                offer.extend_from_slice(&digest(chunk));
                match client.call(op::OFFER, &offer)?.as_slice() {
                    [1] => progress.stats.reused(size, false),
                    [0] => {
                        for data in chunk.chunks(BATCH) {
                            client.call(op::WRITE, data)?;
                            progress.stats.transferred += data.len() as u32;
                            progress.update(self.len);
                        }
                    }
                    _ => bail!("Invalid block response"),
                }
            }
            offset += size;
            index += 1;
            progress.update(self.len);
        }

        if self.file.metadata()?.len() != u64::from(self.len) || hash.finalize()[..] != self.hash {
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
    ensure!(
        force || !path.try_exists()?,
        "Output exists. Choose a new name or pass --force"
    );
    let tag = u64::from_be_bytes(doc.hash[..8].try_into()?);
    let part =
        path.with_added_extension(format!("reader-{}-{}-{tag:016x}.part", doc.id, doc.version));
    if let Ok(meta) = part.symlink_metadata() {
        ensure!(meta.is_file(), "Unsafe partial file");
    }
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)?;
    let result = read_document(client, doc, Some(&mut file))?;
    file.set_len(u64::from(doc.len))?;
    file.sync_all()?;
    drop(file);
    if force {
        std::fs::rename(part, path)?;
    } else if std::fs::hard_link(&part, path).is_ok() {
        std::fs::remove_file(part)?;
    } else {
        // Some removable filesystems cannot hard-link. Reserve the name
        // exclusively before replacing our own empty file with verified data.
        File::create_new(path).context("Cannot reserve output without overwriting")?;
        if let Err(error) = std::fs::rename(part, path) {
            let _ = std::fs::remove_file(path);
            return Err(error.into());
        }
    }
    Ok(result)
}

pub fn verify(client: &mut Client<'_>, doc: &Document) -> Result<Stats> {
    read_document(client, doc, None).with_context(|| {
        format!(
            "If the stored data are damaged, run reader-cli update {} ORIGINAL --repair",
            doc.id
        )
    })
}

fn read_document(
    client: &mut Client<'_>,
    doc: &Document,
    mut output: Option<&mut File>,
) -> Result<Stats> {
    let mut progress = Progress::new(client);
    let mut index = 0;
    let mut offset = 0u32;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; MAX_BLOCK];
    while index < doc.blocks {
        for block in client.manifest(doc, index)? {
            let end = offset.checked_add(block.len).context("Invalid manifest")?;
            ensure!(end <= doc.len, "Manifest exceeds document length");
            let data = &mut buffer[..block.len as usize];
            let cached = if let Some(file) = output.as_mut()
                && file.metadata()?.len() >= u64::from(end)
            {
                file.seek(SeekFrom::Start(u64::from(offset)))?;
                file.read_exact(data)?;
                digest(data) == block.hash
            } else {
                false
            };

            if cached {
                progress.stats.reused(block.len, true);
            } else {
                let mut pos = offset;
                for destination in data.chunks_mut(BATCH) {
                    let len = destination.len() as u32;
                    let reply = client.call(op::READ, &words(&[doc.id, doc.version, pos, len]))?;
                    ensure!(reply.len() == destination.len(), "Short block read");
                    destination.copy_from_slice(&reply);
                    progress.stats.transferred += len;
                    progress.update(doc.len);
                    pos += len;
                }
                ensure!(digest(data) == block.hash, "Block {index} failed SHA-256 verification");
                if let Some(file) = output.as_mut() {
                    file.seek(SeekFrom::Start(u64::from(offset)))?;
                    file.write_all(data)?;
                }
            }
            hash.update(&*data);
            offset = end;
            index += 1;
        }
    }
    let actual: [u8; 32] = hash.finalize().into();
    ensure!(
        offset == doc.len && actual == doc.hash,
        "Document failed SHA-256 verification"
    );
    Ok(progress.finish(client))
}
