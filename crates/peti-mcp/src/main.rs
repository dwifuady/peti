mod redact;
mod server;
mod tools;

use std::path::PathBuf;
use std::sync::Arc;

use peti_core::secrets::WindowsCredentialStore;
use peti_core::storage::Storage;
use studio_mcp::run_stdio;

use crate::server::PetiMcpHandler;

struct CliArgs {
    db_path: Option<PathBuf>,
    read_only: bool,
    show_help: bool,
    show_version: bool,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<CliArgs, String> {
    let mut parsed = CliArgs {
        db_path: None,
        read_only: false,
        show_help: false,
        show_version: false,
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--db" | "--state" => {
                let path = iter
                    .next()
                    .ok_or_else(|| format!("missing path after {arg}"))?;
                parsed.db_path = Some(PathBuf::from(path));
            }
            "--read-only" => parsed.read_only = true,
            "--version" | "-V" => parsed.show_version = true,
            "--help" | "-h" => parsed.show_help = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(parsed)
}

fn print_help() {
    println!(
        "peti-mcp {}\n\
         Standalone Model Context Protocol (MCP) stdio server for Peti.\n\n\
         USAGE:\n\
         \tpeti-mcp [OPTIONS]\n\n\
         OPTIONS:\n\
         \t--db, --state <path>  Path to peti.db (defaults to Peti's data directory)\n\
         \t--read-only           Block all S3-mutating tools (upload_file, delete_object)\n\
         \t-V, --version         Print version information\n\
         \t-h, --help            Print help information",
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("peti-mcp: {err}");
            eprintln!("Run 'peti-mcp --help' for usage.");
            std::process::exit(2);
        }
    };

    if args.show_help {
        print_help();
        return;
    }

    if args.show_version {
        println!("peti-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let storage = match args.db_path {
        Some(path) => Storage::open(path),
        None => Storage::open_default(),
    };
    let storage = match storage {
        Ok(s) => s,
        Err(err) => {
            eprintln!("peti-mcp: failed to open database: {err}");
            std::process::exit(1);
        }
    };

    let secrets = Arc::new(WindowsCredentialStore::new());
    let handler = Arc::new(PetiMcpHandler::new(storage, secrets, args.read_only));
    if let Err(err) = run_stdio(handler).await {
        eprintln!("peti-mcp: stdio error: {err}");
        std::process::exit(1);
    }
}
