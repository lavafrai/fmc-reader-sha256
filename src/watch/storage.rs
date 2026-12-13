//! JX402 1.0.0.73. Document data and publication use the SDK. Its load()
//! conflates an inaccessible file with ENOENT, so read the slot's WP2D
//! header directly and finish interrupted renames before the first save.

use cmf_wp2_app::Api;
use core::mem::transmute;
use document_store::{Backend, Error, Result};

use super::timing;
use crate::{
    catalogue::{self, CatalogueFiles},
    firmware,
    nand::File,
};

const STUB: usize = 0x3871_eec0;
const FS_RENAME: usize = 0x1010_7705;
const FS_OPENDIR: usize = 0x1010_7d09;
const FS_READDIR: usize = 0x1010_7e09;
const FS_CLOSEDIR: usize = 0x1010_7ae9;

const _: () = assert!(cmf_wp2_app::FILE_CHUNK == 2022 && cmf_wp2_app::FILE_NAME_MAX >= 18);

fn checked(n: i32) -> Result<usize> {
    match n {
        -28 => Err(Error::NoSpace),
        -2 => Err(Error::Missing),
        n if n < 0 => Err(Error::Io),
        n => Ok(n as usize),
    }
}

pub(super) struct Storage {
    api: &'static Api,
    slot: u8,
}

impl Storage {
    pub fn open(api: &'static Api) -> Result<Self> {
        if !firmware::supports_storage(api) {
            return Err(Error::Io);
        }
        // SAFETY: WP2 StubRam has a stable prefix. The loader owns this
        // mapped region and holds running_slot fixed throughout the call.
        let id = unsafe {
            if (STUB as *const u32).read_volatile() != 0x5750_3253 {
                return Err(Error::Io);
            }
            ((STUB + 6) as *const u8).read_volatile()
        };
        let slot = *b"0123456789ABCDEF".get(id as usize).ok_or(Error::Io)?;
        Ok(Self { api, slot })
    }

    fn path(&self, extension: &[u8; 3]) -> [u8; 21] {
        let mut path = *b"/NAND:/wp2apps/0.dat\0";
        path[15] = self.slot;
        path[17..20].copy_from_slice(extension);
        path
    }
}

impl CatalogueFiles for Storage {
    fn read_blob(&self, extension: &[u8; 3], header: &mut [u8; 12], data: &mut [u8]) -> Result<()> {
        let mut file = File::open(&self.path(extension)).map_err(|status| {
            if status == -2 {
                Error::Missing
            } else {
                Error::Io
            }
        })?;
        file.read_exact(header)
            .and_then(|_| file.read_exact(data))
            .map_err(|_| Error::Io)
    }

    fn promote(&self) -> Result<()> {
        // SAFETY: same verified Thumb ABI as the loader. Both paths are
        // terminated, private to the running slot and live through rename.
        let rc = unsafe {
            let rename: unsafe extern "C" fn(*const u8, *const u8) -> i32 = transmute(FS_RENAME);
            rename(self.path(b"new").as_ptr(), self.path(b"dat").as_ptr())
        };
        checked(rc).map(|_| ())
    }

    // Keep the 264-byte directory entry off the normal catalogue read stack.
    #[inline(never)]
    fn check_empty(&self) -> Result<()> {
        // Inspect only wp2apps, only when both catalogues are absent. An SDK
        // recursive scan stops at 96 names and cannot prove a slot empty.
        let mut dir = [0u32; 4];
        // SAFETY: the verified JX402 wrappers use a 16-byte directory and a
        // 264-byte aligned dirent. The handle is closed on every loop exit.
        unsafe {
            let open: unsafe extern "C" fn(*mut u32, *const u8) -> i32 = transmute(FS_OPENDIR);
            let read: unsafe extern "C" fn(*mut u32, *mut u32) -> i32 = transmute(FS_READDIR);
            let close: unsafe extern "C" fn(*mut u32) -> i32 = transmute(FS_CLOSEDIR);
            checked(open(dir.as_mut_ptr(), c"/NAND:/wp2apps".as_ptr().cast()))?;
            let result = loop {
                let mut entry = [0u32; 66];
                if read(dir.as_mut_ptr(), entry.as_mut_ptr()) < 0 {
                    break Err(Error::Io);
                }
                let [_, first, second, _] = entry[0].to_le_bytes();
                if first == 0 {
                    break Ok(());
                }
                if first.to_ascii_uppercase() == self.slot && second == b'_' {
                    break Err(Error::Corrupt);
                }
            };
            checked(close(dir.as_mut_ptr()))?;
            result
        }
    }
}

impl Backend for Storage {
    fn load(&mut self, data: &mut [u8]) -> Result<usize> {
        catalogue::load(self, data)
    }

    fn save(&mut self, bytes: &[u8]) -> Result<()> {
        checked(self.api.save(bytes)).map(|_| ())
    }

    fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize> {
        timing::measure(self.api, || checked(self.api.file_read(name, skip as usize, out)))
    }

    fn file_len(&mut self, name: &str) -> Result<usize> {
        // Only the fixed-length manifest names are checked after a short read.
        let mut path = *b"/NAND:/wp2apps/0_m00000000000000000\0";
        path[15] = self.slot;
        if name.len() != 18 || !name.starts_with('m') {
            return Err(Error::Invalid);
        }
        path[17..35].copy_from_slice(name.as_bytes());
        let mut file = File::open(&path).map_err(|_| Error::Io)?;
        file.length().map(|n| n as usize).map_err(|_| Error::Io)
    }

    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
        if checked(self.api.file_write(name, bytes, append))? != bytes.len() {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<()> {
        match checked(self.api.file_delete(name)) {
            Ok(_) | Err(Error::Missing) => Ok(()),
            Err(error) => Err(error),
        }
    }
}
