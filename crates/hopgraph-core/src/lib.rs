//! Types, ID width generics, errors, settings, progress and cancellation, the work-stealing
//! pool, the extension registry, the OS file layer under the VFS, and later the catalog,
//! statistics, and bitsets (architecture §10).

#[cfg(not(target_pointer_width = "64"))]
compile_error!("HopGraph supports 64-bit targets only: physical IDs index arrays as usize.");

pub mod crash;
pub mod error;
pub mod ext;
pub mod id;
pub mod io;
pub mod pool;
pub mod progress;
pub mod settings;
pub mod simd;
pub mod system;
pub mod text;

pub use error::{Error, ErrorCode, Result, Warning, WarningCode};

/// The HopGraph version, shared by every crate in the workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
