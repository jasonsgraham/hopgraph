//! M0-20 CSR spike. See README.md.
//!
//!     csr build   --input EDGES(.txt|.gz) --out DIR (--directed | --undirected) [--tmp DIR]
//!     csr reorder --from DIR --out DIR --by degree|bfs [--tmp DIR]
//!     csr run     --graph DIR --kernel pagerank|bfs|wcc|tc [--io mmap|pread] [--encoding fixed|packed]
//!                 [--decoded-cache] [--iters 20] [--source ID] [--dump FILE] [--threads N]
//!     csr stats   --graph DIR

mod build;
mod graph;
mod kernels;
mod pack;
mod store;
#[cfg(test)]
mod tests;

use build::{Built, Emit, Relabeled, TextSource};
use graph::Graph;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use store::{Encoding, Io};

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

struct Args {
    flags: HashMap<String, String>,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Self> {
        let mut flags = HashMap::new();
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            let key = a
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {a}"))?;
            let value = match key {
                "directed" | "undirected" | "decoded-cache" => "true".to_string(),
                _ => it
                    .next()
                    .ok_or_else(|| format!("--{key} needs a value"))?
                    .clone(),
            };
            flags.insert(key.to_string(), value);
        }
        Ok(Self { flags })
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str)
    }
    fn req(&self, k: &str) -> Result<&str> {
        self.get(k)
            .ok_or_else(|| format!("--{k} is required").into())
    }
    fn path(&self, k: &str) -> Result<PathBuf> {
        Ok(PathBuf::from(self.req(k)?))
    }
    fn num<T: std::str::FromStr>(&self, k: &str, default: T) -> Result<T> {
        self.get(k).map_or(Ok(default), |v| {
            v.parse()
                .map_err(|_| format!("--{k}: bad number {v}").into())
        })
    }
}

fn partition_json(b: &Built) -> Value {
    let s = &b.stats;
    json!({
        "entries": s.entries, "max_degree": s.max_degree, "fixed_bytes": s.fixed_bytes,
        "packed_bytes": s.packed_bytes, "bits_histogram": s.bits_histogram.to_vec(), "build_s": b.seconds,
    })
}

fn write_meta(dir: &Path, meta: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(meta)?;
    bytes.push(b'\n');
    fs::write(dir.join("meta.json"), bytes)?;
    Ok(())
}

fn cmd_build(a: &Args) -> Result<()> {
    let input = a.path("input")?;
    let out = a.path("out")?;
    let tmp = a.get("tmp").map(PathBuf::from);
    let directed = match (a.get("directed"), a.get("undirected")) {
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => return Err("give exactly one of --directed and --undirected".into()),
    };
    fs::create_dir_all(&out)?;
    let t = Instant::now();
    let src = TextSource(input.clone());
    let mut parts = serde_json::Map::new();
    let (n, edges) = if directed {
        let o = build::build_partition(&src, Emit::Forward, &out, "out", tmp.as_deref(), None)?;
        eprintln!(
            "out: {} nodes, {} entries, {:.1} s",
            o.n, o.stats.entries, o.seconds
        );
        let i = build::build_partition(&src, Emit::Reverse, &out, "in", tmp.as_deref(), Some(o.n))?;
        eprintln!("in:  {} entries, {:.1} s", i.stats.entries, i.seconds);
        parts.insert("out".into(), partition_json(&o));
        parts.insert("in".into(), partition_json(&i));
        (o.n, o.input_edges)
    } else {
        let b = build::build_partition(&src, Emit::Symmetric, &out, "both", tmp.as_deref(), None)?;
        eprintln!(
            "both: {} nodes, {} entries, {:.1} s",
            b.n, b.stats.entries, b.seconds
        );
        parts.insert("both".into(), partition_json(&b));
        (b.n, b.input_edges)
    };
    let meta = json!({
        "format": "hopgraph-csr-spike/1", "directed": directed, "nodes": n, "input_edges": edges,
        "input": input.display().to_string(), "input_bytes": fs::metadata(&input)?.len(),
        "reorder": "none", "partitions": parts, "build_s": t.elapsed().as_secs_f64(),
    });
    write_meta(&out, &meta)?;
    println!("{}", serde_json::to_string(&meta)?);
    Ok(())
}

