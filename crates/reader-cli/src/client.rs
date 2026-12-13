use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use document_store::{Block, MAX_BLOCK, TITLE_MAX};
use document_sync::{
    Assembly, BATCH, DAMAGED_EDITS, Fragment, Header, META_BYTES, PACKET, RECORD_BYTES,
    UNAVAILABLE_EDITS, VERSION, op, status,
};

use crate::transport::Transport;

pub const MAX_WAIT: Duration = Duration::from_secs(8);

pub fn words(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn word(bytes: &[u8], index: usize) -> u32 {
    let start = 4 * index;
    u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
}

#[derive(Clone, Debug)]
pub struct Document {
    pub id: u32,
    pub overlay_hash: Option<[u8; 32]>,
    /// Set only on inspection. Ordinary reads and writes require an intact snapshot.
    pub damaged_edits: bool,
    pub unavailable_edits: bool,
    pub title_hash: [u8; 32],
    pub markdown: bool,
    pub len: u32,
    pub blocks: u32,
    pub hash: [u8; 32],
    /// An empty name in LIST/META means the title needs repair via rename.
    pub title: String,
}

impl Document {
    pub fn from_wire(data: &[u8]) -> Result<Self> {
        ensure!(
            (META_BYTES..=META_BYTES + TITLE_MAX).contains(&data.len()),
            "Bad metadata size"
        );
        ensure!(data[36] <= UNAVAILABLE_EDITS && data[77] <= 1, "Invalid metadata flags");
        let len = word(&data[69..], 0);
        let blocks = word(&data[69..], 1);
        ensure!(blocks <= len && (len == 0) == (blocks == 0), "Bad block count");
        Ok(Self {
            id: word(data, 0),
            overlay_hash: (data[36] == 1).then(|| data[37..69].try_into().unwrap()),
            damaged_edits: data[36] == DAMAGED_EDITS,
            unavailable_edits: data[36] == UNAVAILABLE_EDITS,
            title_hash: data[78..110].try_into()?,
            markdown: data[77] == 1,
            len,
            blocks,
            hash: data[4..36].try_into()?,
            title: std::str::from_utf8(&data[META_BYTES..])?.to_owned(),
        })
    }

    pub fn base(&self) -> Vec<u8> {
        [&self.id.to_le_bytes()[..], &self.hash].concat()
    }
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = self.base();
        out.push(if self.unavailable_edits {
            UNAVAILABLE_EDITS
        } else if self.damaged_edits {
            DAMAGED_EDITS
        } else {
            u8::from(self.overlay_hash.is_some())
        });
        out.extend(self.overlay_hash.unwrap_or_default());
        out
    }
    pub fn delete_request(&self) -> Vec<u8> {
        let mut out = self.snapshot();
        out.push(self.markdown as u8);
        out.extend(self.title_hash);
        out
    }
    pub fn rename_request(&self, title: &str) -> Vec<u8> {
        [
            &self.id.to_le_bytes()[..],
            &self.title_hash,
            title.as_bytes(),
        ]
        .concat()
    }

    pub fn check_hash(&self, expected: Option<&str>) -> Result<()> {
        if let Some(expected) = expected {
            ensure!(
                self.identity().eq_ignore_ascii_case(expected),
                "Document changed. Check reader-cli list"
            );
        }
        Ok(())
    }
    pub(crate) fn require_edits(&self) -> Result<()> {
        ensure!(
            !self.unavailable_edits,
            "Checkbox edits are temporarily unavailable. Retry or export the original with reader-cli get {} --base -o ORIGINAL",
            self.id
        );
        ensure!(
            !self.damaged_edits,
            "Damaged checkbox edits. Recover the verified original with reader-cli get {} --base -o ORIGINAL",
            self.id
        );
        Ok(())
    }
    pub fn identity(&self) -> String {
        let hex = |hash: &[u8]| hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut id = hex(&self.hash);
        if self.unavailable_edits {
            id.push_str("+unavailable");
        } else if self.damaged_edits {
            id.push_str("+damaged");
        } else if let Some(patches) = self.overlay_hash {
            id.push('+');
            id.push_str(&hex(&patches));
        }
        id
    }
}

pub struct Client<'a> {
    link: &'a mut dyn Transport,
    session: u32,
    seq: u32,
    pub sent: u64,
    pub received: u64,
}

