mod common;

use std::fs;

use anyhow::Result;
use common::{Files, Virtual, text};
use document_store::{MAX_BLOCK, Ram, STORE_BYTES, TITLE_MAX};
use document_sync::{WORK_BYTES, op};
use reader_cli::client::{Client, words};
use reader_cli::transfer::{Source, download, download_base, verify};

#[test]
fn markdown_uses_the_source_extension_and_honors_the_watch_override() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("Book.MaRkDoWn");
    let plain = files.0.join("other.txt");
    let title = "Книга";
    fs::write(&input, "# Привет\r\n")?;
    fs::copy(&input, &plain)?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (book, _) = Source::open(&input)?.upload(&mut client, title, None)?;
    let (copy, _) = Source::open(&plain)?.upload(&mut client, "Title.md", None)?;
    client.close();
    assert_eq!(channel.store.markdown(book.id), Ok(true));
    assert_eq!(channel.store.markdown(copy.id), Ok(false));
    channel.store.set_markdown(book.id, false).unwrap();

    let mut client = Client::open(&mut channel)?;
    let (_, stats) = Source::open(&input)?.upload(&mut client, title, None)?;
    assert!(stats.metadata_match);
    client.close();
    assert_eq!(channel.store.markdown(book.id), Ok(false));

    fs::write(&input, "# Исправлено\n")?;
    let mut client = Client::open(&mut channel)?;
    let (new, _) = Source::open(&input)?.upload(&mut client, title, Some(&book))?;
    client.close();
    assert_eq!(channel.store.markdown(new.id), Ok(false));

    let mut client = Client::open(&mut channel)?;
    let (same, stats) =
        Source::open(&input)?
            .with_markdown(true)
            .upload(&mut client, title, Some(&new))?;
    assert_eq!(stats.transferred, 0);
    assert_eq!(same.snapshot(), new.snapshot());
    verify(&mut client, &same)?;
    client.close();
    assert_eq!(channel.store.markdown(same.id), Ok(true));
    Ok(())
}

#[test]
fn roundtrip_disorder_deduplication_conflicts_and_lost_commit() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("original.txt");
    let output = files.0.join("получено.txt");
    let content = text(500_000);
    let title = "Я".repeat(TITLE_MAX / 2);
    fs::write(&input, &content)?;

    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    channel.disorder = true;
    channel.drop_fragment = true;
    channel.drop_replies.extend([op::COMMIT, op::COMMIT]);

    let mut client = Client::open(&mut channel)?;
    let (a, first) = Source::open(&input)?.upload(&mut client, &title, None)?;
    assert_eq!(first.transferred, content.len() as u32);
    assert_eq!(client.list()?.len(), 1);
    assert_eq!(client.meta(a.id)?.title, title);
    let (same, repeat) = Source::open(&input)?.upload(&mut client, &title, None)?;
    assert_eq!(same.id, a.id);
    assert_eq!(repeat.transferred, 0);
    assert!(repeat.metadata_match);

    let (b, shared) = Source::open(&input)?.upload(&mut client, "B", None)?;
    assert_ne!(a.id, b.id);
    assert_eq!(shared.transferred, 0);
    assert_eq!(shared.reused_blocks, a.blocks);
    let rename = b.rename_request("日記");
    client.call(op::RENAME, &rename)?;
    assert_eq!(client.meta(b.id)?.title, "日記");
    let stale = b.delete_request();
    assert!(client.call(op::DELETE, &stale).is_err());
    assert!(client.call(op::RENAME, &rename).is_err());
    // A rename has no effect on a base read.
    let mut read = b.base();
    read.extend(words(&[0]));
    assert!(client.call(op::READ, &read).is_ok());
    read[4] ^= 1;
    assert!(client.call(op::READ, &read).is_err());

    let mut changed = content.clone();
    changed.splice(0..0, b"intro\n".iter().copied());
    fs::write(&input, &changed)?;
    let (a2, delta) = Source::open(&input)?.upload(&mut client, &title, Some(&a))?;
    assert_eq!(a.id, a2.id);
    assert_ne!(a2.hash, a.hash);
    assert!(delta.reused_blocks > 0);
    assert!(delta.transferred < 2 * MAX_BLOCK as u32);

    download(&mut client, &a2, &output, false)?;
    assert_eq!(fs::read(&output)?, changed);
    assert!(download(&mut client, &a2, &output, false).is_err());
    client.call(op::DELETE, &a2.delete_request())?;
    let b2 = client.meta(b.id)?;
    verify(&mut client, &b2)?;
    download(&mut client, &b2, &output, true)?;
    assert_eq!(fs::read(&output)?, content);
    client.call(op::DELETE, &b2.delete_request())?;
    while client.call(op::GC, &[])? == words(&[0]) {}
    assert!(client.list()?.is_empty());
    client.close();
    assert!(channel.drop_replies.is_empty());
    assert!(!channel.server.active());
    assert!(channel.store.into_backend().files.is_empty());
    Ok(())
}

