//! The kernels, each a job over a [`Domain`] that any scheduler can run.
//!
//! - [`Gather`]: one pull PageRank iteration's sums over in-neighbors, the bulk kernel of M0-20.
//!   A split node's parts add into its sum atomically.
//! - [`Apply`]: the rest of the iteration, a job over nodes without lists.
//! - [`TwoHop`]: every entry two hops from one source, over the frontier of its neighbors: the
//!   query-engine case, where a supernode's frontier holds other supernodes.
//! - [`Triangles`]: degree-ordered triangle count, whose work per entry is an intersection, so a
//!   morsel's weight is only a proxy for its cost.
//! - [`Noop`]: morsels that do nothing, for scheduling overhead.

use crate::csr::Part;
use crate::sched::Kernel;
use crate::task::{Domain, Task};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

fn load(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Relaxed))
}

fn add(a: &AtomicU64, x: f64) {
    let mut cur = a.load(Relaxed);
    while let Err(v) =
        a.compare_exchange_weak(cur, (f64::from_bits(cur) + x).to_bits(), Relaxed, Relaxed)
    {
        cur = v;
    }
}

/// PageRank state, as f64 bits.
pub struct Ranks {
    pub rank: Vec<AtomicU64>,
    pub contrib: Vec<AtomicU64>,
    pub next: Vec<AtomicU64>,
}

impl Ranks {
    /// Uniform ranks; `out` gives the out-degrees.
    pub fn new(out: &Part) -> Self {
        let n = out.nodes() as usize;
        let r = 1.0 / n as f64;
        let rank = (0..n).map(|_| AtomicU64::new(r.to_bits())).collect();
        let contrib = (0..n as u32)
            .into_par_iter()
            .map(|u| {
                let d = out.degree(u);
                AtomicU64::new(if d == 0 { 0.0 } else { r / d as f64 }.to_bits())
            })
            .collect();
        let next = (0..n).map(|_| AtomicU64::new(0)).collect();
        Ranks {
            rank,
            contrib,
            next,
        }
    }

    pub fn clear_next(&self) {
        self.next.par_iter().for_each(|x| x.store(0, Relaxed));
    }

    pub fn next_sum(&self) -> f64 {
        self.next.iter().map(load).sum()
    }
}

pub struct Gather<'g> {
    pub inn: &'g Part,
    pub ranks: &'g Ranks,
}

impl Kernel for Gather<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Lists(self.inn.offsets())
    }

    fn run(&self, t: Task) {
        let c = &self.ranks.contrib;
        for v in t.lo..t.hi {
            let s: f64 = t
                .slice(self.inn.list(v))
                .iter()
                .map(|&u| load(&c[u as usize]))
                .sum();
            let next = &self.ranks.next[v as usize];
            match t.part {
                None => next.store(s.to_bits(), Relaxed),
                Some(_) => add(next, s),
            }
        }
    }
}

pub struct Apply<'g> {
    pub out: &'g Part,
    pub ranks: &'g Ranks,
}

impl Kernel for Apply<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.out.nodes())
    }

    fn run(&self, t: Task) {
        let n = f64::from(self.out.nodes());
        let r = &self.ranks;
        for u in t.lo..t.hi {
            let i = u as usize;
            let rank = 0.15 / n + 0.85 * load(&r.next[i]);
            r.rank[i].store(rank.to_bits(), Relaxed);
            let d = self.out.degree(u);
            let c = if d == 0 { 0.0 } else { rank / d as f64 };
            r.contrib[i].store(c.to_bits(), Relaxed);
            r.next[i].store(0, Relaxed);
        }
    }
}

pub struct TwoHop<'g> {
    part: &'g Part,
    frontier: Vec<u32>,
    prefix: Vec<u64>,
    pub entries: AtomicU64,
    pub id_sum: AtomicU64,
}

impl<'g> TwoHop<'g> {
    pub fn new(part: &'g Part, source: u32) -> Self {
        let frontier = part.list(source).to_vec();
        let mut prefix = Vec::with_capacity(frontier.len() + 1);
        prefix.push(0);
        let mut acc = 0;
        for &u in &frontier {
            acc += part.degree(u);
            prefix.push(acc);
        }
        TwoHop {
            part,
            frontier,
            prefix,
            entries: AtomicU64::new(0),
            id_sum: AtomicU64::new(0),
        }
    }

    pub fn total(&self) -> u64 {
        *self.prefix.last().unwrap()
    }

    pub fn reset(&self) {
        self.entries.store(0, Relaxed);
        self.id_sum.store(0, Relaxed);
    }
}

impl Kernel for TwoHop<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Lists(&self.prefix)
    }

    fn run(&self, t: Task) {
        let (mut entries, mut sum) = (0u64, 0u64);
        for i in t.lo..t.hi {
            let l = t.slice(self.part.list(self.frontier[i as usize]));
            entries += l.len() as u64;
            sum = l.iter().fold(sum, |s, &w| s.wrapping_add(u64::from(w)));
        }
        self.entries.fetch_add(entries, Relaxed);
        self.id_sum.fetch_add(sum, Relaxed);
    }
}

pub struct Triangles {
    pub oriented: Part,
    pub count: AtomicU64,
}

impl Triangles {
    /// Orients the simple undirected view of `both` (duplicates and self-loops dropped) toward
    /// the endpoint of higher (degree, ID).
    pub fn new(both: &Part) -> Self {
        let n = both.nodes();
        let simple = |u: u32| {
            let l = both.list(u);
            l.iter()
                .enumerate()
                .filter(move |&(i, &v)| v != u && (i == 0 || l[i - 1] != v))
                .map(|(_, &v)| v)
        };
        let deg: Vec<u32> = (0..n)
            .into_par_iter()
            .map(|u| simple(u).count() as u32)
            .collect();
        let rank = |u: u32| (deg[u as usize], u);
        let keep = |u: u32| simple(u).filter(move |&v| rank(v) > rank(u));
        let odeg: Vec<u64> = (0..n)
            .into_par_iter()
            .map(|u| keep(u).count() as u64)
            .collect();
        let mut offsets = Vec::with_capacity(n as usize + 1);
        offsets.push(0u64);
        for d in &odeg {
            offsets.push(offsets.last().unwrap() + d);
        }
        let mut nbrs = vec![0u32; *offsets.last().unwrap() as usize];
        let mut lists = Vec::with_capacity(n as usize);
        let mut rest = &mut nbrs[..];
        for &d in &odeg {
            let (a, b) = rest.split_at_mut(d as usize);
            lists.push(a);
            rest = b;
        }
        lists.into_par_iter().enumerate().for_each(|(u, out)| {
            for (o, v) in out.iter_mut().zip(keep(u as u32)) {
                *o = v;
            }
        });
        Triangles {
            oriented: Part::from_vecs(offsets, nbrs),
            count: AtomicU64::new(0),
        }
    }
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

impl Kernel for Triangles {
    fn domain(&self) -> Domain<'_> {
        Domain::Lists(self.oriented.offsets())
    }

    fn run(&self, t: Task) {
        let g = &self.oriented;
        let mut c = 0;
        for u in t.lo..t.hi {
            let lu = g.list(u);
            c += t
                .slice(lu)
                .iter()
                .map(|&v| intersect(lu, g.list(v)))
                .sum::<u64>();
        }
        self.count.fetch_add(c, Relaxed);
    }
}

pub struct Noop(pub u32);

impl Kernel for Noop {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.0)
    }

    fn run(&self, t: Task) {
        std::hint::black_box(t);
    }
}
