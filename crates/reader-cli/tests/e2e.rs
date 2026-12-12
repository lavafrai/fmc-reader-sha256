mod common;

use std::fs;

use anyhow::Result;
use common::{Files, Virtual, text};
use document_store::{MAX_BLOCK, Ram, STORE_BYTES, TITLE_MAX};
use document_sync::{WORK_BYTES, op};
use reader_cli::client::{Client, words};
use reader_cli::transfer::{Source, download, verify};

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
    let mut rename = words(&[b.id, b.version]);
    rename.extend_from_slice("日記".as_bytes());
    client.call(op::RENAME, &rename)?;
    assert_eq!(client.meta(b.id)?.title, "日記");
    let stale = words(&[b.id, b.version]);
    assert!(client.call(op::DELETE, &stale).is_err());
    assert!(client.call(op::RENAME, &rename).is_err());
    assert!(
        client
            .call(op::READ, &words(&[b.id, b.version, 0]))
            .is_err()
    );

    let mut changed = content.clone();
    changed.splice(0..0, b"intro\n".iter().copied());
    fs::write(&input, &changed)?;
    let (a2, delta) = Source::open(&input)?.upload(&mut client, &title, Some(&a))?;
    assert_eq!(a.id, a2.id);
    assert_eq!(a2.version, a.version + 1);
    assert!(delta.reused_blocks > 0);
    assert!(delta.transferred < 2 * MAX_BLOCK as u32);

    download(&mut client, &a2, &output, false)?;
    assert_eq!(fs::read(&output)?, changed);
    assert!(download(&mut client, &a2, &output, false).is_err());
    client.call(op::DELETE, &words(&[a2.id, a2.version]))?;
    let b2 = client.meta(b.id)?;
    verify(&mut client, &b2)?;
    download(&mut client, &b2, &output, true)?;
    assert_eq!(fs::read(&output)?, content);
    client.call(op::DELETE, &words(&[b2.id, b2.version]))?;
    client.call(op::GC, &[])?;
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
    let mut rename = words(&[doc.id, doc.version]);
    rename.extend_from_slice(b"A");
    client.call(op::RENAME, &rename)?;
    let current = client.meta(doc.id)?;
    assert_eq!(current.title, "A");
    assert!(verify(&mut client, &current).is_err());
    assert!(Source::open(&other)?.repair(&mut client, &current).is_err());
    let (fixed, stats) = Source::open(&input)?.repair(&mut client, &current)?;
    assert_eq!(fixed.id, doc.id);
    assert_eq!(fixed.version, current.version + 1);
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
    let mut request = words(&[doc.id, doc.version, 23]);
    request.extend_from_slice(&[0; 32]);
    request.push(b'X');
    client.call(op::BEGIN, &request)?;
    client.call(op::ABORT, &[])?;
    assert!(client.call(op::COMMIT, &[]).is_err());
    assert_eq!(client.meta(doc.id)?.len, 0);
    Ok(())
}
