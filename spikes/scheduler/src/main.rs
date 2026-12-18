//! M0-22 spike: morsel scheduling. See README.md.
//!
//!     scheduler-spike info --graph DIR [--part in]
//!     scheduler-spike run --kernel pagerank|twohop|tc|noop --sched static|rayon-nodes|rayon-split|custom
//!                         [--graph DIR] [--part in] [--rank K | --source ID] [--items N]
//!                         [--threads N] [--budget W] [--reps 3] [--warmup 1]
//!     scheduler-spike cancel <as run> [--trials 30] [--seed 1]
//!     scheduler-spike concurrent --graph DIR --sched S [--short-pool shared|separate]
//!                                [--seconds 20] [--interval-ms 50] [--threads N] [--seed 1]
//!
//! `pagerank` runs one gather pass over `in`; `twohop` expands from the node of `--rank` K
//! (0 = highest degree) in `--part`; `tc` counts triangles over `both`. Each run prints one JSON
//! line per repetition or experiment.

mod csr;
mod deque;
mod kernels;
mod pool;
mod sched;
mod task;
#[cfg(test)]
mod tests;

use csr::Part;
use kernels::{Apply, Gather, Noop, Ranks, Triangles, TwoHop};
use sched::{Kernel, Kind, Report, Sched};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use task::BUDGET;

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
            let v = it.next().ok_or_else(|| format!("--{k} needs a value"))?;
            m.insert(k.to_string(), v.clone());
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
    fn kind(&self) -> Result<Kind> {
        let s = self.req("sched")?;
        Kind::parse(s).ok_or_else(|| {
            format!("--sched {s}: expected static, rayon-nodes, rayon-split, or custom").into()
        })
    }
    fn threads(&self) -> Result<usize> {
        let all = std::thread::available_parallelism().map_or(1, |n| n.get());
        self.num("threads", all)
    }
}

/// A kernel the CLI can repeat and check.
trait Job: Kernel {
    fn reset(&self);
    fn check(&self) -> Value;
}

impl Job for Gather<'_> {
    fn reset(&self) {
        self.ranks.clear_next();
    }
    fn check(&self) -> Value {
        json!({ "rank_sum": self.ranks.next_sum() })
    }
}

impl Job for TwoHop<'_> {
    fn reset(&self) {
        TwoHop::reset(self);
    }
    fn check(&self) -> Value {
        json!({ "entries": self.entries.load(Relaxed), "id_sum": self.id_sum.load(Relaxed) })
    }
}

impl Job for Triangles {
    fn reset(&self) {
        self.count.store(0, Relaxed);
    }
    fn check(&self) -> Value {
        json!({ "triangles": self.count.load(Relaxed) })
    }
}

impl Job for Noop {
    fn reset(&self) {}
    fn check(&self) -> Value {
        Value::Null
    }
}

/// The `k` + 1 highest-degree nodes, highest first.
fn top(part: &Part, k: usize) -> Vec<(u64, u32)> {
    let mut best: Vec<(u64, u32)> = Vec::with_capacity(k + 2);
    for u in 0..part.nodes() {
        let d = part.degree(u);
        if best.len() <= k || d > best[best.len() - 1].0 {
            let at = best.partition_point(|&(x, _)| x >= d);
            best.insert(at, (d, u));
            best.truncate(k + 1);
        }
    }
    best
}

fn source(a: &Args, part: &Part) -> Result<u32> {
    match a.get("source") {
        Some(_) => a.num("source", 0),
        None => {
            let k: usize = a.num("rank", 0)?;
            Ok(top(part, k)[k].1)
        }
    }
}

fn graph(a: &Args) -> Result<PathBuf> {
    Ok(PathBuf::from(a.req("graph")?))
}

