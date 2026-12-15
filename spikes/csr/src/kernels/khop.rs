//! Random k-hop expansion (M0-36): independent queries from random sources, the point-lookup
//! access pattern of graph queries. Hop h reads the neighbor lists of every distinct node reached
//! at hop h - 1, and every hop reads each list's IDs (it sums them), so lists are really read in
//! every I/O mode. Entries read and the ID sum must be the same for every reader.

use crate::graph::Graph;
use rayon::prelude::*;
use std::io;
use std::time::Instant;

pub struct Output {
    /// Entries read, summed over the queries.
    pub entries: u64,
    /// Wrapping sum of the original IDs of every entry read.
    pub id_sum: u64,
    /// Seconds per query, in query order.
    pub latencies_s: Vec<f64>,
}

/// `count` sources drawn uniformly from `0..n` with splitmix64, the same for every run with the
/// same seed.
pub fn sources(n: u32, count: usize, seed: u64) -> Vec<u32> {
    let mut x = seed;
    (0..count)
        .map(|_| {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) % u64::from(n)) as u32
        })
        .collect()
}

/// Runs the queries in parallel, one query per task. `both` follows in-edges too (directed
/// graphs); `prefetch` asks for each hop's lists before reading them. Under `Io::Uring` each
/// hop's lists are read as one batch instead.
pub fn run(
    g: &Graph,
    sources: &[u32],
    hops: u32,
    both: bool,
    prefetch: bool,
) -> io::Result<Output> {
    let parts: Vec<_> = std::iter::once(&g.out)
        .chain(g.inn.as_ref().filter(|_| both))
        .collect();
    let ids = |l: &[u32]| -> u64 {
        match &g.old_of_new {
            None => l.iter().map(|&v| u64::from(v)).sum(),
            Some(p) => l.iter().map(|&v| u64::from(p[v as usize])).sum(),
        }
    };
    let results: Vec<(f64, u64, u64)> = sources
        .par_iter()
        .with_max_len(1)
        .map_init(
            || parts.iter().map(|p| p.cursor()).collect::<Vec<_>>(),
            |cursors, &s| -> io::Result<(f64, u64, u64)> {
                let t = Instant::now();
                let mut frontier = vec![s];
                let (mut entries, mut id_sum) = (0u64, 0u64);
                for h in 1..=hops {
                    let last = h == hops;
                    if prefetch && frontier.len() > 1 {
                        for p in parts.iter().filter(|p| !p.batched()) {
                            p.prefetch(&frontier)?;
                        }
                    }
                    let mut next = Vec::new();
                    for (p, c) in parts.iter().zip(cursors.iter_mut()) {
                        let mut visit = |l: &[u32]| {
                            entries += l.len() as u64;
                            id_sum = id_sum.wrapping_add(ids(l));
                            if !last {
                                next.extend_from_slice(l);
                            }
                        };
                        if p.batched() {
                            p.for_lists(&frontier, visit)?;
                        } else {
                            for &v in &frontier {
                                visit(c.neighbors(v));
                            }
                        }
                    }
                    if !last {
                        next.sort_unstable();
                        next.dedup();
                        frontier = next;
                    }
                }
                Ok((t.elapsed().as_secs_f64(), entries, id_sum))
            },
        )
        .collect::<io::Result<_>>()?;
    Ok(Output {
        entries: results.iter().map(|r| r.1).sum(),
        id_sum: results.iter().fold(0, |a, r| a.wrapping_add(r.2)),
        latencies_s: results.iter().map(|r| r.0).collect(),
    })
}

/// The p-th percentile (0..=100) of unsorted samples, nearest rank.
pub fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut v = samples.to_vec();
    v.sort_unstable_by(f64::total_cmp);
    let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
    v[rank.clamp(1, v.len()) - 1]
}