#[test]
fn damaged_title_and_block_can_be_repaired_without_replacing_the_document() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("original");
    let other = files.0.join("other");
    fs::write(&input, text(110_000))?;
    fs::write(&other, "different")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "A", None)?;
    let mut ram = channel.store.into_backend();
    for kind in ['t', 'b'] {
        let (_, data) = ram
            .files
            .iter_mut()
            .find(|(k, _)| k.starts_with(kind))
            .unwrap();
        data[0] ^= 1;
    }

    let mut channel = Virtual::open(ram, &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    assert!(client.list()?[0].title.is_empty());
    assert!(client.meta(doc.id)?.title.is_empty());
    Source::open(&other)?.upload(&mut client, "B", None)?;
    let rename = doc.rename_request("A");
    client.call(op::RENAME, &rename)?;
    let current = client.meta(doc.id)?;
    assert_eq!(current.title, "A");
    assert!(verify(&mut client, &current).is_err());
    assert!(Source::open(&other)?.repair(&mut client, &current).is_err());
    let (fixed, stats) = Source::open(&input)?.repair(&mut client, &current)?;
    assert_eq!(fixed.id, doc.id);
    assert_eq!(fixed.snapshot(), current.snapshot());
    assert!(stats.transferred > 0 && stats.reused_blocks > 0);
    verify(&mut client, &fixed)?;
    Ok(())
}

#[test]
fn file_changed_after_validation_does_not_poison_a_retry() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("input");
    fs::write(&input, b"abc")?;
    let source = Source::open(&input)?;
    fs::write(&input, b"xyz")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    assert!(source.upload(&mut client, "A", None).is_err());
    assert!(client.list()?.is_empty());
    // An invalid replacement would make WRITE fail before the final
    // checksum check, leaving an unfinished block with the wrong hash.
    fs::write(&input, b"abc")?;
    let source = Source::open(&input)?;
    fs::write(&input, [0xff; 3])?;
    let error = source.upload(&mut client, "A", None).unwrap_err();
    assert!(error.to_string().contains("changed"));
    client.close();
    let mut client = Client::open(&mut channel)?;
    fs::write(&input, b"abc")?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "A", None)?;
    verify(&mut client, &doc)?;
    let unchanged = Source::open(&input)?;
    fs::write(&input, b"xyz")?;
    assert!(unchanged.upload(&mut client, "A", Some(&doc)).is_err());
    let shortened = Source::open(&input)?;
    fs::write(&input, b"x")?;
    assert!(shortened.upload(&mut client, "A", Some(&doc)).is_err());
    verify(&mut client, &doc)?;
    Ok(())
}

