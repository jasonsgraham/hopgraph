//! Triangle count on the simple undirected view (both directions merged, duplicates and
//! self-loops dropped): orient each edge toward the endpoint of higher (degree, ID), then sum
//! |N+(u) ∩ N+(v)| over oriented edges (u, v), with sorted-list merges.

use super::{MORSEL, SyncPtr};
use crate::graph::Graph;
use crate::store::Cursor;
use rayon::prelude::*;
use std::time::Instant;

pub struct Output {
    pub triangles: u64,
    pub undirected_edges: u64,
    pub prepare_s: f64,
}

/// u's simple undirected neighbors: sorted union of out(u) and in(u), without u or duplicates.
fn simple(u: u32, co: &mut Cursor, ci: Option<&mut Cursor>, out: &mut Vec<u32>) {
    out.clear();
    let a = co.neighbors(u);
    match ci {
        None => out.extend_from_slice(a),
        Some(ci) => {
            let b = ci.neighbors(u);
            let (mut i, mut j) = (0, 0);
            while i < a.len() || j < b.len() {
                let x = if j == b.len() || (i < a.len() && a[i] <= b[j]) {
                    i += 1;
                    a[i - 1]
                } else {
                    j += 1;
                    b[j - 1]
                };
                out.push(x);
            }
        }
    }
    out.dedup();
    out.retain(|&v| v != u);
}

fn intersect(a: &[u32], b: &[u32]) -> u64 {
    let (mut i, mut j, mut c) = (0, 0, 0u64);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                c += 1;
                i += 1;
                j += 1;
            }
        }
    }
    c
}

// `u` is the node: it indexes offsets, degrees, and the output together.
#[allow(clippy::needless_range_loop)]
pub fn run(g: &Graph) -> Output {
    let t = Instant::now();
    let n = g.n as usize;
    let cursors = || {
        (
            g.out.cursor(),
            g.inn.as_ref().map(|p| p.cursor()),
            Vec::new(),
        )
    };
    let morsels = || {
        (0..n.div_ceil(MORSEL))
            .into_par_iter()
            .map(|m| (m * MORSEL, ((m + 1) * MORSEL).min(n)))
    };

    // Pass 1: simple degrees. Pass 2: oriented degrees. Pass 3: oriented lists.
    let mut deg = vec![0u32; n];
    let dp = SyncPtr(deg.as_mut_ptr());
    morsels().for_each_init(cursors, |(co, ci, buf), (lo, hi)| {
        for u in lo..hi {
            simple(u as u32, co, ci.as_mut(), buf);
            // SAFETY: morsels are disjoint, so each index is written by one thread.
            unsafe { *dp.get().add(u) = buf.len() as u32 };
        }
    });
    let rank = |u: u32| (deg[u as usize], u);
    let mut odeg = vec![0u64; n + 1];
    let op = SyncPtr(odeg.as_mut_ptr());
    morsels().for_each_init(cursors, |(co, ci, buf), (lo, hi)| {
        for u in lo..hi {
            simple(u as u32, co, ci.as_mut(), buf);
            let k = buf.iter().filter(|&&v| rank(v) > rank(u as u32)).count();
            // SAFETY: disjoint morsels, as above.
            unsafe { *op.get().add(u + 1) = k as u64 };
        }
    });
    for u in 0..n {
        odeg[u + 1] += odeg[u];
    }
    let offs = odeg;
    let total = offs[n] as usize;
    let mut nbrs = vec![0u32; total];
    let np = SyncPtr(nbrs.as_mut_ptr());
    morsels().for_each_init(cursors, |(co, ci, buf), (lo, hi)| {
        for u in lo..hi {
            simple(u as u32, co, ci.as_mut(), buf);
            for (at, &v) in
                (offs[u] as usize..).zip(buf.iter().filter(|&&v| rank(v) > rank(u as u32)))
            {
                // SAFETY: node u owns nbrs[offs[u]..offs[u + 1]], and morsels are disjoint.
                unsafe { *np.get().add(at) = v };
            }
        }
    });
    let prepare_s = t.elapsed().as_secs_f64();
    let list = |u: u32| &nbrs[offs[u as usize] as usize..offs[u as usize + 1] as usize];
    let triangles = (0..g.n)
        .into_par_iter()
        .with_min_len(64)
        .map(|u| {
            list(u)
                .iter()
                .map(|&v| intersect(list(u), list(v)))
                .sum::<u64>()
        })
        .sum();
    Output {
        triangles,
        undirected_edges: total as u64,
        prepare_s,
    }
}
