//! M0-37 spike: factorized batches vs. flat rows. See README.md.
//!
//!     factorized-spike query --graph DIR --hops out,out [--agg count|sum|distinct|topk|limit:N]
//!                            [--source out-hub|in-hub|total-hub|ID] [--unique] [--star]
//!                            [--b-followers-below T] --mode flat|factorized [--threads N]
//!     factorized-spike seeds --graph DIR --hops out,out --seeds 1000 [--seed 42]
//!                            --mode flat|factorized [--threads N]
//!
//! Hops are `out`, `in`, or `both` (out ∪ in). The graph is an M0-20 CSR build (fixed encoding).

mod csr;
mod fact;
mod flat;
mod query;
#[cfg(test)]
mod tests;

use csr::{Dir, Graph};
use query::{Agg, Mode, Output, Query};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

struct Args(HashMap<String, String>);

impl Args {
    fn parse(raw: &[String]) -> Result<Self> {
        let mut m = HashMap::new();
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            let k = a
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {a}"))?;
            let v = match k {
                "unique" | "star" => "true".to_string(),
                _ => it
                    .next()
                    .ok_or_else(|| format!("--{k} needs a value"))?
                    .clone(),
            };
            m.insert(k.to_string(), v);
        }
        Ok(Self(m))
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
    fn req(&self, k: &str) -> Result<&str> {
        self.get(k)
            .ok_or_else(|| format!("--{k} is required").into())
    }
    fn num<T: std::str::FromStr>(&self, k: &str, default: T) -> Result<T> {
        self.get(k).map_or(Ok(default), |v| {
            v.parse()
                .map_err(|_| format!("--{k}: bad number {v}").into())
        })
    }
}

pub fn parse_hops(s: &str) -> Result<Vec<Vec<Dir>>> {
    s.split(',')
        .map(|h| match h {
            "out" => Ok(vec![Dir::Out]),
            "in" => Ok(vec![Dir::In]),
            "both" => Ok(vec![Dir::Out, Dir::In]),
            x => Err(format!("hop {x}: expected out, in, or both").into()),
        })
        .collect()
}

fn mode(a: &Args) -> Result<Mode> {
    match a.req("mode")? {
        "flat" => Ok(Mode::Flat),
        "factorized" => Ok(Mode::Factorized),
        x => Err(format!("--mode {x}: expected flat or factorized").into()),
    }
}

fn query_of(a: &Args) -> Result<Query> {
    let agg = match a.get("agg").unwrap_or("count") {
        "count" => Agg::Count,
        "sum" => Agg::Sum,
        "distinct" => Agg::Distinct,
        "topk" => Agg::TopK,
        x => match x.strip_prefix("limit:").map(str::parse) {
            Some(Ok(n)) => Agg::Limit(n),
            _ => {
                return Err(
                    format!("--agg {x}: expected count, sum, distinct, topk, or limit:N").into(),
                );
            }
        },
    };
    let q = Query {
        hops: parse_hops(a.req("hops")?)?,
        agg,
        unique: a.get("unique").is_some(),
        b_followers_below: a.get("b-followers-below").map(str::parse).transpose()?,
        star: a.get("star").is_some(),
    };
    q.check()?;
    Ok(q)
}

/// The node with the largest degree over the given lists (ties: lowest ID).
fn hub(g: &Graph, dirs: &[Dir]) -> u32 {
    (0..g.nodes)
        .into_par_iter()
        .map(|u| (dirs.iter().map(|&d| g.part(d).degree(u)).sum::<u64>(), u))
        .max_by(|x, y| x.0.cmp(&y.0).then(y.1.cmp(&x.1)))
        .map_or(0, |(_, u)| u)
}

fn output_json(o: &Output) -> Value {
    match o {
        Output::Value(v) => json!({"value": v}),
        Output::TopK(t) => json!({"top": t, "top_count": t.first().map_or(0, |x| x.1)}),
        Output::Limit { rows, checksum } => json!({"rows": rows, "checksum": checksum}),
    }
}

