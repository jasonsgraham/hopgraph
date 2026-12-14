//! Path and star queries from one bound source, run factorized or flat over the same morsels.
//!
//! A query is `(a)-[h1]-(b)-[h2]-(c)…` (each hop over `out`, `in`, or both lists), optionally
//! with a filter on `b`, relationship uniqueness (2 hops only), or the star `(b)-[h1]-(a)-[h2]-(c)`,
//! and one aggregate over the last variable. The source's first list is split into morsels of
//! 2,048 entries (degree-aware splitting of a supernode), run in parallel.

use crate::csr::{Dir, Graph};
use crate::fact::Batch;
use crate::flat::{self, Chunk, Hop, PathPattern, Sink};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const MORSEL: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Flat,
    Factorized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agg {
    /// `count(*)`
    Count,
    /// `sum(last.followers)`
    Sum,
    /// `count(DISTINCT last)`
    Distinct,
    /// `last, count(*) ORDER BY count DESC LIMIT 10`
    TopK,
    /// `RETURN * LIMIT n`: the rows' wrapping sum of values, as a checksum
    Limit(u64),
}

pub struct Query {
    pub hops: Vec<Vec<Dir>>,
    pub agg: Agg,
    pub unique: bool,
    /// Keep only `b` with fewer followers than this.
    pub b_followers_below: Option<u64>,
    pub star: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Value(u64),
    TopK(Vec<(u32, u64)>),
    Limit { rows: u64, checksum: u64 },
}

impl Query {
    pub fn check(&self) -> Result<(), String> {
        if self.hops.is_empty() {
            return Err("a query needs at least one hop".into());
        }
        if self.unique && (self.hops.len() != 2 || self.star || self.agg != Agg::Count) {
            return Err("relationship uniqueness is implemented for 2-hop path counts".into());
        }
        if self.star && (self.hops.len() != 2 || self.b_followers_below.is_some()) {
            return Err("a star has exactly two unfiltered hops".into());
        }
        if self.b_followers_below.is_some() && self.hops.len() < 2 {
            return Err("the b filter needs a hop after b".into());
        }
        Ok(())
    }

    /// Morsels of the source's first hop: (direction, slice of its list).
    fn morsels<'g>(&self, g: &'g Graph, a: u32) -> Vec<(Dir, &'g [u32])> {
        self.hops[0]
            .iter()
            .flat_map(|&d| g.part(d).list(a).chunks(MORSEL).map(move |c| (d, c)))
            .collect()
    }
}

/// Shared aggregate state, identical in both modes.
struct State {
    count: AtomicU64,
    bits: Vec<AtomicU64>,
    counts: Vec<AtomicU32>,
}

