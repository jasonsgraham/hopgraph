//! Both modes against a naive enumeration of every row, on a random directed graph with a hub
//! (several morsels), self-loops, and reciprocal edges.

use crate::csr::{Dir, Graph};
use crate::parse_hops;
use crate::query::{self, Agg, Mode, Output, Query};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

const N: u32 = 3000;
const HUB: u32 = 7;

fn write(dir: &Path, name: &str, lists: &[Vec<u32>]) {
    let mut off = vec![0u64];
    let mut nb = Vec::new();
    for l in lists {
        nb.extend_from_slice(l);
        off.push(nb.len() as u64);
    }
    fs::write(
        dir.join(format!("{name}.offsets")),
        off.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>(),
    )
    .unwrap();
    fs::write(
        dir.join(format!("{name}.fixed")),
        nb.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>(),
    )
    .unwrap();
}

/// (graph directory, out lists, in lists). Edges are a set: no parallel edges.
fn graph() -> (PathBuf, Vec<Vec<u32>>, Vec<Vec<u32>>) {
    let dir = std::env::temp_dir().join(format!("factorized-spike-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut x = 12345u64;
    let mut rnd = move |m: u32| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % u64::from(m)) as u32
    };
    let mut edges = BTreeSet::new();
    for _ in 0..20_000 {
        let u = rnd(N);
        edges.insert((u, rnd(N)));
        if u % 5 == 0 {
            edges.insert((rnd(N), u)); // reciprocal-ish
        }
    }
    for v in 0..N {
        edges.insert((HUB, v)); // a hub with 3,000 out-neighbors: two morsels
        if v % 50 == 0 {
            edges.insert((v, HUB)); // and 60 in-neighbors
        }
    }
    for s in [HUB, 0, 11] {
        edges.insert((s, s)); // self-loops, including on the hub
    }
    let mut out = vec![Vec::new(); N as usize];
    let mut inn = vec![Vec::new(); N as usize];
    for &(u, v) in &edges {
        out[u as usize].push(v);
        inn[v as usize].push(u);
    }
    for l in inn.iter_mut() {
        l.sort_unstable();
    }
    write(&dir, "out", &out);
    write(&dir, "in", &inn);
    (dir, out, inn)
}

/// Every row of the query, by definition: (values, direction of each hop).
fn naive_rows(out: &[Vec<u32>], inn: &[Vec<u32>], q: &Query, a: u32) -> Vec<Vec<u32>> {
    let list = |d: Dir, u: u32| {
        if d == Dir::Out {
            &out[u as usize]
        } else {
            &inn[u as usize]
        }
    };
    let followers = |u: u32| inn[u as usize].len() as u64;
    let mut rows = Vec::new();
    let mut stack: Vec<(Vec<u32>, Vec<Dir>)> = vec![(vec![a], vec![])];
    while let Some((vals, dirs)) = stack.pop() {
        let k = vals.len() - 1;
        if k == q.hops.len() {
            rows.push(vals);
            continue;
        }
        let from = if q.star { a } else { vals[k] };
        let mut next = Vec::new();
        for &d in &q.hops[k] {
            for &v in list(d, from) {
                if k == 0 && q.b_followers_below.is_some_and(|t| followers(v) >= t) {
                    continue;
                }
                if q.unique && k == 1 {
                    let e1 = if dirs[0] == Dir::Out {
                        (a, vals[1])
                    } else {
                        (vals[1], a)
                    };
                    let e2 = if d == Dir::Out {
                        (vals[1], v)
                    } else {
                        (v, vals[1])
                    };
                    if e1 == e2 {
                        continue;
                    }
                }
                let (mut nv, mut nd) = (vals.clone(), dirs.clone());
                nv.push(v);
                nd.push(d);
                next.push((nv, nd));
            }
        }
        // Depth-first in list order, like both engines.
        stack.extend(next.into_iter().rev());
    }
    rows
}

fn naive(out: &[Vec<u32>], inn: &[Vec<u32>], q: &Query, a: u32) -> Output {
    let rows = naive_rows(out, inn, q, a);
    let last = |r: &Vec<u32>| *r.last().unwrap();
    match q.agg {
        Agg::Count => Output::Value(rows.len() as u64),
        Agg::Sum => Output::Value(
            rows.iter()
                .map(|r| inn[last(r) as usize].len() as u64)
                .sum(),
        ),
        Agg::Distinct => Output::Value(rows.iter().map(last).collect::<BTreeSet<_>>().len() as u64),
        Agg::TopK => {
            let mut c: HashMap<u32, u64> = HashMap::new();
            for r in &rows {
                *c.entry(last(r)).or_default() += 1;
            }
            let mut t: Vec<(u32, u64)> = c.into_iter().collect();
            t.sort_unstable_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            t.truncate(10);
            Output::TopK(t)
        }
        Agg::Limit(n) => {
            let mut checksum = 0u64;
            let taken = rows.iter().take(n as usize);
            let count = taken.len() as u64;
            for r in rows.iter().take(n as usize) {
                for &v in r {
                    checksum = checksum.wrapping_mul(31).wrapping_add(u64::from(v));
                }
            }
            Output::Limit {
                rows: count,
                checksum,
            }
        }
    }
}

#[test]
fn both_modes_match_naive_enumeration() {
    let (dir, out, inn) = graph();
    let g = Graph::open(&dir).unwrap();
    let mut cases = 0;
    for hops in [
        "out",
        "out,out",
        "out,in",
        "in,in",
        "both,both",
        "out,out,out",
        "both,in,out",
    ] {
        for agg in [
            Agg::Count,
            Agg::Sum,
            Agg::Distinct,
            Agg::TopK,
            Agg::Limit(5000),
        ] {
            for (unique, star, filter) in [
                (false, false, None),
                (true, false, None),
                (false, true, None),
                (false, false, Some(3)),
                (true, false, Some(3)),
            ] {
                let q = Query {
                    hops: parse_hops(hops).unwrap(),
                    agg,
                    unique,
                    b_followers_below: filter,
                    star,
                };
                if q.check().is_err() {
                    continue;
                }
                for a in [HUB, 0, 11, 1234] {
                    let want = naive(&out, &inn, &q, a);
                    for mode in [Mode::Flat, Mode::Factorized] {
                        let got = query::run(&g, &q, a, mode);
                        assert_eq!(
                            got, want,
                            "{hops} {agg:?} unique={unique} star={star} filter={filter:?} from {a} {mode:?}"
                        );
                    }
                    cases += 1;
                }
            }
        }
    }
    assert!(cases > 150, "{cases} cases");
    fs::remove_dir_all(dir).unwrap();
}
