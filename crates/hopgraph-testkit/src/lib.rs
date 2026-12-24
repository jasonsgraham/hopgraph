//! Test infrastructure shared by the engine crates' tests; a dev-dependency only, never a
//! dependency of shipped code (crates/README.md).
//!
//! - [`corpus`]: reads the messy-input corpus (`corpus/`) and compares an ingest result with
//!   each fixture's `expected.json`.
//! - [`oracle`]: checks a graph's neighbor lists against the edge multiset it was built from.
//! - [`crash`]: runs a workload in a child process, kills it at crash points or after a random
//!   delay, and checks what it left behind.

pub mod corpus;
pub mod crash;
pub mod oracle;