#[test]
fn restarts_both_sides_after_partial_upload_and_download() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("input");
    let output = files.0.join("output");
    let content = text(300_000);
    fs::write(&input, &content)?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    channel.interrupt = Some((op::WRITE, 42));

    let mut client = Client::open(&mut channel)?;
    assert!(
        Source::open(&input)?
            .upload(&mut client, "A", None)
            .is_err()
    );
    assert_eq!(channel.store.len(), 0);
    let ram = channel.store.into_backend();

    let mut channel = Virtual::open(ram, &mut store, &mut sync);
    channel.interrupt = Some((op::READ, 40));
    let mut client = Client::open(&mut channel)?;
    let (a, stats) = Source::open(&input)?.upload(&mut client, "A", None)?;
    assert!(stats.resumed_blocks > 0);
    assert_eq!(stats.transferred + stats.reused, a.len);
    assert!(download(&mut client, &a, &output, false).is_err());
    assert!(!output.exists());

    let mut channel = Virtual::open(channel.store.into_backend(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let received = download(&mut client, &a, &output, false)?;
    assert!(received.resumed_blocks > 0);
    assert_eq!(fs::read(&output)?, content);
    Ok(())
}

#[test]
fn invalid_local_utf8_and_bad_remote_content_cannot_replace_output() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("input");
    let output = files.0.join("output");
    fs::write(&input, [0xff, 0x80])?;
    assert!(Source::open(&input).is_err());
    fs::write(&input, [0xe2, 0x82])?;
    assert!(Source::open(&input).is_err());

    let mut content = vec![b'B'; MAX_BLOCK - 1];
    content.extend_from_slice("🙂\r\n\u{301}".as_bytes());
    fs::write(&input, &content)?;
    fs::write(&output, "existing")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    channel.corrupt_read = true;
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "C", None)?;
    assert!(verify(&mut client, &doc).is_err());
    assert!(download(&mut client, &doc, &output, true).is_err());
    assert_eq!(fs::read(&output)?, b"existing");
    Ok(())
}

#[test]
fn empty_document_and_cancelled_transaction() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("input");
    let output = files.0.join("output");
    fs::write(&input, [])?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, stats) = Source::open(&input)?.upload(&mut client, "Empty", None)?;
    assert_eq!(stats.transferred, 0);
    assert_eq!(doc.blocks, 0);
    download(&mut client, &doc, &output, false)?;
    assert!(fs::read(&output)?.is_empty());
    let mut request = 33u64.to_le_bytes().to_vec();
    request.extend(doc.snapshot());
    request.extend(23u32.to_le_bytes());
    request.extend_from_slice(&[0; 35]);
    request.extend(b"Empty");
    client.call(op::BEGIN, &request)?;
    client.call(op::ABORT, &[])?;
    assert!(client.call(op::COMMIT, &[]).is_err());
    // Cancellation is durable before all unreachable files are reclaimed.
    assert_eq!(client.call(op::GC, &[])?, words(&[0]));
    assert_eq!(client.meta(doc.id)?.len, 0);
    Ok(())
}

#[test]
fn overlay_roundtrip_and_optimistic_conflicts() -> Result<()> {
    use document_store::{OverlayPolicy, digest};
    let files = Files::new();
    let input = files.0.join("notes.md");
    let output = files.0.join("out.md");
    let original = "- [ ] Hello\n- [X] Мир";
    let effective = "- [x] Hello\n- [X] Мир";
    fs::write(&input, original)?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Notes", None)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    let mut client = Client::open(&mut channel)?;
    let edited = client.meta(doc.id)?;
    assert_eq!(doc.hash, edited.hash);
    assert_ne!(doc.snapshot(), edited.snapshot());
    assert!(download(&mut client, &doc, &output, false).is_err());
    assert!(!output.exists());
    assert!(client.call(op::DELETE, &doc.delete_request()).is_err());
    assert_eq!(
        download(&mut client, &edited, &output, false)?.effective_hash,
        digest(effective.as_bytes())
    );
    assert_eq!(fs::read_to_string(&output)?, effective);
    assert!(
        Source::open(&output)?
            .upload(&mut client, "Notes", Some(&edited))
            .is_err()
    );
    fs::write(&input, "unrelated")?;
    assert!(
        Source::open(&input)?
            .overlay_policy(OverlayPolicy::Materialize)
            .upload(&mut client, "Notes", Some(&edited))
            .is_err()
    );
    client.close();
    channel.store.patch_task(doc.id, 3, b' ').unwrap();
    let mut client = Client::open(&mut channel)?;
    assert_eq!(client.meta(doc.id)?.snapshot(), doc.snapshot());
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    let mut client = Client::open(&mut channel)?;
    let (new, _) = Source::open(&output)?
        .overlay_policy(OverlayPolicy::Materialize)
        .upload(&mut client, "Notes", Some(&edited))?;
    assert!(new.overlay_hash.is_none());
    assert_eq!(new.hash, digest(effective.as_bytes()));
    verify(&mut client, &new)?;
    Ok(())
}

