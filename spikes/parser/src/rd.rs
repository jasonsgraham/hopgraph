//! Candidate 1: a hand-written lexer and recursive-descent parser (Pratt-style precedence levels
//! as one function each). Errors name what was expected, point at the offending token, and add
//! targeted hints: nearest keyword, unclosed delimiters, reserved words as names, chained
//! comparisons, `==`.

use crate::ast::*;
use crate::error::{CLAUSE_KEYWORDS, KEYWORDS, ParseError, nearest};

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// An unquoted name; keywords are recognized case-insensitively by the parser.
    Ident(String),
    /// A backtick-quoted name: never a keyword.
    Quoted(String),
    Int(u64),
    Float(f64),
    Str(String),
    Param(String),
    Punct(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    start: usize,
    end: usize,
}

const PUNCT: &[&str] = &[
    "<>", "<=", ">=", "<-", "->", "..", "(", ")", "[", "]", "{", "}", ",", ":", ";", ".", "|", "=",
    "<", ">", "+", "-", "*", "/", "%", "^",
];

fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if src[i..].starts_with("//") {
            i = src[i..].find('\n').map_or(b.len(), |n| i + n);
            continue;
        }
        if src[i..].starts_with("/*") {
            let end = src[i + 2..].find("*/").ok_or_else(|| {
                ParseError::new(i, i + 2, "unterminated comment: `/*` has no closing `*/`")
            })?;
            i += end + 4;
            continue;
        }
        let start = i;
        let tok = if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            Tok::Ident(src[start..i].to_string())
        } else if c == b'`' {
            let mut s = String::new();
            i += 1;
            loop {
                match src[i..].chars().next() {
                    None => {
                        return Err(ParseError::new(
                            start,
                            start + 1,
                            "unterminated quoted name: the opening backtick has no closing one",
                        ));
                    }
                    Some('`') if src[i + 1..].starts_with('`') => {
                        s.push('`');
                        i += 2;
                    }
                    Some('`') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            Tok::Quoted(s)
        } else if c.is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let mut float = false;
            // `1..3` is a range, not the float `1.`.
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    float = true;
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            if i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
                return Err(ParseError::new(
                    start,
                    i + 1,
                    "invalid number: a digit sequence can't be followed by a letter",
                )
                .with_help("names start with a letter or `_`; quote other names with backticks"));
            }
            let text = &src[start..i];
            if float {
                Tok::Float(
                    text.parse()
                        .map_err(|_| ParseError::new(start, i, "invalid number"))?,
                )
            } else {
                Tok::Int(text.parse().map_err(|_| {
                    ParseError::new(start, i, "integer is too large: it doesn't fit in 64 bits")
                })?)
            }
        } else if c == b'\'' || c == b'"' {
            let quote = c as char;
            let mut s = String::new();
            i += 1;
            loop {
                let Some(ch) = src[i..].chars().next() else {
                    return Err(ParseError::new(
                        start,
                        start + 1,
                        "unterminated string: the opening quote has no closing one",
                    ));
                };
                i += ch.len_utf8();
                match ch {
                    c if c == quote => break,
                    '\\' => {
                        let Some(e) = src[i..].chars().next() else {
                            continue;
                        };
                        let esc_start = i - 1;
                        i += e.len_utf8();
                        s.push(match e {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            'b' => '\u{8}',
                            'f' => '\u{c}',
                            '\\' | '\'' | '"' => e,
                            'u' => {
                                let hex = src.get(i..i + 4).filter(|h| h.chars().all(|c| c.is_ascii_hexdigit()));
                                let ch = hex.and_then(|h| char::from_u32(u32::from_str_radix(h, 16).ok()?));
                                let Some(ch) = ch else {
                                    return Err(ParseError::new(esc_start, (i + 4).min(src.len()), "invalid `\\u` escape: expected 4 hex digits"));
                                };
                                i += 4;
                                ch
                            }
                            _ => {
                                return Err(ParseError::new(esc_start, i, format!("invalid escape `\\{e}` in string"))
                                    .with_help("valid escapes are \\n \\t \\r \\b \\f \\\\ \\' \\\" and \\uXXXX"));
                            }
                        });
                    }
                    ch => s.push(ch),
                }
            }
            Tok::Str(s)
        } else if c == b'$' {
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if i == start + 1 {
                return Err(ParseError::new(
                    start,
                    start + 1,
                    "expected a parameter name after `$`",
                ));
            }
            Tok::Param(src[start + 1..i].to_string())
        } else if let Some(p) = PUNCT.iter().find(|p| src[i..].starts_with(**p)) {
            i += p.len();
            Tok::Punct(p)
        } else {
            let ch = src[i..].chars().next().unwrap();
            return Err(ParseError::new(
                i,
                i + ch.len_utf8(),
                format!("unexpected character `{ch}`"),
            ));
        };
        out.push(Token { tok, start, end: i });
    }
    out.push(Token {
        tok: Tok::Eof,
        start: src.len(),
        end: src.len(),
    });
    Ok(out)
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) if is_keyword(s) => format!("keyword `{}`", s.to_ascii_uppercase()),
        Tok::Ident(s) => format!("name `{s}`"),
        Tok::Quoted(s) => format!("name `{s}`"),
        Tok::Int(i) => format!("number `{i}`"),
        Tok::Float(x) => format!("number `{x}`"),
        Tok::Str(_) => "a string".to_string(),
        Tok::Param(p) => format!("parameter `${p}`"),
        Tok::Punct(p) => format!("`{p}`"),
        Tok::Eof => "end of input".to_string(),
    }
}

