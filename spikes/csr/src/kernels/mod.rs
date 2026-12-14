//! Graph kernels over a built graph, generic over encoding and I/O mode through `Cursor`.

pub mod bfs;
pub mod khop;
pub mod pagerank;
pub mod tc;
pub mod wcc;

/// Nodes per parallel work unit.
pub const MORSEL: usize = 4096;

/// A shared mutable pointer for disjoint parallel writes.
#[derive(Clone, Copy)]
pub struct SyncPtr<T>(pub *mut T);

impl<T> SyncPtr<T> {
    /// Through a method, so closures capture the whole (Sync) wrapper, not the raw field.
    pub fn get(&self) -> *mut T {
        self.0
    }
}

// SAFETY: users write disjoint indexes from different threads (documented at each use).
unsafe impl<T> Send for SyncPtr<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for SyncPtr<T> {}