/// Opens what `--kernel` needs and hands its job to `f`, with a description.
fn with_job(a: &Args, f: &mut dyn FnMut(&dyn Job, Value) -> Result<()>) -> Result<()> {
    match a.req("kernel")? {
        "noop" => {
            let n = a.num("items", 100_000_000u32)?;
            f(&Noop(n), json!({ "items": n }))
        }
        "pagerank" => {
            let dir = graph(a)?;
            let (inn, out) = (Part::open(&dir, "in")?, Part::open(&dir, "out")?);
            let ranks = Ranks::new(&out);
            let k = Gather {
                inn: &inn,
                ranks: &ranks,
            };
            f(
                &k,
                json!({ "nodes": inn.nodes(), "entries": inn.offsets()[inn.nodes() as usize] }),
            )
        }
        "twohop" => {
            let part = Part::open(&graph(a)?, a.get("part").unwrap_or("in"))?;
            let s = source(a, &part)?;
            let k = TwoHop::new(&part, s);
            let max = (0..part.degree(s) as usize)
                .map(|i| k.domain().list_len(i as u32))
                .max()
                .unwrap_or(0);
            f(
                &k,
                json!({ "source": s, "degree": part.degree(s), "entries": k.total(), "max_list": max }),
            )
        }
        "tc" => {
            let both = Part::open(&graph(a)?, "both")?;
            let t = Instant::now();
            let k = Triangles::new(&both);
            let o = &k.oriented;
            let max = (0..o.nodes()).map(|u| o.degree(u)).max().unwrap_or(0);
            f(
                &k,
                json!({ "prepare_s": t.elapsed().as_secs_f64(), "entries": o.offsets()[o.nodes() as usize], "max_list": max }),
            )
        }
        x => Err(format!("--kernel {x}: expected pagerank, twohop, tc, or noop").into()),
    }
}

fn summary(r: &Report) -> Value {
    let min = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    json!({
        "wall_s": r.wall_s,
        "plan_s": r.plan_s,
        "utilization": r.utilization(),
        "tail_s": r.tail_s(),
        "busy_min_s": min(&r.busy_s),
        "busy_max_s": max(&r.busy_s),
        "morsels": r.morsels,
        "worker_utilization": r.busy_s.iter().map(|b| b / r.wall_s).collect::<Vec<_>>(),
    })
}

fn quantiles(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    v.sort_by(f64::total_cmp);
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    json!({
        "n": v.len(),
        "p50_ms": q(0.5) * 1e3,
        "p90_ms": q(0.9) * 1e3,
        "p99_ms": q(0.99) * 1e3,
        "max_ms": q(1.0) * 1e3,
    })
}

struct Rng(u64);

