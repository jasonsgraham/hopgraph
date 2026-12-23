//! The extension registry (specs/extension-abi.md, architecture §6.6).
//!
//! Built-in readers and URL schemes register through the same C descriptors and host table an
//! extension uses, so every path an extension would exercise is exercised by the built-ins:
//!
//! - [`abi`]: `#[repr(C)]` mirrors of `specs/extension-abi.h`.
//! - The implementer side: the safe [`Reader`], [`ReaderState`], and [`Filesystem`] traits, the
//!   [`Ctx`] and [`ExtFile`] handles, and [`Registrar`], which turns trait implementations into
//!   descriptors with `extern "C"` trampolines that catch panics and report errors through
//!   `host->set_error`.
//! - The host side: the [`HOST`] table, [`Operation`] (what a callback's context reports to),
//!   and the [`Registry`] that validates and stores descriptors and calls through them.
//!
//! Loading extensions from disk is post-1.0; [`RegistryBuilder::extension`] runs an
//! `hopgraph_extension_init_v1` function that is already linked in, with every loading check
//! of the spec.

pub mod abi;
mod api;
mod host;
mod registry;

#[cfg(test)]
mod tests;

use arrow_array::ArrayRef;

pub use api::{
    Ctx, ExtFile, Filesystem, FilesystemInfo, Reader, ReaderInfo, ReaderState, Registrar,
    stream_error,
};
pub use host::{HOST, HostFile, MemoryBudget, MemoryCounter, Operation};
pub use registry::{
    ExtensionListing, ItemKind, ItemListing, OpenReader, Origin, RegisteredFilesystem,
    RegisteredReader, Registry, RegistryBuilder, ScanStream, SniffAnswer,
};

/// How sure a reader is that a file is in its format (specs/ingest-spec.md, Sniffer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    /// Not this format.
    None,
    /// Possibly this format.
    Low,
    /// Certainly this format, such as from magic bytes.
    High,
}

impl Confidence {
    fn to_abi(self) -> abi::hopgraph_ext_confidence {
        match self {
            Confidence::None => abi::HOPGRAPH_CONFIDENCE_NONE,
            Confidence::Low => abi::HOPGRAPH_CONFIDENCE_LOW,
            Confidence::High => abi::HOPGRAPH_CONFIDENCE_HIGH,
        }
    }

    fn from_abi(value: abi::hopgraph_ext_confidence) -> Option<Confidence> {
        match value {
            abi::HOPGRAPH_CONFIDENCE_NONE => Some(Confidence::None),
            abi::HOPGRAPH_CONFIDENCE_LOW => Some(Confidence::Low),
            abi::HOPGRAPH_CONFIDENCE_HIGH => Some(Confidence::High),
            _ => None,
        }
    }
}

/// A file's size, modification time, and ETag, as `file_info` and `stat` report them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// Bytes.
    pub size: u64,
    /// Unix time in microseconds, when known.
    pub mtime_us: Option<i64>,
    /// The ETag of a remote object, when it has one.
    pub etag: Option<String>,
}

/// The comparison of a pushed-down predicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    /// `=`
    Eq,
    /// `<>`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `IS NULL`
    IsNull,
    /// `IS NOT NULL`
    IsNotNull,
    /// `IN (…)`
    In,
}

impl CompareOp {
    fn to_abi(self) -> abi::hopgraph_ext_compare_op {
        match self {
            CompareOp::Eq => abi::HOPGRAPH_OP_EQ,
            CompareOp::Ne => abi::HOPGRAPH_OP_NE,
            CompareOp::Lt => abi::HOPGRAPH_OP_LT,
            CompareOp::Le => abi::HOPGRAPH_OP_LE,
            CompareOp::Gt => abi::HOPGRAPH_OP_GT,
            CompareOp::Ge => abi::HOPGRAPH_OP_GE,
            CompareOp::IsNull => abi::HOPGRAPH_OP_IS_NULL,
            CompareOp::IsNotNull => abi::HOPGRAPH_OP_IS_NOT_NULL,
            CompareOp::In => abi::HOPGRAPH_OP_IN,
        }
    }

    fn from_abi(value: abi::hopgraph_ext_compare_op) -> Option<CompareOp> {
        Some(match value {
            abi::HOPGRAPH_OP_EQ => CompareOp::Eq,
            abi::HOPGRAPH_OP_NE => CompareOp::Ne,
            abi::HOPGRAPH_OP_LT => CompareOp::Lt,
            abi::HOPGRAPH_OP_LE => CompareOp::Le,
            abi::HOPGRAPH_OP_GT => CompareOp::Gt,
            abi::HOPGRAPH_OP_GE => CompareOp::Ge,
            abi::HOPGRAPH_OP_IS_NULL => CompareOp::IsNull,
            abi::HOPGRAPH_OP_IS_NOT_NULL => CompareOp::IsNotNull,
            abi::HOPGRAPH_OP_IN => CompareOp::In,
            _ => return None,
        })
    }
}

/// One conjunct of a pushed-down filter. Readers may ignore it: the host re-applies every
/// predicate to what a scan returns.
#[derive(Clone, Debug)]
pub struct Predicate {
    /// Index into the reader's schema.
    pub column: usize,
    /// The comparison.
    pub op: CompareOp,
    /// One value, or the `IN` list; `None` for `IS NULL` and `IS NOT NULL`.
    pub values: Option<ArrayRef>,
}

/// What one `scan` call produces: a split, projected, with hints the reader may ignore.
#[derive(Clone, Debug, Default)]
pub struct ScanRequest {
    /// The projection, in output order; `None` for every column.
    pub columns: Option<Vec<usize>>,
    /// Conjunctive predicates.
    pub predicates: Vec<Predicate>,
    /// The most rows the caller needs.
    pub limit: Option<u64>,
    /// Which of the reader's splits to scan.
    pub split: u64,
}
