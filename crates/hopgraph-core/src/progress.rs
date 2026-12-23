//! Progress reporting and cancellation for long operations (architecture §2.5, §3.3).
//!
//! An operation reports [`Progress`] to a [`ProgressSink`] (the CLI's bar, the C ABI's
//! callback, the explorer's events) and polls a [`CancellationToken`] at every morsel
//! boundary, failing with [`ErrorCode::Cancelled`] once it is cancelled.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, ErrorCode, Result};

/// What a progress count measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressUnit {
    /// Input bytes.
    Bytes,
    /// Input rows.
    Rows,
    /// Anything else the phase counts (nodes, partitions, iterations).
    Items,
}

/// One progress report: the phase, work done, and total work when known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress<'a> {
    /// The phase, such as `parse` or `build`.
    pub phase: &'a str,
    /// What `done` and `total` count.
    pub unit: ProgressUnit,
    /// Work done so far in this phase.
    pub done: u64,
    /// Total work of this phase, when known.
    pub total: Option<u64>,
}

/// Receives progress reports. Called from worker threads, so it must be cheap and must not
/// block; renderers rate-limit on their side.
pub trait ProgressSink: Send + Sync {
    /// Records one report.
    fn report(&self, progress: &Progress<'_>);
}

/// A sink that discards reports.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoProgress;

impl ProgressSink for NoProgress {
    fn report(&self, _: &Progress<'_>) {}
}

/// A cancellation flag shared by the caller and the operation. Clones share the flag.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// A token that isn't cancelled.
    pub fn new() -> CancellationToken {
        CancellationToken::default()
    }

    /// Cancels every operation holding a clone of this token. Idempotent.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether the token was cancelled.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// `Err(cancelled)` once the token is cancelled; operations call it between morsels.
    #[inline]
    pub fn check(&self, operation: &str) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::new(
                ErrorCode::Cancelled,
                format!("{operation} was cancelled."),
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_a_clone_cancels_every_holder() {
        let token = CancellationToken::new();
        let worker = token.clone();
        assert!(worker.check("ingest").is_ok());
        let caller = std::thread::spawn(move || token.cancel());
        caller.join().unwrap();
        let err = worker.check("ingest").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Cancelled);
        assert_eq!(err.message(), "ingest was cancelled.");
    }
}
