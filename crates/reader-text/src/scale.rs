//! Area filtering of unpacked 2-bit coverage into MSB-first A2 masks.
//!
//! Coverage runs from 0 (transparent) to 3 (opaque). Four consecutive
//! samples share a byte, so [0, 1, 2, 3] packs to 0x1B.

use crate::Error;

pub(crate) const MAX_ALPHA: u8 = 3;
const PIXELS_PER_BYTE: usize = 4;

/// Modest enlargement is useful for headings on a single bitmap face.
pub(crate) fn valid_size(px: u16, native: u16) -> bool {
    px != 0 && px <= native.saturating_add(native / 4)
}

/// Keep the last, partially covered pixel. Return zero for invalid or
/// unrepresentable scale factors.
pub fn dimension(length: u16, px: u16, native: u16) -> u16 {
    checked_dimension(length, px, native).unwrap_or(0)
}

pub(crate) fn checked_dimension(length: u16, px: u16, native: u16) -> Result<u16, Error> {
    if !valid_size(px, native) {
        return Err(Error::InvalidSize);
    }
    let result = (u32::from(length) * u32::from(px)).div_ceil(u32::from(native));
    u16::try_from(result).map_err(|_| Error::Bounds)
}

/// Rows share bytes at their boundaries.
pub fn bytes(width: u16, height: u16) -> usize {
    (usize::from(width) * usize::from(height)).div_ceil(PIXELS_PER_BYTE)
}

#[inline]
fn bit_shift(index: usize) -> usize {
    (PIXELS_PER_BYTE - 1 - index % PIXELS_PER_BYTE) * 2
}

#[inline]
pub fn get(data: &[u8], index: usize) -> u8 {
    let shift = bit_shift(index);
    (data[index / PIXELS_PER_BYTE] >> shift) & MAX_ALPHA
}

#[inline]
pub fn set(data: &mut [u8], index: usize, value: u8) {
    let shift = bit_shift(index);
    let byte = &mut data[index / PIXELS_PER_BYTE];
    *byte = (*byte & !(MAX_ALPHA << shift)) | ((value & MAX_ALPHA) << shift);
}

// On this integer grid a source pixel spans px units and a destination
// pixel spans native units. Only visit source cells that intersect the box.
#[inline(always)]
fn overlaps(
    destination: u16,
    length: u16,
    px: u32,
    native: u32,
) -> impl Iterator<Item = (usize, u32)> + Clone {
    let start = u32::from(destination) * native;
    let end = (start + native).min(u32::from(length) * px);

    (start / px..end.div_ceil(px)).map(move |source| {
        let left = source * px;
        (source as usize, end.min(left + px) - start.max(left))
    })
}

/// Pack already validated samples without filtering or quantizing them.
pub(crate) fn pack_native(src: &[u8], dst: &mut [u8]) {
    let (groups, tail) = src.as_chunks::<4>();
    for (byte, &[a, b, c, d]) in dst.iter_mut().zip(groups) {
        *byte = (a << 6) | (b << 4) | (c << 2) | d;
    }

    if !tail.is_empty() {
        let last = &mut dst[groups.len()];
        *last = 0;
        for (index, sample) in tail.iter().enumerate() {
            *last |= sample << bit_shift(index);
        }
    }
}

/// Scale one glyph from its original mask (one byte per sample, 0..=3).
/// Bytes after the packed result remain untouched. No scratch space is needed.
pub fn scale(
    src: &[u8],
    width: u16,
    height: u16,
    px: u16,
    native: u16,
    dst: &mut [u8],
) -> Result<(), Error> {
    if !valid_size(px, native) {
        return Err(Error::InvalidSize);
    }

    let stride = usize::from(width);
    let src = src
        .get(..stride * usize::from(height))
        .ok_or(Error::Bounds)?;
    if src.iter().any(|&alpha| alpha > MAX_ALPHA) {
        return Err(Error::InvalidFont);
    }

    let output_width = checked_dimension(width, px, native)?;
    let output_height = checked_dimension(height, px, native)?;
    let output = dst
        .get_mut(..bytes(output_width, output_height))
        .ok_or(Error::NoSpace)?;
    if px == native {
        pack_native(src, output);
        return Ok(());
    }

    output.fill(0);
    let (px, native) = (u32::from(px), u32::from(native));

    // At right/bottom edges, the uncovered area remains transparent.
    let area = u64::from(native * native);
    let mut position = 0;

    for y in 0..output_height {
        let rows = overlaps(y, height, px, native);

        for x in 0..output_width {
            let columns = overlaps(x, width, px, native);
            let mut weighted_alpha = 0u64;

            for (sy, dy) in rows.clone() {
                for (sx, dx) in columns.clone() {
                    weighted_alpha += u64::from(src[sy * stride + sx]) * u64::from(dx * dy);
                }
            }

            // Round once after integrating over the full 2D footprint.
            let alpha = (weighted_alpha + area / 2) / area;
            set(output, position, alpha as u8);
            position += 1;
        }
    }

    Ok(())
}
