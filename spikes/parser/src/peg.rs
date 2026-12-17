//! Candidate 3's glue: the pest-generated parser (src/cypher.pest) and the walk from its parse
//! tree to the shared AST.

use crate::ast::*;
use crate::error::ParseError;
use pest::Parser as _;
use pest::error::{ErrorVariant, InputLocation};
use pest::iterators::Pair;

#[derive(pest_derive::Parser)]
#[grammar = "cypher.pest"]
struct Cypher;

type R<T> = Result<T, ParseError>;

pub fn parse(src: &str) -> R<Query> {
    let mut pairs = Cypher::parse(Rule::query, src).map_err(convert)?;
    query(pairs.next().unwrap())
}

/// pest's error: the furthest position reached and the rules that could have matched there.
fn convert(e: pest::error::Error<Rule>) -> ParseError {
    let (start, end) = match e.location {
        InputLocation::Pos(p) => (p, p),
        InputLocation::Span((a, b)) => (a, b),
    };
    let message = match &e.variant {
        ErrorVariant::ParsingError {
            positives,
            negatives,
        } => {
            let names = |rs: &[Rule]| {
                rs.iter()
                    .map(|r| format!("{r:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match (positives.is_empty(), negatives.is_empty()) {
                (false, true) => format!("expected {}", names(positives)),
                (true, false) => format!("unexpected {}", names(negatives)),
                (false, false) => format!(
                    "unexpected {}; expected {}",
                    names(negatives),
                    names(positives)
                ),
                (true, true) => "unknown parsing error".to_string(),
            }
        }
        ErrorVariant::CustomError { message } => message.clone(),
    };
    ParseError::new(start, end, message)
}

fn custom(p: &Pair<'_, Rule>, message: &str) -> ParseError {
    ParseError::new(p.as_span().start(), p.as_span().end(), message)
}

fn query(p: Pair<'_, Rule>) -> R<Query> {
    let (mut parts, mut all) = (Vec::new(), Vec::new());
    for x in p.into_inner() {
        match x.as_rule() {
            Rule::single => parts.push(x.into_inner().map(clause).collect::<R<_>>()?),
            Rule::union => all.push(x.into_inner().any(|k| k.as_rule() == Rule::ALL)),
            _ => {}
        }
    }
    Ok(Query { parts, all })
}

fn clause(p: Pair<'_, Rule>) -> R<Clause> {
    let rule = p.as_rule();
    let mut it = p.into_inner().peekable();
    Ok(match rule {
        Rule::match_clause => {
            let mut optional = false;
            let (mut patterns, mut filter) = (Vec::new(), None);
            for x in it {
                match x.as_rule() {
                    Rule::OPTIONAL => optional = true,
                    Rule::pattern => patterns.push(pattern(x)?),
                    Rule::where_clause => filter = Some(where_(x)?),
                    _ => {}
                }
            }
            Clause::Match {
                optional,
                patterns,
                filter,
            }
        }
        Rule::unwind => {
            let expr = expr(it.nth(1).unwrap())?;
            Clause::Unwind {
                expr,
                alias: name(&it.nth(1).unwrap()),
            }
        }
        Rule::call => {
            it.next();
            let procedure = it.next().unwrap().into_inner().map(|s| name(&s)).collect();
            let (mut args, mut yields, mut filter) = (Vec::new(), Vec::new(), None);
            for x in it {
                match x.as_rule() {
                    Rule::expr => args.push(expr(x)?),
                    Rule::yield_clause => {
                        for y in x.into_inner() {
                            match y.as_rule() {
                                Rule::yield_item => {
                                    let mut v =
                                        y.into_inner().filter(|v| v.as_rule() == Rule::variable);
                                    let n = name(&v.next().unwrap());
                                    yields.push((n, v.next().map(|a| name(&a))));
                                }
                                Rule::where_clause => filter = Some(where_(y)?),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            Clause::Call {
                procedure,
                args,
                yields,
                filter,
            }
        }
        Rule::with => {
            it.next();
            let projection = projection(it.next().unwrap())?;
            let filter = it.next().map(where_).transpose()?;
            Clause::With { projection, filter }
        }
        Rule::return_clause => Clause::Return(projection(it.nth(1).unwrap())?),
        r => unreachable!("{r:?}"),
    })
}

fn where_(p: Pair<'_, Rule>) -> R<Expr> {
    expr(p.into_inner().nth(1).unwrap())
}

fn projection(p: Pair<'_, Rule>) -> R<Projection> {
    let mut out = Projection {
        distinct: false,
        items: Some(Vec::new()),
        order: Vec::new(),
        skip: None,
        limit: None,
    };
    for x in p.into_inner() {
        match x.as_rule() {
            Rule::DISTINCT => out.distinct = true,
            Rule::star => out.items = None,
            Rule::item => {
                let mut it = x.into_inner();
                let e = expr(it.next().unwrap())?;
                let alias = it.find(|a| a.as_rule() == Rule::variable).map(|a| name(&a));
                out.items.as_mut().unwrap().push((e, alias));
            }
            Rule::order => {
                for s in x.into_inner().filter(|s| s.as_rule() == Rule::sort_item) {
                    let mut it = s.into_inner();
                    let e = expr(it.next().unwrap())?;
                    let desc = it
                        .next()
                        .is_some_and(|d| matches!(d.as_rule(), Rule::DESC | Rule::DESCENDING));
                    out.order.push((e, desc));
                }
            }
            Rule::skip => out.skip = Some(expr(x.into_inner().nth(1).unwrap())?),
            Rule::limit => out.limit = Some(expr(x.into_inner().nth(1).unwrap())?),
            _ => {}
        }
    }
    Ok(out)
}

/// The name of a `variable` or `symbol` token, with backtick quoting removed.
fn name(p: &Pair<'_, Rule>) -> String {
    let s = p.as_str();
    if s.starts_with('`') {
        s[1..s.len() - 1].replace("``", "`")
    } else {
        s.to_string()
    }
}

fn pattern(p: Pair<'_, Rule>) -> R<Pattern> {
    let mut var = None;
    for x in p.into_inner() {
        let kind = match x.as_rule() {
            Rule::variable => {
                var = Some(name(&x));
                continue;
            }
            Rule::shortest_path => PathKind::Shortest,
            Rule::all_shortest_paths => PathKind::AllShortest,
            _ => PathKind::Plain,
        };
        let el = if kind == PathKind::Plain {
            x
        } else {
            x.into_inner().next().unwrap()
        };
        let (start, hops) = element(el)?;
        return Ok(Pattern {
            var,
            kind,
            start,
            hops,
        });
    }
    unreachable!("a pattern has an element")
}

fn element(p: Pair<'_, Rule>) -> R<(Node, Vec<(Rel, Node)>)> {
    let mut it = p.into_inner();
    let start = node(it.next().unwrap())?;
    let mut hops = Vec::new();
    while let Some(r) = it.next() {
        hops.push((rel(r)?, node(it.next().unwrap())?));
    }
    Ok((start, hops))
}

fn node(p: Pair<'_, Rule>) -> R<Node> {
    let mut n = Node {
        var: None,
        labels: Vec::new(),
        props: None,
    };
    for x in p.into_inner() {
        match x.as_rule() {
            Rule::variable => n.var = Some(name(&x)),
            Rule::label => n.labels.push(name(&x.into_inner().next().unwrap())),
            Rule::props => n.props = Some(props(x)?),
            _ => {}
        }
    }
    Ok(n)
}

fn props(p: Pair<'_, Rule>) -> R<Expr> {
    atom(p.into_inner().next().unwrap())
}

fn rel(p: Pair<'_, Rule>) -> R<Rel> {
    let x = p.into_inner().next().unwrap();
    let dir = match x.as_rule() {
        Rule::left_rel => Dir::Left,
        Rule::right_rel => Dir::Right,
        _ => Dir::Both,
    };
    let mut r = Rel {
        var: None,
        types: Vec::new(),
        dir,
        range: None,
        props: None,
    };
    let Some(detail) = x.into_inner().next() else {
        return Ok(r);
    };
    for d in detail.into_inner() {
        match d.as_rule() {
            Rule::variable => r.var = Some(name(&d)),
            Rule::rel_types => r.types = d.into_inner().map(|s| name(&s)).collect(),
            Rule::var_len => r.range = Some(var_len(d)?),
            Rule::props => r.props = Some(props(d)?),
            _ => {}
        }
    }
    Ok(r)
}

fn uint(p: &Pair<'_, Rule>) -> R<u64> {
    p.as_str()
        .parse()
        .map_err(|_| custom(p, "integer is too large"))
}

fn var_len(p: Pair<'_, Rule>) -> R<VarLen> {
    let mut v = VarLen {
        walk: Walk::Any,
        min: None,
        max: None,
        filter: None,
    };
    for x in p.into_inner() {
        match x.as_rule() {
            Rule::walk => {
                let w = x.into_inner().next().unwrap();
                let weight = || {
                    w.clone()
                        .into_inner()
                        .find(|s| s.as_rule() == Rule::symbol)
                        .map(|s| name(&s))
                };
                v.walk = match w.as_rule() {
                    Rule::shortest => Walk::Shortest,
                    Rule::all_shortest => Walk::AllShortest,
                    Rule::wshortest => Walk::WShortest(weight().unwrap()),
                    Rule::trail => Walk::Trail,
                    Rule::acyclic => Walk::Acyclic,
                    _ => Walk::AllWShortest(weight().unwrap()),
                };
            }
            Rule::bounds => {
                let b = x.into_inner().next().unwrap();
                let rule = b.as_rule();
                let last = b.clone().into_inner().next_back().unwrap();
                let ns: Vec<u64> = b.into_inner().map(|u| uint(&u)).collect::<R<_>>()?;
                (v.min, v.max) = match rule {
                    Rule::range_both if ns[0] > ns[1] => {
                        let m = format!(
                            "invalid range: the lower bound {} is above the upper bound {}",
                            ns[0], ns[1]
                        );
                        return Err(custom(&last, &m));
                    }
                    Rule::range_both => (Some(ns[0]), Some(ns[1])),
                    Rule::range_from => (Some(ns[0]), None),
                    Rule::range_to => (None, Some(ns[0])),
                    _ => (Some(ns[0]), Some(ns[0])),
                };
            }
            Rule::var_filter => {
                let mut it = x
                    .into_inner()
                    .filter(|y| matches!(y.as_rule(), Rule::variable | Rule::expr));
                let r = name(&it.next().unwrap());
                let n = name(&it.next().unwrap());
                v.filter = Some((r, n, Box::new(expr(it.next().unwrap())?)));
            }
            _ => {}
        }
    }
    Ok(v)
}

// --- expressions -----------------------------------------------------------------------------

fn expr(p: Pair<'_, Rule>) -> R<Expr> {
    match p.as_rule() {
        Rule::expr => expr(p.into_inner().next().unwrap()),
        Rule::or_expr
        | Rule::xor_expr
        | Rule::and_expr
        | Rule::additive
        | Rule::multiplicative
        | Rule::power => {
            let mut it = p.into_inner();
            let mut l = expr(it.next().unwrap())?;
            while let Some(op) = it.next() {
                let op = match (op.as_rule(), op.as_str()) {
                    (Rule::OR, _) => Op::Or,
                    (Rule::XOR, _) => Op::Xor,
                    (Rule::AND, _) => Op::And,
                    (_, "+") => Op::Add,
                    (_, "-") => Op::Sub,
                    (_, "*") => Op::Mul,
                    (_, "/") => Op::Div,
                    (_, "%") => Op::Mod,
                    _ => Op::Pow,
                };
                l = Expr::bin(op, l, expr(it.next().unwrap())?);
            }
            Ok(l)
        }
        Rule::not_expr => {
            let mut nots = 0;
            let mut inner = None;
            for x in p.into_inner() {
                if x.as_rule() == Rule::not {
                    nots += 1;
                } else {
                    inner = Some(expr(x)?);
                }
            }
            let mut e = inner.unwrap();
            for _ in 0..nots {
                e = Expr::un(Op::Not, e);
            }
            Ok(e)
        }
        Rule::comparison => {
            let mut it = p.into_inner();
            let l = expr(it.next().unwrap())?;
            let Some(op) = it.next() else { return Ok(l) };
            let op = match op.as_str() {
                "=" => Op::Eq,
                "<>" => Op::Ne,
                "<" => Op::Lt,
                "<=" => Op::Le,
                ">" => Op::Gt,
                _ => Op::Ge,
            };
            Ok(Expr::bin(op, l, expr(it.next().unwrap())?))
        }
        Rule::predicate => {
            let mut it = p.into_inner();
            let mut l = expr(it.next().unwrap())?;
            for s in it {
                let rule = s.as_rule();
                let operand = s.into_inner().find(|x| x.as_rule() == Rule::additive);
                l = match rule {
                    Rule::is_null => Expr::IsNull(Box::new(l), false),
                    Rule::is_not_null => Expr::IsNull(Box::new(l), true),
                    r => {
                        let op = match r {
                            Rule::in_suffix => Op::In,
                            Rule::starts_suffix => Op::StartsWith,
                            Rule::ends_suffix => Op::EndsWith,
                            _ => Op::Contains,
                        };
                        Expr::bin(op, l, expr(operand.unwrap())?)
                    }
                };
            }
            Ok(l)
        }
        Rule::unary => {
            let mut signs = Vec::new();
            let mut inner = None;
            for x in p.into_inner() {
                if x.as_rule() == Rule::sign {
                    signs.push(if x.as_str() == "-" { Op::Neg } else { Op::Pos });
                } else {
                    inner = Some(expr(x)?);
                }
            }
            Ok(signs
                .into_iter()
                .rev()
                .fold(inner.unwrap(), |e, s| Expr::un(s, e)))
        }
        Rule::postfix => {
            let mut it = p.into_inner();
            let mut e = atom(it.next().unwrap())?;
            for x in it {
                e = match x.as_rule() {
                    Rule::prop => Expr::Prop(Box::new(e), name(&x.into_inner().next().unwrap())),
                    Rule::index => {
                        Expr::Index(Box::new(e), Box::new(expr(x.into_inner().next().unwrap())?))
                    }
                    _ => {
                        let (mut lo, mut hi) = (None, None);
                        for b in x.into_inner() {
                            let v = Some(Box::new(expr(b.clone().into_inner().next().unwrap())?));
                            if b.as_rule() == Rule::slice_lo {
                                lo = v
                            } else {
                                hi = v
                            }
                        }
                        Expr::Slice(Box::new(e), lo, hi)
                    }
                };
            }
            Ok(e)
        }
        _ => atom(p),
    }
}

fn atom(p: Pair<'_, Rule>) -> R<Expr> {
    Ok(match p.as_rule() {
        Rule::float => Expr::Float(p.as_str().parse().unwrap()),
        Rule::integer => Expr::Int(p.as_str().parse().map_err(|_| {
            custom(
                &p,
                "integer is too large: it doesn't fit in a signed 64-bit integer",
            )
        })?),
        Rule::string => Expr::Str(unescape(p.into_inner().next().unwrap().as_str())),
        Rule::parameter => Expr::Param(p.as_str()[1..].to_string()),
        Rule::true_lit => Expr::Bool(true),
        Rule::false_lit => Expr::Bool(false),
        Rule::null_lit => Expr::Null,
        Rule::count_star => Expr::CountStar,
        Rule::variable => Expr::Var(name(&p)),
        Rule::parenthesized => return expr(p.into_inner().next().unwrap()),
        Rule::list => Expr::List(p.into_inner().map(expr).collect::<R<_>>()?),
        Rule::map => {
            let mut kvs = Vec::new();
            for e in p.into_inner() {
                let mut it = e.into_inner();
                let k = name(&it.next().unwrap());
                kvs.push((k, expr(it.next().unwrap())?));
            }
            Expr::Map(kvs)
        }
        Rule::function_call => {
            let mut it = p.into_inner();
            let name_ = it.next().unwrap().into_inner().map(|s| name(&s)).collect();
            let (mut distinct, mut args) = (false, Vec::new());
            for x in it {
                if x.as_rule() == Rule::DISTINCT {
                    distinct = true;
                } else {
                    args.push(expr(x)?);
                }
            }
            Expr::Call {
                name: name_,
                distinct,
                args,
            }
        }
        Rule::case_expr => {
            let (mut subject, mut whens, mut otherwise) = (None, Vec::new(), None);
            for x in p.into_inner() {
                match x.as_rule() {
                    Rule::expr => subject = Some(Box::new(expr(x)?)),
                    Rule::when_then => {
                        let mut it = x.into_inner().filter(|y| y.as_rule() == Rule::expr);
                        let w = expr(it.next().unwrap())?;
                        whens.push((w, expr(it.next().unwrap())?));
                    }
                    Rule::else_clause => {
                        otherwise = Some(Box::new(expr(x.into_inner().nth(1).unwrap())?))
                    }
                    _ => {}
                }
            }
            Expr::Case {
                subject,
                whens,
                otherwise,
            }
        }
        _ => return expr(p),
    })
}

/// The value of a string body the grammar has already checked: escapes are valid.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let e = chars.next().unwrap();
        out.push(match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap_or('\u{fffd}')
            }
            e => e,
        });
    }
    out
}
