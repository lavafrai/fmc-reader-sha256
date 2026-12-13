use reader_text::{Error, ReadAt};

const BLOCK: usize = 2048;
const COUNT: usize = 8;

/// Keep the tags across short borrows of Store. This lets progress saves and
/// bookmarks use the same file service without invalidating the document cache.
pub(super) struct Pages<'a> {
    bytes: &'a mut [u8],
    tags: [u32; COUNT],
    pub reads: u32,
}

impl<'a> Pages<'a> {
    pub const BYTES: usize = COUNT * BLOCK;

    pub fn new(bytes: &'a mut [u8]) -> Self {
        Self {
            bytes,
            tags: [u32::MAX; COUNT],
            reads: 0,
        }
    }

    // During sync the document is closed. Borrow its storage for LZ4 history.
    pub fn history(&mut self) -> &mut [u8] {
        self.clear();
        self.bytes
    }

    pub fn clear(&mut self) {
        self.tags.fill(u32::MAX);
    }

    pub fn bind<'b, R: ReadAt + 'b>(&'b mut self, file: R) -> impl ReadAt + 'b {
        Source { cache: self, file }
    }
}

struct Source<'a, 'b, R> {
    cache: &'a mut Pages<'b>,
    file: R,
}

impl<R: ReadAt> ReadAt for Source<'_, '_, R> {
    fn len(&self) -> u32 {
        self.file.len()
    }

    fn read_at(&mut self, mut offset: u32, mut dst: &mut [u8]) -> Result<(), Error> {
        if offset > self.len() || dst.len() > (self.len() - offset) as usize {
            return Err(Error::Bounds);
        }
        while !dst.is_empty() {
            let within = offset as usize % BLOCK;
            let base = offset - within as u32;
            let at = offset as usize / BLOCK % COUNT;
            let count = BLOCK.min((self.len() - base) as usize);
            let block = &mut self.cache.bytes[at * BLOCK..][..count];
            if self.cache.tags[at] != base {
                self.cache.tags[at] = u32::MAX;
                self.cache.reads = self.cache.reads.saturating_add(1);
                self.file.read_at(base, block)?;
                self.cache.tags[at] = base;
            }
            let n = dst.len().min(count - within);
            dst[..n].copy_from_slice(&block[within..within + n]);
            offset += n as u32;
            dst = &mut dst[n..];
        }
        Ok(())
    }
}
