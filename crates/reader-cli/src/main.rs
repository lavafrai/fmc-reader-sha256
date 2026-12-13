#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use document_store::OverlayPolicy;
use document_sync::{VERSION, op};
use reader_cli::client::{Client, Document};
use reader_cli::transfer::{Source, download, download_base, title_valid, verify};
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
    /// Send uncompressed WRITE batches for comparison.
    #[arg(long, global = true)]
    no_compress: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Plain,
    Markdown,
}

#[derive(Subcommand)]
enum Command {
    /// Show BLE devices advertising as CMF Watch Pro 2.
    Scan,
    /// Show Reader sync capabilities.
    Info,
    /// List IDs, content hashes, sizes and titles on the watch.
    List,
    /// Upload a document. An identical title and SHA-256 reuse the existing entry.
    Put {
        file: PathBuf,
        #[arg(long)]
        title: Option<String>,
        /// Force a format. New .md and .markdown files default to Markdown.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Download and verify a document. Interrupted downloads resume from a .part file.
    Get {
        id: u32,
        #[arg(short, long)]
        output: PathBuf,
        /// Allow replacement of an existing local output file.
        #[arg(long)]
        force: bool,
        /// Export only the verified original, even if checkbox edits are damaged.
        #[arg(long)]
        base: bool,
    },
    /// Permanently discard unreadable checkbox edits. Export with get --base first.
    DiscardDamagedEdits {
        id: u32,
        /// Exact BASE_SHA256+damaged identity shown by list.
        #[arg(long)]
        if_hash: String,
    },
    /// Replace the document content, sending only missing blocks.
    Update {
        id: u32,
        file: PathBuf,
        /// Recheck blocks on the watch and replace damaged ones from the original file.
        #[arg(long)]
        repair: bool,
        /// Override the format selected on the watch, even if the bytes match.
        #[arg(long, value_enum, conflicts_with = "repair")]
        format: Option<Format>,
        /// Fold verified checkbox edits from a downloaded file into the base.
        #[arg(long,conflicts_with_all=["repair","replace"])]
        materialize: bool,
        /// Discard outstanding checkbox edits on successful replacement.
        #[arg(long, conflicts_with = "repair")]
        replace: bool,
        /// Expected content identity from list (base SHA-256 plus optional overlay).
        #[arg(long)]
        if_hash: Option<String>,
    },
    /// Change the title without uploading content.
    Rename {
        id: u32,
        title: String,
        #[arg(long)]
        if_hash: Option<String>,
    },
    /// Delete one document. Shared blocks stay referenced.
    Delete {
        id: u32,
        #[arg(long)]
        if_hash: Option<String>,
    },
    /// Check every block and the full SHA-256 by reading back the document.
    Verify { id: u32 },
    /// Discard the unfinished upload, leaving published versions intact.
    Abort,
    /// Check an interrupted upload by its transaction ID.
    TxStatus { tx: u64 },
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
        "{}\t{}\t{} B\t{} blocks\t{title}",
        doc.id,
        doc.identity(),
        doc.len,
        doc.blocks
    );
    if doc.damaged_edits || doc.unavailable_edits {
        eprintln!(
            "Document {} has unreadable checkbox edits. Recover the original with reader-cli get {} --base -o ORIGINAL",
            doc.id, doc.id
        );
    }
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
                println!("No readable documents");
            }
            for doc in docs {
                describe(&doc);
            }
        }
        Command::Put { file, title, .. } => {
            let title = title
                .as_deref()
                .or_else(|| file.file_stem()?.to_str())
                .context("Specify a UTF-8 title with --title")?;
            let (doc, stats) = source.unwrap().upload(client, title, None)?;
            describe(&doc);
            stats.report();
        }
        Command::Update { id, if_hash, repair, .. } => {
            let current = client.meta(id)?;
            current.check_hash(if_hash.as_deref())?;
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
        Command::Get { id, output, force, base: true } => {
            let doc = client.inspect(id)?;
            download_base(client, &doc, &output, force)?.report();
            println!("Verified original of document {id} exported without checkbox edits");
            if doc.damaged_edits {
                eprintln!(
                    "To discard only the damaged edits, run reader-cli discard-damaged-edits {id} --if-hash {}",
                    doc.identity()
                );
            }
        }
        Command::Get { id, output, force, base: false } => {
            let doc = client.meta(id)?;
            download(client, &doc, &output, force)?.report();
            describe(&doc);
        }
        Command::DiscardDamagedEdits { id, if_hash } => {
            client.discard_damaged_edits(id, &if_hash)?;
            println!("Damaged edits discarded. Document {id} retains its original content");
        }
        Command::Verify { id } => {
            let doc = client.meta(id)?;
            verify(client, &doc)?.report();
            println!("Document {id} verified");
        }
        Command::Rename { id, title, if_hash } => {
            title_valid(&title)?;
            let current = client.meta(id)?;
            current.check_hash(if_hash.as_deref())?;
            if current.title == title {
                describe(&current);
            } else {
                let payload = current.rename_request(&title);
                let mut doc = Document::from_wire(&client.call(op::RENAME, &payload)?)?;
                doc.title = title;
                describe(&doc);
            }
        }
        Command::Delete { id, if_hash } => {
            let current = client.meta(id)?;
            current.check_hash(if_hash.as_deref())?;
            client.call(op::DELETE, &current.delete_request())?;
            println!("Deleted document {id}");
        }
        Command::TxStatus { tx } => {
            let (status, id) = client.tx_status(tx)?;
            println!(
                "{} {id}",
                ["unknown", "staged", "committed", "conflict"][status as usize]
            );
        }
        Command::Abort => {
            eprintln!("Cancelling the pending upload");
            client.call(op::ABORT, &[])?;
            println!("No pending upload. Reader will finish cleanup in the library");
        }
        Command::Gc => {
            client.cleanup()?;
            println!("Cleanup complete");
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let source = match &args.command {
        Command::Scan => return scan(),
        Command::Put { file, format, .. } | Command::Update { file, format, .. } => {
            let policy = match &args.command {
                Command::Update { replace: true, .. } => OverlayPolicy::Replace,
                Command::Update { materialize: true, .. } => OverlayPolicy::Materialize,
                _ => OverlayPolicy::Preserve,
            };
            let source = Source::open(file)?
                .compression(!args.no_compress)
                .overlay_policy(policy);
            Some(match format {
                Some(mode) => source.with_markdown(matches!(mode, Format::Markdown)),
                None => source,
            })
        }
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