#[test]
fn lz4_reduces_app_traffic_and_preserves_every_byte() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("utf8.md");
    let body = "# Океан 🌊\r\n- [ ] 風の歌 читает Reader.\n".repeat(5200);
    fs::write(&input, &body)?;
    let mut sent = [0; 2];
    for compressed in [false, true] {
        let mut store = [0; STORE_BYTES];
        let mut sync = [0; WORK_BYTES];
        let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
        let mut client = Client::open(&mut channel)?;
        let (doc, stats) =
            Source::open(&input)?
                .compression(compressed)
                .upload(&mut client, "Demo", None)?;
        sent[compressed as usize] = stats.sent;
        assert_eq!(doc.hash, document_store::digest(body.as_bytes()));
        assert_eq!(verify(&mut client, &doc)?.effective_hash, doc.hash);
        eprintln!(
            "compressed={compressed}, input={}, payload={}, app={}",
            body.len(),
            stats.payload,
            stats.sent
        );
    }
    assert!(sent[1] < sent[0] / 3);
    Ok(())
}

#[test]
fn edit_between_read_and_publication_keeps_the_old_file() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("notes.md");
    let output = files.0.join("out.md");
    fs::write(&input, "- [ ] check")?;
    fs::write(&output, "original")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Tasks", None)?;
    client.close();

    channel.edit_on_read = Some((doc.id, 3, b'x'));
    let mut client = Client::open(&mut channel)?;
    assert!(download(&mut client, &doc, &output, true).is_err());
    assert_eq!(fs::read_to_string(&output)?, "original");
    let edited = client.meta(doc.id)?;
    download(&mut client, &edited, &output, true)?;
    assert_eq!(fs::read_to_string(&output)?, "- [x] check");
    assert!(edited.check_hash(Some(&doc.identity())).is_err());
    assert!(edited.check_hash(Some(&edited.identity())).is_ok());
    Ok(())
}

#[test]
fn damaged_edits_do_not_block_other_documents() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("tasks.md");
    fs::write(&input, "- [ ] task")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Tasks", None)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    let mut ram = channel.store.into_backend();
    ram.files
        .iter_mut()
        .find(|(k, _)| k.starts_with('o'))
        .unwrap()
        .1[0] ^= 1;
    let mut channel = Virtual::open(ram, &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    assert!(client.meta(doc.id).is_err());
    let (new, _) = Source::open(&input)?.upload(&mut client, "Other", None)?;
    let listed = client.list()?;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].id, new.id);
    verify(&mut client, &new)?;

    let damaged = &listed[0];
    assert_eq!(damaged.id, doc.id);
    assert!(damaged.damaged_edits);
    assert_eq!(damaged.identity(), format!("{}+damaged", doc.identity()));
    assert!(client.call(op::DELETE, &damaged.delete_request()).is_err());
    let output = files.0.join("original.md");
    assert!(download(&mut client, damaged, &output, false).is_err());
    assert!(!output.exists());
    assert_eq!(
        download_base(&mut client, damaged, &output, false)?.effective_hash,
        doc.hash
    );
    assert_eq!(fs::read(&output)?, fs::read(&input)?);
    assert!(
        client
            .discard_damaged_edits(doc.id, &doc.identity())
            .is_err()
    );
    let mut stale = damaged.base();
    stale[4] ^= 1;
    assert!(client.call(op::DISCARD_DAMAGED_EDITS, &stale).is_err());
    client.discard_damaged_edits(doc.id, &damaged.identity())?;
    assert_eq!(client.meta(doc.id)?.snapshot(), doc.snapshot());
    verify(&mut client, &doc)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    let mut client = Client::open(&mut channel)?;
    assert!(client.call(op::DISCARD_DAMAGED_EDITS, &doc.base()).is_err());
    let healthy = client.meta(doc.id)?;
    assert!(healthy.overlay_hash.is_some());
    download_base(&mut client, &healthy, &output, true)?;
    assert_eq!(fs::read(&output)?, fs::read(&input)?);
    Ok(())
}

