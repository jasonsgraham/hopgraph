//! M0-21 spike: one Cypher subset, three parsers, one AST (README.md).

pub mod ast;
pub mod error;
#[cfg(feature = "lalr")]
pub mod lalr;
#[cfg(feature = "pest")]
pub mod peg;
#[cfg(feature = "rd")]
pub mod rd;
#[cfg(test)]
mod tests;

use ast::Query;
use error::ParseError;

/// A candidate parser.
pub type Parse = fn(&str) -> Result<Query, ParseError>;

/// The candidates compiled into this build.
pub fn candidates() -> Vec<(&'static str, Parse)> {
    [
        #[cfg(feature = "rd")]
        ("rd", rd::parse as Parse),
        #[cfg(feature = "lalr")]
        ("lalrpop", lalr::parse as Parse),
        #[cfg(feature = "pest")]
        ("pest", peg::parse as Parse),
    ]
    .into_iter()
    .collect()
}

/// One query of a query file: its title and text. Files separate queries with `//== title` lines;
/// `//! ` lines right after the title are notes (the ideal error, for malformed queries).
pub struct Case {
    pub title: String,
    pub notes: Vec<String>,
    pub text: String,
}

pub fn cases(file: &str) -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in file.lines() {
        if let Some(title) = line.strip_prefix("//== ") {
            out.push(Case {
                title: title.trim().to_string(),
                notes: Vec::new(),
                text: String::new(),
            });
        } else if let Some(c) = out.last_mut() {
            match line.strip_prefix("//! ") {
                Some(note) if c.text.is_empty() => c.notes.push(note.to_string()),
                _ => {
                    c.text.push_str(line);
                    c.text.push('\n');
                }
            }
        }
    }
    for c in &mut out {
        c.text = c.text.trim_end().to_string();
    }
    out
}
