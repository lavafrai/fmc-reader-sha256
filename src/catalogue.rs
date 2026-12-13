//! Reader's boundary with the loader's WP2D save protocol.
//! A committed catalogue always wins over a partially written replacement.

use document_store::{Error, Result, crc32};

pub trait CatalogueFiles {
    fn read_blob(&self, extension: &[u8; 3], header: &mut [u8; 12], data: &mut [u8]) -> Result<()>;
    fn promote(&self) -> Result<()>;
    fn check_empty(&self) -> Result<()>;
}

pub fn load(files: &impl CatalogueFiles, data: &mut [u8]) -> Result<usize> {
    let mut header = [0; 12];
    let recover = match files.read_blob(b"dat", &mut header, data) {
        Ok(()) => false,
        Err(Error::Missing) => match files.read_blob(b"new", &mut header, data) {
            Ok(()) => true,
            Err(Error::Missing) => {
                files.check_empty()?;
                return Ok(0);
            }
            Err(error) => return Err(error),
        },
        Err(error) => return Err(error),
    };
    if &header[..4] != b"WP2D"
        || header[4..8] != (data.len() as u32).to_le_bytes()
        || header[8..] != crc32(data).to_le_bytes()
    {
        return Err(Error::Corrupt);
    }
    // The next SDK save unlinks .new first. Do not allow any writes until
    // the only valid copy is safely back under the committed name.
    if recover {
        files.promote()?;
    }
    Ok(data.len())
}

#[cfg(test)]
#[path = "../tests/host/catalogue.rs"]
mod tests;
