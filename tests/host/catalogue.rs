use super::*;
use std::cell::Cell;

struct Slot {
    dat: Cell<Result<u8>>,
    new: Cell<Result<u8>>,
    scan: Result<()>,
    rename: Result<()>,
    damage: Option<usize>,
}

impl Slot {
    fn new(dat: Result<u8>, new: Result<u8>) -> Self {
        Self {
            dat: Cell::new(dat),
            new: Cell::new(new),
            scan: Ok(()),
            rename: Ok(()),
            damage: None,
        }
    }
}

impl CatalogueFiles for Slot {
    fn read_blob(&self, extension: &[u8; 3], header: &mut [u8; 12], data: &mut [u8]) -> Result<()> {
        let version = match extension {
            b"dat" => self.dat.get()?,
            b"new" => self.new.get()?,
            _ => unreachable!(),
        };
        data.fill(version);
        header[..4].copy_from_slice(b"WP2D");
        header[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
        header[8..].copy_from_slice(&crc32(data).to_le_bytes());
        if let Some(byte) = self.damage {
            header[byte] ^= 1;
        }
        Ok(())
    }

    fn promote(&self) -> Result<()> {
        self.rename?;
        assert_eq!(self.dat.get(), Err(Error::Missing));
        self.dat.set(self.new.replace(Err(Error::Missing)));
        Ok(())
    }

    fn check_empty(&self) -> Result<()> {
        self.scan
    }
}

#[test]
fn committed_copy_wins_even_with_an_unreadable_temporary_file() {
    for pending in [Ok(2), Err(Error::Io)] {
        let files = Slot::new(Ok(1), pending);
        let mut data = [0; 32];
        assert_eq!(load(&files, &mut data), Ok(32));
        assert_eq!(data, [1; 32]);
        assert_eq!(files.new.get(), pending);
    }
}

#[test]
fn only_a_confirmed_empty_slot_may_initialize() {
    let absent = Err(Error::Missing);
    let mut files = Slot::new(absent, absent);
    let mut data = [0; 32];
    assert_eq!(load(&files, &mut data), Ok(0));
    for error in [Error::Corrupt, Error::Io] {
        files.scan = Err(error);
        assert_eq!(load(&files, &mut data), Err(error));
    }
    for files in [
        Slot::new(Err(Error::Io), Ok(2)),
        Slot::new(absent, Err(Error::Io)),
    ] {
        assert_eq!(load(&files, &mut data), Err(Error::Io));
    }
}

#[test]
fn recovery_precedes_the_next_save_even_if_that_save_fails() {
    let files = Slot::new(Err(Error::Missing), Ok(3));
    let mut data = [0; 32];
    assert_eq!(load(&files, &mut data), Ok(32));
    // The loader unlinks .new before trying to create its replacement.
    files.new.set(Err(Error::Missing));
    data.fill(0);
    assert_eq!(load(&files, &mut data), Ok(32));
    assert_eq!(data, [3; 32]);
}

#[test]
fn corrupt_committed_header_never_authorizes_overwriting_the_catalogue() {
    let mut files = Slot::new(Ok(1), Ok(2));
    files.damage = Some(8);
    assert_eq!(load(&files, &mut [0; 32]), Err(Error::Corrupt));
    assert_eq!(files.dat.get(), Ok(1));
    assert_eq!(files.new.get(), Ok(2));
}

#[test]
fn failed_recovery_leaves_the_only_copy_untouched() {
    let mut files = Slot::new(Err(Error::Missing), Ok(4));
    let mut data = [0; 32];
    for byte in [0, 4, 8] {
        files.damage = Some(byte);
        assert_eq!(load(&files, &mut data), Err(Error::Corrupt));
    }
    files.damage = None;
    files.rename = Err(Error::Io);
    assert_eq!(load(&files, &mut data), Err(Error::Io));
    assert_eq!(files.dat.get(), Err(Error::Missing));
    assert_eq!(files.new.get(), Ok(4));
}
