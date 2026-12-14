//! Read-only access to an M0-20 CSR build (spikes/csr), fixed-width encoding only: `<p>.offsets`
//! (u64 × (n + 1)) and `<p>.fixed` (u32 per entry), both mapped. Lists are sorted.

use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(not(target_endian = "little"))]
compile_error!("the CSR files are little-endian and read in place");

/// Which list of a node: its out-neighbors or its in-neighbors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Out,
    In,
}

impl Dir {
    pub fn reverse(self) -> Dir {
        match self {
            Dir::Out => Dir::In,
            Dir::In => Dir::Out,
        }
    }
}

pub struct Part {
    offsets: Option<Mmap>,
    nbrs: Option<Mmap>,
}

fn map(path: &Path) -> io::Result<Option<Mmap>> {
    let f = File::open(path)?;
    if f.metadata()?.len() == 0 {
        return Ok(None);
    }
    // SAFETY: build outputs are written once and never modified while mapped.
    Ok(Some(unsafe { Mmap::map(&f)? }))
}

fn slice<T>(m: &Option<Mmap>) -> &[T] {
    match m {
        // SAFETY: maps are page-aligned (so aligned for T) and hold whole little-endian Ts
        // (u32 or u64), valid for any bit pattern.
        Some(m) => unsafe {
            std::slice::from_raw_parts(m.as_ptr().cast::<T>(), m.len() / size_of::<T>())
        },
        None => &[],
    }
}

impl Part {
    pub fn open(dir: &Path, name: &str) -> io::Result<Self> {
        Ok(Self {
            offsets: map(&dir.join(format!("{name}.offsets")))?,
            nbrs: map(&dir.join(format!("{name}.fixed")))?,
        })
    }

    pub fn offsets(&self) -> &[u64] {
        slice(&self.offsets)
    }

    pub fn list(&self, u: u32) -> &[u32] {
        let o = self.offsets();
        &slice::<u32>(&self.nbrs)[o[u as usize] as usize..o[u as usize + 1] as usize]
    }

    pub fn degree(&self, u: u32) -> u64 {
        let o = self.offsets();
        o[u as usize + 1] - o[u as usize]
    }

    /// Occurrences of `v` in `u`'s sorted list.
    pub fn count_of(&self, u: u32, v: u32) -> u64 {
        let l = self.list(u);
        (l.partition_point(|&x| x <= v) - l.partition_point(|&x| x < v)) as u64
    }
}

/// A directed graph's two partitions. `nodes` is the node count.
pub struct Graph {
    pub out: Part,
    pub inn: Part,
    pub nodes: u32,
}

impl Graph {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let out = Part::open(dir, "out")?;
        let inn = Part::open(dir, "in")?;
        let nodes = (out.offsets().len() - 1) as u32;
        Ok(Self { out, inn, nodes })
    }

    pub fn part(&self, d: Dir) -> &Part {
        match d {
            Dir::Out => &self.out,
            Dir::In => &self.inn,
        }
    }

    /// The node property the queries read: its follower count (in-degree), from `in.offsets`.
    pub fn followers(&self, u: u32) -> u64 {
        self.inn.degree(u)
    }
}
