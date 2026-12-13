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

    fn file_len(&mut self, name: &str) -> Result<usize> {
        self.ram.file_len(name)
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
fn cold_start_does_not_reuse_ids_after_the_first_document_is_gone() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    put(&mut store, 0, 0, b"one").unwrap();
    put(&mut store, 0, 0, b"two").unwrap();
    store.delete(1, 1).unwrap();
    let mut ram = store.into_backend();
    let previous = ram.files.clone();
    ram.root.clear();
    assert!(matches!(Store::open(&mut ram, &mut memory), Err(Error::Corrupt)));
    assert_eq!(ram.files, previous);

    // Older, unmarked FMR3 libraries may still have the original block
    // or an empty first document whose title changed banks after renaming.
    for name in [
        "t00000001000000000",
        "t00000001100000000",
        Name::data(1).as_str(),
    ] {
        let mut old = Ram::default();
        old.write(name, b"old", false).unwrap();
        assert!(matches!(Store::open(&mut old, &mut memory), Err(Error::Corrupt)));
        assert_eq!(old.files[name], b"old");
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
fn failed_overlay_does_not_consume_space_needed_for_the_next_root_save() {
    let mut memory = [0; STORE_BYTES];
    let volume = Volume {
        ram: Ram::default(),
        capacity: 64 * 1024,
    };
    let mut store = Store::open(volume, &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    store.backend.capacity = store.backend.ram.bytes() + ROOT_LEN;
    assert_eq!(store.patch_task(id, 1, b'x'), Err(Error::NoSpace));
    assert_eq!(get(&mut store, id), b"[ ]");
    store.delete(id, 1).unwrap();
    assert!(store.backend.ram.files.is_empty());
}

#[test]
fn failed_readback_releases_the_unpublished_bank() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    let original = store.into_backend();
    let io = Inject {
        ram: original.clone(),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::OverlayPrefix(1),
    };
    let mut store = Store::open(io, &mut memory).unwrap();
    assert_eq!(store.patch_task(id, 1, b'x'), Err(Error::Corrupt));
    assert_eq!(store.backend.ram.files, original.files);
    assert_eq!(get(&mut store, id), b"[ ]");
}

#[test]
fn interrupted_overlay_only_reclaims_the_inactive_bank_when_space_is_tight() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    store.patch_task(id, 1, b'x').unwrap();
    let mut ram = store.into_backend();
    let capacity = ram.bytes() + ROOT_LEN;
    // Power cut before the root switch. Bank A still owns the live edit.
    ram.write(Name::overlay(id, 0x20).as_str(), b"partial", false)
        .unwrap();
    let mut store = Store::open(Volume { ram, capacity }, &mut memory).unwrap();
    assert_eq!(store.set_markdown(id, true), Err(Error::NoSpace));
    assert_eq!(store.backend.ram.bytes() + ROOT_LEN, capacity);
    assert_eq!(get(&mut store, id), b"[x]");
    store.set_markdown(id, true).unwrap();
    store.delete(id, 1).unwrap();
    assert!(store.backend.ram.files.is_empty());
}

#[test]
fn late_save_error_protects_the_newly_published_overlay() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ][ ]").unwrap().0.id;
    store.patch_task(id, 1, b'x').unwrap();
    let io = Inject {
        ram: store.into_backend(),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::LateSave,
    };
    let mut store = Store::open(io, &mut memory).unwrap();
    store.patch_task(id, 4, b'x').unwrap();
    let mut store = Store::open(store.into_backend().ram, &mut memory).unwrap();
    assert_eq!(get(&mut store, id), b"[x][x]");
    assert_eq!(
        store
            .backend
            .files
            .keys()
            .filter(|n| n.starts_with('o'))
            .count(),
        1
    );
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
    LateSave,
    NoSpace,
    ReadError,
    EmptyLoad,
    OverlayPrefix(usize),
    ManifestPrefix(usize),
    FullDirectory,
    LastDirectoryEntry,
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
            if matches!(self.fault, Fault::EmptyLoad) {
                return Ok(0);
            }
            return Err(Error::Io);
        }
        self.ram.load(out)
    }

    fn save(&mut self, bytes: &[u8]) -> Result<()> {
        if matches!(self.fault, Fault::LateSave) {
            self.ram.save(bytes)?;
            return Err(Error::Io);
        }
        if matches!(self.fault, Fault::LastDirectoryEntry) && self.ram.files.contains_key(MARKER) {
            return Err(Error::NoSpace);
        }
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
            if let Fault::ManifestPrefix(n) = self.fault {
                assert!(name.starts_with('m'));
                return self.ram.read(name, skip, &mut dst[..n]);
            }
            return Err(Error::Io);
        }
        if let Fault::OverlayPrefix(n) = self.fault
            && name.starts_with('o')
        {
            return self.ram.read(name, skip, &mut dst[..n]);
        }
        self.ram.read(name, skip, dst)
    }

    fn file_len(&mut self, name: &str) -> Result<usize> {
        self.ram.file_len(name)
    }

    fn write(&mut self, name: &str, bytes: &[u8], append: bool) -> Result<()> {
        if name == MARKER && matches!(self.fault, Fault::FullDirectory) {
            return Err(Error::NoSpace);
        }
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

fn unmarked(mut ram: Ram) -> Ram {
    ram.files.remove(MARKER);
    ram.root[HAS_MARKER] = 0;
    let check = digest(&ram.root[..CHECK]);
    ram.root[CHECK..].copy_from_slice(&check);
    ram
}

#[test]
fn legacy_migration_leaves_the_last_root_save_available_for_deletion() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    put(&mut store, 0, 0, b"one").unwrap();
    let ram = unmarked(store.into_backend());
    let mut volume = Volume {
        capacity: ram.bytes() + ROOT_LEN - 1,
        ram,
    };
    let mut store = Store::open(&mut volume, &mut memory).unwrap();
    let progress = Progress {
        byte_offset: 1,
        ..Progress::default()
    };
    assert_eq!(store.save_progress(1, &progress), Err(Error::NoSpace));
    volume.capacity += 1;
    let mut store = Store::open(&mut volume, &mut memory).unwrap();
    store.save_progress(1, &progress).unwrap();
    assert!(store.backend.ram.files[MARKER].is_empty());
    store.delete(1, 1).unwrap();
    assert!(volume.ram.files.is_empty());
}

