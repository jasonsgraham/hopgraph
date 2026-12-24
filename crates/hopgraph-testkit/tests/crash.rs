//! Self-tests of the crash harness: it reaches every crash point, kills after random delays,
//! and catches a workload that tears a file.

use std::path::Path;
use std::time::Duration;

use hopgraph_core::crash::point;
use hopgraph_testkit::crash::{Harness, Plan};

const VALUES: u32 = 4;
const SIZE: usize = 64 * 1024;

fn value(v: u32) -> Vec<u8> {
    let mut bytes = vec![b'0' + v as u8; SIZE];
    bytes[SIZE - 1] = b'\n';
    bytes
}

/// Replaces `value` atomically: write a temporary file, then rename it into place.
fn replace_atomically(dir: &Path, pause: Duration) {
    for v in 1..=VALUES {
        let tmp = dir.join("value.tmp");
        std::fs::write(&tmp, value(v)).unwrap();
        point("after_write");
        std::thread::sleep(pause);
        std::fs::rename(&tmp, dir.join("value")).unwrap();
        point("after_rename");
    }
}

/// `value` is absent or a whole value; after an uninterrupted run, the last one.
fn whole_value(dir: &Path, finished: bool) -> Result<(), String> {
    match std::fs::read(dir.join("value")) {
        Err(_) if !finished => Ok(()),
        Err(e) => Err(format!("no value after a finished run: {e}")),
        Ok(bytes) => {
            let ok = (1..=VALUES).any(|v| bytes == value(v));
            if !ok {
                return Err(format!("torn value: {} bytes", bytes.len()));
            }
            if finished && bytes != value(VALUES) {
                return Err("a finished run left an old value".into());
            }
            Ok(())
        }
    }
}

#[test]
fn every_crash_point_is_reached_and_atomic_replace_survives_each() {
    let report = Harness::new(
        "every_crash_point_is_reached_and_atomic_replace_survives_each",
        Plan::EveryPoint,
    )
    .run(
        |dir| replace_atomically(dir, Duration::ZERO),
        |dir, kill| whole_value(dir, kill.finished),
    )
    .unwrap();
    assert_eq!(report.points, 2 * u64::from(VALUES));
    let killed: Vec<(u64, String)> = report.runs[1..]
        .iter()
        .map(|k| (k.at.unwrap(), k.point.clone().unwrap()))
        .collect();
    let want: Vec<(u64, String)> = (1..=report.points)
        .map(|n| {
            let name = if n % 2 == 1 {
                "after_write"
            } else {
                "after_rename"
            };
            (n, name.to_owned())
        })
        .collect();
    assert_eq!(killed, want);
    assert!(report.runs[1..].iter().all(|k| !k.finished));
}

#[test]
fn random_plans_mix_point_kills_and_timed_kills() {
    let report = Harness::new(
        "random_plans_mix_point_kills_and_timed_kills",
        Plan::Random { runs: 16 },
    )
    .seed(7)
    .run(
        |dir| replace_atomically(dir, Duration::from_millis(2)),
        |dir, kill| whole_value(dir, kill.finished),
    )
    .unwrap();
    assert_eq!(report.seed, 7);
    let points = report.runs.iter().filter(|k| k.at.is_some()).count();
    let timed = report.runs.iter().filter(|k| k.delay.is_some()).count();
    assert!(
        points > 0 && timed > 0,
        "{points} point kills, {timed} timed kills"
    );
    assert_eq!(points + timed, 16);
}

#[test]
fn a_torn_write_is_caught_and_named() {
    let err = Harness::new("a_torn_write_is_caught_and_named", Plan::EveryPoint)
        .run(
            |dir| {
                // The planted bug: overwriting in place, with a crash between the halves.
                let bytes = value(1);
                let mut f = std::fs::File::create(dir.join("value")).unwrap();
                std::io::Write::write_all(&mut f, &bytes[..SIZE / 2]).unwrap();
                point("mid_write");
                std::io::Write::write_all(&mut f, &bytes[SIZE / 2..]).unwrap();
            },
            |dir, kill| match std::fs::read(dir.join("value")) {
                Ok(b) if b == value(1) => Ok(()),
                Ok(b) => Err(format!("torn value: {} bytes", b.len())),
                Err(_) if !kill.finished => Ok(()),
                Err(e) => Err(e.to_string()),
            },
        )
        .unwrap_err();
    assert!(err.contains("killed at point 1 (mid_write)"), "{err}");
    assert!(err.contains("torn value: 32768 bytes"), "{err}");
    assert!(err.contains("replay with HOPGRAPH_CRASH_SEED="), "{err}");
    remove_kept(&err);
}

/// Removes the directory a failing harness run kept for inspection.
fn remove_kept(err: &str) {
    let kept = err
        .lines()
        .find_map(|l| l.trim().strip_prefix("directory kept at "))
        .unwrap();
    std::fs::remove_dir_all(kept).unwrap();
}

#[test]
fn a_wrong_test_name_is_reported() {
    let err = Harness::new("no_such_test", Plan::EveryPoint)
        .run(|_| {}, |_, _| Ok(()))
        .unwrap_err();
    assert!(
        err.contains("is `no_such_test` the test's full path?"),
        "{err}"
    );
    remove_kept(&err);
}
