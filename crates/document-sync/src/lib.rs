#![no_std]
#![forbid(unsafe_code)]

mod requests;
mod server;
mod wire;

pub use requests::{Direction, TransferProgress};
pub use server::{Server, WORK_BYTES};
pub use wire::*;

pub const META_BYTES: usize = 48;
pub const RECORD_BYTES: usize = 36;