#[test]
fn temporarily_unreadable_edits_allow_base_export_but_not_discard() -> Result<()> {
    use document_store::{Backend, Error};

    struct Locked(Ram);
    impl Backend for Locked {
        fn load(&mut self, out: &mut [u8]) -> Result<usize, Error> {
            self.0.load(out)
        }
        fn save(&mut self, data: &[u8]) -> Result<(), Error> {
            self.0.save(data)
        }
        fn read(&mut self, name: &str, skip: u32, out: &mut [u8]) -> Result<usize, Error> {
            if name.starts_with('o') {
                return Err(Error::Io);
            }
            self.0.read(name, skip, out)
        }
        fn write(&mut self, name: &str, data: &[u8], append: bool) -> Result<(), Error> {
            self.0.write(name, data, append)
        }
        fn delete(&mut self, name: &str) -> Result<(), Error> {
            self.0.delete(name)
        }
    }

    let files = Files::new();
    let input = files.0.join("tasks.md");
    let output = files.0.join("original.md");
    fs::write(&input, "- [ ] task")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Tasks", None)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();

    let mut channel = Virtual::open(Locked(channel.store.into_backend()), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (other, _) = Source::open(&input)?.upload(&mut client, "Other", None)?;
    let docs = client.list()?;
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].identity(), format!("{}+unavailable", doc.identity()));
    assert_eq!(docs[1].id, other.id);
    assert!(client.meta(doc.id).is_err());
    assert!(
        client
            .discard_damaged_edits(doc.id, &docs[0].identity())
            .is_err()
    );
    assert!(client.call(op::DISCARD_DAMAGED_EDITS, &doc.base()).is_err());
    assert!(client.call(op::DELETE, &docs[0].delete_request()).is_err());
    let base = client.inspect(doc.id)?;
    download_base(&mut client, &base, &output, false)?;
    assert_eq!(fs::read(&output)?, b"- [ ] task");
    client.close();

    let mut channel = Virtual::open(channel.store.into_backend().0, &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let restored = client.meta(doc.id)?;
    download(&mut client, &restored, &output, true)?;
    assert_eq!(fs::read(output)?, b"- [x] task");
    Ok(())
}

#[test]
fn mutated_download_cannot_overwrite_a_verified_output() -> Result<()> {
    let files = Files::new();
    let input = files.0.join("source");
    let output = files.0.join("out");
    fs::write(&input, b"verified")?;
    fs::write(&output, b"previous")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Notes", None)?;
    client.close();
    channel.edit_on_meta =
        Some(output.with_added_extension(format!("reader-{}-{:.16}.part", doc.id, doc.identity())));
    let mut client = Client::open(&mut channel)?;
    let err = download(&mut client, &doc, &output, true).unwrap_err();
    assert!(err.to_string().contains("SHA-256"));
    assert_eq!(fs::read(&output)?, b"previous");
    download(&mut client, &doc, &output, true)?;
    assert_eq!(fs::read(&output)?, b"verified");
    assert_eq!(fs::read_dir(&files.0)?.count(), 2);
    Ok(())
}

#[test]
fn interrupted_force_download_never_writes_through_an_old_part_alias() -> Result<()> {
    use std::io::Read;
    let files = Files::new();
    let input = files.0.join("tasks.md");
    let output = files.0.join("out.md");
    fs::write(&input, "- [ ] Old")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Notes", None)?;
    download(&mut client, &doc, &output, false)?;
    let part =
        output.with_added_extension(format!("reader-{}-{:.16}.part", doc.id, doc.identity()));
    if fs::hard_link(&output, &part).is_err() {
        // An open handle also observes writes through a stale file name on
        // filesystems where the test cannot create hard links.
        fs::copy(&output, &part)?;
    }
    let mut old = fs::File::open(&part)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    channel.interrupt = Some((op::META, 1));
    let mut client = Client::open(&mut channel)?;
    let edited = client.meta(doc.id)?;
    assert!(download(&mut client, &edited, &output, true).is_err());
    assert_eq!(fs::read_to_string(&part)?, "- [x] Old");
    assert_eq!(fs::read_to_string(&output)?, "- [ ] Old");
    let mut bytes = String::new();
    old.read_to_string(&mut bytes)?;
    assert_eq!(bytes, "- [ ] Old");
    Ok(())
}

