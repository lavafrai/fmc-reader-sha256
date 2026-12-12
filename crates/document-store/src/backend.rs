use crate::Result;

pub(crate) const FILE_CHUNK: usize = 2022;

/// A single owner. Only save replaces an entire value atomically.
/// write must reject short writes. delete is idempotent.
pub trait Backend {
    fn load(&mut self, out: &mut [u8]) -> Result<usize>;
    fn save(&mut self, bytes: &[u8]) -> Result<()>;
    fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize>;
    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()>;
    fn delete(&mut self, name: &str) -> Result<()>;
}

impl<B: Backend> Backend for &mut B {
    fn load(&mut self, out: &mut [u8]) -> Result<usize> {
        (**self).load(out)
    }

    fn save(&mut self, bytes: &[u8]) -> Result<()> {
        (**self).save(bytes)
    }

    fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize> {
        (**self).read(name, skip, out)
    }

    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
        (**self).write(name, bytes, append)
    }

    fn delete(&mut self, name: &str) -> Result<()> {
        (**self).delete(name)
    }
}

#[cfg(target_os = "none")]
pub struct Sdk(pub &'static cmf_wp2_app::Api);

#[cfg(target_os = "none")]
mod sdk {
    use super::*;
    use crate::Error;

    const _: () = assert!(FILE_CHUNK == cmf_wp2_app::FILE_CHUNK);
    const _: () = assert!(cmf_wp2_app::FILE_NAME_MAX >= 18);

    fn checked(n: i32) -> Result<usize> {
        match n {
            -28 => Err(Error::NoSpace),
            -2 => Err(Error::Missing),
            n if n < 0 => Err(Error::Io),
            n => Ok(n as usize),
        }
    }

    impl Backend for Sdk {
        fn load(&mut self, out: &mut [u8]) -> Result<usize> {
            checked(self.0.load(out))
        }

        fn save(&mut self, bytes: &[u8]) -> Result<()> {
            checked(self.0.save(bytes)).map(|_| ())
        }

        fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize> {
            checked(self.0.file_read(name, skip as usize, out))
        }

        fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
            if checked(self.0.file_write(name, bytes, append))? != bytes.len() {
                return Err(Error::NoSpace);
            }
            Ok(())
        }

        fn delete(&mut self, name: &str) -> Result<()> {
            match checked(self.0.file_delete(name)) {
                Ok(_) | Err(Error::Missing) => Ok(()),
                Err(e) => Err(e),
            }
        }
    }
}

#[cfg(any(test, all(feature = "std", not(target_os = "none"))))]
pub mod memory {
    use super::*;
    use crate::Error;
    use std::{collections::BTreeMap, string::String, vec::Vec};

    /// An inspectable host implementation with the SDK's write size limit.
    #[derive(Default, Clone, Debug)]
    pub struct Ram {
        pub root: Vec<u8>,
        pub files: BTreeMap<String, Vec<u8>>,
    }

    impl Ram {
        pub fn bytes(&self) -> usize {
            self.root.len() + self.files.values().map(Vec::len).sum::<usize>()
        }
    }

    impl Backend for Ram {
        fn load(&mut self, out: &mut [u8]) -> Result<usize> {
            out.get_mut(..self.root.len())
                .ok_or(Error::Corrupt)?
                .copy_from_slice(&self.root);
            Ok(self.root.len())
        }

        fn save(&mut self, bytes: &[u8]) -> Result<()> {
            assert!(bytes.len() <= 4096);
            self.root.clear();
            self.root.extend_from_slice(bytes);
            Ok(())
        }

        fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize> {
            let bytes = self.files.get(name).ok_or(Error::Missing)?;
            let bytes = bytes.get(skip as usize..).unwrap_or_default();
            let n = bytes.len().min(out.len());
            out[..n].copy_from_slice(&bytes[..n]);
            Ok(n)
        }

        fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
            assert!(bytes.len() <= FILE_CHUNK);
            assert!(name.len() <= 20 && !name.starts_with('.'));
            assert!(
                name.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            );
            let file = self.files.entry(name.into()).or_default();
            if !append {
                file.clear();
            }
            file.extend_from_slice(bytes);
            Ok(())
        }

        fn delete(&mut self, name: &str) -> Result<()> {
            self.files.remove(name);
            Ok(())
        }
    }
}
