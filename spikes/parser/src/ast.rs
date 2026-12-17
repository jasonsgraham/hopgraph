//! The AST every candidate parser produces, and its S-expression form (used to compare the
//! candidates and as the expected output in tests).

use std::fmt::{self, Display, Formatter, Write};

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    /// Single queries joined by `UNION` (`all[i]` says whether the i-th join is `UNION ALL`).
    pub parts: Vec<Vec<Clause>>,
    pub all: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Clause {
    Match {
        optional: bool,
        patterns: Vec<Pattern>,
        filter: Option<Expr>,
    },
    Unwind {
        expr: Expr,
        alias: String,
    },
    Call {
        procedure: Vec<String>,
        args: Vec<Expr>,
        yields: Vec<(String, Option<String>)>,
        filter: Option<Expr>,
    },
    With {
        projection: Projection,
        filter: Option<Expr>,
    },
    Return(Projection),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Projection {
    pub distinct: bool,
    /// `None` is `*`.
    pub items: Option<Vec<(Expr, Option<String>)>>,
    /// (key, descending)
    pub order: Vec<(Expr, bool)>,
    pub skip: Option<Expr>,
    pub limit: Option<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    Plain,
    Shortest,
    AllShortest,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub var: Option<String>,
    pub kind: PathKind,
    pub start: Node,
    pub hops: Vec<(Rel, Node)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub var: Option<String>,
    pub labels: Vec<String>,
    pub props: Option<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Both,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rel {
    pub var: Option<String>,
    pub types: Vec<String>,
    pub dir: Dir,
    pub range: Option<VarLen>,
    pub props: Option<Expr>,
}

/// Kùzu's recursive-relationship modes: `*`, `* SHORTEST`, `* ALL SHORTEST`, `* WSHORTEST(w)`,
/// `* ALL WSHORTEST(w)`, `* TRAIL`, `* ACYCLIC`.
#[derive(Clone, Debug, PartialEq)]
pub enum Walk {
    Any,
    Shortest,
    AllShortest,
    WShortest(String),
    AllWShortest(String),
    Trail,
    Acyclic,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VarLen {
    pub walk: Walk,
    pub min: Option<u64>,
    pub max: Option<u64>,
    /// Kùzu's inline filter `(r, n | WHERE …)`: relationship variable, node variable, predicate.
    pub filter: Option<(String, String, Box<Expr>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Or,
    Xor,
    And,
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    StartsWith,
    EndsWith,
    Contains,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Neg,
    Pos,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Param(String),
    Var(String),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Prop(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    Call {
        name: Vec<String>,
        distinct: bool,
        args: Vec<Expr>,
    },
    CountStar,
    Unary(Op, Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    /// `IS NULL` (false) or `IS NOT NULL` (true).
    IsNull(Box<Expr>, bool),
    Case {
        subject: Option<Box<Expr>>,
        whens: Vec<(Expr, Expr)>,
        otherwise: Option<Box<Expr>>,
    },
}

/// Helpers the three builders share, so they construct identical trees.
impl Expr {
    pub fn bin(op: Op, l: Expr, r: Expr) -> Expr {
        Expr::Binary(op, Box::new(l), Box::new(r))
    }
    pub fn un(op: Op, e: Expr) -> Expr {
        Expr::Unary(op, Box::new(e))
    }
}

// --- S-expressions -----------------------------------------------------------------------------

fn opt<T: Display>(f: &mut Formatter<'_>, tag: &str, v: &Option<T>) -> fmt::Result {
    match v {
        Some(v) => write!(f, " ({tag} {v})"),
        None => Ok(()),
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Display for Query {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, part) in self.parts.iter().enumerate() {
            if i > 0 {
                writeln!(
                    f,
                    "{}",
                    if self.all[i - 1] {
                        "UNION ALL"
                    } else {
                        "UNION"
                    }
                )?;
            }
            for c in part {
                writeln!(f, "{c}")?;
            }
        }
        Ok(())
    }
}

impl Display for Clause {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Clause::Match {
                optional,
                patterns,
                filter,
            } => {
                write!(f, "({}", if *optional { "optional-match" } else { "match" })?;
                for p in patterns {
                    write!(f, " {p}")?;
                }
                opt(f, "where", filter)?;
                f.write_char(')')
            }
            Clause::Unwind { expr, alias } => write!(f, "(unwind {expr} {alias})"),
            Clause::Call {
                procedure,
                args,
                yields,
                filter,
            } => {
                write!(f, "(call {} (", procedure.join("."))?;
                for (i, a) in args.iter().enumerate() {
                    write!(f, "{}{a}", if i > 0 { " " } else { "" })?;
                }
                f.write_char(')')?;
                if !yields.is_empty() {
                    f.write_str(" (yield")?;
                    for (n, a) in yields {
                        match a {
                            Some(a) => write!(f, " (as {n} {a})")?,
                            None => write!(f, " {n}")?,
                        }
                    }
                    f.write_char(')')?;
                }
                opt(f, "where", filter)?;
                f.write_char(')')
            }
            Clause::With { projection, filter } => {
                write!(f, "(with {projection}")?;
                opt(f, "where", filter)?;
                f.write_char(')')
            }
            Clause::Return(p) => write!(f, "(return {p})"),
        }
    }
}

impl Display for Projection {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(if self.distinct { "distinct" } else { "all" })?;
        match &self.items {
            None => f.write_str(" *")?,
            Some(items) => {
                for (e, a) in items {
                    match a {
                        Some(a) => write!(f, " (as {e} {a})")?,
                        None => write!(f, " {e}")?,
                    }
                }
            }
        }
        if !self.order.is_empty() {
            f.write_str(" (order")?;
            for (e, desc) in &self.order {
                write!(f, " ({} {e})", if *desc { "desc" } else { "asc" })?;
            }
            f.write_char(')')?;
        }
        opt(f, "skip", &self.skip)?;
        opt(f, "limit", &self.limit)
    }
}

impl Display for Pattern {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            PathKind::Plain => "path",
            PathKind::Shortest => "shortest-path",
            PathKind::AllShortest => "all-shortest-paths",
        };
        write!(f, "({kind}")?;
        if let Some(v) = &self.var {
            write!(f, " {v} =")?;
        }
        write!(f, " {}", self.start)?;
        for (r, n) in &self.hops {
            write!(f, " {r} {n}")?;
        }
        f.write_char(')')
    }
}

impl Display for Node {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "(node {}", self.var.as_deref().unwrap_or("_"))?;
        for l in &self.labels {
            write!(f, " :{l}")?;
        }
        opt(f, "props", &self.props)?;
        f.write_char(')')
    }
}

