//! Random access to the 2 bpp subset of the LVGL binary font format.
//! See https://github.com/lvgl/lv_font_conv/blob/master/doc/font_spec.md

use core::cmp::Ordering;

use crate::{Error, FontMetrics, Glyph, ReadAt, decode};

const INDEX_HEADER_BYTES: u32 = 12;
const CMAP_RANGE_BYTES: u32 = 16;

const FORMAT_0_FULL: u8 = 0;
const SPARSE_FULL: u8 = 1;
const FORMAT_0_TINY: u8 = 2;
const SPARSE_TINY: u8 = 3;

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read<const N: usize>(src: &mut impl ReadAt, offset: u32) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    src.read_at(offset, &mut bytes)?;
    Ok(bytes)
}

/// Return the fixed header and the checked, exclusive end of this table.
fn table<const N: usize>(
    src: &mut impl ReadAt,
    start: u32,
    tag: &[u8; 4],
) -> Result<([u8; N], u32), Error> {
    if src.len().saturating_sub(start) < N as u32 {
        return Err(Error::InvalidFont);
    }

    let header = read::<N>(src, start)?;
    let size = u32_at(&header, 0);
    if &header[4..8] != tag || size < N as u32 || size > src.len() - start {
        return Err(Error::InvalidFont);
    }

    Ok((header, start + size))
}

fn parse_metrics(header: &[u8; 44]) -> Result<FontMetrics, Error> {
    let tables = u16_at(header, 12);
    let version = u32_at(header, 8);
    let bits_per_pixel = header[37];
    let compression = header[41];
    let subpixel_mode = header[42];

    if version != 1
        || !(3..=4).contains(&tables)
        || header[34..=36].iter().any(|&format| format > 1)
        || bits_per_pixel != 2
        || compression > 2
        || subpixel_mode != 0
    {
        return Err(Error::Unsupported);
    }

    let metrics = FontMetrics {
        px: u16_at(header, 14),
        ascent: u16_at(header, 16) as i16,
        descent: u16_at(header, 18) as i16,
        typo_ascent: u16_at(header, 20) as i16,
        typo_descent: u16_at(header, 22) as i16,
        line_gap: u16_at(header, 24) as i16,
    };
    if metrics.px == 0
        || metrics.ascent <= 0
        || metrics.descent > 0
        || !(1..=16).contains(&header[38])
        || !(1..=16).contains(&header[39])
        || header[40] > 16
    {
        return Err(Error::InvalidFont);
    }

    Ok(metrics)
}

/// Positions and counts only. No font table or decoded mask is retained here.
pub struct Font {
    metrics: FontMetrics,
    cmap: u32,
    ranges: u32,
    loca: u32,
    glyphs: u32,
    glyf: u32,
    end: u32,
    loca_stride: u8,
    advance_shift: u8,
    default_advance: u16,
    xy_bits: u8,
    wh_bits: u8,
    advance_bits: u8,
    compression: u8,
    kern: Option<Pairs>,
}

impl Font {
    pub fn open(src: &mut impl ReadAt) -> Result<Self, Error> {
        let (header, cmap) = table::<44>(src, 0, b"head")?;
        let metrics = parse_metrics(&header)?;

        let (map, loca) = table::<12>(src, cmap, b"cmap")?;
        let ranges = u32_at(&map, 8);
        let range_capacity = (loca - cmap - INDEX_HEADER_BYTES) / CMAP_RANGE_BYTES;
        if ranges == 0 || ranges > range_capacity {
            return Err(Error::InvalidFont);
        }

        let (index, glyf) = table::<12>(src, loca, b"loca")?;
        let glyphs = u32_at(&index, 8);
        let loca_stride = 2 << header[34];
        let glyph_capacity = (glyf - loca - INDEX_HEADER_BYTES) / loca_stride as u32;
        if !(2..=65_536).contains(&glyphs) || glyphs > glyph_capacity {
            return Err(Error::InvalidFont);
        }

        let (_, end) = table::<8>(src, glyf, b"glyf")?;
        let kern = if u16_at(&header, 12) == 4 {
            Some(Pairs::open(src, end, header[35], u16_at(&header, 32))?)
        } else {
            None
        };

        Ok(Self {
            metrics,
            cmap,
            ranges,
            loca,
            glyphs,
            glyf,
            end,
            loca_stride,
            advance_shift: 16 - 4 * header[36],
            default_advance: u16_at(&header, 30),
            xy_bits: header[38],
            wh_bits: header[39],
            advance_bits: header[40],
            compression: header[41],
            kern,
        })
    }

