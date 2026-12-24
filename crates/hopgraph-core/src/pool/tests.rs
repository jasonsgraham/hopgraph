//! Ported from spikes/scheduler (coverage, deque stress, cancellation, priorities), plus
//! errors, panics, the `threads` limit, and growth.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::deque::{Deque, Steal};
use super::*;
use crate::error::ErrorCode;

const BUDGETS: [u64; 3] = [1, 200, 65_536];

/// Deterministic pseudo-random numbers below `m`.
fn rand(x: &mut u64, m: u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x % m
}

fn run(pool: &Pool, kernel: &dyn Kernel, limit: &Arc<Limit>, budget: u64) -> Result<()> {
    let cancel = CancellationToken::new();
    let mut options = JobOptions::new("test", limit, &cancel);
    options.budget = budget;
    pool.run(kernel, options)
}

/// Counts every visit of every item and list entry.
struct Cover {
    prefix: Vec<u64>,
    whole: Vec<AtomicU32>,
    entries: Vec<AtomicU32>,
}

impl Cover {
    fn new(lens: &[u64]) -> Cover {
        let mut prefix = vec![0];
        for l in lens {
            prefix.push(prefix.last().unwrap() + l);
        }
        let total = *prefix.last().unwrap() as usize;
        Cover {
            whole: (0..lens.len()).map(|_| AtomicU32::new(0)).collect(),
            entries: (0..total).map(|_| AtomicU32::new(0)).collect(),
            prefix,
        }
    }
}

impl Kernel for Cover {
    fn domain(&self) -> Domain<'_> {
        Domain::Lists(&self.prefix)
    }
    fn run(&self, t: Task) -> Result<()> {
        for i in t.lo..t.hi {
            let (lo, hi) = (self.prefix[i as usize], self.prefix[i as usize + 1]);
            let (a, b) = match t.part {
                None => {
                    self.whole[i as usize].fetch_add(1, Relaxed);
                    (lo, hi)
                }
                Some((a, b)) => (lo + a, lo + b),
            };
            assert!(b <= hi, "a part past the end of its list");
            for e in a..b {
                self.entries[e as usize].fetch_add(1, Relaxed);
            }
        }
        Ok(())
    }
}

#[test]
fn deque_pops_newest_and_steals_oldest_and_reports_full() {
    let d = Deque::new(4);
    for i in 0..4 {
        d.push(Task::items(i, i + 1)).unwrap();
    }
    assert_eq!(d.push(Task::part(9, 0, 5)), Err(Task::part(9, 0, 5)));
    assert_eq!(d.steal(), Steal::Task(Task::items(0, 1)));
    assert_eq!(d.pop(), Some(Task::items(3, 4)));
    d.push(Task::part(9, 0, 5)).unwrap();
    assert_eq!(
        d.pop(),
        Some(Task::part(9, 0, 5)),
        "a part starting at 0 round-trips"
    );
    d.push(Task::part(u64::MAX - 1, 3, u64::MAX)).unwrap();
    assert_eq!(
        d.pop(),
        Some(Task::part(u64::MAX - 1, 3, u64::MAX)),
        "64-bit items round-trip"
    );
    assert_eq!(d.pop(), Some(Task::items(2, 3)));
    assert_eq!(d.steal(), Steal::Task(Task::items(1, 2)));
    assert_eq!(d.pop(), None);
    assert_eq!(d.steal(), Steal::Empty);
}

#[test]
fn deque_hands_out_every_task_once_under_concurrent_theft() {
    const N: u64 = 200_000;
    let d = Deque::new(64);
    let seen: Vec<AtomicU32> = (0..N).map(|_| AtomicU32::new(0)).collect();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while !done.load(Relaxed) {
                    if let Steal::Task(t) = d.steal() {
                        seen[t.lo as usize].fetch_add(1, Relaxed);
                    }
                }
            });
        }
        let mut x = 3;
        for i in 0..N {
            let mut t = Task::items(i, i + 1);
            while let Err(back) = d.push(t) {
                t = back;
                if let Some(p) = d.pop() {
                    seen[p.lo as usize].fetch_add(1, Relaxed);
                }
            }
            if rand(&mut x, 3) == 0
                && let Some(p) = d.pop()
            {
                seen[p.lo as usize].fetch_add(1, Relaxed);
            }
        }
        while let Some(p) = d.pop() {
            seen[p.lo as usize].fetch_add(1, Relaxed);
        }
        done.store(true, Relaxed);
    });
    let bad = seen.iter().filter(|c| c.load(Relaxed) != 1).count();
    assert_eq!(bad, 0, "tasks lost or handed out twice");
}

