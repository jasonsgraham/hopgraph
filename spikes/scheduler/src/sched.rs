//! The four schedulers behind one interface, and what they measure.
//!
//! - `static`: one thread per core, spawned per job, each given an equal share of the job's
//!   weight up front (whole items) and working through it in morsels. No stealing.
//! - `rayon-nodes`: rayon over morsels of 2,048 items, whatever their lists: the M0-20 kernels.
//! - `rayon-split`: rayon over morsels cut up front by weight, with lists over the budget split
//!   into parts (degree-aware splitting).
//! - `custom`: [`crate::pool::Pool`]: own deques, splitting as work is taken, job priorities.
//!
//! Every scheduler checks the job's cancellation flag before each morsel.

use crate::pool::Pool;
use crate::task::{Domain, NODE_MORSEL, Task};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub trait Kernel: Sync {
    fn domain(&self) -> Domain<'_>;
    fn run(&self, t: Task);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Static,
    RayonNodes,
    RayonSplit,
    Custom,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::Static,
        Kind::RayonNodes,
        Kind::RayonSplit,
        Kind::Custom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Static => "static",
            Kind::RayonNodes => "rayon-nodes",
            Kind::RayonSplit => "rayon-split",
            Kind::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }
}

#[repr(align(128))]
#[derive(Default)]
struct Slot {
    busy_ns: AtomicU64,
    last_ns: AtomicU64,
    morsels: AtomicU64,
}

/// Per-worker busy time, end of the last morsel, and morsel count for one job.
pub struct Meter {
    start: Instant,
    slots: Vec<Slot>,
}

impl Meter {
    pub fn new(workers: usize) -> Self {
        Meter {
            start: Instant::now(),
            slots: (0..workers).map(|_| Slot::default()).collect(),
        }
    }

    pub fn time(&self, worker: usize, f: impl FnOnce()) {
        let a = self.start.elapsed().as_nanos() as u64;
        f();
        let b = self.start.elapsed().as_nanos() as u64;
        let s = &self.slots[worker];
        s.busy_ns.fetch_add(b - a, Relaxed);
        s.last_ns.store(b, Relaxed);
        s.morsels.fetch_add(1, Relaxed);
    }

    pub fn report(&self, plan_s: f64) -> Report {
        let s = |a: &AtomicU64| a.load(Relaxed) as f64 * 1e-9;
        Report {
            wall_s: self.start.elapsed().as_secs_f64(),
            plan_s,
            busy_s: self.slots.iter().map(|x| s(&x.busy_ns)).collect(),
            last_s: self.slots.iter().map(|x| s(&x.last_ns)).collect(),
            morsels: self.slots.iter().map(|x| x.morsels.load(Relaxed)).sum(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Report {
    pub wall_s: f64,
    /// Time spent cutting morsels before any ran (`rayon-split`).
    pub plan_s: f64,
    /// Per worker: time inside kernel calls.
    pub busy_s: Vec<f64>,
    /// Per worker: when its last morsel ended, from the job's start.
    pub last_s: Vec<f64>,
    pub morsels: u64,
}

impl Report {
    /// Busy time over workers × wall time.
    pub fn utilization(&self) -> f64 {
        self.busy_s.iter().sum::<f64>() / (self.busy_s.len() as f64 * self.wall_s)
    }

    /// From the first worker running out of work for good to the end of the job.
    pub fn tail_s(&self) -> f64 {
        self.wall_s - self.last_s.iter().copied().fold(f64::INFINITY, f64::min)
    }
}

pub enum Sched {
    Static(usize),
    RayonNodes(rayon::ThreadPool),
    RayonSplit(rayon::ThreadPool),
    Custom(Pool),
}

impl Sched {
    pub fn new(kind: Kind, threads: usize) -> Self {
        let rayon = || {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("rayon pool")
        };
        match kind {
            Kind::Static => Sched::Static(threads),
            Kind::RayonNodes => Sched::RayonNodes(rayon()),
            Kind::RayonSplit => Sched::RayonSplit(rayon()),
            Kind::Custom => Sched::Custom(Pool::new(threads)),
        }
    }

    pub fn threads(&self) -> usize {
        match self {
            Sched::Static(t) => *t,
            Sched::RayonNodes(p) | Sched::RayonSplit(p) => p.current_num_threads(),
            Sched::Custom(p) => p.threads(),
        }
    }

    /// Runs `k` to completion or until `cancel` is set. `priority` orders concurrent jobs in
    /// the custom pool; the others ignore it.
    pub fn run(&self, k: &dyn Kernel, budget: u64, priority: u8, cancel: &AtomicBool) -> Report {
        let d = k.domain();
        let n = d.len();
        match self {
            Sched::Static(threads) => {
                let m = Meter::new(*threads);
                let total = d.weight_to(n);
                let bound = |w: usize| -> u32 {
                    let target = (u128::from(total) * w as u128 / *threads as u128) as u64;
                    // The first item boundary at or past the target weight.
                    let (mut a, mut b) = (0u32, n);
                    while a < b {
                        let mid = a + (b - a) / 2;
                        if d.weight_to(mid) < target {
                            a = mid + 1;
                        } else {
                            b = mid;
                        }
                    }
                    a
                };
                std::thread::scope(|s| {
                    for w in 0..*threads {
                        let (lo, hi, m) = (bound(w), bound(w + 1), &m);
                        s.spawn(move || {
                            for t in d.cut(lo, hi, budget) {
                                if cancel.load(Relaxed) {
                                    break;
                                }
                                m.time(w, || k.run(t));
                            }
                        });
                    }
                });
                m.report(0.0)
            }
            Sched::RayonNodes(pool) => {
                let m = Meter::new(pool.current_num_threads());
                pool.install(|| {
                    (0..n.div_ceil(NODE_MORSEL)).into_par_iter().for_each(|i| {
                        if cancel.load(Relaxed) {
                            return;
                        }
                        let t = Task::items(i * NODE_MORSEL, ((i + 1) * NODE_MORSEL).min(n));
                        m.time(rayon::current_thread_index().unwrap(), || k.run(t));
                    })
                });
                m.report(0.0)
            }
            Sched::RayonSplit(pool) => {
                let m = Meter::new(pool.current_num_threads());
                let p = Instant::now();
                let tasks: Vec<Task> = d.cut(0, n, budget).collect();
                let plan_s = p.elapsed().as_secs_f64();
                pool.install(|| {
                    tasks.par_iter().for_each(|&t| {
                        if cancel.load(Relaxed) {
                            return;
                        }
                        m.time(rayon::current_thread_index().unwrap(), || k.run(t));
                    })
                });
                m.report(plan_s)
            }
            Sched::Custom(pool) => pool.run(k, budget, priority, cancel),
        }
    }
}
