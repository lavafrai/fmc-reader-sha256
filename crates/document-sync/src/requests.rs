use document_store::{Backend, Block, Error, MAX_BLOCK, MAX_DOCS, Meta, Result, Store, TITLE_MAX};

use crate::{BATCH, META_BYTES, RECORD_BYTES, op, status};

pub(crate) fn code(error: Error) -> u8 {
    match error {
        Error::Io => status::IO,
        Error::NoSpace => status::NO_SPACE,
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

fn words(out: &mut [u8], values: &[u32]) -> usize {
    for (dst, value) in out.chunks_exact_mut(4).zip(values) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    values.len() * 4
}

fn describe(meta: Meta, out: &mut [u8]) -> usize {
    words(out, &[meta.id, meta.version, meta.len, meta.blocks]);
    out[16..META_BYTES].copy_from_slice(&meta.hash);
    META_BYTES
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
    /// Payload bytes in successful WRITE or READ requests in this transfer.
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
    ) -> Result<usize> {
        let input = &data[..used];
        if self.begun && !matches!(op, op::BEGIN | op::OFFER | op::WRITE | op::COMMIT | op::ABORT) {
            return Err(Error::Busy);
        }
        match op {
            op::INFO if used == 0 => Ok(words(
                data,
                &[
                    store.len() as u32,
                    MAX_DOCS as u32,
                    TITLE_MAX as u32,
                    MAX_BLOCK as u32,
                    BATCH as u32,
                ],
            )),
            op::LIST | op::META if used == 4 => {
                let key = word(input);
                let meta = if op == op::LIST {
                    store.at(key as usize)?
                } else {
                    store.meta(key)?
                };
                let n = describe(meta, data);
                // Empty titles are reserved for unavailable names. Keep the
                // ID and version accessible so the client can repair the title.
                match store.title(meta.id, &mut data[n..]) {
                    Ok(title) => Ok(n + title.len()),
                    Err(Error::Corrupt | Error::Missing) => Ok(n),
                    Err(error) => Err(error),
                }
            }
            op::MANIFEST | op::READ if used == 12 || (op == op::READ && used == 16) => {
                let id = word(input);
                let version = word(&input[4..]);
                let start = word(&input[8..]);
                let meta = store.meta(id)?;
                if meta.version != version {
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
                    let requested = if used == 16 {
                        word(&input[12..]) as usize
                    } else {
                        BATCH
                    };
                    let n = len.min(requested).min(BATCH);
                    store.read_at(id, start, &mut data[..n])?;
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
            op::BEGIN if used > 44 => {
                *self = Self::default();
                let total = word(&input[8..]);
                let id = store.begin(
                    word(input),
                    word(&input[4..]),
                    data_title(&input[44..])?,
                    total,
                    input[12..44].try_into().unwrap(),
                )?;
                self.begun = true;
                let bytes = store.staged_len();
                self.progress = Some(TransferProgress {
                    direction: Direction::Upload,
                    bytes,
                    total,
                    transferred: 0,
                    committed: false,
                });
                Ok(words(data, &[id, store.staged(), bytes]))
            }
            op::OFFER if self.begun && self.remaining == 0 && used == 40 => {
                if word(input) != store.staged() {
                    return Err(Error::Conflict);
                }
                let block = Block {
                    len: word(&input[4..]),
                    hash: input[8..].try_into().unwrap(),
                };
                let reused = store.offer(block)?;
                if !reused {
                    self.remaining = block.len;
                } else if let Some(progress) = &mut self.progress {
                    progress.bytes = store.staged_len();
                }
                data[0] = u8::from(reused);
                Ok(1)
            }
            op::WRITE if self.begun && used > 0 && used <= self.remaining as usize => {
                if let Err(error) = store.write(input) {
                    *self = Self::default();
                    return Err(error);
                }
                self.remaining -= used as u32;
                if let Some(progress) = &mut self.progress {
                    // OFFER bounds the entire block by the remaining document length.
                    progress.bytes += used as u32;
                    progress.transferred += used as u32;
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
                Ok(describe(meta, data))
            }
            op::ABORT if used == 0 => {
                *self = Self::default();
                store.abort()?;
                Ok(0)
            }
            op::RENAME if used > 8 => {
                let meta =
                    store.rename(word(input), word(&input[4..]), data_title(&input[8..])?)?;
                Ok(describe(meta, data))
            }
            op::DELETE if used == 8 => {
                store.delete(word(input), word(&input[4..]))?;
                Ok(0)
            }
            op::GC if used == 0 => Ok(words(data, &[store.gc()?])),
            _ => Err(Error::Invalid),
        }
    }
}
