use crate::Result;

pub(crate) const FILE_CHUNK: usize = 2022;

/// A single owner. Only save replaces an entire value atomically.
/// write must reject short writes. delete is idempotent.
pub trait Backend {
    /// Zero means an empty slot. An inaccessible catalogue or leftover
    /// document files without a catalogue must return an error.
    fn load(&mut self, out: &mut [u8]) -> Result<usize>;
    fn save(&mut self, bytes: &[u8]) -> Result<()>;
    fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize>;
    /// Independent length check after a short read. Unknown is never EOF.
    fn file_len(&mut self, _name: &str) -> Result<usize> {
        Err(crate::Error::Io)
    }
    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()>;
    fn delete(&mut self, name: &str) -> Result<()>;
}

impl<B: Backend> Backend for &mut B {
    fn file_len(&mut self, name: &str) -> Result<usize> {
        (**self).file_len(name)
    }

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
            if self.root.is_empty() && !self.files.is_empty() {
                return Err(Error::Corrupt);
            }
            out.get_mut(..self.root.len())
                .ok_or(Error::Corrupt)?
                .copy_from_slice(&self.root);
            Ok(self.root.len())
        }

        fn file_len(&mut self, name: &str) -> Result<usize> {
            self.files.get(name).map(Vec::len).ok_or(Error::Missing)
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
