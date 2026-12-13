mod common;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use common::{fixture, table};
use reader_text::{CachedLine, Engine, Error, Font, GlyphCache, Paged, ReadAt, Runs, Style};

#[test]
fn all_cmaps_non_bmp_and_sparse_gaps() {
    let data = fixture();
    let mut src = data.as_slice();
    let font = Font::open(&mut src).unwrap();

    for (codepoint, id) in [
        (65, 1),
        (67, 2),
        (0x10000, 4),
        (0x10004, 3),
        (0x10010, 5),
        (0x10011, 6),
        (0x11000, 7),
        (0x11002, 8),
    ] {
        assert_eq!(font.glyph(&mut src, codepoint).unwrap().id, id);
    }

    for codepoint in [
        64, 66, 68, 0xd800, 0x10001, 0x10012, 0x11001, 0x11003, 0x110000,
    ] {
        assert_eq!(font.glyph(&mut src, codepoint), Err(Error::MissingGlyph));
    }
}

#[test]
fn signed_bearings_fractional_advance_and_unaligned_mask() {
    let data = fixture();
    let mut src = data.as_slice();
    let font = Font::open(&mut src).unwrap();

    let metrics = font.metrics();
    assert_eq!(
        (metrics.px, metrics.ascent, metrics.descent, metrics.line_gap),
        (16, 14, -4, 1)
    );

    let glyph = font.glyph(&mut src, 0x11002).unwrap();
    assert_eq!((glyph.advance, glyph.x, glyph.y), (23 << 12, -1, -2));
    assert_eq!((glyph.width, glyph.height, glyph.bit_offset), (4, 1, 4));
    assert_eq!(font.kerning(&mut src, 1, 2), Ok(0));

    let mut dst = [99; 5];
    assert_eq!(font.decode(&mut src, &glyph, &mut dst[..3]), Err(Error::NoSpace));
    font.decode(&mut src, &glyph, &mut dst).unwrap();
    assert_eq!(dst, [0, 1, 2, 3, 99]);
}

#[test]
fn monospaced_integer_advance_and_scaled_kerning() {
    let mut data = fixture();
    data[12] = 4;
    data[30] = 9;
    data[32] = 20;
    data[36] = 0;
    data[40] = 0;

    // Drop the six advance bits. X, Y, W, H and the mask follow immediately.
    let word = (15_u32 << 28) | (14 << 24) | (4 << 21) | (1 << 18) | (0x1b << 10);
    data[180..184].copy_from_slice(&word.to_be_bytes());

    table(&mut data, 20, b"kern", 0);
    data.extend(1_u32.to_le_bytes());
    data.extend([1, 2, 5, 0]);

    let mut src = data.as_slice();
    let font = Font::open(&mut src).unwrap();

    let glyph = font.glyph(&mut src, 65).unwrap();
    assert_eq!((glyph.advance, glyph.x, glyph.y), (9 << 16, -1, -2));
    assert_eq!(font.kerning(&mut src, 1, 2), Ok(100 << 8));

    let mut out = [0; 4];
    font.decode(&mut src, &glyph, &mut out).unwrap();
    assert_eq!(out, [0, 1, 2, 3]);
}

#[test]
fn metric_reads_end_at_the_last_header_byte_and_io_errors_propagate() {
    struct Traced<'a> {
        data: &'a [u8],
        readable: u32,
    }

    impl ReadAt for Traced<'_> {
        fn len(&self) -> u32 {
            self.data.len() as u32
        }

        fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
            if offset + dst.len() as u32 > self.readable {
                return Err(Error::Io);
            }
            self.data.read_at(offset, dst)
        }
    }

    let data = fixture();
    let mut src = Traced { data: &data, readable: 180 };
    let font = Font::open(&mut src).unwrap();
    assert_eq!(font.glyph(&mut src, 65), Err(Error::Io));

    src.readable += 3;
    let glyph = font.glyph(&mut src, 65).unwrap();
    assert_eq!(font.decode(&mut src, &glyph, &mut [0; 4]), Err(Error::Io));
}

#[test]
fn rejects_truncation_and_invalid_ranges_before_reading_other_tables() {
    let data = fixture();

    for end in 0..data.len() {
        assert!(Font::open(&mut &data[..end]).is_err());
    }

    for offset in [0, 4, 38, 48, 52, 56, 140, 144, 148, 172, 176] {
        let mut bad = data.clone();
        bad[offset..offset + 4].fill(0xff);
        assert!(Font::open(&mut bad.as_slice()).is_err());
    }

    for offset in [60, 154, 156] {
        let mut bad = data.clone();
        bad[offset..offset + 2].fill(0xff);
        let mut src = bad.as_slice();
        let font = Font::open(&mut src).unwrap();
        assert_eq!(font.glyph(&mut src, 65), Err(Error::InvalidFont));
    }
}