fn is_keyword(s: &str) -> bool {
    KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(s))
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    pos: usize,
}

type R<T> = Result<T, ParseError>;

pub fn parse(src: &str) -> R<Query> {
    let mut p = Parser {
        src,
        toks: lex(src)?,
        pos: 0,
    };
    p.query()
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }
    fn tok(&self) -> &Token {
        &self.toks[self.pos]
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn at_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s.eq_ignore_ascii_case(kw))
    }
    fn at_kw_n(&self, n: usize, kw: &str) -> bool {
        matches!(self.peek_at(n), Tok::Ident(s) if s.eq_ignore_ascii_case(kw))
    }
    fn eat_kw(&mut self, kw: &str) -> bool {
        let at = self.at_kw(kw);
        if at {
            self.bump();
        }
        at
    }
    fn at(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(q) if *q == p)
    }
    fn eat(&mut self, p: &str) -> bool {
        let at = self.at(p);
        if at {
            self.bump();
        }
        at
    }
    fn error(&self, expected: &str) -> ParseError {
        let t = self.tok();
        let mut e = ParseError::new(
            t.start,
            t.end,
            format!("expected {expected}, found {}", describe(&t.tok)),
        );
        if self.at("=") && self.pos > 0 && matches!(self.toks[self.pos - 1].tok, Tok::Punct("=")) {
            e = e.with_help("`==` isn't an operator: equality is a single `=`");
        }
        e
    }
    fn expect_kw(&mut self, kw: &str) -> R<()> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(self.error(&format!("`{kw}`")))
        }
    }
    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(self.error(&format!("`{p}`")))
        }
    }
    /// Expects the `close` of a bracket opened at `open`, naming the opener when it's missing.
    fn close(&mut self, close: &str, open: &Token) -> R<()> {
        if self.eat(close) {
            return Ok(());
        }
        let (line, col) = ParseError::new(open.start, open.end, "").line_col(self.src);
        let opener = describe(&open.tok);
        Err(self
            .error(&format!("`{close}`"))
            .with_help(format!("to close the {opener} at {line}:{col}")))
    }

    /// A variable: a name that isn't a reserved word.
    fn variable(&mut self, what: &str) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(s) if is_keyword(&s) => {
                let t = self.tok();
                Err(ParseError::new(t.start, t.end, format!("expected {what}, found keyword `{}`", s.to_ascii_uppercase()))
                    .with_help(format!("`{s}` is a reserved word; quote it with backticks to use it as a name: `` `{s}` ``")))
            }
            Tok::Ident(s) | Tok::Quoted(s) => {
                self.bump();
                Ok(s)
            }
            _ => Err(self.error(what)),
        }
    }
    /// A symbolic name (label, type, property key, map key, function or procedure name part):
    /// keywords are allowed.
    fn symbol(&mut self, what: &str) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(s) | Tok::Quoted(s) => {
                self.bump();
                Ok(s)
            }
            _ => Err(self.error(what)),
        }
    }

    fn query(&mut self) -> R<Query> {
        let mut parts = vec![self.single()?];
        let mut all = Vec::new();
        while self.eat_kw("UNION") {
            all.push(self.eat_kw("ALL"));
            parts.push(self.single()?);
        }
        self.eat(";");
        if !matches!(self.peek(), Tok::Eof) {
            return Err(self.clause_error());
        }
        Ok(Query { parts, all })
    }

    fn clause_error(&self) -> ParseError {
        let mut e = self.error("a clause (MATCH, OPTIONAL MATCH, UNWIND, CALL, WITH, RETURN)");
        if let Tok::Ident(s) = self.peek()
            && !is_keyword(s)
            && let Some(k) = nearest(s, CLAUSE_KEYWORDS)
        {
            e = e.with_help(format!("did you mean `{k}`?"));
        } else if self.at_kw("WHERE") {
            e = e.with_help("WHERE follows MATCH, OPTIONAL MATCH, WITH, or CALL … YIELD");
        }
        e
    }

    fn single(&mut self) -> R<Vec<Clause>> {
        let mut clauses = Vec::new();
        loop {
            let c = if self.at_kw("MATCH") || self.at_kw("OPTIONAL") {
                self.match_clause()?
            } else if self.eat_kw("UNWIND") {
                let expr = self.expr()?;
                self.expect_kw("AS")?;
                Clause::Unwind {
                    expr,
                    alias: self.variable("a variable after AS")?,
                }
            } else if self.at_kw("CALL") {
                self.call()?
            } else if self.eat_kw("WITH") {
                let projection = self.projection("WITH")?;
                let filter = if self.eat_kw("WHERE") {
                    Some(self.expr()?)
                } else {
                    None
                };
                Clause::With { projection, filter }
            } else if self.eat_kw("RETURN") {
                Clause::Return(self.projection("RETURN")?)
            } else if clauses.is_empty()
                || !matches!(self.peek(), Tok::Eof | Tok::Punct(";")) && !self.at_kw("UNION")
            {
                return Err(self.clause_error());
            } else {
                return Ok(clauses);
            };
            clauses.push(c);
        }
    }

    fn match_clause(&mut self) -> R<Clause> {
        let optional = self.eat_kw("OPTIONAL");
        self.expect_kw("MATCH")?;
        let mut patterns = vec![self.pattern()?];
        while self.eat(",") {
            patterns.push(self.pattern()?);
        }
        let filter = if self.eat_kw("WHERE") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Clause::Match {
            optional,
            patterns,
            filter,
        })
    }

    fn call(&mut self) -> R<Clause> {
        self.expect_kw("CALL")?;
        let mut procedure = vec![self.symbol("a procedure name")?];
        while self.eat(".") {
            procedure.push(self.symbol("a procedure name part after `.`")?);
        }
        let open = self.tok().clone();
        self.expect("(")?;
        let args = self.list_until(")", &open)?;
        let mut yields = Vec::new();
        let mut filter = None;
        if self.eat_kw("YIELD") {
            loop {
                let name = self.variable("a procedure output name")?;
                let alias = if self.eat_kw("AS") {
                    Some(self.variable("a variable after AS")?)
                } else {
                    None
                };
                yields.push((name, alias));
                if !self.eat(",") {
                    break;
                }
            }
            if self.eat_kw("WHERE") {
                filter = Some(self.expr()?);
            }
        }
        Ok(Clause::Call {
            procedure,
            args,
            yields,
            filter,
        })
    }

    fn projection(&mut self, clause: &str) -> R<Projection> {
        let distinct = self.eat_kw("DISTINCT");
        let items = if self.eat("*") {
            None
        } else {
            if matches!(self.peek(), Tok::Eof | Tok::Punct(";")) {
                return Err(self.error(&format!("an expression or `*` after {clause}")));
            }
            let mut items = Vec::new();
            loop {
                let e = self.expr()?;
                let alias = if self.eat_kw("AS") {
                    Some(self.variable("a variable after AS")?)
                } else {
                    None
                };
                items.push((e, alias));
                if !self.eat(",") {
                    break;
                }
            }
            Some(items)
        };
        let mut order = Vec::new();
        if self.eat_kw("ORDER") {
            self.expect_kw("BY")?;
            loop {
                let e = self.expr()?;
                let desc = if self.eat_kw("DESC") || self.eat_kw("DESCENDING") {
                    true
                } else {
                    let _ = self.eat_kw("ASC") || self.eat_kw("ASCENDING");
                    false
                };
                order.push((e, desc));
                if !self.eat(",") {
                    break;
                }
            }
        }
        let skip = if self.eat_kw("SKIP") {
            Some(self.expr()?)
        } else {
            None
        };
        let limit = if self.eat_kw("LIMIT") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Projection {
            distinct,
            items,
            order,
            skip,
            limit,
        })
    }

    // --- patterns ------------------------------------------------------------------------------

    fn pattern(&mut self) -> R<Pattern> {
        let var = if matches!(self.peek(), Tok::Ident(_) | Tok::Quoted(_))
            && matches!(self.peek_at(1), Tok::Punct("="))
        {
            let v = self.variable("a path variable")?;
            self.bump();
            Some(v)
        } else {
            None
        };
        let kind = match self.peek() {
            Tok::Ident(s) if s.eq_ignore_ascii_case("shortestPath") => PathKind::Shortest,
            Tok::Ident(s) if s.eq_ignore_ascii_case("allShortestPaths") => PathKind::AllShortest,
            _ => PathKind::Plain,
        };
        if kind != PathKind::Plain {
            self.bump();
            let open = self.tok().clone();
            self.expect("(")?;
            let (start, hops) = self.element()?;
            self.close(")", &open)?;
            return Ok(Pattern {
                var,
                kind,
                start,
                hops,
            });
        }
        let (start, hops) = self.element()?;
        Ok(Pattern {
            var,
            kind,
            start,
            hops,
        })
    }

    fn element(&mut self) -> R<(Node, Vec<(Rel, Node)>)> {
        let start = self.node()?;
        let mut hops = Vec::new();
        while self.at("-") || self.at("<-") {
            let rel = self.rel()?;
            hops.push((rel, self.node()?));
        }
        Ok((start, hops))
    }

    fn node(&mut self) -> R<Node> {
        let open = self.tok().clone();
        if !self.eat("(") {
            return Err(self.error("`(` to start a node pattern"));
        }
        let var = if matches!(self.peek(), Tok::Ident(_) | Tok::Quoted(_)) {
            Some(self.variable("a node variable")?)
        } else {
            None
        };
        let mut labels = Vec::new();
        while self.eat(":") {
            labels.push(self.symbol("a label after `:`")?);
        }
        let props = self.props()?;
        self.close(")", &open)?;
        Ok(Node { var, labels, props })
    }

    fn props(&mut self) -> R<Option<Expr>> {
        if self.at("{") {
            Ok(Some(self.map()?))
        } else if let Tok::Param(p) = self.peek().clone() {
            self.bump();
            Ok(Some(Expr::Param(p)))
        } else {
            Ok(None)
        }
    }

    fn rel(&mut self) -> R<Rel> {
        let left = self.eat("<-");
        if !left {
            self.expect("-")?;
        }
        let mut rel = Rel {
            var: None,
            types: Vec::new(),
            dir: Dir::Both,
            range: None,
            props: None,
        };
        let open = self.tok().clone();
        if self.eat("[") {
            if matches!(self.peek(), Tok::Ident(_) | Tok::Quoted(_)) {
                rel.var = Some(self.variable("a relationship variable")?);
            }
            if self.eat(":") {
                rel.types
                    .push(self.symbol("a relationship type after `:`")?);
                while self.eat("|") {
                    self.eat(":");
                    rel.types
                        .push(self.symbol("a relationship type after `|`")?);
                }
            }
            if self.eat("*") {
                rel.range = Some(self.var_len()?);
            }
            rel.props = self.props()?;
            self.close("]", &open)?;
        }
        if left {
            if self.at("->") {
                return Err(self
                    .error("`-`")
                    .with_help("a relationship pattern has one direction: `<-[…]-` or `-[…]->`"));
            }
            self.expect("-")?;
            rel.dir = Dir::Left;
        } else if self.eat("->") {
            rel.dir = Dir::Right;
        } else if self.eat("-") {
            rel.dir = Dir::Both;
        } else {
            let mut e = self.error("`-` or `->` to end the relationship pattern");
            if self.at(">") {
                e = e
                    .with_help("write the arrow as `->`, with no space or `]` between `-` and `>`");
            }
            return Err(e);
        }
        Ok(rel)
    }

    fn var_len(&mut self) -> R<VarLen> {
        let walk = if self.eat_kw("SHORTEST") {
            Walk::Shortest
        } else if self.at_kw("ALL") && self.at_kw_n(1, "SHORTEST") {
            self.bump();
            self.bump();
            Walk::AllShortest
        } else if self.eat_kw("WSHORTEST") {
            Walk::WShortest(self.weight()?)
        } else if self.at_kw("ALL") && self.at_kw_n(1, "WSHORTEST") {
            self.bump();
            self.bump();
            Walk::AllWShortest(self.weight()?)
        } else if self.eat_kw("TRAIL") {
            Walk::Trail
        } else if self.eat_kw("ACYCLIC") {
            Walk::Acyclic
        } else if self.at_kw("ALL") {
            self.bump();
            return Err(self.error("`SHORTEST` or `WSHORTEST` after `* ALL`"));
        } else {
            Walk::Any
        };
        let int = |p: &mut Self| -> Option<u64> {
            if let Tok::Int(i) = *p.peek() {
                p.bump();
                Some(i)
            } else {
                None
            }
        };
        let (mut min, mut max) = (int(self), None);
        if self.eat("..") {
            max = int(self);
        } else if min.is_some() {
            max = min;
        }
        if let (Some(a), Some(b)) = (min, max)
            && a > b
        {
            let t = &self.toks[self.pos - 1];
            return Err(ParseError::new(
                t.start,
                t.end,
                format!("invalid range: the lower bound {a} is above the upper bound {b}"),
            ));
        }
        if matches!(self.peek(), Tok::Float(_)) {
            return Err(self
                .error("a range such as `1..3`")
                .with_help("ranges use two dots and whole numbers: `*1..3`"));
        }
        let mut filter = None;
        let open = self.tok().clone();
        if self.eat("(") {
            let r = self.variable("the relationship variable of the filter")?;
            self.expect(",")?;
            let n = self.variable("the node variable of the filter (or `_`)")?;
            self.expect("|")?;
            self.expect_kw("WHERE")?;
            let e = self.expr()?;
            self.close(")", &open)?;
            filter = Some((r, n, Box::new(e)));
        }
        if min.is_none() && max.is_none() {
            min = None;
        }
        Ok(VarLen {
            walk,
            min,
            max,
            filter,
        })
    }

    fn weight(&mut self) -> R<String> {
        let open = self.tok().clone();
        self.expect("(")?;
        let w = self.symbol("a weight property")?;
        self.close(")", &open)?;
        Ok(w)
    }

    // --- expressions ---------------------------------------------------------------------------

    fn expr(&mut self) -> R<Expr> {
        self.or()
    }

    fn or(&mut self) -> R<Expr> {
        let mut l = self.xor()?;
        while self.eat_kw("OR") {
            l = Expr::bin(Op::Or, l, self.xor()?);
        }
        Ok(l)
    }
    fn xor(&mut self) -> R<Expr> {
        let mut l = self.and()?;
        while self.eat_kw("XOR") {
            l = Expr::bin(Op::Xor, l, self.and()?);
        }
        Ok(l)
    }
    fn and(&mut self) -> R<Expr> {
        let mut l = self.not()?;
        while self.eat_kw("AND") {
            l = Expr::bin(Op::And, l, self.not()?);
        }
        Ok(l)
    }
    fn not(&mut self) -> R<Expr> {
        if self.eat_kw("NOT") {
            return Ok(Expr::un(Op::Not, self.not()?));
        }
        self.comparison()
    }
    fn comp_op(&self) -> Option<Op> {
        match self.peek() {
            Tok::Punct("=") => Some(Op::Eq),
            Tok::Punct("<>") => Some(Op::Ne),
            // In an expression, `<-` is `<` then a minus: `a<-1` is `a < -1`.
            Tok::Punct("<") | Tok::Punct("<-") => Some(Op::Lt),
            Tok::Punct("<=") => Some(Op::Le),
            Tok::Punct(">") => Some(Op::Gt),
            Tok::Punct(">=") => Some(Op::Ge),
            _ => None,
        }
    }
    fn comparison(&mut self) -> R<Expr> {
        let l = self.predicate()?;
        let Some(op) = self.comp_op() else {
            return Ok(l);
        };
        let t = &mut self.toks[self.pos];
        if t.tok == Tok::Punct("<-") {
            t.tok = Tok::Punct("-");
            t.start += 1;
        } else {
            self.bump();
        }
        let r = self.predicate()?;
        if self.comp_op().is_some() {
            let t = self.tok();
            return Err(
                ParseError::new(t.start, t.end, "comparisons can't be chained")
                    .with_help("write `a < b AND b < c` instead of `a < b < c`"),
            );
        }
        Ok(Expr::bin(op, l, r))
    }
    /// `IN`, `STARTS WITH`, `ENDS WITH`, `CONTAINS`, `IS [NOT] NULL`, left to right.
    fn predicate(&mut self) -> R<Expr> {
        let mut l = self.additive()?;
        loop {
            if self.eat_kw("IN") {
                l = Expr::bin(Op::In, l, self.additive()?);
            } else if self.at_kw("STARTS") {
                self.bump();
                self.expect_kw("WITH")?;
                l = Expr::bin(Op::StartsWith, l, self.additive()?);
            } else if self.at_kw("ENDS") {
                self.bump();
                self.expect_kw("WITH")?;
                l = Expr::bin(Op::EndsWith, l, self.additive()?);
            } else if self.eat_kw("CONTAINS") {
                l = Expr::bin(Op::Contains, l, self.additive()?);
            } else if self.eat_kw("IS") {
                let not = self.eat_kw("NOT");
                self.expect_kw("NULL")?;
                l = Expr::IsNull(Box::new(l), not);
            } else {
                return Ok(l);
            }
        }
    }
    fn additive(&mut self) -> R<Expr> {
        let mut l = self.multiplicative()?;
        loop {
            let op = match self.peek() {
                Tok::Punct("+") => Op::Add,
                Tok::Punct("-") => Op::Sub,
                _ => return Ok(l),
            };
            self.bump();
            l = Expr::bin(op, l, self.multiplicative()?);
        }
    }
    fn multiplicative(&mut self) -> R<Expr> {
        let mut l = self.power()?;
        loop {
            let op = match self.peek() {
                Tok::Punct("*") => Op::Mul,
                Tok::Punct("/") => Op::Div,
                Tok::Punct("%") => Op::Mod,
                _ => return Ok(l),
            };
            self.bump();
            l = Expr::bin(op, l, self.power()?);
        }
    }
    fn power(&mut self) -> R<Expr> {
        let mut l = self.unary()?;
        while self.eat("^") {
            l = Expr::bin(Op::Pow, l, self.unary()?);
        }
        Ok(l)
    }
    fn unary(&mut self) -> R<Expr> {
        if self.eat("-") {
            return Ok(Expr::un(Op::Neg, self.unary()?));
        }
        if self.eat("+") {
            return Ok(Expr::un(Op::Pos, self.unary()?));
        }
        self.postfix()
    }
    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.atom()?;
        loop {
            if self.eat(".") {
                e = Expr::Prop(Box::new(e), self.symbol("a property name after `.`")?);
            } else if self.at("[") {
                let open = self.bump();
                if self.eat("..") {
                    let hi = if self.at("]") {
                        None
                    } else {
                        Some(Box::new(self.expr()?))
                    };
                    self.close("]", &open)?;
                    e = Expr::Slice(Box::new(e), None, hi);
                    continue;
                }
                let i = self.expr()?;
                if self.eat("..") {
                    let hi = if self.at("]") {
                        None
                    } else {
                        Some(Box::new(self.expr()?))
                    };
                    self.close("]", &open)?;
                    e = Expr::Slice(Box::new(e), Some(Box::new(i)), hi);
                } else {
                    self.close("]", &open)?;
                    e = Expr::Index(Box::new(e), Box::new(i));
                }
            } else {
                return Ok(e);
            }
        }
    }

    /// Comma-separated expressions up to `close`.
    fn list_until(&mut self, close: &str, open: &Token) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        if self.eat(close) {
            return Ok(out);
        }
        loop {
            out.push(self.expr()?);
            if self.eat(",") {
                if self.at(close) {
                    return Err(self
                        .error("an expression after `,`")
                        .with_help("remove the trailing comma"));
                }
                continue;
            }
            self.close(close, open)?;
            return Ok(out);
        }
    }

    fn map(&mut self) -> R<Expr> {
        let open = self.bump();
        let mut kvs = Vec::new();
        if self.eat("}") {
            return Ok(Expr::Map(kvs));
        }
        loop {
            let k = self.symbol("a map key")?;
            self.expect(":")?;
            kvs.push((k, self.expr()?));
            if !self.eat(",") {
                break;
            }
        }
        self.close("}", &open)?;
        Ok(Expr::Map(kvs))
    }

    fn atom(&mut self) -> R<Expr> {
        let t = self.tok().clone();
        match &t.tok {
            &Tok::Int(i) => {
                self.bump();
                i64::try_from(i).map(Expr::Int).map_err(|_| {
                    ParseError::new(
                        t.start,
                        t.end,
                        "integer is too large: it doesn't fit in a signed 64-bit integer",
                    )
                })
            }
            &Tok::Float(x) => {
                self.bump();
                Ok(Expr::Float(x))
            }
            Tok::Str(s) => {
                let s = s.clone();
                self.bump();
                Ok(Expr::Str(s))
            }
            Tok::Param(p) => {
                let p = p.clone();
                self.bump();
                Ok(Expr::Param(p))
            }
            Tok::Punct("(") => {
                self.bump();
                let e = self.expr()?;
                self.close(")", &t)?;
                Ok(e)
            }
            Tok::Punct("[") => {
                self.bump();
                Ok(Expr::List(self.list_until("]", &t)?))
            }
            Tok::Punct("{") => self.map(),
            Tok::Ident(s) if s.eq_ignore_ascii_case("TRUE") => {
                self.bump();
                Ok(Expr::Bool(true))
            }
            Tok::Ident(s) if s.eq_ignore_ascii_case("FALSE") => {
                self.bump();
                Ok(Expr::Bool(false))
            }
            Tok::Ident(s) if s.eq_ignore_ascii_case("NULL") => {
                self.bump();
                Ok(Expr::Null)
            }
            Tok::Ident(s) if s.eq_ignore_ascii_case("CASE") => self.case(),
            Tok::Ident(_) | Tok::Quoted(_) => {
                // A function call is a dotted name followed by `(`; anything else is a variable.
                let mut n = 1;
                while matches!(self.peek_at(n), Tok::Punct("."))
                    && matches!(self.peek_at(n + 1), Tok::Ident(_) | Tok::Quoted(_))
                {
                    n += 2;
                }
                if matches!(self.peek_at(n), Tok::Punct("(")) {
                    return self.call_expr();
                }
                Ok(Expr::Var(self.variable("an expression")?))
            }
            _ => Err(self.error("an expression")),
        }
    }

    fn call_expr(&mut self) -> R<Expr> {
        let mut name = vec![self.symbol("a function name")?];
        while self.eat(".") {
            name.push(self.symbol("a function name part")?);
        }
        let open = self.bump();
        if name.len() == 1 && name[0].eq_ignore_ascii_case("count") && self.at("*") {
            self.bump();
            self.close(")", &open)?;
            return Ok(Expr::CountStar);
        }
        let distinct = self.eat_kw("DISTINCT");
        let args = self.list_until(")", &open)?;
        Ok(Expr::Call {
            name,
            distinct,
            args,
        })
    }

    fn case(&mut self) -> R<Expr> {
        let open = self.bump();
        let subject = if self.at_kw("WHEN") {
            None
        } else {
            Some(Box::new(self.expr()?))
        };
        let mut whens = Vec::new();
        while self.eat_kw("WHEN") {
            let w = self.expr()?;
            self.expect_kw("THEN")?;
            whens.push((w, self.expr()?));
        }
        if whens.is_empty() {
            return Err(self.error("`WHEN`"));
        }
        let otherwise = if self.eat_kw("ELSE") {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        if !self.eat_kw("END") {
            let (line, col) = ParseError::new(open.start, open.end, "").line_col(self.src);
            return Err(self
                .error("`END`")
                .with_help(format!("to close the CASE at {line}:{col}")));
        }
        Ok(Expr::Case {
            subject,
            whens,
            otherwise,
        })
    }
}