#[test]
fn retry_can_use_the_last_directory_entry_for_the_catalogue() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    put(&mut store, 0, 0, b"one").unwrap();
    let mut io = Inject {
        ram: unmarked(store.into_backend()),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::LastDirectoryEntry,
    };
    let mut store = Store::open(&mut io, &mut memory).unwrap();
    let progress = Progress {
        byte_offset: 1,
        ..Progress::default()
    };
    assert_eq!(store.save_progress(1, &progress), Err(Error::NoSpace));
    assert!(!store.backend.ram.files.contains_key(MARKER));
    store.save_progress(1, &progress).unwrap();
    assert_eq!(store.progress(1), Ok(progress));
    let mut store = Store::open(&mut io, &mut memory).unwrap();
    store.delete(1, 1).unwrap();
    assert!(io.ram.files.is_empty());
}

#[test]
fn a_full_directory_defers_migration_without_blocking_cleanup() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    put(&mut store, 0, 0, b"one").unwrap();
    put(&mut store, 0, 0, b"two").unwrap();
    let mut io = Inject {
        ram: unmarked(store.into_backend()),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::FullDirectory,
    };
    let mut store = Store::open(&mut io, &mut memory).unwrap();
    store.delete(1, 1).unwrap();
    assert!(!io.ram.files.contains_key(MARKER));
    assert_eq!(io.ram.root[HAS_MARKER], 0);
    let mut store = Store::open(&mut io.ram, &mut memory).unwrap();
    assert_eq!(get(&mut store, 2), b"two");
    store.set_markdown(2, true).unwrap();
    assert!(io.ram.files[MARKER].is_empty());
    io.ram.root.clear();
    assert!(matches!(Store::open(&mut io.ram, &mut memory), Err(Error::Corrupt)));
}

#[test]
fn transient_empty_load_never_replaces_a_legacy_catalogue() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    put(&mut store, 0, 0, b"one").unwrap();
    put(&mut store, 0, 0, b"two").unwrap();
    store.delete(1, 1).unwrap();
    let ram = unmarked(store.into_backend());

    let mut io = Inject {
        ram: ram.clone(),
        step: 0,
        fail_at: 1,
        fault: Fault::EmptyLoad,
    };
    assert!(matches!(Store::open(&mut io, &mut memory), Err(Error::Corrupt)));
    assert_eq!(io.ram.root, ram.root);
    assert_eq!(io.ram.files, ram.files);

    let mut unavailable = ram.clone();
    unavailable.root.clear();
    assert!(matches!(Store::open(unavailable, &mut memory), Err(Error::Corrupt)));

    // The old library becomes visible only after startup, before the first transfer.
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    store.backend = ram.clone();
    assert_eq!(put(&mut store, 0, 0, b"three"), Err(Error::Conflict));
    assert_eq!(store.backend.root, ram.root);
    assert_eq!(store.backend.files, ram.files);
    assert_eq!(get(&mut store, 2), b"two");

    let mut store = Store::open(io.ram, &mut memory).unwrap();
    assert_eq!(get(&mut store, 2), b"two");
    store.set_markdown(2, true).unwrap();
    assert!(store.backend.files.contains_key(MARKER));
    store.delete(2, 1).unwrap();
    assert!(store.backend.files.is_empty());
}

