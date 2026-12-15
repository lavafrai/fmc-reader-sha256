use document_store::{
    Backend, Block, Error, MAX_BLOCK, MAX_DOCS, Meta, OverlayPolicy, Result, Snapshot, Store,
    TITLE_MAX, TxStatus, WriteRequest,
};

use crate::{
    BATCH, DAMAGED_EDITS, HISTORY, MAX_DECODED, META_BYTES, RECORD_BYTES, UNAVAILABLE_EDITS, op,
    status,
};

pub(crate) fn code(error: Error) -> u8 {
    match error {
        Error::Io => status::IO,
        Error::NoSpace | Error::PatchLimit => status::NO_SPACE,
        Error::Corrupt => status::CORRUPT,
        Error::Invalid => status::INVALID,
        Error::Missing => status::MISSING,
        Error::Conflict => status::CONFLICT,
        Error::Busy => status::BUSY,
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn data_title(bytes: &[u8]) -> Result<&str> {
    if bytes.is_empty() || bytes.len() > TITLE_MAX {
        return Err(Error::Invalid);
    }
    core::str::from_utf8(bytes).map_err(|_| Error::Invalid)
}

fn markdown(byte: u8) -> Result<bool> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Invalid),
    }
}

fn words(out: &mut [u8], values: &[u32]) -> usize {
    for (dst, value) in out.chunks_exact_mut(4).zip(values) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    values.len() * 4
}

fn snapshot(bytes: &[u8]) -> Result<Snapshot> {
    Ok(Snapshot {
        id: word(bytes),
        base_hash: bytes[4..36].try_into().unwrap(),
        overlay_hash: markdown(bytes[36])?.then(|| bytes[37..69].try_into().unwrap()),
    })
}

fn describe(store: &mut Store<'_, impl Backend>, meta: Meta, out: &mut [u8]) -> Result<usize> {
    // Keep the immutable base accessible even when an edits file is damaged.
    // Neither damaged nor temporarily unreadable edits form a write precondition.
    let (state, hash) = match store.snapshot(meta.id) {
        Ok(snap) => (u8::from(snap.overlay_hash.is_some()), snap.overlay_hash),
        Err(Error::Corrupt | Error::Missing) => (DAMAGED_EDITS, None),
        Err(Error::Io) => (UNAVAILABLE_EDITS, None),
        Err(error) => return Err(error),
    };
    words(out, &[meta.id]);
    out[4..36].copy_from_slice(&meta.hash);
    out[36] = state;
    out[37..69].copy_from_slice(&hash.unwrap_or_default());
    words(&mut out[69..], &[meta.len, meta.blocks]);
    out[77] = u8::from(store.markdown(meta.id)?);
    out[78..META_BYTES].copy_from_slice(&store.title_hash(meta.id)?);
    Ok(META_BYTES)
}

/// Direction as seen by the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

/// Logical document position, independent of packet headers and retransmissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferProgress {
    pub direction: Direction,
    /// Uploads include resumed and reused bytes. Reads report the end of the range.
    pub bytes: u32,
    pub total: u32,
    /// Logical bytes in successful WRITE, WRITE_LZ4 or READ requests.
    /// Excludes resumed prefixes, reused blocks and protocol retries.
    pub transferred: u32,
    /// Only a successful COMMIT publishes a new document, even at 100% received.
    pub committed: bool,
}

/// The store can retain a staged transaction across connections. Only a client
/// which has supplied its identity again may add data to it or publish it.
#[derive(Default)]
pub(crate) struct Transfer {
    begun: bool,
    id: u32,
    history: usize,
    remaining: u32,
    pub progress: Option<TransferProgress>,
}

