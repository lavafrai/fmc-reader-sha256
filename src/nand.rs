//! Read-only JX402 1.0.0.73 adapter for the WP2 app thread.
//! Opening the font requires the firmware signatures checked in `firmware::supports_font`.

use core::mem::transmute;

use cmf_wp2_app::Api;
use reader_text::{Error, ReadAt};

const FONT_PATH: &[u8] = b"/NAND:C/sans32.font\0";
const FONT_BYTES: u32 = 5_320_508;

const READ_ONLY: u8 = 1;
const SEEK_START: i32 = 0;
const SEEK_END: i32 = 2;

// Thumb entry points in the stock, memory-mapped app.bin.
const FS_OPEN: usize = 0x1010_7031;
const FS_CLOSE: usize = 0x1010_71e1;
const FS_READ: usize = 0x1010_7239;
const FS_SEEK: usize = 0x1010_72f1;
const FS_TELL: usize = 0x1010_7351;

// Opaque fs_file_t. The firmware stores pointers, flags and a copy of the
// path here. SDFS does not retain the address of this movable wrapper.
#[repr(C)]
struct File([u32; 11]);

pub struct NandFont {
    file: File,
}

impl NandFont {
    pub fn open(api: &Api) -> Result<Self, Error> {
        if !crate::firmware::supports_font(api, FONT_PATH) {
            return Err(Error::Unsupported);
        }

        let mut file = File([0; 11]);

        // SAFETY: verified firmware, aligned zeroed file, static terminated
        // path, FS_O_READ only. Only a successful open creates a Drop owner.
        let status = unsafe {
            let open: unsafe extern "C" fn(*mut File, *const u8, u8) -> i32 = transmute(FS_OPEN);
            open(&mut file, FONT_PATH.as_ptr(), READ_ONLY)
        };

        if status != 0 {
            return Err(Error::Io);
        }

        let mut font = Self { file };
        font.verify_length()?;

        Ok(font)
    }

    fn verify_length(&mut self) -> Result<(), Error> {
        self.seek(0, SEEK_END)?;

        // SAFETY: the same verified ABI and sole owner of the open file.
        let length = unsafe {
            let tell: unsafe extern "C" fn(*mut File) -> i32 = transmute(FS_TELL);
            tell(&mut self.file)
        };

        if length < 0 {
            return Err(Error::Io);
        }
        if length as u32 != FONT_BYTES {
            return Err(Error::InvalidFont);
        }

        Ok(())
    }

    fn seek(&mut self, offset: i32, origin: i32) -> Result<(), Error> {
        // SAFETY: only called on a live file with an in-range SET or END.
        let status = unsafe {
            let seek: unsafe extern "C" fn(*mut File, i32, i32) -> i32 = transmute(FS_SEEK);
            seek(&mut self.file, offset, origin)
        };

        if status != 0 {
            return Err(Error::Io);
        }

        Ok(())
    }
}

impl ReadAt for NandFont {
    fn len(&self) -> u32 {
        FONT_BYTES
    }

    fn read_at(&mut self, offset: u32, mut destination: &mut [u8]) -> Result<(), Error> {
        if offset > FONT_BYTES || destination.len() > (FONT_BYTES - offset) as usize {
            return Err(Error::Bounds);
        }
        if destination.is_empty() {
            return Ok(());
        }

        self.seek(offset as i32, SEEK_START)?;

        while !destination.is_empty() {
            // SAFETY: synchronous read into the exclusive initialized slice.
            // SDFS neither retains the pointer nor changes the file's length.
            let count = unsafe {
                let read: unsafe extern "C" fn(*mut File, *mut u8, usize) -> i32 =
                    transmute(FS_READ);
                read(&mut self.file, destination.as_mut_ptr(), destination.len())
            };

            if count <= 0 || count as usize > destination.len() {
                return Err(Error::Io);
            }

            destination = &mut destination[count as usize..];
        }

        Ok(())
    }
}

impl Drop for NandFont {
    fn drop(&mut self) {
        // SAFETY: the handle is unique and always initialized by fs_open.
        unsafe {
            let close: unsafe extern "C" fn(*mut File) -> i32 = transmute(FS_CLOSE);
            close(&mut self.file);
        }
    }
}
