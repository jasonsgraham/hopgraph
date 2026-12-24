//! The crash-injection harness: runs a workload in a child process, kills it partway, and
//! checks what it left on disk.
//!
//! A test calls [`Harness::run`] with the workload and a check. The harness re-runs the test's
//! own binary, filtered to that one test, as the child; the child sees `HOPGRAPH_CRASH_CHILD`,
//! runs the workload in a fresh directory, and exits. The parent then runs the check on the
//! directory. Kills come in two kinds:
//!
//! - **At a crash point** ([`hopgraph_core::crash::point`]): the child aborts at the N-th point
//!   it passes. A first, uninterrupted run counts the points; [`Plan::EveryPoint`] then kills
//!   at each in turn, and [`Plan::Random`] draws them from a seed.
//! - **After a random delay** ([`Plan::Random`] only): for state between points nobody marked.
//!
//! A failure names the run, the point, and the seed; `HOPGRAPH_CRASH_SEED` replays it.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use hopgraph_core::crash::{CRASH_AT, CRASH_LINE};

/// Set in the child to the name of the test it runs.
const CHILD: &str = "HOPGRAPH_CRASH_CHILD";
/// The child's working directory for the workload.
const DIR: &str = "HOPGRAPH_CRASH_DIR";
/// Replays a random plan.
const SEED: &str = "HOPGRAPH_CRASH_SEED";
/// The line the child prints when the workload finishes: `HOPGRAPH_CRASH_PASSED <points>`.
const PASSED: &str = "HOPGRAPH_CRASH_PASSED";

/// Which kills to make after the counting run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// One run per crash point, killing at each in turn.
    EveryPoint,
    /// `runs` runs, each killed at a random point (three in four) or after a random delay.
    Random {
        /// The number of killed runs.
        runs: usize,
    },
}

/// How one run of the workload ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kill {
    /// 0 for the counting run, then 1, 2, …
    pub run: usize,
    /// The 1-based crash point the child was told to abort at.
    pub at: Option<u64>,
    /// The name of the point it aborted at, from its last words.
    pub point: Option<String>,
    /// The delay after which the parent killed it.
    pub delay: Option<Duration>,
    /// Whether the workload finished before the kill (or no kill was asked for).
    pub finished: bool,
}

impl std::fmt::Display for Kill {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "run {}", self.run)?;
        match (&self.at, &self.point, &self.delay) {
            (Some(n), Some(p), _) => write!(f, ", killed at point {n} ({p})"),
            (Some(n), None, _) => write!(f, ", point {n} asked for"),
            (None, _, Some(d)) => write!(f, ", killed after {d:?}"),
            _ => Ok(()),
        }?;
        if self.finished && self.run > 0 {
            f.write_str(", finished first")?;
        }
        Ok(())
    }
}

/// What a passing harness run did.
#[derive(Clone, Debug)]
pub struct Report {
    /// Crash points the uninterrupted workload passes.
    pub points: u64,
    /// Every run, the counting run first.
    pub runs: Vec<Kill>,
    /// The seed of a random plan.
    pub seed: u64,
}

/// A crash-injection test.
#[derive(Clone, Debug)]
pub struct Harness {
    test: String,
    plan: Plan,
    seed: Option<u64>,
}

impl Harness {
    /// A harness for the test named `test`: its path as `cargo test` lists it, such as
    /// `generation_survives_crashes` in an integration test or `vfs::tests::x` in a unit test.
    pub fn new(test: &str, plan: Plan) -> Harness {
        Harness {
            test: test.to_owned(),
            plan,
            seed: None,
        }
    }

    /// Fixes the seed of a random plan; `HOPGRAPH_CRASH_SEED` overrides it.
    pub fn seed(mut self, seed: u64) -> Harness {
        self.seed = Some(seed);
        self
    }

