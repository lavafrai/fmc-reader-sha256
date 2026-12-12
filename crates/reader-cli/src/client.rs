use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use document_store::{Block, MAX_BLOCK, TITLE_MAX};
use document_sync::{
    Assembly, BATCH, Fragment, Header, META_BYTES, PACKET, RECORD_BYTES, VERSION, op, status,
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
    pub version: u32,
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
        let len = word(data, 2);
        let blocks = word(data, 3);
        ensure!(blocks <= len && (len == 0) == (blocks == 0), "Bad block count");
        Ok(Self {
            id: word(data, 0),
            version: word(data, 1),
            len,
            blocks,
            hash: data[16..META_BYTES].try_into()?,
            title: std::str::from_utf8(&data[META_BYTES..])?.to_owned(),
        })
    }

    pub fn check_version(&self, expected: Option<u32>) -> Result<()> {
        if let Some(version) = expected {
            ensure!(
                version == self.version,
                "Version conflict. Expected {version}, found {}",
                self.version
            );
        }
        Ok(())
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
            op::BEGIN | op::COMMIT | op::ABORT | op::GC | op::RENAME | op::DELETE => {
                [60, 90, 180].map(Duration::from_secs)
            }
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
        self.seq = self.seq.checked_add(1).context("Start a new session")?;
        let header = Header::request(operation, self.session, self.seq);
        let (code, bytes) = self.exchange(header, data)?;
        check(code)?;
        Ok(bytes)
    }

    pub fn info(&mut self) -> Result<[u32; 5]> {
        let data = self.call(op::INFO, &[])?;
        ensure!(
            data.len() == 20 && word(&data, 0) <= word(&data, 1),
            "Invalid capabilities"
        );
        Ok(std::array::from_fn(|i| word(&data, i)))
    }

    pub fn meta(&mut self, id: u32) -> Result<Document> {
        let doc = Document::from_wire(&self.call(op::META, &words(&[id]))?)?;
        ensure!(doc.id == id, "Wrong document ID");
        Ok(doc)
    }

    pub fn list(&mut self) -> Result<Vec<Document>> {
        let n = self.info()?[0];
        let mut docs = Vec::new();
        for index in 0..n {
            docs.push(Document::from_wire(&self.call(op::LIST, &words(&[index]))?)?);
        }
        Ok(docs)
    }

    pub fn manifest(&mut self, doc: &Document, start: u32) -> Result<Vec<Block>> {
        let data = self.call(op::MANIFEST, &words(&[doc.id, doc.version, start]))?;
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
            bail!("Document version changed. Check reader-cli list before retrying")
        }
        status::BUSY => bail!("Reader is busy. End the previous sync session on the watch"),
        _ => bail!("Unexpected Reader status {code}"),
    }
}
