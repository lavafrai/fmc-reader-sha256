#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use document_sync::{VERSION, op};
use reader_cli::client::{Client, Document, word, words};
use reader_cli::transfer::{Source, download, title_valid, verify};
use reader_cli::transport::{Ble, Simulator, Transport, scan};

/// Transfer UTF-8 documents while Reader is open on CMF Watch Pro 2.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Watch identifier printed by scan. Optional when a single watch is available.
    #[arg(long, global = true, conflicts_with = "tcp")]
    device: Option<String>,
    /// Local SDK simulator in place of BLE (127.0.0.1:PORT).
    #[arg(long, global = true)]
    tcp: Option<SocketAddr>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show BLE devices advertising as CMF Watch Pro 2.
    Scan,
    /// Show Reader sync capabilities.
    Info,
    /// List IDs, versions, sizes and titles on the watch.
    List,
    /// Upload a document. An identical title and SHA-256 reuse the existing entry.
    Put {
        file: PathBuf,
        #[arg(long)]
        title: Option<String>,
    },
    /// Download and verify a document. Interrupted downloads resume from a .part file.
    Get {
        id: u32,
        #[arg(short, long)]
        output: PathBuf,
        /// Allow replacement of an existing local output file.
        #[arg(long)]
        force: bool,
    },
    /// Replace the document content, sending only missing blocks.
    Update {
        id: u32,
        file: PathBuf,
        /// Recheck blocks on the watch and replace damaged ones from the original file.
        #[arg(long)]
        repair: bool,
        /// Refuse to replace any other version.
        #[arg(long)]
        if_version: Option<u32>,
    },
    /// Change the title without uploading content.
    Rename {
        id: u32,
        title: String,
        #[arg(long)]
        if_version: Option<u32>,
    },
    /// Delete one document. Shared blocks stay referenced.
    Delete {
        id: u32,
        #[arg(long)]
        if_version: Option<u32>,
    },
    /// Check every block and the full SHA-256 by reading back the document.
    Verify { id: u32 },
    /// Discard the unfinished upload, leaving published versions intact.
    Abort,
    /// Finish interrupted garbage collection.
    Gc,
}

fn describe(doc: &Document) {
    let title = if doc.title.is_empty() {
        format!("[title unavailable, use reader-cli rename {} TITLE]", doc.id)
    } else {
        doc.title.chars().flat_map(char::escape_debug).collect()
    };
    println!(
        "{}\tv{}\t{} B\t{} blocks\t{title}",
        doc.id, doc.version, doc.len, doc.blocks
    );
}

fn run(command: Command, client: &mut Client<'_>, source: Option<Source>) -> Result<()> {
    match command {
        Command::Scan => unreachable!(),
        Command::Info => {
            let [count, max, title, block, batch] = client.info()?;
            println!(
                "Reader protocol {VERSION}, {count}/{max} documents, title {title} B, block {block} B, batch {batch} B"
            );
        }
        Command::List => {
            let docs = client.list()?;
            if docs.is_empty() {
                println!("Library is empty");
            }
            for doc in docs {
                describe(&doc);
            }
        }
        Command::Put { file, title } => {
            let title = title
                .as_deref()
                .or_else(|| file.file_stem()?.to_str())
                .context("Specify a UTF-8 title with --title")?;
            let (doc, stats) = source.unwrap().upload(client, title, None)?;
            describe(&doc);
            stats.report();
        }
        Command::Update { id, if_version, repair, .. } => {
            let current = client.meta(id)?;
            current.check_version(if_version)?;
            ensure!(
                !current.title.is_empty(),
                "Restore the title first with reader-cli rename {id} TITLE"
            );
            let source = source.unwrap();
            let (doc, stats) = if repair {
                source.repair(client, &current)?
            } else {
                source.upload(client, &current.title, Some(&current))?
            };
            describe(&doc);
            stats.report();
        }
        Command::Get { id, output, force } => {
            let doc = client.meta(id)?;
            download(client, &doc, &output, force)?.report();
            describe(&doc);
        }
        Command::Verify { id } => {
            let doc = client.meta(id)?;
            verify(client, &doc)?.report();
            println!("Document {id} v{} verified", doc.version);
        }
        Command::Rename { id, title, if_version } => {
            title_valid(&title)?;
            let current = client.meta(id)?;
            current.check_version(if_version)?;
            if current.title == title {
                describe(&current);
            } else {
                let mut payload = words(&[id, current.version]);
                payload.extend_from_slice(title.as_bytes());
                let mut doc = Document::from_wire(&client.call(op::RENAME, &payload)?)?;
                doc.title = title;
                describe(&doc);
            }
        }
        Command::Delete { id, if_version } => {
            let current = client.meta(id)?;
            current.check_version(if_version)?;
            client.call(op::DELETE, &words(&[id, current.version]))?;
            println!("Deleted document {id}");
        }
        Command::Abort => {
            client.call(op::ABORT, &[])?;
            println!("No pending upload");
        }
        Command::Gc => {
            let reply = client.call(op::GC, &[])?;
            ensure!(reply.len() == 4, "Invalid GC response");
            println!("Reclaimed {} blocks", word(&reply, 0));
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let source = match &args.command {
        Command::Scan => return scan(),
        Command::Put { file, .. } | Command::Update { file, .. } => Some(Source::open(file)?),
        _ => None,
    };
    let mut transport: Box<dyn Transport> = match args.tcp {
        Some(addr) => Box::new(Simulator::connect(addr)?),
        None => Box::new(Ble::connect(args.device.as_deref())?),
    };
    let mut client = Client::open(&mut *transport)?;
    let result = run(args.command, &mut client, source);
    client.close();
    result
}
