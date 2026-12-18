//! Read-only access to one partition of an M0-20 CSR build (spikes/csr), fixed-width encoding
//! only: `<p>.offsets` (u64 × (n + 1)) and `<p>.fixed` (u32 per entry), both mapped. Lists are
//! sorted. Tests and the triangle count build partitions in memory instead.

use memmap2::Mmap;
use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(not(target_endian = "little"))]
compile_error!("the CSR files are little-endian and read in place");

enum Store<T> {
    Map(Option<Mmap>),
    Vec(Vec<T>),
}

impl<T: Copy> Store<T> {
    fn map(path: &Path) -> io::Result<Self> {
        let f = File::open(path)?;
        if f.metadata()?.len() == 0 {
            return Ok(Store::Map(None));
        }
        // SAFETY: build outputs are written once and never modified while mapped.
        Ok(Store::Map(Some(unsafe { Mmap::map(&f)? })))
    }

    fn get(&self) -> &[T] {
        match self {
            // SAFETY: maps are page-aligned (so aligned for T) and hold whole little-endian Ts
            // (u32 or u64), valid for any bit pattern.
            Store::Map(Some(m)) => unsafe {
                std::slice::from_raw_parts(m.as_ptr().cast::<T>(), m.len() / size_of::<T>())
            },
            Store::Map(None) => &[],
            Store::Vec(v) => v,
        }
    }
}

pub struct Part {
    offsets: Store<u64>,
    nbrs: Store<u32>,
}

impl Part {
    /// Partition `name` (`out`, `in`, or `both`) of the build in `dir`.
    pub fn open(dir: &Path, name: &str) -> io::Result<Self> {
        Ok(Self {
            offsets: Store::map(&dir.join(format!("{name}.offsets")))?,
            nbrs: Store::map(&dir.join(format!("{name}.fixed")))?,
        })
    }

    pub fn from_vecs(offsets: Vec<u64>, nbrs: Vec<u32>) -> Self {
        assert_eq!(offsets.last().copied(), Some(nbrs.len() as u64));
        Self {
            offsets: Store::Vec(offsets),
            nbrs: Store::Vec(nbrs),
        }
    }

    #[cfg(test)]
    pub fn from_lists(lists: &[Vec<u32>]) -> Self {
        let mut offsets = vec![0u64];
        for l in lists {
            offsets.push(offsets.last().unwrap() + l.len() as u64);
        }
        Self::from_vecs(offsets, lists.concat())
    }

    pub fn offsets(&self) -> &[u64] {
        self.offsets.get()
    }

    pub fn nodes(&self) -> u32 {
        (self.offsets().len() - 1) as u32
    }

    pub fn list(&self, u: u32) -> &[u32] {
        let o = self.offsets();
        &self.nbrs.get()[o[u as usize] as usize..o[u as usize + 1] as usize]
    }

    pub fn degree(&self, u: u32) -> u64 {
        let o = self.offsets();
        o[u as usize + 1] - o[u as usize]
    }
}