#[test]
fn overlapping_base_export_cannot_replace_the_verified_download() -> Result<()> {
    use reader_cli::{client::Document, transport::Transport};
    use std::{path::Path, time::Duration};

    // Interleave two independent sessions at the first downloader's final
    // snapshot check. The second session loses its reply before publication.
    struct Overlap<'a> {
        first: Virtual<'a, 'a>,
        second: Virtual<'a, 'a>,
        document: &'a Document,
        output: &'a Path,
        force: bool,
    }

    impl Transport for Overlap<'_> {
        fn send(&mut self, requests: &[Vec<u8>]) -> Result<()> {
            if requests[0][2] == op::META {
                let mut other = Client::open(&mut self.second)?;
                let err = download(&mut other, self.document, self.output, self.force).unwrap_err();
                assert!(err.to_string().to_lowercase().contains("download"));
                assert!(download_base(&mut other, self.document, self.output, self.force).is_err());
            }
            self.first.send(requests)
        }

        fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
            self.first.receive(wait)
        }
    }

    let files = Files::new();
    let input = files.0.join("tasks.md");
    let output = files.0.join("out.md");
    fs::write(&input, "- [ ] task")?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Notes", None)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    let mut client = Client::open(&mut channel)?;
    let edited = client.meta(doc.id)?;
    client.close();
    let ram = channel.store.into_backend();
    for force in [false, true] {
        let mut other_store = [0; STORE_BYTES];
        let mut other_sync = [0; WORK_BYTES];
        let mut both = Overlap {
            first: Virtual::open(ram.clone(), &mut store, &mut sync),
            second: Virtual::open(ram.clone(), &mut other_store, &mut other_sync),
            document: &edited,
            output: &output,
            force,
        };
        both.second.interrupt = Some((op::META, 0));
        let mut client = Client::open(&mut both)?;
        let stats = download(&mut client, &edited, &output, force)?;
        let saved = fs::read(&output)?;
        assert_eq!(saved, b"- [x] task");
        assert_eq!(document_store::digest(&saved), stats.effective_hash);
        // The interrupted base export retains its own verified blocks.
        let mut channel = Virtual::open(ram.clone(), &mut store, &mut sync);
        let mut client = Client::open(&mut channel)?;
        let resumed = download_base(&mut client, &edited, &output, true)?;
        assert_eq!(resumed.transferred, 0);
        assert_eq!(resumed.resumed_blocks, 1);
        assert_eq!(fs::read(&output)?, b"- [ ] task");
        assert_eq!(fs::read_dir(&files.0)?.count(), 2);
    }
    Ok(())
}

#[test]
fn materialization_checks_all_hashes_and_fetches_only_the_edited_block() -> Result<()> {
    use document_store::{OverlayPolicy, chunks, digest};
    use document_sync::BATCH;
    let files = Files::new();
    let input = files.0.join("tasks.md");
    let mut content = b"- [ ] First\n".to_vec();
    content.resize(4 * MAX_BLOCK, b'a');
    let expected_reads = chunks(&content).next().unwrap().len().div_ceil(BATCH);
    fs::write(&input, &content)?;
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);
    let mut client = Client::open(&mut channel)?;
    let (doc, _) = Source::open(&input)?.upload(&mut client, "Tasks", None)?;
    client.close();
    channel.store.patch_task(doc.id, 3, b'x').unwrap();
    content[3] = b'x';
    let mut client = Client::open(&mut channel)?;
    let edited = client.meta(doc.id)?;
    for at in [8, MAX_BLOCK + 5] {
        content[at] ^= 1;
        fs::write(&input, &content)?;
        assert!(
            Source::open(&input)?
                .overlay_policy(OverlayPolicy::Materialize)
                .upload(&mut client, "Tasks", Some(&edited))
                .is_err()
        );
        content[at] ^= 1;
    }
    client.close();
    channel.interrupt = Some((op::READ, expected_reads));
    fs::write(&input, &content)?;
    let mut client = Client::open(&mut channel)?;
    let (merged, _) = Source::open(&input)?
        .overlay_policy(OverlayPolicy::Materialize)
        .upload(&mut client, "Tasks", Some(&edited))?;
    assert_eq!(merged.hash, digest(&content));
    assert!(merged.overlay_hash.is_none());
    assert_eq!(channel.interrupt, Some((op::READ, 0)));
    Ok(())
}