#[test]
fn split_halves_by_weight_and_conserves_work() {
    let prefix = [0u64, 5, 5, 1_000, 1_010, 1_020];
    let d = Domain::Lists(&prefix);
    let all = Task::items(0, 5);
    assert_eq!(d.weight(all), 5 * ITEM_COST + 1_020);
    let mut stack = vec![all];
    let (mut work, mut morsels) = (0, 0);
    while let Some(t) = stack.pop() {
        match d.split(t).filter(|_| d.weight(t) > 200) {
            Some((a, b)) => {
                assert_eq!(d.work(a) + d.work(b), d.work(t), "{t:?}");
                stack.extend([a, b]);
            }
            None => {
                assert!(d.weight(t) <= 200, "{t:?} is over the budget");
                work += d.work(t);
                morsels += 1;
            }
        }
    }
    assert_eq!(work, d.work(all));
    assert!(morsels > 5, "item 2's list was split into parts");
}

#[test]
fn every_item_and_entry_runs_exactly_once_at_every_budget() {
    let mut x = 11;
    let mut lens: Vec<u64> = (0..20_000).map(|_| rand(&mut x, 40)).collect();
    lens[17] = 100_000;
    lens[18] = 0;
    lens[19_999] = 70_001;
    let pool = Pool::new(4);
    for threads in [4, 2] {
        let limit = Limit::new(threads);
        for budget in BUDGETS {
            let k = Cover::new(&lens);
            run(&pool, &k, &limit, budget).unwrap();
            for (i, &len) in lens.iter().enumerate() {
                let w = k.whole[i].load(Relaxed);
                // An item is run whole once, or split into parts (len ≥ 2) and never run whole.
                assert!(
                    w == 1 || (w == 0 && len >= 2),
                    "threads {threads}, budget {budget}: item {i} run whole {w} times"
                );
            }
            let bad = k.entries.iter().filter(|c| c.load(Relaxed) != 1).count();
            assert_eq!(bad, 0, "threads {threads}, budget {budget}");
        }
    }
}

#[test]
fn an_empty_domain_runs_nothing() {
    let pool = Pool::new(1);
    let k = Cover::new(&[]);
    run(&pool, &k, &Limit::new(1), BUDGET).unwrap();
}

/// Counts items run, sleeping per morsel, and cancels its token after its first morsel.
struct SelfCancel {
    n: u64,
    cancel: CancellationToken,
    ran: AtomicU64,
    morsels: AtomicU64,
}

impl Kernel for SelfCancel {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, t: Task) -> Result<()> {
        self.ran.fetch_add(t.hi - t.lo, Relaxed);
        self.morsels.fetch_add(1, Relaxed);
        std::thread::sleep(Duration::from_micros(200));
        self.cancel.cancel();
        Ok(())
    }
}

#[test]
fn a_cancelled_job_stops_within_the_morsels_in_flight() {
    let pool = Pool::new(4);
    let k = SelfCancel {
        n: 2_000_000,
        cancel: CancellationToken::new(),
        ran: AtomicU64::new(0),
        morsels: AtomicU64::new(0),
    };
    let limit = Limit::new(4);
    let err = pool
        .run(&k, JobOptions::new("pagerank", &limit, &k.cancel))
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Cancelled);
    assert_eq!(err.message(), "pagerank was cancelled.");
    // The morsel that cancelled, plus at most one more in flight per other worker.
    let morsels = k.morsels.load(Relaxed);
    assert!(morsels <= 4, "{morsels} morsels ran");
    assert!(k.ran.load(Relaxed) <= 4 * 2_048);
}

