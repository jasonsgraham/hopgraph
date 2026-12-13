//! Pull PageRank, fixed iterations: pr'(u) = (1 - d)/n + d · Σ_{v ∈ in(u)} pr(v)/outdeg(v).
//! Dangling nodes' mass is not redistributed (NetworKit's default, and GAPBS's).

use super::MORSEL;
use crate::graph::Graph;
use rayon::prelude::*;
use std::time::Instant;

pub struct Output {
    pub scores: Vec<f64>,
    pub prepare_s: f64,
}

pub fn run(g: &Graph, iters: u32, damping: f64, decoded_cache: bool) -> Output {
    let t = Instant::now();
    let n = g.n as usize;
    let inp = g.in_part();
    let outdeg: Vec<u32> = (0..g.n).into_par_iter().map(|u| g.out.degree(u)).collect();
    // The decoded cache (§4.5): decode the in-partition once, reuse it every iteration.
    let decoded = decoded_cache.then(|| inp.decode_all());
    let offs = inp.offsets();
    let prepare_s = t.elapsed().as_secs_f64();

    let base = (1.0 - damping) / n as f64;
    let mut pr = vec![1.0 / n as f64; n];
    let mut next = vec![0.0f64; n];
    let mut contrib = vec![0.0f64; n];
    for _ in 0..iters {
        contrib
            .par_iter_mut()
            .zip(&pr)
            .zip(&outdeg)
            .for_each(|((c, &p), &d)| *c = if d > 0 { p / d as f64 } else { 0.0 });
        let contrib = &contrib;
        match &decoded {
            Some(nb) => next
                .par_iter_mut()
                .enumerate()
                .with_min_len(MORSEL)
                .for_each(|(u, x)| {
                    let l = &nb[offs[u] as usize..offs[u + 1] as usize];
                    *x = base + damping * l.iter().map(|&v| contrib[v as usize]).sum::<f64>();
                }),
            None => next.par_chunks_mut(MORSEL).enumerate().for_each_init(
                || inp.cursor(),
                |cur, (ci, chunk)| {
                    let lo = ci * MORSEL;
                    cur.for_each(lo as u32, (lo + chunk.len()) as u32, |u, l| {
                        chunk[u as usize - lo] =
                            base + damping * l.iter().map(|&v| contrib[v as usize]).sum::<f64>();
                    });
                },
            ),
        }
        std::mem::swap(&mut pr, &mut next);
    }
    Output {
        scores: pr,
        prepare_s,
    }
}