fn emit(report: &Value) -> Result<()> {
    println!("{}", serde_json::to_string(report)?);
    if let Ok(path) = std::env::var("HOPGRAPH_BENCH_METRICS") {
        let mut m = serde_json::Map::new();
        for section in [&report["timing"], &report["result"]] {
            for (k, v) in section.as_object().into_iter().flatten() {
                if v.is_number() {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        std::fs::write(path, serde_json::to_vec(&Value::Object(m))?)?;
    }
    Ok(())
}

fn cmd_query(a: &Args) -> Result<()> {
    let g = Graph::open(&PathBuf::from(a.req("graph")?))?;
    let q = query_of(a)?;
    let mode = mode(a)?;
    let source = match a.get("source").unwrap_or("out-hub") {
        "out-hub" => hub(&g, &[Dir::Out]),
        "in-hub" => hub(&g, &[Dir::In]),
        "total-hub" => hub(&g, &[Dir::Out, Dir::In]),
        id => id
            .parse()
            .map_err(|_| format!("--source {id}: expected a hub name or a node ID"))?,
    };
    let t = Instant::now();
    let out = query::run(&g, &q, source, mode);
    let query_ms = t.elapsed().as_secs_f64() * 1e3;
    emit(&json!({
        "mode": format!("{mode:?}").to_lowercase(), "hops": a.req("hops")?, "agg": a.get("agg").unwrap_or("count"),
        "unique": q.unique, "star": q.star, "b_followers_below": q.b_followers_below,
        "source": source, "first_hop_degree": q.hops[0].iter().map(|&d| g.part(d).degree(source)).sum::<u64>(),
        "threads": rayon::current_num_threads(),
        "timing": {"query_ms": query_ms}, "result": output_json(&out),
    }))
}

fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
    v[rank.clamp(1, v.len()) - 1]
}

/// Independent count queries from random seeds of median out-degree, one query per task.
fn cmd_seeds(a: &Args) -> Result<()> {
    let g = Graph::open(&PathBuf::from(a.req("graph")?))?;
    let q = Query {
        agg: Agg::Count,
        ..query_of(a)?
    };
    let mode = mode(a)?;
    let mut degs: Vec<u64> = (0..g.nodes).map(|u| g.out.degree(u)).collect();
    let median = *degs.select_nth_unstable(g.nodes as usize / 2).1;
    let pool: Vec<u32> = (0..g.nodes)
        .filter(|&u| g.out.degree(u) == median)
        .collect();
    let mut x = a.num("seed", 42u64)?;
    let seeds: Vec<u32> = (0..a.num("seeds", 1000usize)?)
        .map(|_| {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let z = (x ^ (x >> 31)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            pool[((z ^ (z >> 29)) % pool.len() as u64) as usize]
        })
        .collect();
    let t = Instant::now();
    let results: Vec<(f64, u64)> = seeds
        .par_iter()
        .with_max_len(1)
        .map(|&s| {
            let t = Instant::now();
            let Output::Value(v) = query::run(&g, &q, s, mode) else {
                unreachable!()
            };
            (t.elapsed().as_secs_f64() * 1e3, v)
        })
        .collect();
    let total_ms = t.elapsed().as_secs_f64() * 1e3;
    let mut lat: Vec<f64> = results.iter().map(|r| r.0).collect();
    emit(&json!({
        "mode": format!("{mode:?}").to_lowercase(), "hops": a.req("hops")?, "seed_degree": median,
        "seeds": seeds.len(), "threads": rayon::current_num_threads(),
        "timing": {"total_ms": total_ms, "p50_ms": percentile(&mut lat, 50.0), "p95_ms": percentile(&mut lat, 95.0),
                   "p99_ms": percentile(&mut lat, 99.0), "max_ms": percentile(&mut lat, 100.0)},
        "result": {"rows": results.iter().map(|r| r.1).sum::<u64>()},
    }))
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = argv.split_first() else {
        eprintln!("usage: factorized-spike query|seeds ... (see src/main.rs)");
        return ExitCode::from(2);
    };
    let outcome = Args::parse(rest).and_then(|a| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(a.num("threads", 0usize)?)
            .build_global()?;
        match cmd.as_str() {
            "query" => cmd_query(&a),
            "seeds" => cmd_seeds(&a),
            _ => Err(format!("unknown command {cmd}").into()),
        }
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("factorized-spike: {e}");
            ExitCode::FAILURE
        }
    }
}
