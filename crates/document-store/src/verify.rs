use crate::{Backend, Error, Result, format::*};
use sha2::{Digest, Sha256};

// Two lookups per byte keep the table at 64 bytes on the watch.
const CRC_NIBBLES: [u32; 16] = {
    let mut table = [0; 16];
    let mut i = 0;
    while i < table.len() {
        let mut crc = i as u32;
        let mut n = 0;
        while n < 4 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
            n += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// The CRC-32 used by both the SDK storage header and the document list.
pub fn crc32(bytes: &[u8]) -> u32 {
    update_crc32(0, bytes)
}

fn update_crc32(previous: u32, bytes: &[u8]) -> u32 {
    let mut crc = !previous;
    for &byte in bytes {
        crc ^= u32::from(byte);
        crc = (crc >> 4) ^ CRC_NIBBLES[(crc & 15) as usize];
        crc = (crc >> 4) ^ CRC_NIBBLES[(crc & 15) as usize];
    }
    !crc
}

#[derive(Clone, Default)]
struct Utf8 {
    // At most three bytes can be left over after consuming a valid prefix.
    carry: [u8; 4],
    used: usize,
}

impl Utf8 {
    fn push(&mut self, mut bytes: &[u8]) -> Result<()> {
        while self.used != 0 && !bytes.is_empty() {
            self.carry[self.used] = bytes[0];
            self.used += 1;
            bytes = &bytes[1..];
            match core::str::from_utf8(&self.carry[..self.used]) {
                Ok(_) => self.used = 0,
                Err(e) if e.error_len().is_some() => return Err(Error::Invalid),
                _ => {}
            }
        }
        if let Err(e) = core::str::from_utf8(bytes) {
            if e.error_len().is_some() {
                return Err(Error::Invalid);
            }
            let tail = &bytes[e.valid_up_to()..];
            self.carry[..tail.len()].copy_from_slice(tail);
            self.used = tail.len();
        }
        Ok(())
    }
}

#[derive(Default, Clone)]
pub(crate) struct Verifier {
    document: Sha256,
    text: Utf8,
    crc32: u32,
}

impl Verifier {
    /// Read the stored bytes (including deduplicated files), not just the input.
    /// Advance the stream hash only after checking the whole block.
    #[inline(never)]
    pub fn accept(
        &mut self,
        backend: &mut impl Backend,
        entry: Record,
        scratch: &mut [u8],
    ) -> Result<()> {
        let mut next = self.clone();
        let mut hash = Sha256::new();
        let name = Name::data(entry.serial);
        let mut offset = 0;
        loop {
            let count = backend.read(name.as_str(), offset, scratch)?;
            let n = ((entry.block.len - offset) as usize).min(scratch.len());
            if n != count {
                return Err(Error::Corrupt);
            }
            let part = &scratch[..n];
            hash.update(part);
            next.document.update(part);
            next.crc32 = update_crc32(next.crc32, part);
            next.text.push(part)?;
            if n < scratch.len() {
                break;
            }
            offset += n as u32;
        }
        if hash.finalize()[..] != entry.block.hash {
            return Err(Error::Corrupt);
        }
        *self = next;
        Ok(())
    }

    pub fn finish(&self, expected: &[u8; 32]) -> Result<u32> {
        if self.text.used != 0 {
            return Err(Error::Invalid);
        }
        if self.document.clone().finalize()[..] != *expected {
            return Err(Error::Corrupt);
        }
        Ok(self.crc32)
    }
}