    pub fn metrics(&self) -> FontMetrics {
        self.metrics
    }

    fn glyph_id(&self, src: &mut impl ReadAt, codepoint: u32) -> Result<u32, Error> {
        char::from_u32(codepoint).ok_or(Error::MissingGlyph)?;

        let mut lo = 0;
        let mut hi = self.ranges;
        let directory = self.cmap + INDEX_HEADER_BYTES;

        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let range = read::<16>(src, directory + mid * CMAP_RANGE_BYTES)?;
            let first = u32_at(&range, 4);
            let length = u32::from(u16_at(&range, 8));

            if codepoint < first {
                hi = mid;
            } else if codepoint - first >= length {
                lo = mid + 1;
            } else {
                return self.lookup_range(src, &range, codepoint - first);
            }
        }

        Err(Error::MissingGlyph)
    }

    fn lookup_range(
        &self,
        src: &mut impl ReadAt,
        range: &[u8; 16],
        delta: u32,
    ) -> Result<u32, Error> {
        let offset = u32_at(range, 0);
        let base = u32::from(u16_at(range, 10));
        let entries = u32::from(u16_at(range, 12));
        let format = range[14];

        let bytes = match format {
            FORMAT_0_TINY => return Ok(base + delta),
            FORMAT_0_FULL => u32::from(u16_at(range, 8)),
            SPARSE_FULL => entries * 4,
            SPARSE_TINY => entries * 2,
            _ => return Err(Error::Unsupported),
        };

        let directory_end = INDEX_HEADER_BYTES + self.ranges * CMAP_RANGE_BYTES;
        let table_size = self.loca - self.cmap;
        if offset < directory_end || offset > table_size || bytes > table_size - offset {
            return Err(Error::InvalidFont);
        }

        let data = self.cmap + offset;
        let relative_id = if format == FORMAT_0_FULL {
            let id = read::<1>(src, data + delta)?[0];
            // Zero names the first glyph and marks later holes.
            if id == 0 && delta != 0 {
                return Err(Error::MissingGlyph);
            }
            u32::from(id)
        } else {
            sparse_id(src, data, entries, delta, format == SPARSE_TINY)?
        };

        Ok(base + relative_id)
    }

    fn bounds(&self, src: &mut impl ReadAt, id: u32) -> Result<(u32, u32), Error> {
        if id == 0 || id >= self.glyphs {
            return Err(Error::InvalidFont);
        }

        let stride = self.loca_stride as usize;
        let last = id + 1 == self.glyphs;
        let mut pair = [0; 8];
        let count = if last { stride } else { stride * 2 };
        let offset = self.loca + INDEX_HEADER_BYTES + id * stride as u32;
        src.read_at(offset, &mut pair[..count])?;

        let location = |offset| {
            if stride == 2 {
                u16_at(&pair, offset) as u32
            } else {
                u32_at(&pair, offset)
            }
        };

        let start = location(0);

        // The last glyph has no trailing loca sentinel. The following table
        // (e.g. kern) must still remain outside the decoder's input.
        let end = if last {
            self.end - self.glyf
        } else {
            location(stride)
        };
        if start < 8 || start >= end || end > self.end - self.glyf {
            return Err(Error::InvalidFont);
        }

        Ok((self.glyf + start, self.glyf + end))
    }

    /// Fetch metrics without decoding the bitmap. The lower-left corner is
    /// expressed relative to the pen and baseline, with positive Y upwards.
    pub fn glyph(&self, src: &mut impl ReadAt, codepoint: u32) -> Result<Glyph, Error> {
        let id = self.glyph_id(src, codepoint)?;
        let (start, end) = self.bounds(src, id)?;
        let header_bits = self.advance_bits + 2 * (self.xy_bits + self.wh_bits);
        let bytes = header_bits.div_ceil(8) as u32;
        if bytes > end - start {
            return Err(Error::InvalidFont);
        }

        let mut bits = decode::Bits::new(src, start, start + bytes);
        let advance = if self.advance_bits == 0 {
            self.default_advance
        } else {
            bits.read(self.advance_bits)?
        };
        let advance = (advance as u32) << self.advance_shift;

        Ok(Glyph {
            id,
            advance: i32::try_from(advance).map_err(|_| Error::InvalidFont)?,
            x: bits.signed(self.xy_bits)?,
            y: bits.signed(self.xy_bits)?,
            width: bits.read(self.wh_bits)?,
            height: bits.read(self.wh_bits)?,
            offset: start + (header_bits / 8) as u32,
            bit_offset: header_bits % 8,
            end,
        })
    }

    /// Write one unpacked alpha sample (0..=3) per pixel, in row-major order.
    pub fn decode(
        &self,
        src: &mut impl ReadAt,
        glyph: &Glyph,
        dst: &mut [u8],
    ) -> Result<(), Error> {
        if glyph.offset < self.glyf + 8 || glyph.end > self.end {
            return Err(Error::InvalidFont);
        }

        decode::unpack(src, glyph, self.compression, dst)
    }

    /// Pair adjustment in original Q16.16 pixels, indexed by glyph IDs.
    pub fn kerning(&self, src: &mut impl ReadAt, left: u32, right: u32) -> Result<i32, Error> {
        match &self.kern {
            None => Ok(0),
            Some(pairs) => pairs.adjustment(src, left, right),
        }
    }
}