impl Display for Rel {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let dir = match self.dir {
            Dir::Left => "<-",
            Dir::Right => "->",
            Dir::Both => "--",
        };
        write!(f, "(rel {dir} {}", self.var.as_deref().unwrap_or("_"))?;
        for t in &self.types {
            write!(f, " :{t}")?;
        }
        if let Some(v) = &self.range {
            let walk = match &v.walk {
                Walk::Any => "walk".to_string(),
                Walk::Shortest => "shortest".to_string(),
                Walk::AllShortest => "all-shortest".to_string(),
                Walk::WShortest(w) => format!("wshortest {w}"),
                Walk::AllWShortest(w) => format!("all-wshortest {w}"),
                Walk::Trail => "trail".to_string(),
                Walk::Acyclic => "acyclic".to_string(),
            };
            let b = |x: Option<u64>| x.map_or("_".to_string(), |x| x.to_string());
            write!(f, " ({walk} {} {}", b(v.min), b(v.max))?;
            if let Some((r, n, e)) = &v.filter {
                write!(f, " (filter {r} {n} {e})")?;
            }
            f.write_char(')')?;
        }
        opt(f, "props", &self.props)?;
        f.write_char(')')
    }
}

impl Display for Op {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Op::Or => "or",
            Op::Xor => "xor",
            Op::And => "and",
            Op::Not => "not",
            Op::Eq => "=",
            Op::Ne => "<>",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::In => "in",
            Op::StartsWith => "starts-with",
            Op::EndsWith => "ends-with",
            Op::Contains => "contains",
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
            Op::Div => "/",
            Op::Mod => "%",
            Op::Pow => "^",
            Op::Neg => "neg",
            Op::Pos => "pos",
        })
    }
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Int(i) => write!(f, "{i}"),
            Expr::Float(x) => write!(f, "{x:?}"),
            Expr::Str(s) => f.write_str(&quote(s)),
            Expr::Bool(b) => write!(f, "{b}"),
            Expr::Null => f.write_str("null"),
            Expr::Param(p) => write!(f, "${p}"),
            Expr::Var(v) => f.write_str(v),
            Expr::List(xs) => {
                f.write_str("(list")?;
                for x in xs {
                    write!(f, " {x}")?;
                }
                f.write_char(')')
            }
            Expr::Map(kvs) => {
                f.write_str("(map")?;
                for (k, v) in kvs {
                    write!(f, " ({k} {v})")?;
                }
                f.write_char(')')
            }
            Expr::Prop(e, k) => write!(f, "(. {e} {k})"),
            Expr::Index(e, i) => write!(f, "(index {e} {i})"),
            Expr::Slice(e, a, b) => {
                let s =
                    |x: &Option<Box<Expr>>| x.as_ref().map_or("_".to_string(), |x| x.to_string());
                write!(f, "(slice {e} {} {})", s(a), s(b))
            }
            Expr::Call {
                name,
                distinct,
                args,
            } => {
                write!(
                    f,
                    "({}{}",
                    name.join("."),
                    if *distinct { " distinct" } else { "" }
                )?;
                for a in args {
                    write!(f, " {a}")?;
                }
                f.write_char(')')
            }
            Expr::CountStar => f.write_str("(count *)"),
            Expr::Unary(op, e) => write!(f, "({op} {e})"),
            Expr::Binary(op, l, r) => write!(f, "({op} {l} {r})"),
            Expr::IsNull(e, not) => {
                write!(f, "({} {e})", if *not { "is-not-null" } else { "is-null" })
            }
            Expr::Case {
                subject,
                whens,
                otherwise,
            } => {
                f.write_str("(case")?;
                if let Some(s) = subject {
                    write!(f, " {s}")?;
                }
                for (w, t) in whens {
                    write!(f, " (when {w} {t})")?;
                }
                opt(f, "else", otherwise)?;
                f.write_char(')')
            }
        }
    }
}
