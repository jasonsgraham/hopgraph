//! M0-20 CSR spike, extended for the M0-36 I/O mode study. See README.md.
//!
//!     csr build   --input EDGES(.txt|.gz) --out DIR (--directed | --undirected) [--tmp DIR]
//!     csr reorder --from DIR --out DIR --by degree|bfs [--tmp DIR]
//!     csr run     --graph DIR --kernel pagerank|bfs|wcc|tc|khop [IO] [--encoding fixed|packed]
//!                 [--decoded-cache] [--iters 20] [--source ID] [--dump FILE] [--threads N]
//!                 khop: [--hops 2] [--queries 1000] [--seed 42] [--direction both|out] [--prefetch] [--passes 1]
//!     csr rows    --file FILE [IO] [--row-bytes 512] [--batch 1024] [--batches 1000] [--seed 42]
//!                 [--prefetch] [--passes 1] [--threads N]
//!     csr scan    --file FILE [IO] [--chunk-mib 4] [--threads N]
//!     csr stats   --graph DIR
//!
//! IO: [--io mmap|pread|buffered|uring|uring-direct] [--advice normal|random|sequential] (mmap)
//!     [--cache-mib 1024] [--block-kib 16] [--queue-depth 32] (buffered; uring: per thread)
//!     uring (Linux) reads a k-hop frontier or a row batch as one io_uring batch: no --prefetch.
//!     On Windows, pread has no --prefetch (src/os.rs) and reports no page-in counters.

mod build;
mod cache;
mod files;
mod graph;
mod kernels;
mod os;
mod pack;
mod store;
#[cfg(test)]
mod tests;
mod uring;

use build::{Built, Emit, Relabeled, TextSource};
use cache::BlockCache;
use graph::Graph;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use store::{Advice, Array, Encoding, Io};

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
                "directed" | "undirected" | "decoded-cache" | "prefetch" => "true".to_string(),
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
    let g = Graph::open(&from, &Io::Mmap(Advice::Normal), Encoding::Fixed)?;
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

fn io_from_args(a: &Args) -> Result<Io> {
    let advice = match a.get("advice") {
        None | Some("normal") => Advice::Normal,
        Some("random") => Advice::Random,
        Some("sequential") => Advice::Sequential,
        Some(x) => {
            return Err(format!("--advice {x}: expected normal, random, or sequential").into());
        }
    };
    let io = a.get("io").unwrap_or("mmap");
    if io != "mmap" && a.get("advice").is_some() {
        return Err("--advice applies to --io mmap".into());
    }
    if io.starts_with("uring") && a.get("prefetch").is_some() {
        return Err(
            format!("--io {io} reads each frontier or batch at once; drop --prefetch").into(),
        );
    }
    if io.starts_with("uring") && !cfg!(target_os = "linux") {
        return Err(format!("--io {io}: io_uring is Linux-only").into());
    }
    if io == "pread"
        && a.get("prefetch").is_some()
        && !cfg!(any(target_os = "macos", target_os = "linux"))
    {
        return Err("--io pread --prefetch: this OS has no read-ahead request for positioned reads; use --io mmap".into());
    }
    Ok(match io {
        "mmap" => Io::Mmap(advice),
        "pread" => Io::Pread,
        "buffered" => Io::Buffered(Arc::new(BlockCache::new(
            a.num("cache-mib", 1024usize)? << 20,
            a.num("block-kib", 16usize)? << 10,
            a.num("queue-depth", 32usize)?,
        ))),
        "uring" | "uring-direct" => Io::Uring {
            direct: io == "uring-direct",
            depth: a.num("queue-depth", 32usize)?,
        },
        x => {
            return Err(format!(
                "--io {x}: expected mmap, pread, buffered, uring, or uring-direct"
            )
            .into());
        }
    })
}

/// Process counters at a point in time, so a report covers only the measured interval.
struct Mark {
    rusage: Option<os::Rusage>,
    cache: cache::CacheStats,
}

fn mark(io: &Io) -> Mark {
    Mark {
        rusage: os::rusage(),
        cache: match io {
            Io::Buffered(c) => c.stats(),
            _ => cache::CacheStats::default(),
        },
    }
}

