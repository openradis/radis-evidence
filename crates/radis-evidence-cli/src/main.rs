//! `radis-evidence`: the smallest usable CLI over this workspace.
//!
//! No dashboard, no server, no UI beyond a terminal. Four subcommands —
//! `record`, `observe`, `show`, `recent` — each a thin shell around
//! `radis_evidence_core::pipeline::execute` or a `radis_evidence_store::SqliteRecorder`
//! read, printing JSON to stdout so a customer can pipe this into their
//! own tooling without ever opening this crate's source. This binary
//! exists because a library workspace with no binary quietly limits
//! "anyone can use this" to "any Rust engineer can use this" — see the
//! root `README.md`'s "Try it" section for an end-to-end example that
//! runs this exact binary against a real local RADIS-conformant listener.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod cli;
mod commands;
mod render;

use std::process::ExitCode;

use cli::Command;

fn main() -> ExitCode {
    let argv = std::env::args().skip(1);
    let command = match cli::parse(argv) {
        Ok(command) => command,
        Err(cli::ParseError(message)) => {
            eprintln!("radis-evidence: {message}\n");
            eprint!("{}", cli::USAGE);
            return ExitCode::FAILURE;
        }
    };

    let result = match command {
        Command::Help => {
            print!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Command::Record(args) => commands::record(args),
        Command::Observe(args) => commands::observe(args),
        Command::Show(args) => commands::show(args),
        Command::Recent(args) => commands::recent(args),
    };

    match result {
        Ok(value) => {
            // `to_string_pretty` never fails on a `serde_json::Value` built
            // entirely from this workspace's own `Serialize` types — every
            // key is a plain string and every value already round-tripped
            // through serde once to get here.
            println!(
                "{}",
                serde_json::to_string_pretty(&value)
                    .unwrap_or_else(|e| format!("{{\"error\":\"could not render JSON: {e}\"}}"))
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("radis-evidence: {err}");
            ExitCode::FAILURE
        }
    }
}
