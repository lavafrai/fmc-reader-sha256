use reader_text::{Error, PageStats, Paged, ReadAt};

const PAGE_BYTES: usize = 512;

#[test]
fn cross_page_and_short_final_read() {
    let mut bytes = [0; PAGE_BYTES + 3];
    bytes[PAGE_BYTES - 1..].copy_from_slice(b"test");
    let mut file = bytes.as_slice();
    let mut storage = [0; Paged::<&[u8]>::BYTES];
    let mut src = Paged::new(&mut file, &mut storage).unwrap();
    let mut out = [0; 4];

    src.read_at(PAGE_BYTES as u32 - 1, &mut out).unwrap();
    assert_eq!(&out, b"test");
    let cold = PageStats {
        hits: 0,
        misses: 2,
        reads: 2,
        bytes_read: bytes.len() as u32,
    };
    assert_eq!(src.stats(), cold);

    src.read_at(PAGE_BYTES as u32 - 1, &mut out).unwrap();
    src.read_at(src.len(), &mut []).unwrap();
    assert_eq!(src.read_at(PAGE_BYTES as u32, &mut out), Err(Error::Bounds));
    assert_eq!(src.read_at(u32::MAX, &mut out), Err(Error::Bounds));
    assert_eq!(src.stats(), PageStats { hits: 2, ..cold });
}

#[test]
fn failed_read_counts_the_attempt_and_does_not_cache_partial_data() {
    struct FailOnce {
        attempts: u32,
    }

    impl ReadAt for FailOnce {
        fn len(&self) -> u32 {
            4
        }

        fn read_at(&mut self, offset: u32, dst: &mut [u8]) -> Result<(), Error> {
            assert_eq!(offset, 0);
            self.attempts += 1;
            if self.attempts == 1 {
                dst[0] = 0xff;
                return Err(Error::Io);
            }

            dst.copy_from_slice(b"test");
            Ok(())
        }
    }

    let mut file = FailOnce { attempts: 0 };
    let mut storage = [0; Paged::<FailOnce>::BYTES];
    let mut src = Paged::new(&mut file, &mut storage).unwrap();
    let mut out = [0; 2];

    assert_eq!(src.read_at(0, &mut out), Err(Error::Io));
    assert_eq!(
        src.stats(),
        PageStats {
            hits: 0,
            misses: 1,
            reads: 1,
            bytes_read: 0
        }
    );

    src.read_at(0, &mut out).unwrap();
    assert_eq!(&out, b"te");
    src.read_at(2, &mut out).unwrap();
    assert_eq!(&out, b"st");
    assert_eq!(
        src.stats(),
        PageStats {
            hits: 1,
            misses: 2,
            reads: 2,
            bytes_read: 4
        }
    );
    assert_eq!(file.attempts, 2);
}
