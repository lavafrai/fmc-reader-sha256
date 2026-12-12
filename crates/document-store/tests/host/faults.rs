use super::*;

/// save needs space for a second root until the atomic replacement succeeds.
struct Volume {
    ram: Ram,
    capacity: usize,
}

impl Backend for Volume {
    fn load(&mut self, out: &mut [u8]) -> Result<usize> {
        self.ram.load(out)
    }

    fn save(&mut self, bytes: &[u8]) -> Result<()> {
        if self.ram.bytes() + bytes.len() > self.capacity {
            return Err(Error::NoSpace);
        }
        self.ram.save(bytes)
    }

    fn read(&mut self, name: &str, skip: u32, dst: &mut [u8]) -> Result<usize> {
        self.ram.read(name, skip, dst)
    }

    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
        let free = self.capacity - self.ram.bytes();
        self.ram
            .write(name, &bytes[..free.min(bytes.len())], append)?;
        if free < bytes.len() {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<()> {
        self.ram.delete(name)
    }
}

#[test]
fn losing_the_catalogue_on_save_cannot_restart_numbering() {
    let mut memory = [0; STORE_BYTES];
    let mut volume = Volume { ram: Ram::default(), capacity: 0 };
    let mut store = Store::open(&mut volume, &mut memory).unwrap();
    assert_eq!(store.begin(0, 0, "new", 1, digest(b"x")), Err(Error::NoSpace));
    store.backend.capacity = 32 * 1024;
    let doc = put(&mut store, 0, 0, b"still here").unwrap().0;
    store.backend.ram.root.clear();
    store.backend.capacity = 0;
    assert_eq!(store.delete(doc.id, 1), Err(Error::Corrupt));
    store.backend.capacity = 32 * 1024;
    assert_eq!(store.begin(0, 0, "new", 1, digest(b"x")), Err(Error::Io));
    assert_eq!(store.backend.ram.files[Name::data(1).as_str()], b"still here");
}

#[test]
fn full_volume_can_abort_and_recover_without_overwriting_active_files() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut volume = Volume {
        ram: Ram::default(),
        capacity: 18 * 1024,
    };
    let mut store = Store::open(&mut volume, &mut memory).unwrap();
    let book = put(&mut store, 0, 0, b"First").unwrap().0;
    assert_eq!(put(&mut store, book.id, 1, &sample(22 * 1024)), Err(Error::NoSpace));
    assert_eq!(volume.ram.bytes(), volume.capacity);
    let mut store = Store::open(&mut volume, &mut memory).unwrap();
    assert_eq!(get(&mut store, book.id), b"First");
    store.abort().unwrap();
    assert_eq!(get(&mut store, book.id), b"First");
    put(&mut store, book.id, 1, b"Short replacement").unwrap();
    store.delete(book.id, 2).unwrap();
    assert!(volume.ram.files.is_empty());
}

#[derive(Clone, Copy)]
enum Fault {
    PowerCut,
    NoSpace,
    ReadError,
}

struct Inject {
    ram: Ram,
    step: usize,
    fail_at: usize,
    fault: Fault,
}

impl Inject {
    fn next(&mut self) -> Result<bool> {
        self.step += 1;
        if self.step > self.fail_at && matches!(self.fault, Fault::PowerCut) {
            return Err(Error::Io);
        }
        Ok(self.step == self.fail_at)
    }
}

impl Backend for Inject {
    fn load(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.next()? {
            return Err(Error::Io);
        }
        self.ram.load(out)
    }

    fn save(&mut self, bytes: &[u8]) -> Result<()> {
        if self.next()? {
            if matches!(self.fault, Fault::PowerCut) {
                self.ram.save(bytes)?;
                return Err(Error::Io);
            }
            return Err(Error::NoSpace);
        }
        self.ram.save(bytes)
    }

    fn read(&mut self, name: &str, skip: u32, dst: &mut [u8]) -> Result<usize> {
        if self.next()? {
            return Err(Error::Io);
        }
        self.ram.read(name, skip, dst)
    }

    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
        if self.next()? {
            self.ram.write(name, &bytes[..bytes.len() / 2], append)?;
            return Err(Error::NoSpace);
        }
        self.ram.write(name, bytes, append)
    }

    fn delete(&mut self, name: &str) -> Result<()> {
        if self.next()? {
            if matches!(self.fault, Fault::PowerCut) {
                self.ram.delete(name)?;
            }
            return Err(Error::Io);
        }
        self.ram.delete(name)
    }
}