fn sparse_id(
    src: &mut impl ReadAt,
    data: u32,
    entries: u32,
    delta: u32,
    tiny: bool,
) -> Result<u32, Error> {
    let mut lo = 0;
    let mut hi = entries;

    while lo < hi {
        let mid = (lo + hi) / 2;
        let code = u32::from(u16::from_le_bytes(read(src, data + 2 * mid)?));

        match delta.cmp(&code) {
            Ordering::Less => hi = mid,
            Ordering::Greater => lo = mid + 1,
            Ordering::Equal if tiny => return Ok(mid),
            Ordering::Equal => {
                let offset = data + 2 * (entries + mid);
                return Ok(u32::from(u16::from_le_bytes(read(src, offset)?)));
            }
        }
    }

    Err(Error::MissingGlyph)
}

/// Sorted kern format 0. Keep just the outer bounds so unrelated scripts
/// never need to search this optional table.
struct Pairs {
    data: u32,
    count: u32,
    first: u32,
    last: u32,
    stride: u8,
    scale: u16,
}

impl Pairs {
    fn open(src: &mut impl ReadAt, offset: u32, id_format: u8, scale: u16) -> Result<Self, Error> {
        let (header, end) = table::<16>(src, offset, b"kern")?;
        if header[8] != 0 {
            return Err(Error::Unsupported);
        }

        let stride = 2 << id_format;
        let count = u32_at(&header, 12);
        let data = offset + 16;
        if count == 0 || count > (end - data) / (stride as u32 + 1) {
            return Err(Error::InvalidFont);
        }

        let mut pairs = Self {
            data,
            count,
            first: 0,
            last: 0,
            stride,
            scale,
        };
        pairs.first = pairs.pair(src, 0)?.0;
        pairs.last = pairs.pair(src, count - 1)?.0;
        Ok(pairs)
    }

    fn pair(&self, src: &mut impl ReadAt, index: u32) -> Result<(u32, u32), Error> {
        let offset = self.data + index * self.stride as u32;
        if self.stride == 2 {
            let pair = read::<2>(src, offset)?;
            Ok((pair[0] as u32, pair[1] as u32))
        } else {
            let pair = read::<4>(src, offset)?;
            Ok((u16_at(&pair, 0) as u32, u16_at(&pair, 2) as u32))
        }
    }

    fn adjustment(&self, src: &mut impl ReadAt, left: u32, right: u32) -> Result<i32, Error> {
        if left < self.first || left > self.last {
            return Ok(0);
        }

        let mut lo = 0;
        let mut hi = self.count;

        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = self.pair(src, mid)?;

            match (left, right).cmp(&key) {
                Ordering::Less => hi = mid,
                Ordering::Greater => lo = mid + 1,
                Ordering::Equal => {
                    let values = self.data + self.count * self.stride as u32;
                    let value = read::<1>(src, values + mid)?[0] as i8;
                    // FP4.4 × FP12.4 gives eight fractional bits before conversion.
                    let adjustment = i64::from(value) * i64::from(self.scale) * 256;
                    return i32::try_from(adjustment).map_err(|_| Error::InvalidFont);
                }
            }
        }

        Ok(0)
    }
}
