//! End to end: build a skewed random graph, then check every kernel, under every reader
//! (mmap/pread × fixed/packed) and every node order, against naive implementations.

use crate::build::{self, Emit, Relabeled, TextSource};
use crate::graph::{self, Graph};
use crate::kernels;
use crate::store::{Encoding, Io};
use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("csr-spike-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}

/// Skewed random edges: hubs with hundreds of neighbors (multi-block lists), duplicates,
/// self-loops, and isolated nodes (ids that only appear as the max id).
fn edges(n: u32, m: usize, seed: u64) -> Vec<(u32, u32)> {
    let mut x = seed;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut e: Vec<(u32, u32)> = (0..m)
        .map(|_| {
            let f = |r: u64| ((r % 1000) as f64 / 1000.0).powi(3);
            ((f(rnd()) * n as f64) as u32 % n, (rnd() % n as u64) as u32)
        })
        .collect();
    e.extend([(5, 5), (7, 8), (7, 8), (n - 1, 0)]);
    e
}

fn write_text(dir: &Path, e: &[(u32, u32)]) -> PathBuf {
    let p = dir.join("edges.txt");
    let mut s = String::from("# comment line\n% another\n");
    for (i, (u, v)) in e.iter().enumerate() {
        s += &if i % 3 == 0 {
            format!("{u}\t{v}\n")
        } else {
            format!("{u} {v}\r\n")
        };
    }
    fs::write(&p, s).unwrap();
    p
}

fn build(dir: &Path, input: &Path, directed: bool, tmp: Option<&Path>) {
    let src = TextSource(input.to_path_buf());
    let (n, parts) = if directed {
        let o = build::build_partition(&src, Emit::Forward, dir, "out", tmp, None).unwrap();
        build::build_partition(&src, Emit::Reverse, dir, "in", tmp, Some(o.n)).unwrap();
        (o.n, "out")
    } else {
        (
            build::build_partition(&src, Emit::Symmetric, dir, "both", tmp, None)
                .unwrap()
                .n,
            "both",
        )
    };
    let _ = parts;
    fs::write(
        dir.join("meta.json"),
        format!("{{\"directed\": {directed}, \"nodes\": {n}}}"),
    )
    .unwrap();
}

fn reorder(from: &Path, to: &Path, by: &str) {
    let g = Graph::open(from, Io::Mmap, Encoding::Fixed).unwrap();
    let new_of_old = if by == "degree" {
        graph::degree_order(&g)
    } else {
        graph::bfs_order(&g)
    };
    let src = Relabeled {
        partition: &g.out,
        new_of_old: &new_of_old,
    };
    if g.directed {
        build::build_partition(&src, Emit::Forward, to, "out", None, Some(g.n)).unwrap();
        build::build_partition(&src, Emit::Reverse, to, "in", None, Some(g.n)).unwrap();
    } else {
        build::build_partition(&src, Emit::Forward, to, "both", None, Some(g.n)).unwrap();
    }
    let mut old_of_new = vec![0u32; g.n as usize];
    for (old, &new) in new_of_old.iter().enumerate() {
        old_of_new[new as usize] = g.orig(old as u32);
    }
    graph::write_u32s(&to.join("old_of_new.u32"), &old_of_new).unwrap();
    fs::copy(from.join("meta.json"), to.join("meta.json")).unwrap();
}

struct Naive {
    out: Vec<Vec<u32>>,
    inn: Vec<Vec<u32>>,
}

fn naive(e: &[(u32, u32)], n: usize, directed: bool) -> Naive {
    let (mut out, mut inn) = (vec![vec![]; n], vec![vec![]; n]);
    for &(u, v) in e {
        out[u as usize].push(v);
        if directed {
            inn[v as usize].push(u);
        } else if u != v {
            out[v as usize].push(u);
        }
    }
    if !directed {
        inn = out.clone();
    }
    Naive { out, inn }
}

fn naive_pagerank(g: &Naive, iters: u32) -> Vec<f64> {
    let n = g.out.len();
    let mut pr = vec![1.0 / n as f64; n];
    for _ in 0..iters {
        pr = (0..n)
            .map(|u| {
                0.15 / n as f64
                    + 0.85
                        * g.inn[u]
                            .iter()
                            .map(|&v| pr[v as usize] / g.out[v as usize].len() as f64)
                            .sum::<f64>()
            })
            .collect();
    }
    pr
}

fn naive_bfs(g: &Naive, s: u32) -> Vec<u32> {
    let mut d = vec![u32::MAX; g.out.len()];
    d[s as usize] = 0;
    let mut q = VecDeque::from([s]);
    while let Some(u) = q.pop_front() {
        for &v in &g.out[u as usize] {
            if d[v as usize] == u32::MAX {
                d[v as usize] = d[u as usize] + 1;
                q.push_back(v);
            }
        }
    }
    d
}

fn naive_wcc(g: &Naive) -> Vec<u32> {
    let n = g.out.len();
    let mut label = vec![u32::MAX; n];
    for s in 0..n {
        if label[s] != u32::MAX {
            continue;
        }
        let mut stack = vec![s as u32];
        label[s] = s as u32; // s is the smallest id in its component: earlier ids are labelled
        while let Some(u) = stack.pop() {
            for &v in g.out[u as usize].iter().chain(&g.inn[u as usize]) {
                if label[v as usize] == u32::MAX {
                    label[v as usize] = s as u32;
                    stack.push(v);
                }
            }
        }
    }
    label
}

fn naive_tc(g: &Naive) -> u64 {
    let n = g.out.len();
    let adj: Vec<BTreeSet<u32>> = (0..n)
        .map(|u| {
            g.out[u]
                .iter()
                .chain(&g.inn[u])
                .copied()
                .filter(|&v| v != u as u32)
                .collect()
        })
        .collect();
    let mut t = 0u64;
    for u in 0..n as u32 {
        for &v in adj[u as usize].range(u + 1..) {
            t += adj[v as usize]
                .range(v + 1..)
                .filter(|w| adj[u as usize].contains(w))
                .count() as u64;
        }
    }
    t
}

fn check_all(dir: &Path, reference: &Naive) {
    let n = reference.out.len();
    let pr = naive_pagerank(reference, 20);
    let bfs_sources = [0u32, 7, (n - 1) as u32];
    let wcc = naive_wcc(reference);
    let tc = naive_tc(reference);
    for io in [Io::Mmap, Io::Pread] {
        for enc in [Encoding::Fixed, Encoding::Packed] {
            let g = Graph::open(dir, io, enc).unwrap();
            let what = format!("{} {io:?} {enc:?}", dir.display());
            for cache in [false, true] {
                let got = g.to_orig(kernels::pagerank::run(&g, 20, 0.85, cache).scores);
                let err: f64 = got.iter().zip(&pr).map(|(a, b)| (a - b).abs()).sum();
                assert!(err < 1e-12, "{what} pagerank L1 error {err}");
            }
            for s in bfs_sources {
                assert_eq!(
                    g.to_orig(kernels::bfs::run(&g, g.node_of_orig(s))),
                    naive_bfs(reference, s),
                    "{what} bfs from {s}"
                );
            }
            assert_eq!(
                kernels::wcc::canonical_labels(&g, &kernels::wcc::run(&g)),
                wcc,
                "{what} wcc"
            );
            assert_eq!(kernels::tc::run(&g).triangles, tc, "{what} tc");
        }
    }
}

fn scenario(directed: bool, out_of_core: bool) {
    let n = 3000;
    let e = edges(n, 40_000, if directed { 7 } else { 11 });
    let t = tmp(&format!("{directed}-{out_of_core}"));
    let input = write_text(&t.0, &e);
    let base = t.0.join("none");
    fs::create_dir_all(&base).unwrap();
    let spill = t.0.join("spill");
    fs::create_dir_all(&spill).unwrap();
    build(
        &base,
        &input,
        directed,
        out_of_core.then_some(spill.as_path()),
    );
    let reference = naive(&e, n as usize, directed);
    check_all(&base, &reference);
    for by in ["degree", "bfs"] {
        let d = t.0.join(by);
        fs::create_dir_all(&d).unwrap();
        reorder(&base, &d, by);
        check_all(&d, &reference);
    }
}

#[test]
fn directed_in_memory() {
    scenario(true, false);
}

#[test]
fn directed_out_of_core() {
    scenario(true, true);
}

#[test]
fn undirected_in_memory() {
    scenario(false, false);
}

#[test]
fn parser_rejects_garbage_and_huge_ids() {
    let mut v = Vec::new();
    assert!(build::parse_lines(b"1 2\nx y\n", &mut v).is_err());
    assert!(build::parse_lines(b"1 99999999999\n", &mut v).is_err());
    v.clear();
    build::parse_lines(b"  3,4\n#c\n\n5\t6 extra\n7 8", &mut v).unwrap();
    assert_eq!(v, [(3, 4), (5, 6), (7, 8)]);
}