struct OriginalFont(File);

impl ReadAt for OriginalFont {
    fn len(&self) -> u32 {
        5_320_508
    }

    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
        self.0
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|_| Error::Io)?;
        self.0.read_exact(dst).map_err(|_| Error::Io)
    }
}

#[test]
#[ignore = "set SANS32_FONT to the JX402 1.0.0.73 sans32.font file"]
fn original_sans32_styled_rows_agree_at_every_size() {
    let path = std::env::var_os("SANS32_FONT").expect("SANS32_FONT");
    let mut font = OriginalFont(File::open(path).unwrap());
    let mut pages = [0; Paged::<OriginalFont>::BYTES];
    let mut src = Paged::new(&mut font, &mut pages).unwrap();
    let mut glyphs = [0; 32 * 1024];
    let mut scratch = [0; 3072];
    let cache = GlyphCache::new(&mut glyphs, 160).unwrap();
    let mut engine = Engine::open(1, &mut src, cache, &mut scratch).unwrap();
    let mut slot = [0; 6656];
    let mut line = CachedLine::new(&mut slot);

    for px in [20, 24, 28, 32, 36, 40] {
        for (text, style) in [
            ("Ёжик, путь", Style::BOLD | Style::ITALIC),
            ("東京 한글", Style::MARK),
            ("a = 42", Style::CODE),
            ("Go дальше", Style::LINK | Style::ITALIC),
            ("ABC", Style::STRIKE | Style::UNDERLINE),
        ] {
            let mut cursor = engine.cursor(px).unwrap();
            let mut runs = Runs::default();
            for (i, ch) in text.char_indices() {
                let before = cursor.metrics().advance;
                let after = cursor.push_styled(ch, style).unwrap().advance;
                runs.push(i, i + ch.len_utf8(), style, before, after)
                    .unwrap();
            }
            let metrics = cursor.metrics();
            let mut job = line
                .begin_styled(&mut engine, text, px, metrics, &runs)
                .unwrap()
                .unwrap();
            while !job.step(&mut engine, 1).unwrap() {}
            line = job.into_line();
            assert_ne!(line.ink().width, 0);
            assert_eq!(line.metrics(), metrics);
            assert_eq!(
                line.bytes_used(),
                CachedLine::required_bytes(text, metrics).unwrap() + runs.bytes_used()
            );
        }
    }
}

#[test]
#[ignore = "set SANS32_FONT to the JX402 1.0.0.73 sans32.font file"]
fn original_sans32_all_glyphs() {
    let path = std::env::var_os("SANS32_FONT").expect("SANS32_FONT");
    let mut file = OriginalFont(File::open(path).unwrap());
    assert_eq!(file.0.metadata().unwrap().len(), file.len() as u64);

    let mut pages = [0; Paged::<OriginalFont>::BYTES];
    let mut src = Paged::new(&mut file, &mut pages).unwrap();
    let font = Font::open(&mut src).unwrap();

    let metrics = font.metrics();
    assert_eq!((metrics.px, metrics.ascent, metrics.descent), (32, 43, -18));
    assert_eq!(
        (metrics.typo_ascent, metrics.typo_descent, metrics.line_gap),
        (31, -8, 0)
    );

    assert_eq!(font.kerning(&mut src, 775, 777), Ok(-15 << 12));
    assert_eq!(font.kerning(&mut src, 1973, 1964), Ok(-26 << 12));
    assert_eq!(font.kerning(&mut src, 775, 776), Ok(0));

    let glyph = font.glyph(&mut src, 'р' as u32).unwrap();
    assert_eq!((glyph.id, glyph.advance, glyph.x, glyph.y), (589, 317 << 12, 2, -7));
    assert_eq!((glyph.width, glyph.height), (17, 25));

    let mut mask = [0; 2736];
    let mut count = 0;
    let mut samples = 0;
    let mut checksum = 0x811c_9dc5_u32;

    // All ranges in this particular font end within the BMP.
    for codepoint in 0..=0xffff {
        let glyph = match font.glyph(&mut src, codepoint) {
            Ok(glyph) => glyph,
            Err(Error::MissingGlyph) => continue,
            Err(e) => panic!("U+{codepoint:04X}: {e:?}"),
        };

        count += 1;
        assert_eq!(glyph.id, count);

        let len = glyph.width as usize * glyph.height as usize;
        font.decode(&mut src, &glyph, &mut mask[..len]).unwrap();
        samples += len;

        for &a in &mask[..len] {
            checksum = (checksum ^ a as u32).wrapping_mul(16_777_619);
        }
    }

    // FNV-1a over the unfiltered 2-bit samples, checked independently of Rust.
    assert_eq!((count, samples, checksum), (36_020, 29_528_305, 0x1678_ff66));
}
