//! Packet codec. The SDK delivers whole messages, but may duplicate or reorder them.

pub const VERSION: u8 = 4;
pub const PACKET: usize = 128;
pub const HEADER: usize = 14;
pub const PAYLOAD: usize = PACKET - HEADER;
pub const BATCH: usize = 2022;
pub const MAX_PARTS: usize = BATCH.div_ceil(PAYLOAD);
pub const REPLY: u8 = 0x80;

pub mod op {
    pub const HELLO: u8 = 1;
    pub const INFO: u8 = 2;
    pub const LIST: u8 = 3;
    pub const META: u8 = 4;
    pub const MANIFEST: u8 = 5;
    pub const READ: u8 = 6;
    pub const BEGIN: u8 = 7;
    pub const OFFER: u8 = 8;
    pub const WRITE: u8 = 9;
    pub const COMMIT: u8 = 10;
    pub const ABORT: u8 = 11;
    pub const RENAME: u8 = 12;
    pub const DELETE: u8 = 13;
    pub const GC: u8 = 14;
    pub const CLOSE: u8 = 15;
    pub const READ_OVERLAY: u8 = 16;
    pub const SET_FORMAT: u8 = 17;
    pub const WRITE_LZ4: u8 = 18;
    pub const TX_STATUS: u8 = 19;
    pub const RESUME: u8 = 20;
    /// Only a still-damaged edits file may be discarded. Payload is ID + base hash.
    pub const DISCARD_DAMAGED_EDITS: u8 = 21;
}

pub mod status {
    pub const OK: u8 = 0;
    pub const PENDING: u8 = 1;
    pub const DENIED: u8 = 2;
    pub const VERSION: u8 = 3;
    pub const SEQUENCE: u8 = 4;
    pub const IO: u8 = 5;
    pub const NO_SPACE: u8 = 6;
    pub const CORRUPT: u8 = 7;
    pub const INVALID: u8 = 8;
    pub const MISSING: u8 = 9;
    pub const CONFLICT: u8 = 10;
    pub const BUSY: u8 = 11;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Header {
    pub op: u8,
    pub status: u8,
    pub session: u32,
    pub seq: u32,
}

impl Header {
    pub const fn request(op: u8, session: u32, seq: u32) -> Self {
        Self { op, status: 0, session, seq }
    }

    pub const fn reply(self, status: u8) -> Self {
        Self { op: self.op | REPLY, status, ..self }
    }

    pub fn packet<'a>(self, data: &[u8], part: u8, frame: &'a mut [u8]) -> Option<&'a [u8]> {
        let count = data.len().div_ceil(PAYLOAD).max(1);
        if data.len() > BATCH || usize::from(part) >= count {
            return None;
        }
        let start = usize::from(part) * PAYLOAD;
        let payload = &data[start..data.len().min(start + PAYLOAD)];
        let out = frame.get_mut(..HEADER + payload.len())?;
        out[..4].copy_from_slice(&[b'R', VERSION, self.op, self.status]);
        out[4..8].copy_from_slice(&self.session.to_le_bytes());
        out[8..12].copy_from_slice(&self.seq.to_le_bytes());
        out[12] = part;
        out[13] = count as u8;
        out[HEADER..].copy_from_slice(payload);
        Some(out)
    }
}

pub struct Fragment<'a> {
    pub header: Header,
    pub version: u8,
    pub part: u8,
    count: u8,
    data: &'a [u8],
}

impl<'a> Fragment<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        if !(HEADER..=PACKET).contains(&bytes.len()) || bytes[0] != b'R' {
            return None;
        }
        let (part, count) = (bytes[12], bytes[13]);
        let data = &bytes[HEADER..];
        if part >= count
            || count as usize > MAX_PARTS
            || (part + 1 < count && data.len() != PAYLOAD)
            || (count > 1 && data.is_empty())
            || usize::from(part) * PAYLOAD + data.len() > BATCH
        {
            return None;
        }
        Some(Self {
            header: Header {
                op: bytes[2],
                status: bytes[3],
                session: u32::from_le_bytes(bytes[4..8].try_into().ok()?),
                seq: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
            },
            version: bytes[1],
            part,
            count,
            data,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// The backing bytes are supplied by the caller so the watch can reuse them for replies.
#[derive(Default)]
pub struct Assembly {
    mask: u32,
    count: u8,
    len: usize,
    header: Option<Header>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BadFragment;

impl Assembly {
    pub fn accept(
        &mut self,
        fragment: Fragment<'_>,
        buffer: &mut [u8],
    ) -> Result<Option<usize>, BadFragment> {
        if self.mask != 0 && (self.count != fragment.count || self.header != Some(fragment.header))
        {
            return Err(BadFragment);
        }

        let start = usize::from(fragment.part) * PAYLOAD;
        let end = start + fragment.data.len();
        let dst = buffer.get_mut(start..end).ok_or(BadFragment)?;
        let bit = 1 << fragment.part;
        if self.mask & bit != 0
            && (dst != fragment.data || (fragment.part + 1 == fragment.count && end != self.len))
        {
            return Err(BadFragment);
        }

        self.mask |= bit;
        self.header = Some(fragment.header);
        self.count = fragment.count;
        self.len = self.len.max(end);
        dst.copy_from_slice(fragment.data);

        Ok((self.mask == (1 << self.count) - 1).then_some(self.len))
    }
}