    /// In the child: runs `workload` in its directory and exits. In the parent: runs the
    /// plan, calling `check` on the directory after every run, and returns the first failure.
    pub fn run(
        &self,
        workload: impl FnOnce(&Path),
        mut check: impl FnMut(&Path, &Kill) -> Result<(), String>,
    ) -> Result<Report, String> {
        if std::env::var(CHILD).as_deref() == Ok(self.test.as_str()) {
            let dir = PathBuf::from(std::env::var_os(DIR).expect("HOPGRAPH_CRASH_DIR is set"));
            workload(&dir);
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "{PASSED} {}", hopgraph_core::crash::passed());
            let _ = err.flush();
            std::process::exit(0);
        }
        let seed = std::env::var(SEED)
            .ok()
            .and_then(|s| s.parse().ok())
            .or(self.seed)
            .unwrap_or_else(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(1, |d| d.as_nanos() as u64)
                    | 1
            });
        let fail = |kill: &Kill, dir: &Path, why: String| {
            format!(
                "{}: {kill}: {why}\n  directory kept at {}\n  replay with {SEED}={seed}",
                self.test,
                dir.display()
            )
        };

        // The counting run: no kill.
        let dir = self.fresh_dir(0)?;
        let start = Instant::now();
        let child = self.spawn(&dir, None)?;
        let (finished, stderr) = wait(child, None)?;
        let took = start.elapsed();
        let points = stderr
            .lines()
            .find_map(|l| l.strip_prefix(PASSED)?.trim().parse::<u64>().ok());
        let counting = Kill {
            run: 0,
            at: None,
            point: None,
            delay: None,
            finished,
        };
        let Some(points) = points.filter(|_| finished) else {
            return Err(fail(
                &counting,
                &dir,
                format!(
                    "the uninterrupted workload didn't finish; is `{}` the test's full path?\n{stderr}",
                    self.test
                ),
            ));
        };
        check(&dir, &counting).map_err(|e| fail(&counting, &dir, e))?;
        remove(&dir);

        let mut rng = seed.max(1);
        let kills: Vec<(Option<u64>, Option<Duration>)> = match self.plan {
            Plan::EveryPoint => (1..=points).map(|n| (Some(n), None)).collect(),
            Plan::Random { runs } => (0..runs)
                .map(|_| {
                    if points > 0 && !next(&mut rng).is_multiple_of(4) {
                        (Some(1 + next(&mut rng) % points), None)
                    } else {
                        let span = took.as_micros().max(1) as u64 * 3 / 2;
                        (None, Some(Duration::from_micros(next(&mut rng) % span)))
                    }
                })
                .collect(),
        };
        let mut runs = vec![counting];
        for (i, (at, delay)) in kills.into_iter().enumerate() {
            let run = i + 1;
            let dir = self.fresh_dir(run)?;
            let child = self.spawn(&dir, at)?;
            let (finished, stderr) = wait(child, delay)?;
            let point = stderr.lines().find_map(|l| {
                let rest = l.strip_prefix(CRASH_LINE)?.trim();
                let (n, name) = rest.split_once(' ')?;
                (n.parse::<u64>().ok() == at).then(|| name.to_owned())
            });
            let kill = Kill {
                run,
                at,
                point,
                delay,
                finished,
            };
            if at.is_some() && (finished || kill.point.is_none()) {
                return Err(fail(
                    &kill,
                    &dir,
                    format!(
                        "the child didn't abort at the point; the workload passes a different \
                         number of points each run\n{stderr}"
                    ),
                ));
            }
            check(&dir, &kill).map_err(|e| fail(&kill, &dir, e))?;
            remove(&dir);
            runs.push(kill);
        }
        Ok(Report { points, runs, seed })
    }

    fn fresh_dir(&self, run: usize) -> Result<PathBuf, String> {
        let dir = std::env::temp_dir().join(format!(
            "hopgraph-crash-{}-{}-{run}",
            std::process::id(),
            self.test.replace("::", "-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(dir)
    }

    fn spawn(&self, dir: &Path, at: Option<u64>) -> Result<std::process::Child, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.args([&self.test, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, &self.test)
            .env(DIR, dir)
            .env_remove(CRASH_AT)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(n) = at {
            cmd.env(CRASH_AT, n.to_string());
        }
        cmd.spawn().map_err(|e| format!("starting the child: {e}"))
    }
}

/// Waits for the child, killing it after `delay` if given; returns whether it finished on its
/// own (exit status 0) and its standard error.
fn wait(mut child: std::process::Child, delay: Option<Duration>) -> Result<(bool, String), String> {
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut s);
        s
    });
    if let Some(delay) = delay {
        let deadline = Instant::now() + delay;
        while Instant::now() < deadline {
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_micros(200).min(delay));
        }
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let stderr = reader.join().unwrap_or_default();
    Ok((status.success(), stderr))
}

fn remove(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// xorshift64.
fn next(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}
