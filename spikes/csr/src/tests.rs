//! End to end: build a skewed random graph, then check every kernel, under every reader
//! (mmap/pread × fixed/packed) and every node order, against naive implementations.

use crate::build::{self, Emit, Relabeled, TextSource};
use crate::cache::BlockCache;
use crate::files;
use crate::graph::{self, Graph};
use crate::kernels;
use crate::store::{Advice, Array, Encoding, Io};
use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let g = Graph::open(from, &Io::Mmap(Advice::Normal), Encoding::Fixed).unwrap();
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

/// Every reader: mmap with and without a hint, pread, buffered with a cache far smaller than the
/// graph (16 blocks of 4 KiB), so reads constantly evict, and on Linux io_uring batches with and
/// without O_DIRECT, 4 reads in flight, so batches refill the queue.
fn readers() -> Vec<Io> {
    let mut v = vec![
        Io::Mmap(Advice::Normal),
        Io::Mmap(Advice::Random),
        Io::Pread,
        Io::Buffered(Arc::new(BlockCache::new(16 * 4096, 4096, 4))),
    ];
    if cfg!(target_os = "linux") {
        v.push(Io::Uring {
            direct: false,
            depth: 4,
        });
        v.push(Io::Uring {
            direct: true,
            depth: 4,
        });
    }
    v
}

fn check_all(dir: &Path, reference: &Naive) {
    let n = reference.out.len();
    let pr = naive_pagerank(reference, 20);
    let bfs_sources = [0u32, 7, (n - 1) as u32];
    let wcc = naive_wcc(reference);
    let tc = naive_tc(reference);
    let khop_sources = kernels::khop::sources(n as u32, 50, 3);
    for io in readers() {
        // Direct io_uring is for batches (k-hop); any other read through it is an uncached
        // 4 KiB read, too slow to run every kernel on.
        let batches_only = matches!(io, Io::Uring { direct: true, .. });
        for enc in [Encoding::Fixed, Encoding::Packed] {
            if batches_only && enc == Encoding::Packed {
                continue;
            }
            let g = Graph::open(dir, &io, enc).unwrap();
            let what = format!("{} {io:?} {enc:?}", dir.display());
            if !batches_only {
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
            for (hops, both) in [(1, false), (2, false), (2, true), (3, true)] {
                let want = naive_khop(reference, &g, &khop_sources, hops, both);
                for prefetch in [false, enc == Encoding::Fixed] {
                    let got = kernels::khop::run(&g, &khop_sources, hops, both, prefetch);
                    // One hop prefetches nothing: the frontier is the source alone.
                    if prefetch && no_readahead(&io) && hops > 1 {
                        assert_unsupported(got.err(), &what);
                        continue;
                    }
                    let got = got.unwrap();
                    assert_eq!(
                        (got.entries, got.id_sum),
                        want,
                        "{what} khop {hops} both={both} prefetch={prefetch}"
                    );
                    assert_eq!(got.latencies_s.len(), khop_sources.len());
                }
            }
        }
    }
}

/// Whether `--prefetch` is refused: pread on an OS with no read-ahead request (Windows, src/os.rs).
fn no_readahead(io: &Io) -> bool {
    matches!(io, Io::Pread) && !cfg!(any(target_os = "macos", target_os = "linux"))
}

fn assert_unsupported<E: std::fmt::Debug>(e: Option<E>, what: &str) {
    let e = e.unwrap_or_else(|| panic!("{what}: prefetch should be unsupported"));
    assert!(format!("{e:?}").contains("read-ahead"), "{what}: {e:?}");
}

/// (entries, ID sum) a k-hop query set reads: each distinct node reached at hop h - 1 contributes
/// its list at hop h. Sources are build-order IDs, mapped through the build's permutation.
fn naive_khop(r: &Naive, g: &Graph, sources: &[u32], hops: u32, both: bool) -> (u64, u64) {
    let (mut total, mut id_sum) = (0u64, 0u64);
    for &s in sources {
        let mut frontier = BTreeSet::from([g.orig(s)]);
        for h in 1..=hops {
            let mut next = BTreeSet::new();
            for &v in &frontier {
                let mut lists = vec![&r.out[v as usize]];
                if both && g.directed {
                    lists.push(&r.inn[v as usize]);
                }
                for l in lists {
                    total += l.len() as u64;
                    id_sum = l.iter().fold(id_sum, |a, &x| a.wrapping_add(u64::from(x)));
                    if h < hops {
                        next.extend(l.iter().copied());
                    }
                }
            }
            frontier = next;
        }
    }
    (total, id_sum)
}

#[test]
fn rows_and_scan_agree_with_the_bytes_under_every_reader() {
    let t = tmp("rows");
    let path = t.0.join("feat.bin");
    // 3,000 rows of 96 bytes plus a ragged 7-byte tail: no block or chunk size divides the file.
    let bytes: Vec<u8> = (0..3000 * 96 + 7).map(|i| (i * 31 % 251) as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let words = |b: &[u8]| -> u64 {
        let (w, rest) = b.as_chunks::<4>();
        w.iter()
            .map(|w| u64::from(u32::from_le_bytes(*w)))
            .sum::<u64>()
            + rest.iter().map(|&x| u64::from(x)).sum::<u64>()
    };
    let ids = kernels::khop::sources(3000, 64 * 20, 9);
    let want_rows: u64 = ids
        .iter()
        .map(|&r| words(&bytes[r as usize * 96..(r as usize + 1) * 96]))
        .sum();
    for io in readers() {
        let a = Array::<u8>::open(&path, &io).unwrap();
        assert_eq!(files::scan(&a, 4096).checksum, words(&bytes), "{io:?} scan");
        for prefetch in [false, true] {
            let o = files::rows(&a, 96, 64, 20, 9, prefetch);
            if prefetch && no_readahead(&io) {
                assert_unsupported(o.err(), &format!("{io:?} rows"));
                continue;
            }
            let o = o.unwrap();
            assert_eq!(o.rows, 64 * 20);
            assert_eq!(o.checksum, want_rows, "{io:?} rows prefetch={prefetch}");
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