/// The I/O mode and what it did since `before`: page-ins for every mode, cache counters for
/// buffered.
fn io_report(io: &Io, before: &Mark) -> Value {
    let mut v = json!({});
    if let (Some(after), Some(b)) = (os::rusage(), before.rusage) {
        v["major_faults"] = json!(after.major_faults - b.major_faults);
        v["block_inputs"] = json!(after.block_inputs - b.block_inputs);
    }
    match io {
        Io::Mmap(advice) => {
            v["mode"] = json!("mmap");
            v["advice"] = json!(format!("{advice:?}").to_lowercase());
        }
        Io::Pread => v["mode"] = json!("pread"),
        &Io::Uring { direct, depth } => {
            v["mode"] = json!("uring");
            v["direct"] = json!(direct);
            v["queue_depth"] = json!(depth);
        }
        Io::Buffered(c) => {
            let s = c.stats();
            v["mode"] = json!("buffered");
            v["direct"] = json!(s.direct);
            v["cache_bytes"] = json!(s.capacity_bytes);
            v["block_bytes"] = json!(s.block_bytes);
            v["queue_depth"] = json!(c.queue_depth);
            v["cache_hits"] = json!(s.hits - before.cache.hits);
            v["cache_misses"] = json!(s.misses - before.cache.misses);
            v["prefetched_blocks"] = json!(s.prefetched - before.cache.prefetched);
        }
    }
    v
}