#[test]
fn unreadable_storage_never_counts_as_an_empty_library() {
    let mut memory = [0; STORE_BYTES];
    let mut io = Inject {
        ram: Ram::default(),
        step: 0,
        fail_at: 2,
        fault: Fault::ReadError,
    };
    assert!(matches!(Store::open(&mut io, &mut memory), Err(Error::Io)));
    assert_eq!(io.ram.bytes(), 0);
}

#[test]
fn repeated_short_reads_never_authorize_discarding_healthy_edits() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let doc = put(&mut store, 0, 0, &[b' '; MAX_PATCHES]).unwrap().0;
    for i in 0..MAX_PATCHES {
        store.patch_task(doc.id, i as u32, b'x').unwrap();
    }
    let original = store.into_backend();
    let mut io = Inject {
        ram: original.clone(),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::OverlayPrefix(0),
    };
    let mut store = Store::open(&mut io, &mut memory).unwrap();
    for n in 0..backend::FILE_CHUNK {
        store.backend.fault = Fault::OverlayPrefix(n);
        assert_eq!(store.snapshot(doc.id), Err(Error::Corrupt), "prefix {n}");
        assert_eq!(
            store.discard_damaged_overlay(doc.id, doc.hash),
            Err(Error::Io),
            "prefix {n}"
        );
    }
    let mut base = [0; MAX_PATCHES];
    store.read_base_at(doc.id, 0, &mut base).unwrap();
    assert_eq!(base, [b' '; MAX_PATCHES]);
    assert_eq!(io.ram.root, original.root);
    assert_eq!(io.ram.files, original.files);
    let mut store = Store::open(io.ram, &mut memory).unwrap();
    assert_eq!(get(&mut store, doc.id), [b'x'; MAX_PATCHES]);
}