impl<'a> Client<'a> {
    pub fn open(link: &'a mut dyn Transport) -> Result<Self> {
        let session = rand::random::<u32>().max(1);
        let mut client = Self {
            link,
            session,
            seq: 0,
            sent: 0,
            received: 0,
        };
        let request = Header::request(op::HELLO, session, 0);
        let end = Instant::now() + Duration::from_secs(60);
        let mut shown = false;
        loop {
            if Instant::now() >= end {
                client.close();
                bail!("Watch approval timed out");
            }
            let (code, _) = client.exchange(request, &[])?;
            if code != status::PENDING {
                check(code)?;
                return Ok(client);
            }
            if !shown {
                eprintln!("Approve this connection on Reader. Code {:06}", session % 1_000_000);
                shown = true;
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn close(&mut self) {
        let request = Header::request(op::CLOSE, self.session, self.seq.saturating_add(1));
        let mut frame = [0; PACKET];
        if let Some(bytes) = request.packet(&[], 0, &mut frame)
            && self.link.send(&[bytes.to_vec()]).is_ok()
        {
            let _ = self.link.receive(Duration::from_secs(2));
        }
    }

    fn exchange(&mut self, request: Header, bytes: &[u8]) -> Result<(u8, Vec<u8>)> {
        ensure!(bytes.len() <= BATCH, "Request too long");
        let mut frame = [0; PACKET];
        let mut messages = Vec::new();
        while let Some(packet) = request.packet(bytes, messages.len() as u8, &mut frame) {
            messages.push(packet.to_vec());
        }

        let mut response = vec![0; BATCH];
        let mut assembly = Assembly::default();
        let waits = match request.op {
            op::HELLO => [Duration::from_secs(2); 3],
            // Retry while the watch still caches the reply (120 s idle).
            // Leave a longer final wait for synchronous storage operations.
            op::BEGIN
            | op::RESUME
            | op::SET_FORMAT
            | op::COMMIT
            | op::ABORT
            | op::GC
            | op::DISCARD_DAMAGED_EDITS
            | op::RENAME
            | op::DELETE => [60, 90, 180].map(Duration::from_secs),
            _ => [MAX_WAIT; 3],
        };
        for wait in waits {
            self.link.send(&messages)?;
            self.sent += messages.iter().map(|m| m.len() as u64).sum::<u64>();

            let end = Instant::now() + wait;
            while Instant::now() < end {
                let Some(data) = self
                    .link
                    .receive(end.saturating_duration_since(Instant::now()))?
                else {
                    break;
                };
                self.received += data.len() as u64;
                let Some(packet) = Fragment::parse(&data) else {
                    continue;
                };
                let code = packet.header.status;
                if packet.header != request.reply(code) {
                    continue;
                }
                ensure!(packet.version == VERSION, "Unsupported Reader protocol");
                let progress = assembly
                    .accept(packet, &mut response)
                    .map_err(|_| anyhow::anyhow!("Inconsistent Reader fragments"))?;
                if let Some(n) = progress {
                    response.truncate(n);
                    return Ok((code, response));
                }
            }
        }
        bail!(
            "Reader did not reply. Open the library on the watch, check the connection and re-run the command to resume"
        )
    }

    pub fn call(&mut self, operation: u8, data: &[u8]) -> Result<Vec<u8>> {
        // Reclamation is journalled. Each request yields to the watch UI.
        if matches!(
            operation,
            op::BEGIN | op::RENAME | op::DELETE | op::DISCARD_DAMAGED_EDITS
        ) {
            self.cleanup()?;
        }
        // ABORT journals cancellation. Only a *previous* deletion can block
        // it. Leave reclamation of this upload to the library's idle loop.
        if operation == op::ABORT {
            let (code, reply) = self.request(operation, data)?;
            if code != status::BUSY {
                check(code)?;
                return Ok(reply);
            }
            self.cleanup()?;
        }
        self.command(operation, data)
    }

    fn command(&mut self, operation: u8, data: &[u8]) -> Result<Vec<u8>> {
        let (code, bytes) = self.request(operation, data)?;
        if operation == op::DISCARD_DAMAGED_EDITS && code == status::IO {
            bail!(
                "Could not confirm removal of checkbox edits. The watch may have read only part of the file. Reopen Reader, check reader-cli list and export with get --base before retrying"
            );
        }
        check(code)?;
        Ok(bytes)
    }

    fn request(&mut self, operation: u8, data: &[u8]) -> Result<(u8, Vec<u8>)> {
        self.seq = self.seq.checked_add(1).context("Start a new session")?;
        self.exchange(Header::request(operation, self.session, self.seq), data)
    }

    pub fn cleanup(&mut self) -> Result<()> {
        let mut steps = 0u64;
        let mut last = Instant::now();
        loop {
            let reply = self.command(op::GC, &[])?;
            ensure!(reply.len() == 4, "Invalid cleanup response");
            match word(&reply, 0) {
                1 => return Ok(()),
                0 => {
                    steps += 1;
                    if steps == 1 || last.elapsed() >= Duration::from_secs(1) {
                        eprintln!("Cleaning watch storage, {steps} steps completed");
                        last = Instant::now();
                    }
                }
                _ => bail!("Invalid cleanup status"),
            }
        }
    }

    pub fn info(&mut self) -> Result<[u32; 5]> {
        let data = self.call(op::INFO, &[])?;
        ensure!(
            data.len() == 20 && word(&data, 0) <= word(&data, 1),
            "Invalid capabilities"
        );
        Ok(std::array::from_fn(|i| word(&data, i)))
    }

    pub fn inspect(&mut self, id: u32) -> Result<Document> {
        let doc = Document::from_wire(&self.call(op::META, &words(&[id]))?)?;
        ensure!(doc.id == id, "Wrong document ID");
        Ok(doc)
    }

    pub fn meta(&mut self, id: u32) -> Result<Document> {
        let doc = self.inspect(id)?;
        doc.require_edits()?;
        Ok(doc)
    }

    pub fn discard_damaged_edits(&mut self, id: u32, expected: &str) -> Result<()> {
        let doc = self.inspect(id)?;
        doc.check_hash(Some(expected))?;
        ensure!(
            !doc.unavailable_edits,
            "Cannot confirm damage. Retry after the watch can read the checkbox edits"
        );
        ensure!(
            doc.damaged_edits,
            "Checkbox edits are readable. Refusing to discard them"
        );
        self.call(op::DISCARD_DAMAGED_EDITS, &doc.base())?;
        Ok(())
    }

    pub fn list(&mut self) -> Result<Vec<Document>> {
        let n = self.info()?[0];
        let mut docs = Vec::new();
        for index in 0..n {
            // Older v4 servers may reject an entire entry for damaged edits.
            let (code, bytes) = self.request(op::LIST, &words(&[index]))?;
            if matches!(code, status::MISSING | status::CORRUPT) {
                eprintln!("Warning: unreadable library entry {}. Skipping it.", index + 1);
                continue;
            }
            check(code)?;
            docs.push(Document::from_wire(&bytes)?);
        }
        Ok(docs)
    }

    pub fn tx_status(&mut self, tx: u64) -> Result<(u32, u32)> {
        let bytes = self.call(op::TX_STATUS, &tx.to_le_bytes())?;
        ensure!(bytes.len() == 8 && word(&bytes, 0) <= 3, "Invalid transaction status");
        Ok((word(&bytes, 0), word(&bytes, 1)))
    }

    pub fn manifest(&mut self, doc: &Document, start: u32) -> Result<Vec<Block>> {
        let mut request = doc.base();
        request.extend(start.to_le_bytes());
        let data = self.call(op::MANIFEST, &request)?;
        ensure!(
            !data.is_empty()
                && data.len().is_multiple_of(RECORD_BYTES)
                && data.len() / RECORD_BYTES <= (doc.blocks - start) as usize,
            "Invalid manifest length"
        );
        let mut records = Vec::new();
        for record in data.chunks_exact(RECORD_BYTES) {
            let len = word(record, 0);
            ensure!((1..=MAX_BLOCK).contains(&(len as usize)), "Invalid block length");
            records.push(Block { len, hash: record[4..].try_into()? });
        }
        Ok(records)
    }
}

fn check(code: u8) -> Result<()> {
    match code {
        status::OK => Ok(()),
        status::DENIED => bail!("Connection rejected or expired. Approve a new connection"),
        status::VERSION => bail!("Incompatible Reader protocol. Update both Reader and reader-cli"),
        status::SEQUENCE => bail!("Request out of order. Re-run the command"),
        status::IO => bail!("Watch storage I/O failed. Re-run to resume"),
        status::NO_SPACE => {
            bail!("Watch storage or library full. Delete an unused document or run gc")
        }
        status::CORRUPT => bail!("Integrity check failed. The watch refused damaged data"),
        status::INVALID => bail!("Invalid request or unsupported document"),
        status::MISSING => bail!("Document or block does not exist"),
        status::CONFLICT => {
            bail!(
                "Document changed or unapplied edits exist. Check reader-cli list before retrying"
            )
        }
        status::BUSY => bail!(
            "Reader is busy. Close any other session or resume the staged upload. Use reader-cli abort to discard it"
        ),
        _ => bail!("Unexpected Reader status {code}"),
    }
}