fn cmd_reorder(a: &Args) -> Result<()> {
    let from = a.path("from")?;
    let out = a.path("out")?;
    let by = a.req("by")?;
    let tmp = a.get("tmp").map(PathBuf::from);
    let g = Graph::open(&from, Io::Mmap, Encoding::Fixed)?;
    let t = Instant::now();
    let new_of_old = match by {
        "degree" => graph::degree_order(&g),
        "bfs" => graph::bfs_order(&g),
        _ => return Err(format!("--by {by}: expected degree or bfs").into()),
    };
    let order_s = t.elapsed().as_secs_f64();
    fs::create_dir_all(&out)?;
    let mut parts = serde_json::Map::new();
    let src = Relabeled {
        partition: &g.out,
        new_of_old: &new_of_old,
    };
    if g.directed {
        let o =
            build::build_partition(&src, Emit::Forward, &out, "out", tmp.as_deref(), Some(g.n))?;
        let i = build::build_partition(&src, Emit::Reverse, &out, "in", tmp.as_deref(), Some(g.n))?;
        parts.insert("out".into(), partition_json(&o));
        parts.insert("in".into(), partition_json(&i));
    } else {
        // `both` is already symmetric: copy its entries as they are.
        let b =
            build::build_partition(&src, Emit::Forward, &out, "both", tmp.as_deref(), Some(g.n))?;
        parts.insert("both".into(), partition_json(&b));
    }
    // Compose with the source's own permutation, so results map back to the input's IDs.
    let mut old_of_new = vec![0u32; g.n as usize];
    for (mid, &new) in new_of_old.iter().enumerate() {
        old_of_new[new as usize] = g.orig(mid as u32);
    }
    graph::write_u32s(&out.join("old_of_new.u32"), &old_of_new)?;
    let mut meta = g.meta.clone();
    meta["reorder"] = json!(by);
    meta["reordered_from"] = json!(from.display().to_string());
    meta["partitions"] = Value::Object(parts);
    meta["order_s"] = json!(order_s);
    meta["build_s"] = json!(t.elapsed().as_secs_f64());
    write_meta(&out, &meta)?;
    println!("{}", serde_json::to_string(&meta)?);
    Ok(())
}

fn dump<T: Copy>(path: &Path, v: &[T], to_le: impl Fn(T) -> Vec<u8>) -> Result<()> {
    let mut f = std::io::BufWriter::new(fs::File::create(path)?);
    for &x in v {
        f.write_all(&to_le(x))?;
    }
    f.flush()?;
    Ok(())
}

