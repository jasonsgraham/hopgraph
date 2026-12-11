//! The `hopgraph` command-line interface (architecture §6.2).
//!
//! M0-02 implements only `--version` and `--help`; the REPL and commands arrive in M1–M3.

use std::process::ExitCode;

const USAGE: &str = "\
HopGraph: an embedded, local-first graph database (pre-alpha; nothing is implemented yet)

Usage: hopgraph [OPTIONS]

Options:
  -V, --version  Print the version
  -h, --help     Print this help
";

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("-V" | "--version") => {
            println!("hopgraph {}", hopgraph_core::VERSION);
            ExitCode::SUCCESS
        }
        None | Some("-h" | "--help") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("hopgraph: '{other}' is not implemented yet\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
