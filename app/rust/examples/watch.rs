//! Host integration fixture. Each input line is one hex Reader packet.
//! One output line contains space-separated hex replies, or is empty.
//! "patch <id> <offset> <value>" simulates a local checkbox edit (decimal).
//! "close" simulates the user disconnecting from the watch library.
//! "damage-edits" drops the checkbox files, leaving the catalogue and base intact.
#[path = "../src/hex.rs"]
mod hex;

use std::io::{self, BufRead, Write};

use document_store::{Ram, STORE_BYTES, Store};
use document_sync::{HISTORY, Server, WORK_BYTES};

fn main() -> io::Result<()> {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut history = [0; HISTORY];
    let mut store = Store::open(Ram::default(), &mut arena).unwrap();
    let mut server = Server::new(&mut work).unwrap();
    let mut out = io::BufWriter::new(io::stdout().lock());

    for line in io::stdin().lock().lines() {
        let line = line?;
        if line == "close" {
            server.close();
            writeln!(out, "OK")?;
        } else if line == "damage-edits" {
            let mut ram = store.into_backend();
            ram.files.retain(|name, _| !name.starts_with('o'));
            store = Store::open(ram, &mut arena).unwrap();
            writeln!(out, "OK")?;
        } else if let Some(args) = line.strip_prefix("patch ") {
            let mut fields = args.split_whitespace();
            let id = fields.next().unwrap().parse().unwrap();
            let offset = fields.next().unwrap().parse().unwrap();
            let value = fields.next().unwrap().parse().unwrap();
            store.patch_task(id, offset, value).unwrap();
            writeln!(out, "OK")?;
        } else {
            let packet = hex::from_hex(line.as_bytes()).expect("expected hex Reader packet");
            server.receive_with_history(&mut store, &packet, 0, &mut history);
            server.approve(true);
            let mut separator = "";
            while let Some(reply) = server.outgoing() {
                write!(out, "{separator}")?;
                for byte in reply {
                    write!(out, "{byte:02x}")?;
                }
                server.sent();
                separator = " ";
            }
            writeln!(out)?;
        }
        out.flush()?;
    }
    Ok(())
}
