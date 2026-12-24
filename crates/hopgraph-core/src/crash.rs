//! Crash points for crash-injection tests (`hopgraph-testkit`'s crash harness).
//!
//! Code that must survive a crash at any moment marks the spots between its durable steps with
//! [`point`], such as between writing a file and renaming it into place. Without the
//! `crash-points` feature, `point` compiles to nothing. With it, a process started by the
//! harness counts the points it passes and aborts at the one numbered by
//! `HOPGRAPH_CRASH_AT`, after printing which one it was to standard error, so a failure
//! replays exactly. Outside the harness the points only count.

/// The variable naming the 1-based point to abort at; unset or `0` never aborts.
pub const CRASH_AT: &str = "HOPGRAPH_CRASH_AT";

/// The line a process prints to standard error just before it aborts at a point:
/// `HOPGRAPH_CRASH_POINT <n> <name>`.
pub const CRASH_LINE: &str = "HOPGRAPH_CRASH_POINT";

/// Marks a spot where a crash must leave consistent state. `name` says where, such as
/// `generation.before_rename`.
#[inline(always)]
pub fn point(name: &'static str) {
    #[cfg(feature = "crash-points")]
    enabled::point(name);
    #[cfg(not(feature = "crash-points"))]
    let _ = name;
}

/// The number of points this process has passed: the harness's counting run reports it.
/// Always 0 without the `crash-points` feature.
pub fn passed() -> u64 {
    #[cfg(feature = "crash-points")]
    return enabled::PASSED.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "crash-points"))]
    0
}

#[cfg(feature = "crash-points")]
mod enabled {
    use std::io::Write;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    pub(super) static PASSED: AtomicU64 = AtomicU64::new(0);
    static AT: OnceLock<u64> = OnceLock::new();

    pub(super) fn point(name: &'static str) {
        let n = PASSED.fetch_add(1, Relaxed) + 1;
        let at = *AT.get_or_init(|| {
            std::env::var(super::CRASH_AT)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        });
        if n == at {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "{} {n} {name}", super::CRASH_LINE);
            let _ = err.flush();
            std::process::abort();
        }
    }
}
