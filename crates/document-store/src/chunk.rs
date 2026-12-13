use sha2::{Digest, Sha256};

pub const MIN_BLOCK: usize = 16 * 1024;
pub const TARGET_BLOCK: usize = 32 * 1024;
pub const MAX_BLOCK: usize = 64 * 1024;

pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Gear hash. Mixing the byte gives a reproducible table without an RNG or a dependency.
const fn gear() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = (i as u32 + 1).wrapping_mul(0x9e37_79b9);
        x = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
        x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
        table[i] = x ^ (x >> 16);
        i += 1;
    }
    table
}

/// Each decision uses at most MAX_BLOCK bytes. The last chunk may be short.
/// Splitting a UTF-8 scalar is intentional. The transaction validates the byte stream.
pub fn chunks(mut bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    const GEAR: [u32; 256] = gear();
    core::iter::from_fn(move || {
        if bytes.is_empty() {
            return None;
        }
        let limit = bytes.len().min(MAX_BLOCK);
        let mut end = limit;
        let mut hash = 0u32;
        let mut smallest = u32::MAX;
        for i in MIN_BLOCK - 1..limit {
            hash = (hash << 1).wrapping_add(GEAR[bytes[i] as usize]);
            // Use the high bits. A low-bit cutoff would ignore most of the
            // rolling window on repetitive text with short variable prefixes.
            let threshold = if i < TARGET_BLOCK { 1 << 17 } else { 1 << 19 };
            if hash < threshold {
                end = i + 1;
                break;
            }
            // If no natural cutoff is reached, prefer a local minimum to a
            // fixed 64 KiB cut. An insertion can then resynchronize sooner.
            if bytes.len() >= MAX_BLOCK && i >= TARGET_BLOCK && hash <= smallest {
                smallest = hash;
                end = i + 1;
            }
        }
        let (part, tail) = bytes.split_at(end);
        bytes = tail;
        Some(part)
    })
}
