//! LZ4 blocks with a shared prefix per 16 KiB window. The hash chains are
//! built once on the desktop, even when a batch needs a shorter retry.
use document_sync::{BATCH, HISTORY, MAX_DECODED, op};

fn length(out: &mut Vec<u8>, n: usize) {
    if n >= 15 {
        let mut extra = n - 15;
        while extra >= 255 {
            out.push(255);
            extra -= 255;
        }
        out.push(extra as u8);
    }
}

pub struct Window<'a> {
    bytes: &'a [u8],
    previous: Vec<u16>,
    packed: Vec<u8>,
}

impl<'a> Window<'a> {
    pub fn new(bytes: &'a [u8], compress: bool) -> Self {
        debug_assert!(bytes.len() <= HISTORY);
        let mut previous = Vec::new();
        if compress && bytes.len() >= 13 {
            let mut heads = vec![u16::MAX; HISTORY];
            for (i, key) in bytes.windows(4).enumerate() {
                let hash =
                    u32::from_le_bytes(key.try_into().unwrap()).wrapping_mul(2654435761) >> 18;
                previous.push(std::mem::replace(&mut heads[hash as usize], i as u16));
            }
        }
        Self { bytes, previous, packed: Vec::new() }
    }

    fn pack(&mut self, start: usize, end: usize) {
        let out = &mut self.packed;
        out.clear();
        out.extend(((end - start) as u16).to_le_bytes());
        let mut literal = start;
        let mut i = start;
        while i + 12 <= end {
            let max = end - i - 5;
            let mut best = 3;
            let mut distance = 0;
            let mut at = self.previous[i] as usize;
            for _ in 0..96 {
                if at >= i {
                    break;
                }
                if self.bytes[at + best] == self.bytes[i + best] {
                    let mut n = 0;
                    while n < max && self.bytes[at + n] == self.bytes[i + n] {
                        n += 1;
                    }
                    if n > best {
                        best = n;
                        distance = i - at;
                        if n == max {
                            break;
                        }
                    }
                }
                at = self.previous[at] as usize;
            }
            if distance == 0 {
                i += 1;
                continue;
            }
            let n = i - literal;
            out.push(((n.min(15) << 4) | (best - 4).min(15)) as u8);
            length(out, n);
            out.extend(&self.bytes[literal..i]);
            out.extend((distance as u16).to_le_bytes());
            length(out, best - 4);
            i += best;
            literal = i;
        }
        out.push(((end - literal).min(15) << 4) as u8);
        length(out, end - literal);
        out.extend(&self.bytes[literal..end]);
    }

    pub fn batch(&mut self, start: usize) -> (u8, usize, &[u8]) {
        let left = self.bytes.len() - start;
        if !self.previous.is_empty() {
            let mut n = left.min(MAX_DECODED);
            loop {
                self.pack(start, start + n);
                let bytes = self.packed.len();
                if bytes <= BATCH && bytes < n {
                    return (op::WRITE_LZ4, n, &self.packed);
                }
                if n <= BATCH {
                    break;
                }
                n = (n * (BATCH - 32) / bytes).max(BATCH);
            }
        }
        let n = left.min(BATCH);
        (op::WRITE, n, &self.bytes[start..start + n])
    }
}
