use crate::{Block, Error, MAX_BLOCK, MAX_DOCS, Meta, Progress, ReadingState, Result, TITLE_MAX};

pub const MAGIC: &[u8] = b"FMR3";
pub const COUNT: usize = 4;
pub const NEXT_ID: usize = 8;
pub const NEXT_SERIAL: usize = 12;
pub const END: usize = 16;
pub const UNFINISHED: usize = 20;
pub const PHASE: usize = 21;
// Reserved bytes between the original FMR3 headers. A transaction ID identifies
// a request, never a document revision. The last receipt survives lost replies.
pub const POLICY: usize = 22;
pub const FORMAT: usize = 23;
pub const PENDING_TX: usize = 24;
pub const EXPECT_BASE: usize = 32;
pub const PENDING: usize = 64;
pub const LAST_TX: usize = 152;
pub const RETIRED: usize = 160;
pub const LAST_ID: usize = 248;
pub const EXPECT_PATCH: usize = 252;
pub const HAS_PATCH: usize = 284;
pub const EXPECT_FORMAT: usize = 285;
pub const HAS_MARKER: usize = 286;
pub const FIRST: usize = 320;
pub const REC: usize = 168;
// Reserved bytes of a published FMR3 record, ignored by older readers.
// Header and Progress writes deliberately leave them untouched.
pub const DOC_CRC: usize = 84;
pub const DOC_FLAGS: usize = 99;
pub const HAS_CRC: u8 = 4;
pub const MARKDOWN: u8 = 8;
pub const OVERLAY: u8 = 0x30;
const STATE_BITS: u8 = 3;
const PROGRESS: usize = 88;
const OFFSET_Y: usize = 4;
const RESTART: usize = 76;
pub const TAIL: usize = FIRST + MAX_DOCS * REC;
pub const ENTRY: usize = 44;
pub const PAGE: u32 = 24;
pub const CHECK: usize = TAIL + PAGE as usize * ENTRY;
pub const ROOT_LEN: usize = CHECK + 32;
const _: () = assert!(ROOT_LEN <= 4096);

pub fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