#[test]
fn a_job_cancelled_before_it_starts_runs_nothing() {
    let pool = Pool::new(2);
    let k = Cover::new(&[3, 4, 5]);
    let (limit, cancel) = (Limit::new(2), CancellationToken::new());
    cancel.cancel();
    let err = pool
        .run(&k, JobOptions::new("ingest", &limit, &cancel))
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Cancelled);
    assert!(k.entries.iter().all(|c| c.load(Relaxed) == 0));
}

/// Fails at `bad`, counting every item run.
struct FailsAt {
    n: u64,
    bad: u64,
    ran: AtomicU64,
}

impl Kernel for FailsAt {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, t: Task) -> Result<()> {
        self.ran.fetch_add(t.hi - t.lo, Relaxed);
        if (t.lo..t.hi).contains(&self.bad) {
            return Err(Error::new(
                ErrorCode::ParseError,
                format!("bad item {}", self.bad),
            ));
        }
        std::thread::sleep(Duration::from_micros(50));
        Ok(())
    }
}

#[test]
fn the_first_error_stops_the_job_and_is_returned() {
    let pool = Pool::new(4);
    let k = FailsAt {
        n: 1_000_000,
        bad: 0,
        ran: AtomicU64::new(0),
    };
    let err = run(&pool, &k, &Limit::new(4), 100 * ITEM_COST).unwrap_err();
    assert_eq!(err.code(), ErrorCode::ParseError);
    assert_eq!(err.message(), "bad item 0");
    let ran = k.ran.load(Relaxed);
    assert!(ran < 100_000, "{ran} items ran after the failure");
    // The pool is unharmed.
    let ok = Cover::new(&[1, 2, 3]);
    run(&pool, &ok, &Limit::new(4), 1).unwrap();
}

struct Panics;

impl Kernel for Panics {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(10_000)
    }
    fn run(&self, t: Task) -> Result<()> {
        if t.lo == 0 {
            panic!("kernel bug");
        }
        Ok(())
    }
}

#[test]
fn a_panicking_kernel_panics_in_the_caller_and_leaves_the_pool_working() {
    let pool = Pool::new(2);
    let limit = Limit::new(2);
    let payload = std::panic::catch_unwind(AssertUnwindSafe(|| run(&pool, &Panics, &limit, 64)))
        .expect_err("the panic reaches the caller");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"kernel bug"));
    let k = Cover::new(&[5; 100]);
    run(&pool, &k, &limit, 64).unwrap();
    assert!(k.entries.iter().all(|c| c.load(Relaxed) == 1));
    assert_eq!(limit.free.load(Relaxed), 2, "the panic leaked no slot");
}

struct Nested<'a> {
    pool: &'a Pool,
}

impl Kernel for Nested<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(1)
    }
    fn run(&self, _: Task) -> Result<()> {
        run(self.pool, &Cover::new(&[1]), &Limit::new(1), BUDGET)
    }
}

#[test]
fn running_a_job_from_a_kernel_panics() {
    let pool = Pool::new(2);
    let payload = std::panic::catch_unwind(AssertUnwindSafe(|| {
        run(&pool, &Nested { pool: &pool }, &Limit::new(1), BUDGET)
    }))
    .expect_err("nested run panics");
    let message = payload.downcast_ref::<&str>().copied().unwrap_or_default();
    assert!(message.contains("called from a pool worker"), "{message}");
}

/// One item per morsel; records how many morsels run at once.
struct Concurrency {
    n: u64,
    sleep: Duration,
    running: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

impl Concurrency {
    fn new(n: u64, sleep: Duration, running: &Arc<AtomicUsize>, peak: &Arc<AtomicUsize>) -> Self {
        Concurrency {
            n,
            sleep,
            running: Arc::clone(running),
            peak: Arc::clone(peak),
        }
    }
}

impl Kernel for Concurrency {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, _: Task) -> Result<()> {
        let now = self.running.fetch_add(1, Relaxed) + 1;
        self.peak.fetch_max(now, Relaxed);
        std::thread::sleep(self.sleep);
        self.running.fetch_sub(1, Relaxed);
        Ok(())
    }
}