fn cmd_run(a: &Args) -> Result<()> {
    let dir = a.path("graph")?;
    let kernel = a.req("kernel")?;
    let io = match a.get("io").unwrap_or("mmap") {
        "mmap" => Io::Mmap,
        "pread" => Io::Pread,
        x => return Err(format!("--io {x}: expected mmap or pread").into()),
    };
    let encoding = match a.get("encoding").unwrap_or("fixed") {
        "fixed" => Encoding::Fixed,
        "packed" => Encoding::Packed,
        x => return Err(format!("--encoding {x}: expected fixed or packed").into()),
    };
    let decoded_cache = a.get("decoded-cache").is_some();
    let t = Instant::now();
    let g = Graph::open(&dir, io, encoding)?;
    let open_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let dump_path = a.get("dump").map(PathBuf::from);
    let mut prepare_s = 0.0;
    let result = match kernel {
        "pagerank" => {
            let iters = a.num("iters", 20u32)?;
            let o = kernels::pagerank::run(&g, iters, 0.85, decoded_cache);
            prepare_s = o.prepare_s;
            let scores = g.to_orig(o.scores);
            let mut top: Vec<u32> = (0..scores.len() as u32).collect();
            let k = 10.min(top.len().saturating_sub(1));
            top.select_nth_unstable_by(k, |&x, &y| {
                scores[y as usize].total_cmp(&scores[x as usize])
            });
            top.truncate(10);
            top.sort_by(|&x, &y| scores[y as usize].total_cmp(&scores[x as usize]));
            if let Some(p) = &dump_path {
                dump(p, &scores, |x: f64| x.to_le_bytes().to_vec())?;
            }
            json!({"iterations": iters, "sum": scores.iter().sum::<f64>(), "top10": top.iter().map(|&u| json!([u, scores[u as usize]])).collect::<Vec<_>>()})
        }
        "bfs" => {
            let src_orig = a.num("source", 0u32)?;
            let dist = g.to_orig(kernels::bfs::run(&g, g.node_of_orig(src_orig)));
            let reached = dist
                .iter()
                .filter(|&&d| d != kernels::bfs::UNREACHED)
                .count();
            let depth = dist
                .iter()
                .filter(|&&d| d != kernels::bfs::UNREACHED)
                .max()
                .copied()
                .unwrap_or(0);
            if let Some(p) = &dump_path {
                dump(p, &dist, |x: u32| x.to_le_bytes().to_vec())?;
            }
            json!({"source": src_orig, "reached": reached, "depth": depth})
        }
        "wcc" => {
            let roots = kernels::wcc::run(&g);
            let labels = kernels::wcc::canonical_labels(&g, &roots);
            let mut sizes: HashMap<u32, u64> = HashMap::new();
            for &l in &labels {
                *sizes.entry(l).or_default() += 1;
            }
            let mut largest: Vec<u64> = sizes.values().copied().collect();
            largest.sort_unstable_by(|x, y| y.cmp(x));
            largest.truncate(5);
            if let Some(p) = &dump_path {
                dump(p, &labels, |x: u32| x.to_le_bytes().to_vec())?;
            }
            json!({"components": sizes.len(), "largest": largest})
        }
        "tc" => {
            let o = kernels::tc::run(&g);
            prepare_s = o.prepare_s;
            json!({"triangles": o.triangles, "simple_undirected_edges": o.undirected_edges})
        }
        _ => return Err(format!("--kernel {kernel}: expected pagerank, bfs, wcc, or tc").into()),
    };
    let total_s = t.elapsed().as_secs_f64();
    let report = json!({
        "kernel": kernel, "graph": dir.display().to_string(), "io": format!("{io:?}").to_lowercase(),
        "encoding": format!("{encoding:?}").to_lowercase(), "decoded_cache": decoded_cache,
        "threads": rayon::current_num_threads(), "open_s": open_s, "prepare_s": prepare_s,
        "kernel_s": total_s - prepare_s, "result": result,
    });
    println!("{}", serde_json::to_string(&report)?);
    if let Ok(path) = std::env::var("HOPGRAPH_BENCH_METRICS") {
        let mut m = serde_json::Map::new();
        for k in ["open_s", "prepare_s", "kernel_s"] {
            m.insert(k.into(), report[k].clone());
        }
        for (k, v) in report["result"].as_object().unwrap() {
            if v.is_number() {
                m.insert(k.clone(), v.clone());
            }
        }
        fs::write(path, serde_json::to_vec(&Value::Object(m))?)?;
    }
    Ok(())
}

fn cmd_stats(a: &Args) -> Result<()> {
    let dir = a.path("graph")?;
    let meta: Value = serde_json::from_slice(&fs::read(dir.join("meta.json"))?)?;
    println!("{}", serde_json::to_string_pretty(&meta)?);
    Ok(())
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = argv.split_first() else {
        eprintln!("usage: csr build|reorder|run|stats ... (see src/main.rs)");
        return ExitCode::from(2);
    };
    let outcome = Args::parse(rest).and_then(|a| {
        let threads = a.num("threads", 0usize)?;
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()?;
        match cmd.as_str() {
            "build" => cmd_build(&a),
            "reorder" => cmd_reorder(&a),
            "run" => cmd_run(&a),
            "stats" => cmd_stats(&a),
            _ => Err(format!("unknown command {cmd}").into()),
        }
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("csr: {e}");
            ExitCode::FAILURE
        }
    }
}