impl Rng {
    /// splitmix64, uniform in [0, 1).
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn run(a: &Args) -> Result<()> {
    let kind = a.kind()?;
    let sched = Sched::new(kind, a.threads()?);
    let budget = a.num("budget", BUDGET)?;
    let (reps, warmup): (u32, u32) = (a.num("reps", 3)?, a.num("warmup", 1)?);
    with_job(a, &mut |job, about| {
        let never = AtomicBool::new(false);
        for rep in 0..warmup + reps {
            job.reset();
            let r = sched.run(job, budget, 0, &never);
            if rep >= warmup {
                println!(
                    "{}",
                    json!({
                        "kernel": a.get("kernel"), "sched": kind.name(), "threads": sched.threads(),
                        "budget": budget, "rep": rep - warmup, "job": about,
                        "report": summary(&r), "check": job.check(),
                    })
                );
            }
        }
        Ok(())
    })
}

fn cancel(a: &Args) -> Result<()> {
    let kind = a.kind()?;
    let sched = Sched::new(kind, a.threads()?);
    let budget = a.num("budget", BUDGET)?;
    let trials: u32 = a.num("trials", 30)?;
    let mut rng = Rng(a.num("seed", 1)?);
    with_job(a, &mut |job, about| {
        let never = AtomicBool::new(false);
        // The job's uncancelled time: the fastest of a warm-up and three runs.
        let full = (0..4)
            .map(|_| {
                job.reset();
                sched.run(job, budget, 0, &never).wall_s
            })
            .fold(f64::INFINITY, f64::min);
        let (mut lat, mut finished_first) = (Vec::new(), 0);
        for _ in 0..trials {
            job.reset();
            let flag = AtomicBool::new(false);
            let at = Duration::from_secs_f64(full * (0.1 + 0.8 * rng.unit()));
            let start = Instant::now();
            let (end, set) = std::thread::scope(|s| {
                let h = s.spawn(|| {
                    std::thread::sleep(at.saturating_sub(start.elapsed()));
                    let t = Instant::now();
                    flag.store(true, Relaxed);
                    t
                });
                sched.run(job, budget, 0, &flag);
                (Instant::now(), h.join().unwrap())
            });
            match end.checked_duration_since(set) {
                Some(d) => lat.push(d.as_secs_f64()),
                None => finished_first += 1,
            }
        }
        println!(
            "{}",
            json!({
                "kernel": a.get("kernel"), "sched": kind.name(), "threads": sched.threads(),
                "budget": budget, "job": about, "full_s": full, "trials": trials,
                "finished_first": finished_first, "latency": quantiles(lat),
            })
        );
        Ok(())
    })
}

/// Short two-hop queries alone, then next to a PageRank loop on the same cores.
fn concurrent(a: &Args) -> Result<()> {
    let kind = a.kind()?;
    let threads = a.threads()?;
    let separate = match a.get("short-pool").unwrap_or("shared") {
        "shared" => false,
        "separate" => true,
        x => return Err(format!("--short-pool {x}: expected shared or separate").into()),
    };
    let seconds: f64 = a.num("seconds", 20.0)?;
    let interval = Duration::from_millis(a.num("interval-ms", 50)?);
    let mut rng = Rng(a.num("seed", 1)?);
    let dir = graph(a)?;
    let (inn, out) = (Part::open(&dir, "in")?, Part::open(&dir, "out")?);
    let ranks = Ranks::new(&out);
    let (gather, apply) = (
        Gather {
            inn: &inn,
            ranks: &ranks,
        },
        Apply {
            out: &out,
            ranks: &ranks,
        },
    );
    let long = Sched::new(kind, threads);
    let other = separate.then(|| Sched::new(kind, threads));
    let short = other.as_ref().unwrap_or(&long);
    let never = AtomicBool::new(false);

    // Sources: nodes with 10 to 1,000 followers.
    let mut pick = || loop {
        let u = (rng.unit() * f64::from(inn.nodes())) as u32;
        if (10..=1_000).contains(&inn.degree(u)) {
            return u;
        }
    };
    let mut query = |pause: bool| {
        if pause {
            std::thread::sleep(interval);
        }
        let t = Instant::now();
        let k = TwoHop::new(&inn, pick());
        short.run(&k, BUDGET, 1, &never);
        t.elapsed().as_secs_f64()
    };
    let iteration = || {
        long.run(&gather, BUDGET, 0, &never);
        long.run(&apply, BUDGET, 0, &never);
    };
    let idle: Vec<f64> = (0..100).map(|_| query(true)).collect();
    let t = Instant::now();
    let mut alone = 0;
    while t.elapsed().as_secs_f64() < seconds {
        iteration();
        alone += 1;
    }
    let alone_rate = f64::from(alone) / t.elapsed().as_secs_f64();

    let stop = AtomicBool::new(false);
    let iterations = AtomicU64::new(0);
    let (loaded, loaded_rate) = std::thread::scope(|s| {
        let h = s.spawn(|| {
            let t = Instant::now();
            while !stop.load(Relaxed) {
                iteration();
                iterations.fetch_add(1, Relaxed);
            }
            iterations.load(Relaxed) as f64 / t.elapsed().as_secs_f64()
        });
        std::thread::sleep(Duration::from_millis(500));
        let t = Instant::now();
        let mut lat = Vec::new();
        while t.elapsed().as_secs_f64() < seconds {
            lat.push(query(true));
        }
        stop.store(true, Relaxed);
        (lat, h.join().unwrap())
    });
    println!(
        "{}",
        json!({
            "sched": kind.name(), "threads": threads, "short_pool": if separate { "separate" } else { "shared" },
            "short_idle": quantiles(idle), "short_loaded": quantiles(loaded),
            "pagerank_iterations_per_s_alone": alone_rate,
            "pagerank_iterations_per_s_loaded": loaded_rate,
        })
    );
    Ok(())
}

fn info(a: &Args) -> Result<()> {
    let part = Part::open(&graph(a)?, a.get("part").unwrap_or("in"))?;
    let n = part.nodes();
    let over = (0..n)
        .filter(|&u| part.degree(u) + task::ITEM_COST > BUDGET)
        .count();
    let top: Vec<Value> = top(&part, 9)
        .into_iter()
        .map(|(d, u)| json!({ "node": u, "degree": d }))
        .collect();
    println!(
        "{}",
        json!({ "nodes": n, "entries": part.offsets()[n as usize], "over_budget": over, "top": top })
    );
    Ok(())
}

const USAGE: &str = "usage: scheduler-spike info|run|cancel|concurrent [--flags]; see src/main.rs";

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let r = match raw.split_first() {
        Some((cmd, rest)) => Args::parse(rest).and_then(|a| match cmd.as_str() {
            "info" => info(&a),
            "run" => run(&a),
            "cancel" => cancel(&a),
            "concurrent" => concurrent(&a),
            _ => Err(USAGE.into()),
        }),
        None => Err(USAGE.into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
