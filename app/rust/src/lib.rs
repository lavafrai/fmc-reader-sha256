//! Stateless operations shared by JNI, Kotlin/Native and raw WebAssembly.
//! See include/fmc_reader_bridge.h for the byte layout.
mod ffi;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod jvm;

// Use the same SDK codec and compressor as the desktop client without
// pulling its OS-specific Bluetooth stack into the mobile or web builds.
#[path = "../../../crates/reader-cli/src/transport/link.rs"]
mod link;
#[path = "../../../crates/reader-cli/src/lz4.rs"]
mod lz4;

#[cfg(test)]
mod hex;
#[cfg(test)]
mod tests;
#[cfg(test)]
use hex::from_hex;

use document_store::{MAX_PATCHES, chunks, digest};
use document_sync::{MAX_DECODED, op};

type Output = Result<Vec<u8>, &'static str>;

fn invoke(op: i32, input: &[u8]) -> Output {
    match op {
        1 => Ok(digest(input).to_vec()),
        2 | 3 => {
            let (key, data) = input.split_first_chunk::<16>().ok_or("Missing SDK key")?;
            if op == 2 {
                let (command, payload) = data.split_first_chunk().ok_or("Missing SDK command")?;
                // The SDK decoder accepts up to 4096 encrypted bytes,
                // including a four-byte CRC and at least one padding byte.
                if payload.len() > 4096 - 5 {
                    return Err("SDK payload too large");
                }
                Ok(link::encode(key, u16::from_le_bytes(*command), payload))
            } else {
                Ok(decode_frame(key, data))
            }
        }
        4 => {
            if input.len() > MAX_DECODED {
                return Err("Batch exceeds WRITE_LZ4 limit");
            }
            let mut window = lz4::Window::new(input, true);
            let (command, n, payload) = window.batch(0);
            // The CLI can retry a shorter prefix. A bridge call must cover
            // the entire input, otherwise the caller falls back to WRITE.
            if command == op::WRITE_LZ4 && n == input.len() {
                Ok(payload.to_vec())
            } else {
                Ok(Vec::new())
            }
        }
        5 => effective_text(input),
        6 => {
            let mut manifest = Vec::new();
            for block in chunks(input) {
                manifest.extend((block.len() as u32).to_le_bytes());
                manifest.extend(digest(block));
            }
            Ok(manifest)
        }
        _ => Err("Unknown bridge operation"),
    }
}

fn decode_frame(key: &[u8; 16], data: &[u8]) -> Vec<u8> {
    // The CLI parser can resynchronize a stream. Here the caller has already
    // split the stream and must supply exactly one complete frame.
    let Some((header, body)) = data.split_first_chunk::<11>() else {
        return Vec::new();
    };
    if header[0] != 0xf5
        || body.len() > 4096
        || body.len() != usize::from(u16::from_be_bytes([header[1], header[2]]))
    {
        return Vec::new();
    }
    let mut frames = link::Frames::default();
    frames.push(data);
    let Some((command, data)) = frames.next(key) else {
        return Vec::new();
    };
    let mut result = Vec::with_capacity(2 + data.len());
    result.extend(command.to_le_bytes());
    result.extend(data);
    result
}

fn effective_text(input: &[u8]) -> Output {
    let (size, data) = input.split_first_chunk().ok_or("Missing base length")?;
    let len = u32::from_le_bytes(*size) as usize;
    let (base, edits) = data.split_at_checked(len).ok_or("Truncated base")?;
    let (patches, tail) = edits.as_chunks::<5>();
    if !tail.is_empty() || patches.len() > MAX_PATCHES {
        return Err("Invalid overlay size");
    }
    let mut text = base.to_vec();
    let mut next = 0;
    // Match reader-cli's checkbox restrictions on both original and new bytes.
    for &[a, b, c, d, value] in patches {
        let at = u32::from_le_bytes([a, b, c, d]) as usize;
        if at < next || at >= len {
            return Err("Invalid checkbox offset");
        }
        if !matches!(value, b'x' | b'X' | b' ') || !matches!(text[at], b'x' | b'X' | b' ') {
            return Err("Invalid checkbox patch");
        }
        text[at] = value;
        next = at + 1;
    }
    Ok(text)
}
