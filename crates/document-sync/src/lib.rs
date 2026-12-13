#![no_std]
#![forbid(unsafe_code)]

mod lz4;
mod requests;
mod server;
mod wire;

pub use requests::{Direction, TransferProgress};
pub use server::{Server, WORK_BYTES};
pub use wire::*;

pub const HISTORY: usize = 16 * 1024;
pub const MAX_DECODED: usize = 2 * BATCH;
// id, base SHA-256, overlay present, overlay SHA-256.
pub const SNAPSHOT_BYTES: usize = 69;
// Response-only markers in byte 36. Never valid in a write precondition.
pub const DAMAGED_EDITS: u8 = 2;
pub const UNAVAILABLE_EDITS: u8 = 3;
// snapshot, length, blocks, Markdown flag, title SHA-256, then UTF-8 title.
pub const META_BYTES: usize = 110;
pub const RECORD_BYTES: usize = 36;
