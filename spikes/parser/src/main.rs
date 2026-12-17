//! M0-21 spike CLI (README.md).
//!
//!     parser-spike parse rd|lalrpop|pest [FILE]   S-expression or rendered error (stdin by default)
//!     parser-spike snapshot                       S-expressions of queries/valid.cypher (valid.expected)
//!     parser-spike errors                         every candidate's error for queries/invalid.cypher (Markdown)
//!     parser-spike bench [--iters N]              parse throughput over queries/valid.cypher

use parser_spike::{candidates, cases};
use std::io::Read;
use std::process::ExitCode;
use std::time::Instant;

const VALID: &str = include_str!("../queries/valid.cypher");
const INVALID: &str = include_str!("../queries/invalid.cypher");

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cands = candidates();
    match args.first().map(String::as_str) {
        Some("parse") => {
            let Some((_, parse)) = cands
                .iter()
                .find(|(n, _)| Some(*n) == args.get(1).map(String::as_str))
            else {
                eprintln!(
                    "parse: expected one of {:?}",
                    cands.iter().map(|c| c.0).collect::<Vec<_>>()
                );
                return ExitCode::from(2);
            };
            let mut src = String::new();
            match args.get(2) {
                Some(f) => src = std::fs::read_to_string(f).expect("read query file"),
                None => {
                    std::io::stdin()
                        .read_to_string(&mut src)
                        .expect("read stdin");
                }
            }
            match parse(&src) {
                Ok(q) => print!("{q}"),
                Err(e) => {
                    println!("{}", e.render(&src));
                    return ExitCode::FAILURE;
                }
            }
        }
        Some("snapshot") => {
            let (_, parse) = cands[0];
            for c in cases(VALID) {
                println!("//== {}", c.title);
                print!(
                    "{}",
                    parse(&c.text).unwrap_or_else(|e| panic!(
                        "{}:\n{}",
                        c.title,
                        e.render(&c.text)
                    ))
                );
            }
        }
        Some("errors") => {
            for c in cases(INVALID) {
                println!("### {}\n\n```cypher\n{}\n```\n", c.title, c.text);
                for n in &c.notes {
                    println!("Wanted: {n}\n");
                }
                for (name, parse) in &cands {
                    let out = match parse(&c.text) {
                        Ok(q) => format!("ACCEPTED: {q}"),
                        Err(e) => e.render(&c.text),
                    };
                    println!("**{name}**\n\n```text\n{out}\n```\n");
                }
            }
        }
        Some("bench") => {
            let iters: usize = args
                .iter()
                .position(|a| a == "--iters")
                .and_then(|i| args.get(i + 1)?.parse().ok())
                .unwrap_or(2000);
            let qs: Vec<String> = cases(VALID).into_iter().map(|c| c.text).collect();
            let bytes: usize = qs.iter().map(String::len).sum();
            for (name, parse) in &cands {
                for q in &qs {
                    parse(q).expect("valid query");
                }
                let t = Instant::now();
                for _ in 0..iters {
                    for q in &qs {
                        std::hint::black_box(parse(std::hint::black_box(q)).unwrap());
                    }
                }
                let s = t.elapsed().as_secs_f64();
                let n = (iters * qs.len()) as f64;
                println!(
                    "{name:8} {:>9.2} µs/query {:>8.1} MB/s",
                    s / n * 1e6,
                    (iters * bytes) as f64 / s / 1e6
                );
            }
        }
        _ => {
            eprintln!("usage: parser-spike parse|snapshot|errors|bench (see src/main.rs)");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
