//! Weakly connected components with Afforest (Sutton et al.; GAPBS's `cc`): link two sampled
//! neighbors per node, find the dominant component by sampling, then process the remaining
//! edges of nodes outside it (for a directed graph, also their in-edges).

use super::MORSEL;
use crate::graph::Graph;
use rayon::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const ROUNDS: usize = 2;

fn link(comp: &[AtomicU32], u: u32, v: u32) {
    let mut p1 = comp[u as usize].load(Relaxed);
    let mut p2 = comp[v as usize].load(Relaxed);
    while p1 != p2 {
        let (high, low) = (p1.max(p2), p1.min(p2));
        let p_high = comp[high as usize].load(Relaxed);
        if p_high == low
            || (p_high == high
                && comp[high as usize]
                    .compare_exchange(high, low, Relaxed, Relaxed)
                    .is_ok())
        {
            break;
        }
        p1 = comp[comp[high as usize].load(Relaxed) as usize].load(Relaxed);
        p2 = comp[low as usize].load(Relaxed);
    }
}

fn compress(comp: &[AtomicU32]) {
    comp.par_iter().with_min_len(MORSEL).for_each(|c| {
        let mut x = c.load(Relaxed);
        loop {
            let y = comp[x as usize].load(Relaxed);
            if y == x {
                break;
            }
            x = y;
        }
        c.store(x, Relaxed);
    });
}

fn morsels(n: usize) -> impl ParallelIterator<Item = (u32, u32)> {
    (0..n.div_ceil(MORSEL))
        .into_par_iter()
        .map(move |m| ((m * MORSEL) as u32, ((m + 1) * MORSEL).min(n) as u32))
}

/// Component root of every node (build IDs).
pub fn run(g: &Graph) -> Vec<u32> {
    let n = g.n as usize;
    let comp: Vec<AtomicU32> = (0..n as u32).map(AtomicU32::new).collect();
    for r in 0..ROUNDS {
        morsels(n).for_each_init(
            || g.out.cursor(),
            |cur, (lo, hi)| {
                cur.for_each(lo, hi, |u, l| {
                    if let Some(&v) = l.get(r) {
                        link(&comp, u, v);
                    }
                })
            },
        );
        compress(&comp);
    }
    // The most frequent component in a fixed sample (deterministic xorshift).
    let mut counts = std::collections::HashMap::new();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..1024.min(n) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *counts
            .entry(comp[(x % n as u64) as usize].load(Relaxed))
            .or_insert(0u32) += 1;
    }
    let big = counts
        .into_iter()
        .max_by_key(|&(c, k)| (k, std::cmp::Reverse(c)))
        .map_or(u32::MAX, |(c, _)| c);
    morsels(n).for_each_init(
        || (g.out.cursor(), g.inn.as_ref().map(|p| p.cursor())),
        |(co, ci), (lo, hi)| {
            co.for_each(lo, hi, |u, l| {
                if comp[u as usize].load(Relaxed) != big {
                    for &v in l.iter().skip(ROUNDS) {
                        link(&comp, u, v);
                    }
                }
            });
            if let Some(ci) = ci {
                ci.for_each(lo, hi, |u, l| {
                    if comp[u as usize].load(Relaxed) != big {
                        for &v in l {
                            link(&comp, u, v);
                        }
                    }
                });
            }
        },
    );
    compress(&comp);
    comp.into_iter().map(AtomicU32::into_inner).collect()
}

/// Canonical labels in original-ID order: each node's label is the smallest original ID in its
/// component, so two correct runs agree exactly whatever their node order.
pub fn canonical_labels(g: &Graph, roots: &[u32]) -> Vec<u32> {
    let n = roots.len();
    let min_orig: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(u32::MAX)).collect();
    (0..n as u32).into_par_iter().for_each(|u| {
        min_orig[roots[u as usize] as usize].fetch_min(g.orig(u), Relaxed);
    });
    let labels: Vec<u32> = (0..n)
        .into_par_iter()
        .map(|u| min_orig[roots[u] as usize].load(Relaxed))
        .collect();
    g.to_orig(labels)
}
