//! Candidate 2's glue: the generated parser (src/cypher.lalrpop, built by build.rs), the helpers
//! its actions call, and the conversion of lalrpop's errors.

use crate::ast::{Dir, Expr, PathKind, Query, Rel};
use crate::error::ParseError;
use lalrpop_util::ParseError as LError;

lalrpop_util::lalrpop_mod!(
    #[allow(clippy::all, clippy::pedantic, unused_parens, unreachable_pub)]
    cypher
);

/// An error raised by a grammar action.
#[derive(Clone, Debug)]
pub struct Fail(ParseError);

impl Fail {
    pub fn new(start: usize, end: usize, message: &str) -> Self {
        Fail(ParseError::new(start, end, message))
    }
}

type ActionResult<T, Tok> = Result<T, LError<usize, Tok, Fail>>;

fn fail<T, Tok>(l: usize, r: usize, message: &str) -> ActionResult<T, Tok> {
    Err(LError::User {
        error: Fail::new(l, r, message),
    })
}

pub fn int<Tok>(s: &str, l: usize, r: usize) -> ActionResult<Expr, Tok> {
    match s.parse::<i64>() {
        Ok(i) => Ok(Expr::Int(i)),
        Err(_) => fail(
            l,
            r,
            "integer is too large: it doesn't fit in a signed 64-bit integer",
        ),
    }
}

pub fn unquote(s: &str) -> String {
    s[1..s.len() - 1].replace("``", "`")
}

/// The value of a quoted string literal, quotes included in `s`.
pub fn unescape<Tok>(s: &str, l: usize, r: usize) -> ActionResult<Expr, Tok> {
    let mut out = String::new();
    let mut chars = s[1..s.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let e = chars.next().unwrap_or('\\');
        out.push(match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            '\\' | '\'' | '"' => e,
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(c) if hex.len() == 4 => c,
                    _ => return fail(l, r, "invalid `\\u` escape: expected 4 hex digits"),
                }
            }
            _ => return fail(l, r, &format!("invalid escape `\\{e}` in string")),
        });
    }
    Ok(Expr::Str(out))
}

pub fn rel(detail: Option<Rel>, dir: Dir) -> Rel {
    let mut r = detail.unwrap_or(Rel {
        var: None,
        types: Vec::new(),
        dir,
        range: None,
        props: None,
    });
    r.dir = dir;
    r
}

pub fn pattern_kind<Tok>(f: &str, l: usize, r: usize) -> ActionResult<PathKind, Tok> {
    if f.eq_ignore_ascii_case("shortestPath") {
        Ok(PathKind::Shortest)
    } else if f.eq_ignore_ascii_case("allShortestPaths") {
        Ok(PathKind::AllShortest)
    } else {
        fail(
            l,
            r,
            "expected `shortestPath` or `allShortestPaths` before `(` in a pattern",
        )
    }
}

/// A call `f(args)`: `f` must be a name or a dotted name.
pub fn call<Tok>(
    f: Expr,
    distinct: bool,
    args: Vec<Expr>,
    l: usize,
    r: usize,
) -> ActionResult<Expr, Tok> {
    fn name(e: Expr, out: &mut Vec<String>) -> bool {
        match e {
            Expr::Var(v) => {
                out.push(v);
                true
            }
            Expr::Prop(e, k) => {
                let ok = name(*e, out);
                out.push(k);
                ok
            }
            _ => false,
        }
    }
    let mut parts = Vec::new();
    if !name(f, &mut parts) {
        return fail(l, r, "only a function name can be called");
    }
    if args == [Expr::CountStar] {
        if parts.len() == 1 && parts[0].eq_ignore_ascii_case("count") {
            return Ok(Expr::CountStar);
        }
        return fail(l, r, "`*` is an argument only of `count(*)`");
    }
    Ok(Expr::Call {
        name: parts,
        distinct,
        args,
    })
}

/// Parses with the generated parser. Expected-token lists are lalrpop's terminal names.
pub fn parse(src: &str) -> Result<Query, ParseError> {
    thread_local! {
        static PARSER: cypher::QueryParser = cypher::QueryParser::new();
    }
    PARSER.with(|p| p.parse(src)).map_err(|e| match e {
        LError::InvalidToken { location } => {
            let ch = src[location..].chars().next().map_or(1, char::len_utf8);
            ParseError::new(location, location + ch, "invalid token")
        }
        LError::UnrecognizedEof { location, expected } => ParseError::new(
            location,
            location,
            format!(
                "unexpected end of input; expected one of {}",
                expected.join(", ")
            ),
        ),
        LError::UnrecognizedToken {
            token: (l, t, r),
            expected,
        } => ParseError::new(
            l,
            r,
            format!(
                "unexpected `{}`; expected one of {}",
                t.1,
                expected.join(", ")
            ),
        ),
        LError::ExtraToken { token: (l, t, r) } => {
            ParseError::new(l, r, format!("extra token `{}`", t.1))
        }
        LError::User { error } => error.0,
    })
}
