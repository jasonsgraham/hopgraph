//! Types, ID width generics, Roaring and dense bitset utilities, the catalog, statistics,
//! errors, settings, and the extension registry (architecture §10).
//!
//! Mostly empty until M1; created by M0-02 so the workspace layout and dependency layering
//! exist from the start (crates/README.md).

/// The HopGraph version, shared by every crate in the workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
