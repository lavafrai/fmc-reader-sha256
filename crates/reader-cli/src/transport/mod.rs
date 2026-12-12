//! Both transports exchange complete reader packets. Delivery and retry
//! semantics above the SDK are shared with the host tests.
mod ble;
mod link;
mod simulator;

use std::time::Duration;

use anyhow::Result;

pub use ble::{Ble, scan};
pub use simulator::Simulator;

pub trait Transport {
    fn send(&mut self, messages: &[Vec<u8>]) -> Result<()>;
    fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>>;
}

pub(crate) fn from_hex(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let hi = char::from(pair[0]).to_digit(16)?;
            let lo = char::from(pair[1]).to_digit(16)?;
            Some((hi * 16 + lo) as u8)
        })
        .collect()
}