fn exhaust_cuts(
    seed: &Ram,
    mut change: impl FnMut(&mut Store<&mut Inject>) -> Result<()>,
    mut verify: impl FnMut(&mut Store<&mut Ram>),
) {
    let mut memory = [0; STORE_BYTES];
    for fault in [Fault::PowerCut, Fault::NoSpace, Fault::ReadError] {
        for fail_at in 1..1000 {
            let mut io = Inject {
                ram: seed.clone(),
                step: 0,
                fail_at,
                fault,
            };
            let result = Store::open(&mut io, &mut memory).and_then(|mut s| change(&mut s));
            let complete = io.step < fail_at;
            if complete {
                result.unwrap();
            }
            let mut recovered = Store::open(&mut io.ram, &mut memory).unwrap();
            verify(&mut recovered);
            recovered.abort().unwrap();
            while !recovered.is_empty() {
                let doc = recovered.at(0).unwrap();
                recovered.delete(doc.id, doc.version).unwrap();
            }
            assert!(io.ram.files.is_empty(), "orphans after cut {fail_at}");
            if complete {
                break;
            }
            assert!(fail_at < 999);
        }
    }
}

#[test]
fn reading_state_is_atomic_and_unchanged_metadata_does_not_touch_the_backend() {
    let mut memory = [0; STORE_BYTES];
    let mut seed = Ram::default();
    let mut store = Store::open(&mut seed, &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"123456789").unwrap().0.id;
    let position = Progress {
        byte_offset: 7,
        ..Progress::default()
    };
    exhaust_cuts(
        &seed,
        |s| s.save_reading(id, &position, ReadingState::Finished),
        |s| {
            assert_eq!(s.crc32(id), Ok(Some(0xcbf4_3926)));
            let pair = (s.progress(id).unwrap(), s.reading_state(id).unwrap());
            assert!(
                pair == (position, ReadingState::Finished)
                    || pair == (Progress::default(), ReadingState::New)
            );
        },
    );

    let io = Inject {
        ram: seed,
        step: 0,
        fail_at: 4,
        fault: Fault::NoSpace,
    };
    let mut store = Store::open(io, &mut memory).unwrap();
    store
        .save_reading(id, &position, ReadingState::Finished)
        .unwrap();
    for _ in 0..10 {
        assert_eq!(store.crc32(id), Ok(Some(0xcbf4_3926)));
        assert_eq!(store.reading_state(id), Ok(ReadingState::Finished));
        store
            .save_reading(id, &position, ReadingState::Finished)
            .unwrap();
    }
    assert_eq!(store.backend.step, 2); // open, one root save
}

#[test]
fn crash_at_every_io_boundary_keeps_the_complete_old_or_new_version() {
    let old = sample(5000);
    let mut next = old.clone();
    next[4900..].fill(b'X');
    let mut memory = [0; STORE_BYTES];
    let mut seed = Ram::default();
    let mut store = Store::open(&mut seed, &mut memory).unwrap();
    let a = put(&mut store, 0, 0, &old).unwrap().0;
    let shared = put(&mut store, 0, 0, &old).unwrap().0;
    exhaust_cuts(
        &seed,
        |s| {
            put(s, a.id, 1, &next)?;
            Ok(())
        },
        |s| {
            let version = s.meta(a.id).unwrap().version;
            assert!(matches!(version, 1 | 2));
            assert_eq!(&get(s, a.id), if version == 1 { &old } else { &next });
            assert_eq!(get(s, shared.id), old);
        },
    );
    exhaust_cuts(
        &seed,
        |s| {
            s.rename(a.id, 1, "renamed")?;
            Ok(())
        },
        |s| {
            let v = s.meta(a.id).unwrap().version;
            assert_eq!(
                s.title(a.id, &mut [0; TITLE_MAX]).unwrap(),
                if v == 1 { "Глава 二" } else { "renamed" }
            );
            assert_eq!(get(s, a.id), old);
        },
    );
    exhaust_cuts(
        &seed,
        |s| s.delete(a.id, 1),
        |s| {
            assert_eq!(get(s, shared.id), old);
            if s.len() == 2 {
                assert_eq!(get(s, a.id), old);
            }
        },
    );
}

#[test]
fn interrupted_page_flushes_do_not_orphan_files() {
    let bytes = b"abcdefghijklmnopqrstuvwxyz";
    exhaust_cuts(
        &Ram::default(),
        |s| {
            s.begin(0, 0, "title", bytes.len() as u32, digest(bytes))?;
            for part in bytes.chunks(1) {
                if !s.offer(block(part))? {
                    s.write(part)?;
                }
            }
            s.commit()?;
            Ok(())
        },
        |s| {
            if !s.is_empty() {
                assert_eq!(get(s, 1), bytes);
            }
        },
    );
}