#[test]
fn temporary_read_error_cannot_authorize_discarding_healthy_edits() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let doc = put(&mut store, 0, 0, b"[ ]").unwrap().0;
    store.patch_task(doc.id, 1, b'x').unwrap();
    let mut io = Inject {
        ram: store.into_backend(),
        step: 0,
        fail_at: 2,
        fault: Fault::ReadError,
    };
    let mut store = Store::open(&mut io, &mut memory).unwrap();
    assert_eq!(store.snapshot(doc.id), Err(Error::Io));
    assert_eq!(store.discard_damaged_overlay(doc.id, doc.hash), Err(Error::Conflict));
    store.backend.fail_at = store.backend.step + 1;
    assert_eq!(store.discard_damaged_overlay(doc.id, doc.hash), Err(Error::Io));
    assert_eq!(get(&mut store, doc.id), b"[x]");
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
fn opening_cancelling_and_collecting_large_stages_have_bounded_io() {
    let mut memory = [0; FAST_STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let source = sample(512 * 1024);
    for _ in 0..5 {
        put(&mut store, 0, 0, &source).unwrap();
    }
    let mut upload = sample(2 * 1024 * 1024);
    upload[0] = b'x';
    let request = super::snapshots::write_request(32, Snapshot::default(), &upload);
    store.begin_write(request).unwrap();
    assert!(store.resume_step().unwrap());
    feed(&mut store, &upload).unwrap();
    let io = Inject {
        ram: store.into_backend(),
        step: 0,
        fail_at: usize::MAX,
        fault: Fault::ReadError,
    };
    let mut store = Store::open(io, &mut memory).unwrap();
    assert_eq!(store.backend.step, 1);
    let other = super::snapshots::write_request(33, Snapshot::default(), b"different");
    assert_eq!(store.begin_write(other), Err(Error::Busy));
    assert_eq!(store.backend.step, 1);
    store.abort_deferred().unwrap();
    store.abort_deferred().unwrap();
    assert_eq!(store.backend.step, 2);
    assert_eq!(store.tx_status(32), Ok(TxStatus::Unknown));
    loop {
        let before = store.backend.step;
        let done = store.gc_step().unwrap();
        assert!(store.backend.step - before <= 5);
        if done {
            break;
        }
    }
    assert_eq!(get(&mut store, 1), source);
    assert_eq!(store.len(), 5);
    store.begin_write(other).unwrap();
    store.abort().unwrap();
    while !store.is_empty() {
        let doc = store.at(0).unwrap();
        store.delete(doc.id, doc.version).unwrap();
    }
    assert!(store.backend.ram.files.is_empty());
}

#[test]
fn editing_replacing_and_reverting_a_patch_are_atomic_at_every_io_boundary() {
    let mut memory = [0; STORE_BYTES];
    let mut seed = Ram::default();
    let mut store = Store::open(&mut seed, &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    for (before, after) in [(b' ', b'x'), (b'x', b'X'), (b'X', b' ')] {
        exhaust_cuts(
            &seed,
            |store| store.patch_byte(id, 1, after),
            |store| {
                let effective = get(store, id);
                assert!(effective[1] == before || effective[1] == after);
                assert_eq!(store.overlay(id).unwrap().is_empty(), effective[1] == b' ');
            },
        );
        Store::open(&mut seed, &mut memory)
            .unwrap()
            .patch_byte(id, 1, after)
            .unwrap();
    }
}

#[test]
fn receipt_overlay_and_base_are_published_in_the_same_save() {
    let mut memory = [0; STORE_BYTES];
    let mut seed = Ram::default();
    let mut store = Store::open(&mut seed, &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"[ ]").unwrap().0.id;
    store.patch_task(id, 1, b'x').unwrap();
    let expected = store.snapshot(id).unwrap();
    let request = WriteRequest {
        policy: OverlayPolicy::Materialize,
        ..super::snapshots::write_request(27, expected, b"[x]")
    };
    exhaust_cuts(
        &seed,
        |store| {
            store.begin_write(request)?;
            store.resume_step()?;
            feed(store, b"[x]")?;
            store.commit()?;
            while !store.gc_step()? {}
            Ok(())
        },
        |store| {
            let snapshot = store.snapshot(id).unwrap();
            if store.tx_status(27).unwrap() == TxStatus::Committed(id) {
                assert_eq!(snapshot.base_hash, digest(b"[x]"));
                assert_eq!(snapshot.overlay_hash, None);
            } else {
                assert_eq!(snapshot, expected);
            }
            assert_eq!(get(store, id), b"[x]");
        },
    );
}

#[test]
fn markdown_and_content_publish_together_across_power_cuts() {
    let mut memory = [0; STORE_BYTES];
    let mut seed = Ram::default();
    let mut store = Store::open(&mut seed, &mut memory).unwrap();
    let id = put(&mut store, 0, 0, b"before").unwrap().0.id;
    let data = b"# after";
    exhaust_cuts(
        &seed,
        |s| {
            s.begin(id, 1, "book", data.len() as u32, digest(data))?;
            feed(s, data)?;
            s.commit_with_markdown(Some(true))?;
            Ok(())
        },
        |s| match s.markdown(id).unwrap() {
            true => assert_eq!(get(s, id), data),
            false => assert_eq!(get(s, id), b"before"),
        },
    );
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
        store.set_markdown(id, false).unwrap();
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
fn short_manifest_read_keeps_the_reclamation_journal_across_restart() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let doc = put(&mut store, 0, 0, b"private").unwrap().0;
    store.delete_deferred(doc.id, 1).unwrap();
    let seed = store.into_backend();
    for n in [0, 1, ENTRY + 31] {
        let io = Inject {
            ram: seed.clone(),
            step: 0,
            fail_at: 2,
            fault: Fault::ManifestPrefix(n),
        };
        let mut store = Store::open(io, &mut memory).unwrap();
        assert_eq!(store.gc_step(), Err(Error::Io));
        assert_eq!(store.backend.ram.root, seed.root);
        assert_eq!(store.backend.ram.files, seed.files);
        let mut store = Store::open(store.into_backend().ram, &mut memory).unwrap();
        assert_eq!(store.gc(), Ok(1));
        assert!(store.backend.files.is_empty());
    }
}

#[test]
fn damaged_manifest_preserves_possible_shared_blocks_and_does_not_stall_cleanup() {
    let mut memory = [0; STORE_BYTES];
    let mut store = Store::open(Ram::default(), &mut memory).unwrap();
    let a = put(&mut store, 0, 0, b"shared").unwrap().0;
    let b = put(&mut store, 0, 0, b"shared").unwrap().0;
    let page = store.header(a.id).unwrap().page(0);
    let seed = store.into_backend();

    // Missing file, truncated file and a complete file with a bad checksum.
    for size in [None, Some(1), Some(ENTRY + 32)] {
        let mut ram = seed.clone();
        if let Some(size) = size {
            let bytes = ram.files.get_mut(page.as_str()).unwrap();
            bytes.truncate(size);
            bytes[0] ^= 1;
        } else {
            ram.files.remove(page.as_str());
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