pub fn put(data: &mut [u8], at: usize, n: u32) {
    data[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

pub fn slot(index: usize) -> usize {
    FIRST + REC * index
}

/// A mode change invalidates visual line boundaries, not source byte anchors.
/// Apply it in the same root transaction as the rest of the document settings.
pub fn change_markdown(root: &mut [u8], at: usize, enabled: bool) -> bool {
    let flags = &mut root[at + DOC_FLAGS];
    if (*flags & MARKDOWN != 0) == enabled {
        return false;
    }
    *flags ^= MARKDOWN;
    // Older records may only carry evidence of reading in the vertical offset.
    ReadingState::read(root, at).write(root, at);
    let data = &mut root[at + PROGRESS..at + REC];
    put(data, RESTART, 0);
    put(data, OFFSET_Y, 0);
    true
}

#[derive(Clone, Copy, Default)]
pub struct Header {
    pub meta: Meta,
    pub manifest_bank: u8,
    pub title_bank: u8,
    pub title_hash: [u8; 32],
}

impl Header {
    pub fn read(root: &[u8], at: usize) -> Self {
        let row = &root[at..at + 88];
        Self {
            meta: Meta {
                id: word(row, 0),
                version: word(row, 4),
                len: word(row, 8),
                blocks: word(row, 12),
                title_bytes: u16::from_le_bytes([row[16], row[17]]),
                hash: row[20..52].try_into().unwrap(),
            },
            manifest_bank: row[18],
            title_bank: row[19],
            title_hash: row[52..84].try_into().unwrap(),
        }
    }

    pub fn write(&self, root: &mut [u8], at: usize) {
        let row = &mut root[at..at + 88];
        put(row, 0, self.meta.id);
        put(row, 4, self.meta.version);
        put(row, 8, self.meta.len);
        put(row, 12, self.meta.blocks);
        row[16..18].copy_from_slice(&self.meta.title_bytes.to_le_bytes());
        row[18] = self.manifest_bank;
        row[19] = self.title_bank;
        row[20..52].copy_from_slice(&self.meta.hash);
        row[52..84].copy_from_slice(&self.title_hash);
    }

    pub fn validate(&self) -> Result<()> {
        if self.meta.id == 0
            || self.meta.version == 0
            || self.meta.title_bytes == 0
            || self.meta.title_bytes as usize > TITLE_MAX
            || self.meta.blocks > self.meta.len
            || self.title_bank > 1
            || self.manifest_bank > 1
        {
            return Err(Error::Corrupt);
        }
        Ok(())
    }

    pub fn title(&self) -> Name {
        Name::title(self.meta.id, self.title_bank)
    }

    pub fn page(&self, number: u32) -> Name {
        Name::new(b'm', self.meta.id, self.manifest_bank, number)
    }

    pub fn pages(&self) -> u32 {
        self.meta.blocks.div_ceil(PAGE)
    }
}

impl ReadingState {
    pub(crate) fn read(root: &[u8], at: usize) -> Self {
        let data = &root[at + PROGRESS..at + REC];
        match root[at + DOC_FLAGS] & STATE_BITS {
            1 => Self::New,
            2 => Self::Reading,
            3 => Self::Finished,
            // Legacy progress can only demonstrate a previous opening by its position or marks.
            _ if word(data, 0) != 0 || word(data, OFFSET_Y) != 0 || data[10] != 0 => Self::Reading,
            _ => Self::New,
        }
    }

    pub(crate) fn write(self, root: &mut [u8], at: usize) {
        root[at + DOC_FLAGS] = (root[at + DOC_FLAGS] & !STATE_BITS) | self as u8;
    }
}

impl Progress {
    pub(crate) fn read(root: &[u8], at: usize) -> Self {
        let data = &root[at + PROGRESS..at + REC];
        Self {
            byte_offset: word(data, 0),
            restart: word(data, RESTART),
            offset_y: word(data, OFFSET_Y) as i32,
            px: u16::from_le_bytes([data[8], data[9]]),
            count: data[10],
            bookmarks: core::array::from_fn(|i| word(data, 12 + i * 4)),
        }
    }

    pub(crate) fn write(&self, root: &mut [u8], at: usize) {
        let data = &mut root[at + PROGRESS..at + REC];
        put(data, 0, self.byte_offset);
        put(data, RESTART, self.restart);
        put(data, OFFSET_Y, self.offset_y as u32);
        data[8..10].copy_from_slice(&self.px.to_le_bytes());
        data[10] = self.count;
        for (i, &offset) in self.bookmarks.iter().enumerate() {
            put(data, 12 + i * 4, offset);
        }
    }

    pub(crate) fn validate(&self, len: u32) -> Result<()> {
        if self.count as usize > self.bookmarks.len()
            || self.byte_offset > len
            || self.restart > self.byte_offset
            || !matches!(self.px, 20 | 24 | 28 | 32)
            || self.bookmarks[..self.count as usize]
                .iter()
                .any(|&p| p > len)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
pub struct Record {
    pub start: u32,
    pub serial: u32,
    pub block: Block,
}

impl Record {
    pub fn read(data: &[u8]) -> Result<Self> {
        let start = word(data, 0);
        let serial = word(data, 4);
        let len = word(data, 8);
        if serial == 0 || len == 0 || len as usize > MAX_BLOCK || start.checked_add(len).is_none() {
            return Err(Error::Corrupt);
        }
        Ok(Self {
            start,
            serial,
            block: Block {
                len,
                hash: data[12..44].try_into().unwrap(),
            },
        })
    }

    pub fn write(&self, data: &mut [u8]) {
        put(data, 0, self.start);
        put(data, 4, self.serial);
        put(data, 8, self.block.len);
        data[12..44].copy_from_slice(&self.block.hash);
    }

    pub fn end(&self) -> u32 {
        self.start + self.block.len
    }

    pub fn contains(&self, offset: u32) -> bool {
        (self.start..self.end()).contains(&offset)
    }
}

/// A physical filename depends only on stable numeric ids.
/// Titles and hashes never become filenames.
pub struct Name([u8; 18]);

impl Name {
    fn new(kind: u8, id: u32, bank: u8, number: u32) -> Self {
        let mut bytes = [0; 18];
        bytes[0] = kind;
        hex(id, &mut bytes[1..9]);
        bytes[9] = b'0' + bank;
        hex(number, &mut bytes[10..]);
        Self(bytes)
    }

    pub fn data(serial: u32) -> Self {
        Self::new(b'b', serial, 0, 0)
    }

    pub fn title(id: u32, bank: u8) -> Self {
        Self::new(b't', id, bank, 0)
    }

    pub fn overlay(id: u32, bank: u8) -> Self {
        Self::new(b'o', id, bank >> 4, 0)
    }

    pub fn as_str(&self) -> &str {
        // Names contain only an ASCII prefix and hex digits.
        core::str::from_utf8(&self.0).unwrap_or_else(|_| unreachable!())
    }
}

fn hex(mut value: u32, out: &mut [u8]) {
    for byte in out.iter_mut().rev() {
        *byte = b"0123456789abcdef"[(value & 15) as usize];
        value >>= 4;
    }
}