#[test]
fn jobs_sharing_a_limit_never_run_more_workers_than_it_allows() {
    let pool = Pool::new(6);
    let limit = Limit::new(3);
    let (running, peak) = (Arc::default(), Arc::default());
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let k = Concurrency::new(60, Duration::from_millis(2), &running, &peak);
                run(&pool, &k, &limit, ITEM_COST).unwrap();
            });
        }
    });
    let peak = peak.load(Relaxed);
    assert!((1..=3).contains(&peak), "{peak} workers ran at once");
    assert_eq!(limit.free.load(Relaxed), 3, "every slot came back");
}

/// Runs until `want` morsels are in flight at once, or gives up after five seconds.
struct WaitsForPeers {
    want: usize,
    running: AtomicUsize,
    reached: AtomicBool,
}

impl Kernel for WaitsForPeers {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.want as u64)
    }
    fn run(&self, _: Task) -> Result<()> {
        self.running.fetch_add(1, Relaxed);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if self.running.load(Relaxed) == self.want {
                self.reached.store(true, Relaxed);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }
}

#[test]
fn the_pool_grows_to_a_limit_above_its_size() {
    let pool = Pool::new(1);
    let k = WaitsForPeers {
        want: 3,
        running: AtomicUsize::new(0),
        reached: AtomicBool::new(false),
    };
    run(&pool, &k, &Limit::new(3), ITEM_COST).unwrap();
    assert_eq!(pool.threads(), 3);
    assert!(k.reached.load(Relaxed), "three workers ran at once");
}

/// One item per morsel, each sleeping `ms`, logging when its morsels start and end.
struct Logged<'a> {
    name: &'static str,
    n: u64,
    ms: u64,
    log: &'a Mutex<Vec<(&'static str, &'static str)>>,
}

impl Kernel for Logged<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, t: Task) -> Result<()> {
        self.log.lock().unwrap().push((self.name, "start"));
        std::thread::sleep(Duration::from_millis(self.ms * (t.hi - t.lo)));
        self.log.lock().unwrap().push((self.name, "end"));
        Ok(())
    }
}

/// Checks order, not time, so it holds on a loaded runner. One worker makes the order exact:
/// after the morsel in flight, it runs every query morsel before the next batch morsel.
/// Oldest-first service would run the batch job's remaining morsels first. (With
/// more workers, one that sees no query task, such as while another is splitting it, rightly
/// runs batch work.)
#[test]
fn an_interactive_job_overtakes_a_running_batch_job() {
    let pool = Pool::new(1);
    let log = Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let long = Logged {
                name: "batch",
                n: 100,
                ms: 1,
                log: &log,
            };
            run(&pool, &long, &Limit::new(1), ITEM_COST).unwrap();
        });
        while log.lock().unwrap().len() < 10 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let (limit, cancel) = (Limit::new(1), CancellationToken::new());
        let mut options = JobOptions::new("query", &limit, &cancel);
        options.priority = Priority::Interactive;
        options.budget = ITEM_COST;
        let short = Logged {
            name: "query",
            n: 4,
            ms: 1,
            log: &log,
        };
        pool.run(&short, options).unwrap();
    });
    let log = log.into_inner().unwrap();
    let first = log.iter().position(|&e| e == ("query", "start")).unwrap();
    let last = log.iter().rposition(|&e| e == ("query", "end")).unwrap();
    let during = log[first..last]
        .iter()
        .filter(|&&e| e == ("batch", "start"))
        .count();
    assert_eq!(
        during, 0,
        "batch morsels started while the query ran: {log:?}"
    );
    let after = log[last..]
        .iter()
        .filter(|&&e| e == ("batch", "start"))
        .count();
    assert!(after > 0, "the batch job finished before the query");
}

#[test]
fn the_global_pool_has_a_worker_per_available_cpu() {
    assert_eq!(
        Pool::global().threads(),
        crate::system::available_cpus().max(1)
    );
}
