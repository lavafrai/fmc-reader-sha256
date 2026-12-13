mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

use anyhow::Result;
use common::{Files, Virtual, text};
use document_store::{Ram, STORE_BYTES};
use document_sync::WORK_BYTES;

#[test]
fn cli_process_over_sim_channel() -> Result<()> {
    let dir = Files::new();
    let content = text(110_000);
    std::fs::write(dir.0.join("book.txt"), &content)?;
    std::fs::write(dir.0.join("notes.md"), b"# Test")?;
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?.to_string();
    let mut store = [0; STORE_BYTES];
    let mut sync = [0; WORK_BYTES];
    let mut channel = Virtual::open(Ram::default(), &mut store, &mut sync);

    for args in [
        &["info"][..],
        &["put", "book.txt", "--title", "Повесть"],
        &["list"],
        &["rename", "1", "Библиотека"],
        &["update", "1", "book.txt"],
        &["update", "1", "book.txt", "--repair"],
        &["get", "1", "--output", "out.txt"],
        &["get", "1", "--base", "--output", "original.txt"],
        &["verify", "1"],
        &["delete", "1"],
        &["put", "notes.md"],
        &["update", "2", "notes.md", "--format", "plain"],
        &["put", "notes.md", "--format", "markdown"],
        &["delete", "2"],
        &["gc"],
        &["abort"],
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_reader-cli"))
            .current_dir(&dir.0)
            .args(["--tcp", &address])
            .args(args)
            .spawn()?;
        socket.set_nonblocking(true)?;
        let stream = loop {
            match socket.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(child.try_wait()?.is_none(), "{args:?} exited before connection");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.into()),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_nodelay(true)?;
        let mut output = stream.try_clone()?;
        for line in BufReader::new(stream).lines() {
            let line = line?;
            let frame = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            channel.message(&frame);
            let mut replies = Vec::new();
            while let Some(answer) = channel.incoming.pop_front() {
                for b in answer {
                    write!(&mut replies, "{b:02x}")?;
                }
                writeln!(&mut replies)?;
            }
            output.write_all(&replies)?;
        }
        assert!(child.wait()?.success(), "{args:?}");
        assert!(!channel.server.active(), "{args:?} left access open");
        if args.contains(&"notes.md") {
            assert_eq!(channel.store.markdown(2), Ok(!args.contains(&"plain")));
        }
    }
    assert!(channel.store.is_empty());
    assert_eq!(std::fs::read(dir.0.join("out.txt"))?, content);
    assert_eq!(std::fs::read(dir.0.join("original.txt"))?, content);
    Ok(())
}
