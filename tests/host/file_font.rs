use reader_text::{Error, ReadAt};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

const FONT_BYTES: u32 = 5_320_508;

pub(crate) struct FileFont {
    file: File,
    pub(crate) reads: usize,
    pub(crate) bytes_read: usize,
}

impl FileFont {
    pub(crate) fn open() -> io::Result<Self> {
        let path = std::env::var_os("SANS32_FONT").unwrap_or_else(|| "target/sans32.font".into());
        let file = File::open(path)?;

        if file.metadata()?.len() != u64::from(FONT_BYTES) {
            return Err(io::Error::other("expected the JX402 1.0.0.73 sans32.font"));
        }

        Ok(Self { file, reads: 0, bytes_read: 0 })
    }
}

impl ReadAt for FileFont {
    fn len(&self) -> u32 {
        FONT_BYTES
    }

    fn read_at(&mut self, offset: u32, destination: &mut [u8]) -> Result<(), Error> {
        self.file
            .seek(SeekFrom::Start(offset.into()))
            .map_err(|_| Error::Io)?;
        self.file.read_exact(destination).map_err(|_| Error::Io)?;

        self.reads += 1;
        self.bytes_read += destination.len();

        Ok(())
    }
}
