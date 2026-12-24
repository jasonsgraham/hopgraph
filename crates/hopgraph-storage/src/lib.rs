//! The bundle, manifest, and generation writes; the VFS (mmap with access hints and
//! positioned-read scans, in-memory backend, later the object-store backend); topology (Static
//! partitions, encoding, Delta Tier); property columns (native, virtual, segments, patches); the
//! ID index with namespaces; dump and restore (architecture §1, §10).

pub mod vfs;
