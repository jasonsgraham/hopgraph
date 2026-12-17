//! One error type and one renderer for all candidates, so the comparison is about what each
//! candidate knows (position, expectation, hint), not about formatting.

use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    /// Byte range of the offending text (empty at end of input).
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub help: Option<String>,
}

impl ParseError {
    pub fn new(start: usize, end: usize, message: impl Into<String>) -> Self {
        Self {
            start,
            end,
            message: message.into(),
            help: None,
        }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// 1-based line and column (in characters) of `start`.
    pub fn line_col(&self, src: &str) -> (usize, usize) {
        let before = &src[..self.start.min(src.len())];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        (line, col)
    }

    /// rustc-style: message, location, the source line with a caret under the span, and help.
    pub fn render(&self, src: &str) -> String {
        let (line, col) = self.line_col(src);
        let text = src.lines().nth(line - 1).unwrap_or("");
        let width = src[self.start.min(src.len())..self.end.min(src.len())]
            .lines()
            .next()
            .map_or(1, |s| s.chars().count().max(1));
        let mut out = format!(
            "error: {}\n --> {line}:{col}\n  | {text}\n  | {}{}",
            self.message,
            " ".repeat(col - 1),
            "^".repeat(width)
        );
        if let Some(h) = &self.help {
            let _ = write!(out, "\n  = help: {h}");
        }
        out
    }
}

/// Clause keywords and every other reserved word, for nearest-name hints.
pub const KEYWORDS: &[&str] = &[
    "MATCH",
    "OPTIONAL",
    "WHERE",
    "WITH",
    "RETURN",
    "ORDER",
    "BY",
    "SKIP",
    "LIMIT",
    "UNWIND",
    "AS",
    "CALL",
    "YIELD",
    "UNION",
    "ALL",
    "DISTINCT",
    "ASC",
    "ASCENDING",
    "DESC",
    "DESCENDING",
    "AND",
    "OR",
    "XOR",
    "NOT",
    "IN",
    "STARTS",
    "ENDS",
    "CONTAINS",
    "IS",
    "NULL",
    "TRUE",
    "FALSE",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "SHORTEST",
    "WSHORTEST",
    "TRAIL",
    "ACYCLIC",
];

pub const CLAUSE_KEYWORDS: &[&str] = &["MATCH", "OPTIONAL", "WITH", "RETURN", "UNWIND", "CALL"];

/// Levenshtein distance, case-insensitive.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_ascii_uppercase().chars().collect();
    let b: Vec<char> = b.to_ascii_uppercase().chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let sub = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The candidate within edit distance 2 of `word`, if one is clearly closest.
pub fn nearest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let mut best: Option<(usize, &str)> = None;
    for &c in candidates {
        let d = distance(word, c);
        if d <= 2 && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}