impl State {
    fn new(g: &Graph, agg: Agg) -> Self {
        let n = g.nodes as usize;
        Self {
            count: AtomicU64::new(0),
            bits: match agg {
                Agg::Distinct => (0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
                _ => Vec::new(),
            },
            counts: match agg {
                Agg::TopK => (0..n).map(|_| AtomicU32::new(0)).collect(),
                _ => Vec::new(),
            },
        }
    }

    fn add(&self, g: &Graph, agg: Agg, v: u32, w: u64) {
        match agg {
            Agg::Count => {
                self.count.fetch_add(w, Ordering::Relaxed);
            }
            Agg::Sum => {
                self.count.fetch_add(g.followers(v) * w, Ordering::Relaxed);
            }
            Agg::Distinct => {
                self.bits[v as usize / 64].fetch_or(1 << (v % 64), Ordering::Relaxed);
            }
            Agg::TopK => {
                self.counts[v as usize].fetch_add(w as u32, Ordering::Relaxed);
            }
            Agg::Limit(_) => unreachable!(),
        }
    }

    fn finish(self, agg: Agg) -> Output {
        match agg {
            Agg::Count | Agg::Sum => Output::Value(self.count.into_inner()),
            Agg::Distinct => Output::Value(
                self.bits
                    .into_iter()
                    .map(|b| u64::from(b.into_inner().count_ones()))
                    .sum(),
            ),
            Agg::TopK => {
                let counts: Vec<u32> = self.counts.into_iter().map(AtomicU32::into_inner).collect();
                let mut top: Vec<(u32, u64)> = counts
                    .par_iter()
                    .enumerate()
                    .filter(|(_, c)| **c > 0)
                    .map(|(v, &c)| (v as u32, u64::from(c)))
                    .collect();
                top.sort_unstable_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
                top.truncate(10);
                Output::TopK(top)
            }
            Agg::Limit(_) => unreachable!(),
        }
    }
}

pub fn run(g: &Graph, q: &Query, a: u32, mode: Mode) -> Output {
    let morsels = q.morsels(g, a);
    if let Agg::Limit(n) = q.agg {
        // In order, one morsel at a time, stopping at n rows.
        let mut lim = LimitSink {
            left: n,
            rows: 0,
            checksum: 0,
        };
        for &(d, slice) in &morsels {
            let go = match mode {
                Mode::Flat => flat_morsel(g, q, a, d, slice, &mut lim),
                Mode::Factorized => {
                    let b = batch(g, q, a, slice);
                    b.flatten(&mut |row: &[u32]| lim.row(row));
                    lim.left > 0
                }
            };
            if !go {
                break;
            }
        }
        return Output::Limit {
            rows: lim.rows,
            checksum: lim.checksum,
        };
    }
    let state = State::new(g, q.agg);
    morsels
        .par_iter()
        .with_max_len(1)
        .for_each(|&(d, slice)| match mode {
            Mode::Flat => {
                let mut s = AggSink {
                    g,
                    agg: q.agg,
                    state: &state,
                    local: 0,
                };
                flat_morsel(g, q, a, d, slice, &mut s);
                state.count.fetch_add(s.local, Ordering::Relaxed);
            }
            Mode::Factorized => factorized_morsel(g, q, a, d, slice, &state),
        });
    state.finish(q.agg)
}

/// The factorized batch for one morsel: root `a`, `b` the morsel's slice, then implicit groups.
fn batch<'g>(g: &'g Graph, q: &Query, a: u32, slice: &'g [u32]) -> Batch<'g> {
    let mut b = Batch::root(g, Cow::Owned(vec![a]));
    let mut last = b.expand_slice(0, slice);
    if let Some(t) = q.b_followers_below {
        b.filter(last, |v| g.followers(v) < t);
    }
    if q.star {
        b.expand(0, &q.hops[1]);
    } else {
        for h in &q.hops[1..] {
            last = b.expand(last, h);
        }
    }
    b
}

fn factorized_morsel(g: &Graph, q: &Query, a: u32, d: Dir, slice: &[u32], state: &State) {
    let b = batch(g, q, a, slice);
    match q.agg {
        Agg::Count => {
            let mut n = b.count();
            if q.unique {
                // Relationship uniqueness, kept factorized: each b row loses exactly the c rows that
                // reuse its own edge, found by binary search in b's lists instead of enumerating c.
                for &v in b.values(1) {
                    for &d2 in &q.hops[1] {
                        let reuses = d2 == d.reverse() || v == a;
                        if reuses {
                            n -= g.part(d2).count_of(v, a);
                        }
                    }
                }
            }
            state.count.fetch_add(n, Ordering::Relaxed);
        }
        Agg::Sum => {
            // Accumulated per morsel, like the flat sink: one shared update per morsel.
            let mut s = 0u64;
            let target = b.groups.len() - 1;
            b.weighted(target, &mut |vs, w| {
                s += vs.iter().map(|&v| g.followers(v)).sum::<u64>() * w;
            });
            state.count.fetch_add(s, Ordering::Relaxed);
        }
        agg => {
            let target = b.groups.len() - 1;
            b.weighted(target, &mut |vs, w| {
                for &v in vs {
                    state.add(g, agg, v, w);
                }
            });
        }
    }
}

fn flat_morsel(g: &Graph, q: &Query, a: u32, d: Dir, slice: &[u32], sink: &mut impl Sink) -> bool {
    if q.star {
        return flat::run_star(g, a, slice, &q.hops[1], sink);
    }
    let threshold = q.b_followers_below;
    let b_filter = move |v: u32| threshold.is_none_or(|t| g.followers(v) < t);
    let hops = q
        .hops
        .iter()
        .enumerate()
        .map(|(i, dirs)| Hop {
            dirs: dirs.clone(),
            filter: (i == 0 && threshold.is_some())
                .then_some(&b_filter as &(dyn Fn(u32) -> bool + Sync)),
        })
        .collect();
    let p = PathPattern {
        hops,
        unique: q.unique,
    };
    flat::run_path(g, &p, a, slice, d, sink)
}

/// Aggregates flat chunks: every row of the chunk, reading the last column.
struct AggSink<'a> {
    g: &'a Graph,
    agg: Agg,
    state: &'a State,
    /// Count and sum accumulate locally, flushed once per morsel.
    local: u64,
}

impl Sink for AggSink<'_> {
    fn consume(&mut self, chunk: &Chunk) -> bool {
        let last = &chunk.cols[chunk.cols.len() - 1][..chunk.len];
        match self.agg {
            Agg::Count => self.local += chunk.len as u64,
            Agg::Sum => self.local += last.iter().map(|&v| self.g.followers(v)).sum::<u64>(),
            agg => {
                for &v in last {
                    self.state.add(self.g, agg, v, 1);
                }
            }
        }
        true
    }
}

struct LimitSink {
    left: u64,
    rows: u64,
    checksum: u64,
}

impl LimitSink {
    fn row(&mut self, row: &[u32]) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.rows += 1;
        for &v in row {
            self.checksum = self.checksum.wrapping_mul(31).wrapping_add(u64::from(v));
        }
        self.left > 0
    }
}

impl Sink for LimitSink {
    fn consume(&mut self, chunk: &Chunk) -> bool {
        for r in 0..chunk.len {
            let row: Vec<u32> = chunk.cols.iter().map(|c| c[r]).collect();
            if !self.row(&row) {
                return false;
            }
        }
        true
    }
}
