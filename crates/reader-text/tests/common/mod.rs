pub fn table(data: &mut Vec<u8>, size: u32, tag: &[u8; 4], field: u32) {
    data.extend(size.to_le_bytes());
    data.extend(tag);
    data.extend(field.to_le_bytes());
}

/// Small artificial font with four cmap encodings and 20-bit glyph headers.
pub fn fixture() -> Vec<u8> {
    let mut font = Vec::new();
    table(&mut font, 48, b"head", 1);
    for field in [3_i16, 16, 14, -4, 12, -3, 1, -4, 14, 0, 16] {
        font.extend(field.to_le_bytes());
    }
    font.extend([0, 0, 1, 2, 4, 3, 6, 0, 0, 0, 0, 0, 0, 0]);

    table(&mut font, 92, b"cmap", 4);
    for (offset, start, len, base, entries, format) in [
        (76_u32, 65_u32, 3_u16, 1_u16, 3_u16, 0),
        (80, 0x10000, 5, 3, 2, 1),
        (0, 0x10010, 2, 5, 2, 2),
        (88, 0x11000, 3, 7, 2, 3),
    ] {
        font.extend(offset.to_le_bytes());
        font.extend(start.to_le_bytes());
        font.extend(len.to_le_bytes());
        font.extend(base.to_le_bytes());
        font.extend(entries.to_le_bytes());
        font.extend([format, 0]);
    }
    font.extend([0, 0, 1, 0, 0, 0, 4, 0, 1, 0, 0, 0, 0, 0, 2, 0]);

    table(&mut font, 32, b"loca", 9);
    for off in [8_u16, 8, 12, 16, 20, 24, 28, 32, 36, 0] {
        font.extend(off.to_le_bytes());
    }

    font.extend(40_u32.to_le_bytes());
    font.extend(b"glyf");
    for _ in 0..8 {
        let word = (23_u32 << 26) | (15 << 22) | (14 << 18) | (4 << 15) | (1 << 12) | (0x1b << 4);
        font.extend(word.to_be_bytes());
    }

    font
}
