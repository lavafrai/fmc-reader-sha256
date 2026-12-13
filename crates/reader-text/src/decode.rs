//! MSB-first fields and modified I3BN runs in LVGL's binary glyph records.
//! See https://github.com/lvgl/lv_font_conv/blob/master/lib/font/compress.js

use crate::{Error, Glyph, ReadAt};

const CHUNK_BYTES: usize = 128;
const UNCOMPRESSED: u8 = 0;
const RLE_WITH_XOR: u8 = 1;

/// Refill in bounded chunks. A damaged record cannot consume the next glyph.
pub(crate) struct Bits<'a, R> {
    src: &'a mut R,
    next: u32,
    end: u32,
    bytes: [u8; CHUNK_BYTES],
    cursor: usize,
    valid: usize,
    word: u32,
    available: u8,
}

impl<'a, R: ReadAt> Bits<'a, R> {
    pub(crate) fn new(src: &'a mut R, start: u32, end: u32) -> Self {
        Self {
            src,
            next: start,
            end,
            bytes: [0; CHUNK_BYTES],
            cursor: 0,
            valid: 0,
            word: 0,
            available: 0,
        }
    }

    fn refill(&mut self) -> Result<(), Error> {
        if self.next >= self.end {
            return Err(Error::InvalidFont);
        }

        let size = CHUNK_BYTES.min((self.end - self.next) as usize);
        self.src.read_at(self.next, &mut self.bytes[..size])?;
        self.next += size as u32;
        self.cursor = 0;
        self.valid = size;
        Ok(())
    }

    /// Fetch at most 16 bits. At most seven buffered bits precede a read.
    pub(crate) fn read(&mut self, count: u8) -> Result<u16, Error> {
        debug_assert!(count <= 16);

        while self.available < count {
            if self.cursor == self.valid {
                self.refill()?;
            }

            self.word = self.word << 8 | self.bytes[self.cursor] as u32;
            self.cursor += 1;
            self.available += 8;
        }

        self.available -= count;
        let mask = (1 << count) - 1;
        Ok(((self.word >> self.available) & mask) as u16)
    }

    pub(crate) fn signed(&mut self, count: u8) -> Result<i16, Error> {
        let shift = 16 - count;
        Ok(((self.read(count)? << shift) as i16) >> shift)
    }

    /// Two identical literals enter run mode. Short runs end in a zero.
    /// Eleven one-bits introduce the extended counter, including zero.
    fn extra_pixels(&mut self) -> Result<usize, Error> {
        for extra in 0..=10 {
            if self.read(1)? == 0 {
                return Ok(extra);
            }
        }

        Ok(10 + self.read(6)? as usize)
    }

    fn read_pixels(&mut self, pixels: &mut [u8], compressed: bool) -> Result<(), Error> {
        let mut previous = None;
        let mut position = 0;

        while position < pixels.len() {
            let alpha = self.read(2)? as u8;
            pixels[position] = alpha;
            position += 1;

            if !compressed || previous != Some(alpha) {
                previous = Some(alpha);
                continue;
            }

            let end = position + self.extra_pixels()?;
            let run = pixels.get_mut(position..end).ok_or(Error::InvalidFont)?;
            run.fill(alpha);
            position = end;

            // A run of 75 pixels can be followed by the same literal again.
            previous = None;
        }

        Ok(())
    }
}

pub(crate) fn unpack(
    src: &mut impl ReadAt,
    glyph: &Glyph,
    compression: u8,
    dst: &mut [u8],
) -> Result<(), Error> {
    let width = glyph.width as usize;
    let len = width * glyph.height as usize;
    let pixels = dst.get_mut(..len).ok_or(Error::NoSpace)?;

    if glyph.bit_offset > 7 || glyph.end < glyph.offset || glyph.end > src.len() {
        return Err(Error::InvalidFont);
    }

    let mut bits = Bits::new(src, glyph.offset, glyph.end);
    bits.read(glyph.bit_offset)?;
    bits.read_pixels(pixels, compression != UNCOMPRESSED)?;

    // The filter operates on rows, while a run can cross row boundaries.
    if compression == RLE_WITH_XOR {
        for i in width..len {
            pixels[i] ^= pixels[i - width];
        }
    }

    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/decode.rs"]
mod tests;