impl Transfer {
    pub fn run(
        &mut self,
        store: &mut Store<'_, impl Backend>,
        op: u8,
        data: &mut [u8],
        used: usize,
        history: &mut [u8],
    ) -> Result<usize> {
        let input = &data[..used];
        if self.begun
            && !matches!(
                op,
                op::BEGIN
                    | op::RESUME
                    | op::TX_STATUS
                    | op::OFFER
                    | op::WRITE
                    | op::WRITE_LZ4
                    | op::COMMIT
                    | op::ABORT
            )
        {
            return Err(Error::Busy);
        }
        // A subsequent edit supersedes an earlier transfer receipt. Metadata
        // checks and idle heartbeats after COMMIT leave it intact.
        if matches!(op, op::DELETE | op::RENAME | op::SET_FORMAT | op::DISCARD_DAMAGED_EDITS) {
            self.progress = None;
        }
        match op {
            op::INFO if used == 0 => {
                // An idle heartbeat ends a run of reads. Leave any staged write alone.
                self.progress = self.progress.filter(|p| p.direction != Direction::Download);
                Ok(words(
                    data,
                    &[
                        store.try_len()? as u32,
                        MAX_DOCS as u32,
                        TITLE_MAX as u32,
                        MAX_BLOCK as u32,
                        BATCH as u32,
                    ],
                ))
            }
            op::LIST | op::META if used == 4 => {
                let key = word(input);
                let meta = if op == op::LIST {
                    store.at(key as usize)?
                } else {
                    store.meta(key)?
                };
                let n = describe(store, meta, data)?;
                // Empty titles are reserved for unavailable names. Keep the
                // ID and title hash accessible so the client can repair the title.
                match store.title(meta.id, &mut data[n..]) {
                    Ok(title) => Ok(n + title.len()),
                    Err(Error::Corrupt | Error::Missing | Error::Io) => Ok(n),
                    Err(error) => Err(error),
                }
            }
            op::DISCARD_DAMAGED_EDITS if used == 36 => {
                store.discard_damaged_overlay(word(input), input[4..].try_into().unwrap())?;
                Ok(0)
            }
            op::READ_OVERLAY if used == 69 => {
                let expected = snapshot(input)?;
                if store.snapshot(expected.id)? != expected {
                    return Err(Error::Conflict);
                }
                let bytes = store.overlay(expected.id)?;
                data[..bytes.len()].copy_from_slice(bytes);
                Ok(bytes.len())
            }
            op::MANIFEST | op::READ if used == 40 || (op == op::READ && used == 44) => {
                let id = word(input);
                let start = word(&input[36..]);
                let meta = store.meta(id)?;
                if meta.hash != input[4..36] {
                    return Err(Error::Conflict);
                }

                if op == op::MANIFEST {
                    let count = meta.blocks.checked_sub(start).ok_or(Error::Invalid)? as usize;
                    let count = count.min(BATCH / RECORD_BYTES);
                    for i in 0..count {
                        let block = store.block(id, start + i as u32)?;
                        let record = &mut data[i * RECORD_BYTES..][..RECORD_BYTES];
                        record[..4].copy_from_slice(&block.len.to_le_bytes());
                        record[4..].copy_from_slice(&block.hash);
                    }
                    Ok(count * RECORD_BYTES)
                } else {
                    let len = meta.len.checked_sub(start).ok_or(Error::Invalid)? as usize;
                    let requested = if used == 44 {
                        word(&input[40..]) as usize
                    } else {
                        BATCH
                    };
                    let n = len.min(requested).min(BATCH);
                    store.read_base_at(id, start, &mut data[..n])?;
                    let sent = self
                        .progress
                        .filter(|p| p.direction == Direction::Download)
                        .map_or(0, |p| p.transferred);
                    self.progress = Some(TransferProgress {
                        direction: Direction::Download,
                        bytes: start + n as u32,
                        total: meta.len,
                        transferred: sent.saturating_add(n as u32),
                        committed: false,
                    });
                    Ok(n)
                }
            }
            op::TX_STATUS if used == 8 => {
                let (state, id) =
                    match store.tx_status(u64::from_le_bytes(input.try_into().unwrap()))? {
                        TxStatus::Unknown => (0, 0),
                        TxStatus::Staged(id) => (1, id),
                        TxStatus::Committed(id) => (2, id),
                        TxStatus::Conflict => (3, 0),
                    };
                Ok(words(data, &[state, id]))
            }
            op::BEGIN if used > 116 => {
                *self = Self::default();
                let expected = snapshot(&input[8..])?;
                let total = word(&input[77..]);
                let mode = match input[114] {
                    0 => None,
                    b => Some(markdown(b - 1)?),
                };
                if expected.id != 0
                    && mode.is_some()
                    && store.markdown(expected.id)? != markdown(input[115])?
                {
                    return Err(Error::Conflict);
                }
                self.id = store.begin_write(WriteRequest {
                    tx: u64::from_le_bytes(input[..8].try_into().unwrap()),
                    expected,
                    title: data_title(&input[116..])?,
                    len: total,
                    hash: input[81..113].try_into().unwrap(),
                    policy: match input[113] {
                        0 => OverlayPolicy::Preserve,
                        1 => OverlayPolicy::Materialize,
                        2 => OverlayPolicy::Replace,
                        _ => return Err(Error::Invalid),
                    },
                    markdown: mode,
                })?;
                self.begun = true;
                self.progress = Some(TransferProgress {
                    direction: Direction::Upload,
                    bytes: 0,
                    total,
                    transferred: 0,
                    committed: false,
                });
                self.resume(store, data)
            }
            op::RESUME if self.begun && used == 0 => self.resume(store, data),
            op::OFFER if self.begun && self.remaining == 0 && used == 40 => {
                if word(input) != store.staged() {
                    return Err(Error::Conflict);
                }
                let block = Block {
                    len: word(&input[4..]),
                    hash: input[8..].try_into().unwrap(),
                };
                self.history = 0;
                let reused = store.offer(block)?;
                if !reused {
                    self.remaining = block.len;
                } else if let Some(progress) = &mut self.progress {
                    progress.bytes = store.staged_len();
                }
                data[0] = u8::from(reused);
                Ok(1)
            }
            op::WRITE | op::WRITE_LZ4 if self.begun && used > 0 => {
                let compressed = op == op::WRITE_LZ4;
                let n = if compressed {
                    usize::from(u16::from_le_bytes(
                        input.get(..2).ok_or(Error::Invalid)?.try_into().unwrap(),
                    ))
                } else {
                    used
                };
                if n == 0 || n > MAX_DECODED || n > self.remaining as usize {
                    return Err(Error::Invalid);
                }
                let end = self.history + n;
                let bytes = if compressed {
                    if end > HISTORY {
                        return Err(Error::Invalid);
                    }
                    let prefix = history.get_mut(..end).ok_or(Error::Invalid)?;
                    crate::lz4::decode(&input[2..], prefix, self.history).ok_or(Error::Corrupt)?;
                    &prefix[self.history..]
                } else {
                    if let Some(window) = history.get_mut(..HISTORY) {
                        let take = n.min(HISTORY - self.history);
                        window[self.history..self.history + take].copy_from_slice(&input[..take]);
                        window[..n - take].copy_from_slice(&input[take..]);
                    }
                    input
                };
                self.history = end % HISTORY;
                if let Err(error) = store.write(bytes) {
                    *self = Self::default();
                    return Err(error);
                }
                self.remaining -= n as u32;
                if let Some(progress) = &mut self.progress {
                    // OFFER bounds the entire block by the remaining document length.
                    progress.bytes += n as u32;
                    progress.transferred += n as u32;
                }
                Ok(0)
            }
            op::COMMIT if self.begun && self.remaining == 0 && used == 0 => {
                let transferred = self.progress.map_or(0, |p| p.transferred);
                *self = Self::default();
                let meta = store.commit()?;
                self.progress = Some(TransferProgress {
                    direction: Direction::Upload,
                    bytes: meta.len,
                    total: meta.len,
                    transferred,
                    committed: true,
                });
                describe(store, meta, data)
            }
            op::ABORT if used == 0 => {
                *self = Self::default();
                store.abort_deferred()?;
                Ok(0)
            }
            op::RENAME if used > 36 => {
                let id = word(input);
                if store.title_hash(id)? != input[4..36] {
                    return Err(Error::Conflict);
                }
                let meta = store.rename(id, store.meta(id)?.version, data_title(&input[36..])?)?;
                describe(store, meta, data)
            }
            op::SET_FORMAT if used == 6 => {
                let id = word(input);
                if store.markdown(id)? != markdown(input[4])? {
                    return Err(Error::Conflict);
                }
                store.set_markdown(id, markdown(input[5])?)?;
                Ok(0)
            }
            op::DELETE if used == 102 => {
                let expected = snapshot(input)?;
                let id = expected.id;
                if store.snapshot(id)? != expected
                    || store.markdown(id)? != markdown(input[69])?
                    || store.title_hash(id)? != input[70..]
                {
                    return Err(Error::Conflict);
                }
                store.delete_deferred(id, store.meta(id)?.version)?;
                Ok(0)
            }
            op::GC if used == 0 => Ok(words(data, &[u32::from(store.gc_step()?)])),
            _ => Err(Error::Invalid),
        }
    }

    fn resume(&mut self, store: &mut Store<'_, impl Backend>, data: &mut [u8]) -> Result<usize> {
        let ready = store.resume_step()?;
        let bytes = store.staged_len();
        if let Some(progress) = &mut self.progress {
            progress.bytes = bytes;
        }
        Ok(words(data, &[self.id, store.staged(), bytes, u32::from(ready)]))
    }
}