/// Prints the report and, under the benchmark harness, writes its numbers to
/// `$HOPGRAPH_BENCH_METRICS`: the timings, and every number in `result` and `io`.
fn emit(report: &Value) -> Result<()> {
    println!("{}", serde_json::to_string(report)?);
    if let Ok(path) = std::env::var("HOPGRAPH_BENCH_METRICS") {
        let mut m = serde_json::Map::new();
        for k in ["open_s", "prepare_s", "kernel_s"] {
            if let Some(v) = report.get(k) {
                m.insert(k.into(), v.clone());
            }
        }
        for section in ["result", "io"] {
            for (k, v) in report[section].as_object().into_iter().flatten() {
                if v.is_number() {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        fs::write(path, serde_json::to_vec(&Value::Object(m))?)?;
    }
    Ok(())
}

fn latency_json(samples_s: &[f64]) -> Value {
    let p = |q| kernels::khop::percentile(samples_s, q) * 1e3;
    json!({"p50_ms": p(50.0), "p95_ms": p(95.0), "p99_ms": p(99.0), "max_ms": p(100.0)})
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(x), Value::Object(y)) = (a.as_object_mut(), b) {
        x.extend(y);
    }
    a
}

fn cmd_run(a: &Args) -> Result<()> {
    let dir = a.path("graph")?;
    let kernel = a.req("kernel")?;
    let io = io_from_args(a)?;
    let encoding = match a.get("encoding").unwrap_or("fixed") {
        "fixed" => Encoding::Fixed,
        "packed" => Encoding::Packed,
        x => return Err(format!("--encoding {x}: expected fixed or packed").into()),
    };
    let decoded_cache = a.get("decoded-cache").is_some();
    let t = Instant::now();
    let g = Graph::open(&dir, &io, encoding)?;
    let open_s = t.elapsed().as_secs_f64();
    let mut before = mark(&io);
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
        "khop" => {
            let hops = a.num("hops", 2u32)?;
            let queries = a.num("queries", 1000usize)?;
            let both = match a.get("direction").unwrap_or("both") {
                "both" => true,
                "out" => false,
                x => return Err(format!("--direction {x}: expected both or out").into()),
            };
            let prefetch = a.get("prefetch").is_some();
            if prefetch && encoding != Encoding::Fixed {
                return Err("--prefetch needs --encoding fixed".into());
            }
            let passes = a.num("passes", 1u64)?.max(1);
            let seed = a.num("seed", 42u64)?;
            let mut last = None;
            // Earlier passes (other sources) warm the caches; only the last one is measured.
            for p in 0..passes {
                if p + 1 == passes {
                    prepare_s = t.elapsed().as_secs_f64();
                    before = mark(&io);
                }
                let sources = kernels::khop::sources(g.n, queries, seed + p);
                last = Some(kernels::khop::run(&g, &sources, hops, both, prefetch)?);
            }
            let o = last.expect("at least one pass");
            merge(
                json!({"queries": queries, "hops": hops, "both_directions": both, "prefetch": prefetch,
                       "passes": passes, "entries": o.entries, "id_sum": o.id_sum}),
                latency_json(&o.latencies_s),
            )
        }
        "tc" => {
            let o = kernels::tc::run(&g);
            prepare_s = o.prepare_s;
            json!({"triangles": o.triangles, "simple_undirected_edges": o.undirected_edges})
        }
        _ => {
            return Err(
                format!("--kernel {kernel}: expected pagerank, bfs, wcc, tc, or khop").into(),
            );
        }
    };
    let total_s = t.elapsed().as_secs_f64();
    let mut result = result;
    if let Some(q) = result["queries"].as_f64() {
        result["queries_per_s"] = json!(q / (total_s - prepare_s));
    }
    emit(&json!({
        "kernel": kernel, "graph": dir.display().to_string(), "io": io_report(&io, &before),
        "encoding": format!("{encoding:?}").to_lowercase(), "decoded_cache": decoded_cache,
        "threads": rayon::current_num_threads(), "open_s": open_s, "prepare_s": prepare_s,
        "kernel_s": total_s - prepare_s, "result": result,
    }))
}

fn cmd_rows(a: &Args) -> Result<()> {
    let path = a.path("file")?;
    let io = io_from_args(a)?;
    let (row_bytes, batch, batches) = (
        a.num("row-bytes", 512usize)?,
        a.num("batch", 1024usize)?,
        a.num("batches", 1000usize)?,
    );
    let prefetch = a.get("prefetch").is_some();
    let passes = a.num("passes", 1u64)?.max(1);
    let seed = a.num("seed", 42u64)?;
    let t = Instant::now();
    let file = Array::<u8>::open(&path, &io)?;
    let open_s = t.elapsed().as_secs_f64();
    let (mut before, mut warmup_s) = (mark(&io), 0.0);
    let t = Instant::now();
    let mut last = None;
    // Earlier passes (other rows) warm the caches; only the last one is measured.
    for p in 0..passes {
        if p + 1 == passes {
            warmup_s = t.elapsed().as_secs_f64();
            before = mark(&io);
        }
        last = Some(files::rows(
            &file,
            row_bytes,
            batch,
            batches,
            seed + p,
            prefetch,
        )?);
    }
    let o = last.expect("at least one pass");
    let kernel_s = t.elapsed().as_secs_f64() - warmup_s;
    let result = merge(
        json!({"rows": o.rows, "row_bytes": row_bytes, "batch": batch, "batches": batches,
               "prefetch": prefetch, "passes": passes, "checksum": o.checksum,
               "rows_per_s": o.rows as f64 / kernel_s}),
        latency_json(&o.batch_latencies_s),
    );
    emit(&json!({
        "workload": "rows", "file": path.display().to_string(), "io": io_report(&io, &before),
        "threads": rayon::current_num_threads(), "open_s": open_s, "prepare_s": warmup_s,
        "kernel_s": kernel_s, "result": result,
    }))
}

fn cmd_scan(a: &Args) -> Result<()> {
    let path = a.path("file")?;
    let io = io_from_args(a)?;
    let chunk = a.num("chunk-mib", 4usize)? << 20;
    let t = Instant::now();
    let file = Array::<u8>::open(&path, &io)?;
    let open_s = t.elapsed().as_secs_f64();
    let before = mark(&io);
    let t = Instant::now();
    let o = files::scan(&file, chunk);
    let kernel_s = t.elapsed().as_secs_f64();
    emit(&json!({
        "workload": "scan", "file": path.display().to_string(), "io": io_report(&io, &before),
        "threads": rayon::current_num_threads(), "open_s": open_s, "kernel_s": kernel_s,
        "result": {"bytes": o.bytes, "chunk_bytes": chunk, "checksum": o.checksum,
                   "bytes_per_s": o.bytes as f64 / kernel_s},
    }))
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
        eprintln!("usage: csr build|reorder|run|rows|scan|stats ... (see src/main.rs)");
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
            "rows" => cmd_rows(&a),
            "scan" => cmd_scan(&a),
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
