//! Direction-optimizing BFS (Beamer et al.; GAPBS's heuristic, α = 15, β = 18): top-down steps
//! push from a frontier queue over `out`; bottom-up steps let unvisited nodes pull over `in`
//! from a frontier bitmap.

use super::MORSEL;
use crate::graph::Graph;
use rayon::prelude::*;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

const ALPHA: u64 = 15;
const BETA: u64 = 18;
pub const UNREACHED: u32 = u32::MAX;

struct Bitmap(Vec<AtomicU64>);

impl Bitmap {
    fn new(n: usize) -> Self {
        Self((0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }
    fn set(&self, i: u32) {
        self.0[i as usize / 64].fetch_or(1 << (i % 64), Relaxed);
    }
    fn get(&self, i: u32) -> bool {
        self.0[i as usize / 64].load(Relaxed) & (1 << (i % 64)) != 0
    }
    fn to_queue(&self) -> Vec<u32> {
        self.0
            .par_iter()
            .enumerate()
            .flat_map_iter(|(w, bits)| {
                let mut b = bits.load(Relaxed);
                std::iter::from_fn(move || {
                    (b != 0).then(|| {
                        let t = b.trailing_zeros();
                        b &= b - 1;
                        (w * 64) as u32 + t
                    })
                })
            })
            .collect()
    }
}

/// Distances from `src` (build IDs), UNREACHED where unreachable.
pub fn run(g: &Graph, src: u32) -> Vec<u32> {
    let n = g.n as usize;
    let (out, inp) = (&g.out, g.in_part());
    let dist: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(UNREACHED)).collect();
    dist[src as usize].store(0, Relaxed);
    let mut frontier = vec![src];
    let mut level = 0u32;
    let mut edges_to_check = out.entries();
    let mut scout = out.degree(src) as u64;
    while !frontier.is_empty() {
        if scout > edges_to_check / ALPHA {
            let mut front = Bitmap::new(n);
            frontier.iter().for_each(|&u| front.set(u));
            let mut awake = frontier.len() as u64;
            loop {
                let old = awake;
                let next = Bitmap::new(n);
                awake = (0..n.div_ceil(MORSEL))
                    .into_par_iter()
                    .map_init(
                        || inp.cursor(),
                        |cur, m| {
                            let (lo, hi) = (m * MORSEL, ((m + 1) * MORSEL).min(n));
                            let mut found = 0u64;
                            cur.for_each(lo as u32, hi as u32, |v, l| {
                                if dist[v as usize].load(Relaxed) == UNREACHED
                                    && l.iter().any(|&u| front.get(u))
                                {
                                    dist[v as usize].store(level + 1, Relaxed);
                                    next.set(v);
                                    found += 1;
                                }
                            });
                            found
                        },
                    )
                    .sum();
                level += 1;
                front = next;
                if awake == 0 || !(awake >= old || awake > n as u64 / BETA) {
                    break;
                }
            }
            frontier = front.to_queue();
            scout = 1;
        } else {
            edges_to_check = edges_to_check.saturating_sub(scout);
            let next_level = level + 1;
            let parts: Vec<(Vec<u32>, u64)> = frontier
                .par_chunks(256)
                .map_init(
                    || out.cursor(),
                    |cur, chunk| {
                        let (mut next, mut sc) = (Vec::new(), 0u64);
                        for &u in chunk {
                            for &v in cur.neighbors(u) {
                                if dist[v as usize].load(Relaxed) == UNREACHED
                                    && dist[v as usize]
                                        .compare_exchange(UNREACHED, next_level, Relaxed, Relaxed)
                                        .is_ok()
                                {
                                    next.push(v);
                                    sc += out.degree(v) as u64;
                                }
                            }
                        }
                        (next, sc)
                    },
                )
                .collect();
            scout = parts.iter().map(|p| p.1).sum();
            frontier = parts.into_iter().flat_map(|p| p.0).collect();
            level = next_level;
        }
    }
    dist.into_iter().map(AtomicU32::into_inner).collect()
}