#[test]
fn corrupted_index_data_and_title_fail_closed() {
    let bytes = sample(4096);
    let mut memory = [0; STORE_BYTES];
    let mut ram = Ram::default();
    let meta = put(&mut Store::open(&mut ram, &mut memory).unwrap(), 0, 0, &bytes)
        .unwrap()
        .0;
    let corrupt = |prefix| {
        let mut copy = ram.clone();
        let (_, file) = copy
            .files
            .iter_mut()
            .find(|(name, _)| name.starts_with(prefix))
            .unwrap();
        file[0] ^= 1;
        copy
    };
    let mut store = Store::open(corrupt('m'), &mut memory).unwrap();
    assert_eq!(store.block(meta.id, 0), Err(Error::Corrupt));
    assert_eq!(store.read_at(meta.id, 0, &mut [0; 1]), Err(Error::Corrupt));
    let mut store = Store::open(corrupt('t'), &mut memory).unwrap();
    assert_eq!(store.title(meta.id, &mut [0; 32]), Err(Error::Corrupt));
    let mut store = Store::open(corrupt('b'), &mut memory).unwrap();
    let (fresh, sent) = put(&mut store, 0, 0, &bytes).unwrap();
    assert_eq!(sent, bytes.len());
    assert_eq!(get(&mut store, fresh.id), bytes);
    let mut truncated = ram.clone();
    truncated
        .files
        .iter_mut()
        .find(|(name, _)| name.starts_with('b'))
        .unwrap()
        .1
        .pop();
    let mut store = Store::open(truncated, &mut memory).unwrap();
    assert_eq!(store.read_at(meta.id, 0, &mut [0; 4096]), Err(Error::Corrupt));
    ram.root[100] ^= 1;
    assert!(matches!(Store::open(ram, &mut memory), Err(Error::Corrupt)));
}

#[test]
fn damaged_manifest_preserves_possible_shared_blocks_and_does_not_stall_cleanup() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let a = put(&mut store, 0, 0, b"shared").unwrap().0;
    let b = put(&mut store, 0, 0, b"shared").unwrap().0;
    let page = store.header(a.id).unwrap().page(0);
    let seed = store.into_backend();

    for missing in [false, true] {
        let mut ram = seed.clone();
        if missing {
            ram.files.remove(page.as_str());
        } else {
            ram.files.get_mut(page.as_str()).unwrap()[0] ^= 1;
        }
        let io = Inject {
            ram,
            step: 0,
            fail_at: 3, // First manifest read after opening and publishing the deletion.
            fault: Fault::ReadError,
        };
        let mut store = Store::open(io, &mut memory).unwrap();
        store.delete(b.id, 1).unwrap();
        assert_eq!(store.root[PHASE], gc::RECLAIM);
        let mut store = Store::open(store.into_backend().ram, &mut memory).unwrap();
        assert_eq!(store.gc(), Ok(0));
        assert_eq!(store.root[PHASE], 0);
        assert!(store.backend.files.contains_key(Name::data(1).as_str()));
        store.abort().unwrap();
        let c = put(&mut store, 0, 0, b"new").unwrap().0;
        store.rename(a.id, 1, "damaged").unwrap();
        store.delete(a.id, 2).unwrap();
        assert_eq!(store.root[PHASE], 0);
        assert_eq!(get(&mut store, c.id), b"new");
    }
}

#[test]
fn repairing_shared_blocks_preserves_other_owners_and_progress() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let a = put(&mut store, 0, 0, b"abc").unwrap().0;
    let b = put(&mut store, 0, 0, b"abc").unwrap().0;
    let position = Progress {
        byte_offset: 1,
        count: 1,
        bookmarks: [2; BOOKMARKS],
        ..Progress::default()
    };
    store.save_progress(b.id, &position).unwrap();
    let seed = store.into_backend();
    let name = Name::data(1);
    for damage in [None, Some(b"xbc"), Some(b"\xffbc")] {
        let mut ram = seed.clone();
        ram.files.remove(name.as_str());
        if let Some(data) = damage {
            ram.write(name.as_str(), data, false).unwrap();
        }
        let mut store = Store::open(ram, &mut memory).unwrap();
        assert_eq!(put(&mut store, b.id, 1, b"abc").unwrap().1, 3);
        assert_eq!(get(&mut store, b.id), b"abc");
        assert_eq!(store.progress(b.id), Ok(position));
        assert_eq!(
            store.backend.files.get(name.as_str()),
            damage.map(|d| d.to_vec()).as_ref()
        );
        assert_eq!(put(&mut store, a.id, 1, b"abc").unwrap().1, 0);
        store.delete(b.id, 2).unwrap();
        assert_eq!(get(&mut store, a.id), b"abc");
        store.delete(a.id, 2).unwrap();
        assert!(store.into_backend().files.is_empty());
    }
}
