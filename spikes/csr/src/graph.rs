//! A built graph directory: its partitions, metadata, and the node permutation of a reordered
//! build (results are always reported in the input's original IDs).

use crate::store::{Encoding, Io, Partition};
use rayon::prelude::*;
use serde_json::Value;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Graph {
    pub n: u32,
    pub directed: bool,
    /// `out` for a directed graph, `both` for an undirected one.
    pub out: Partition,
    /// `in` for a directed graph.
    pub inn: Option<Partition>,
    /// Original ID of each node, for a reordered build.
    pub old_of_new: Option<Vec<u32>>,
    pub meta: Value,
}

pub fn read_u32s(path: &Path) -> io::Result<Vec<u32>> {
    let bytes = fs::read(path)?;
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect())
}

pub fn write_u32s(path: &Path, v: &[u32]) -> io::Result<()> {
    fs::write(
        path,
        v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>(),
    )
}

impl Graph {
    pub fn open(dir: &Path, io: &Io, encoding: Encoding) -> io::Result<Self> {
        let meta: Value = serde_json::from_slice(&fs::read(dir.join("meta.json"))?)?;
        let directed = meta["directed"].as_bool().expect("meta.json: directed");
        let out = Partition::open(dir, if directed { "out" } else { "both" }, io, encoding)?;
        let inn = if directed {
            Some(Partition::open(dir, "in", io, encoding)?)
        } else {
            None
        };
        let perm = dir.join("old_of_new.u32");
        let old_of_new = if perm.exists() {
            Some(read_u32s(&perm)?)
        } else {
            None
        };
        Ok(Self {
            n: out.n,
            directed,
            out,
            inn,
            old_of_new,
            meta,
        })
    }

    /// In-neighbors: the `in` partition, or `both` for an undirected graph.
    pub fn in_part(&self) -> &Partition {
        self.inn.as_ref().unwrap_or(&self.out)
    }

    pub fn orig(&self, u: u32) -> u32 {
        self.old_of_new.as_ref().map_or(u, |p| p[u as usize])
    }

    /// The node that has original ID `old`.
    pub fn node_of_orig(&self, old: u32) -> u32 {
        match &self.old_of_new {
            None => old,
            Some(p) => p.iter().position(|&x| x == old).expect("unknown node") as u32,
        }
    }

    /// Reindexes a per-node vector from build order to original-ID order.
    pub fn to_orig<T: Copy + Send + Sync + Default>(&self, v: Vec<T>) -> Vec<T> {
        match &self.old_of_new {
            None => v,
            Some(p) => {
                let mut out = vec![T::default(); v.len()];
                for (new, &old) in p.iter().enumerate() {
                    out[old as usize] = v[new];
                }
                out
            }
        }
    }
}

/// Degree order: total degree descending, ties by ID. Returns new_of_old.
pub fn degree_order(g: &Graph) -> Vec<u32> {
    let n = g.n as usize;
    let deg: Vec<u64> = (0..g.n)
        .into_par_iter()
        .map(|u| g.out.degree(u) as u64 + g.inn.as_ref().map_or(0, |p| p.degree(u) as u64))
        .collect();
    let mut order: Vec<u32> = (0..g.n).collect();
    order.par_sort_unstable_by_key(|&u| (std::cmp::Reverse(deg[u as usize]), u));
    invert(&order, n)
}

/// BFS order over the undirected view, from the highest-degree node; unreached nodes start new
/// searches in degree order. Returns new_of_old.
pub fn bfs_order(g: &Graph) -> Vec<u32> {
    let n = g.n as usize;
    let by_degree = invert_back(&degree_order(g));
    let seen: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(0)).collect();
    let mut order = Vec::with_capacity(n);
    let (mut co, mut ci) = (g.out.cursor(), g.inn.as_ref().map(|p| p.cursor()));
    let mut head = 0;
    for &root in &by_degree {
        if seen[root as usize].swap(1, Ordering::Relaxed) == 1 {
            continue;
        }
        order.push(root);
        while head < order.len() {
            let u = order[head];
            head += 1;
            for &v in co.neighbors(u) {
                if seen[v as usize].swap(1, Ordering::Relaxed) == 0 {
                    order.push(v);
                }
            }
            if let Some(ci) = ci.as_mut() {
                for &v in ci.neighbors(u) {
                    if seen[v as usize].swap(1, Ordering::Relaxed) == 0 {
                        order.push(v);
                    }
                }
            }
        }
    }
    invert(&order, n)
}

/// order[new] = old  ->  new_of_old[old] = new
fn invert(order: &[u32], n: usize) -> Vec<u32> {
    let mut new_of_old = vec![0u32; n];
    for (new, &old) in order.iter().enumerate() {
        new_of_old[old as usize] = new as u32;
    }
    new_of_old
}

fn invert_back(new_of_old: &[u32]) -> Vec<u32> {
    invert(new_of_old, new_of_old.len())
}
