use cmf_wp2_app::Api;
use document_store::{Backend, Result, Sdk};
use fmc_reader::reader::Reader;
use reader_text::{Error, ReadAt};

use crate::nand::NandFont;

pub(super) struct Timed<T>(pub T, pub &'static Api);

// Do not call the SDK clock for profiling in a normal build.
pub(super) fn stamp(api: &Api) -> u32 {
    if cfg!(feature = "diagnostics") {
        api.now()
    } else {
        0
    }
}

#[cfg(feature = "diagnostics")]
static IO_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub static READER_IO_MAX_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub static READER_OPEN_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn measure<T>(_api: &Api, read: impl FnOnce() -> T) -> T {
    #[cfg(feature = "diagnostics")]
    let start = _api.now();
    let value = read();
    #[cfg(feature = "diagnostics")]
    {
        use core::sync::atomic::Ordering;
        let duration = _api.now().wrapping_sub(start);
        IO_MS.fetch_add(duration, Ordering::Relaxed);
        READER_IO_MAX_MS.fetch_max(duration, Ordering::Relaxed);
    }
    value
}

impl ReadAt for Timed<NandFont> {
    fn len(&self) -> u32 {
        self.0.len()
    }
    fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> core::result::Result<(), Error> {
        measure(self.1, || self.0.read_at(offset, dst))
    }
}

impl Backend for Timed<Sdk> {
    fn read(&mut self, name: &str, offset: u32, dst: &mut [u8]) -> Result<usize> {
        measure(self.1, || self.0.read(name, offset, dst))
    }
    fn load(&mut self, dst: &mut [u8]) -> Result<usize> {
        self.0.load(dst)
    }
    fn save(&mut self, data: &[u8]) -> Result<()> {
        self.0.save(data)
    }
    fn write(&mut self, name: &str, data: &[u8], append: bool) -> Result<()> {
        self.0.write(name, data, append)
    }
    fn delete(&mut self, name: &str) -> Result<()> {
        self.0.delete(name)
    }
}

#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub static mut READER_TIMING: [u32; 1281] = [0; 1281];

#[cfg(feature = "diagnostics")]
#[unsafe(no_mangle)]
pub static mut READER_PRESENT_MS: [u32; 128] = [0; 128];

#[derive(Default)]
pub(super) struct Timing {
    #[cfg(feature = "diagnostics")]
    presented_at: u32,
    #[cfg(feature = "diagnostics")]
    opening: Option<u32>,
    #[cfg(feature = "diagnostics")]
    sample: [u32; 10],
}

impl Timing {
    pub fn opening(&mut self, _now: u32) {
        #[cfg(feature = "diagnostics")]
        {
            self.opening = Some(_now);
        }
    }

    pub fn presented(&mut self, _reader: &Reader, _api: &Api) {
        #[cfg(feature = "diagnostics")]
        {
            self.presented_at = _api.now();
        }
        #[cfg(feature = "diagnostics")]
        if _reader.screen() == fmc_reader::reader::Screen::Reading
            && _reader.ready()
            && let Some(start) = self.opening.take()
        {
            READER_OPEN_MS
                .store(_api.now().wrapping_sub(start), core::sync::atomic::Ordering::Relaxed);
        }
    }
    pub fn start(&mut self) {
        #[cfg(feature = "diagnostics")]
        {
            self.sample.fill(0);
            IO_MS.store(0, core::sync::atomic::Ordering::Relaxed);
        }
    }
    pub fn add(&mut self, _i: usize, _api: &Api, _from: u32) {
        #[cfg(feature = "diagnostics")]
        {
            self.sample[_i] = self.sample[_i].saturating_add(_api.now().wrapping_sub(_from));
        }
    }

    pub fn finish(&mut self, _api: &Api, _from: u32) {
        #[cfg(feature = "diagnostics")]
        {
            self.sample[4] = IO_MS.swap(0, core::sync::atomic::Ordering::Relaxed);
            self.sample[9] = _api.now().wrapping_sub(_from);
            // SAFETY: sole app thread, index within the fixed diagnostic ring.
            // Publish the counter last for the emulator's passive reader.
            unsafe {
                let p = core::ptr::addr_of_mut!(READER_TIMING).cast::<u32>();
                let count = p.read_volatile();
                let dst = p.add(1 + (count as usize % 128) * 10);
                for (i, &v) in self.sample.iter().enumerate() {
                    dst.add(i).write_volatile(v);
                }
                core::ptr::addr_of_mut!(READER_PRESENT_MS)
                    .cast::<u32>()
                    .add(count as usize % 128)
                    .write_volatile(self.presented_at);
                p.write_volatile(count.wrapping_add(1));
            }
            self.sample.fill(0);
        }
    }
}
