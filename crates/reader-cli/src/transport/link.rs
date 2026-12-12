//! SDK ABI 1.4 K channel. CRC and CBC are dictated by the SDK, and do
//! not provide end-to-end authentication or confidentiality.
use aes::Aes128;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};

const IV: &[u8; 16] = b"\x50\x51\x52\x53\x54\x55\x56\x57\x60\x61\x62\x63\x64\x65\x66\x5a";
const HEADER: usize = 11;
const SYSTEM: u16 = 0xffff;
pub const PING: u16 = 0x90a7;
pub const MESSAGE: u16 = 0x90a5;
pub const EVENT: u16 = 0xb0a6;
pub const ACK: u16 = MESSAGE | 0xa000;
pub const STATE: u16 = PING | 0xa000;

pub fn encode(key: &[u8; 16], command: u16, data: &[u8]) -> Vec<u8> {
    let mut plain = Vec::from(data);
    plain.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
    let encrypted = cbc::Encryptor::<Aes128>::new(key.into(), IV.into())
        .encrypt_padded_vec_mut::<Pkcs7>(&plain);
    let mut frame = vec![0xf5];
    for word in [encrypted.len() as u16, SYSTEM, 1, 1, command] {
        frame.extend_from_slice(&word.to_be_bytes());
    }
    frame.extend_from_slice(&encrypted);
    frame
}

fn decode(key: &[u8; 16], body: &[u8]) -> Option<Vec<u8>> {
    let mut plain = cbc::Decryptor::<Aes128>::new(key.into(), IV.into())
        .decrypt_padded_vec_mut::<Pkcs7>(body)
        .ok()?;
    let len = plain.len().checked_sub(4)?;
    let checksum = u32::from_le_bytes(plain[len..].try_into().ok()?);
    plain.truncate(len);
    (crc32fast::hash(&plain) == checksum).then_some(plain)
}

#[derive(Default)]
pub struct Frames {
    pending: Vec<u8>,
}

impl Frames {
    pub fn push(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
    }

    pub fn next(&mut self, key: &[u8; 16]) -> Option<(u16, Vec<u8>)> {
        loop {
            let skip = self.pending.iter().take_while(|&&b| b != 0xf5).count();
            self.pending.drain(..skip);
            let header = self.pending.get(..HEADER)?;
            let word = |i: usize| u16::from_be_bytes([header[i], header[i + 1]]);
            let (mut length, family, command) = (usize::from(word(1)), word(3), word(9));
            if family == SYSTEM && command == 0x0048 {
                length = length.saturating_sub(4);
            }
            if length > 4096 {
                self.pending.remove(0);
                continue;
            }

            let body = self.pending.get(HEADER..HEADER + length)?;
            let data = if family == SYSTEM && matches!(command, ACK | STATE | EVENT) {
                decode(key, body)
            } else {
                None
            };
            self.pending.drain(..HEADER + length);
            if let Some(data) = data {
                return Some((command, data));
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/link.rs"]
mod tests;
