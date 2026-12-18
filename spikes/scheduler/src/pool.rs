//! The custom scheduler: a fixed set of worker threads shared by every job.
//!
//! - Each job has a deque per worker ([`crate::deque`]) and a shared queue that holds its first
//!   task and any overflow.
//! - A worker splits the task it takes in halves by weight until it is within the budget, keeps
//!   the first half, and pushes the second, so idle workers steal the largest pieces first.
//!   Splitting happens as work is taken: a supernode's list is split only when someone runs it.
//! - Jobs are ordered by priority, then by age. After every morsel a worker looks for work in
//!   that order, so a new high-priority job gets workers within one morsel.
//! - A job counts the weight it has left ([`crate::task::Domain::work`], which splitting
//!   conserves); it is done when that reaches zero. Workers subtract what they did once per run
//!   of tasks from their own deque, not per morsel, and never per split. On cancellation workers drop the job's tasks unrun, so draining takes as
//!   long as the morsels in flight.
//! - Idle workers spin briefly, then sleep on a condition variable. A worker going to sleep
//!   counts itself as a sleeper, then looks for work once more; a worker that publishes work
//!   checks for sleepers after publishing. One of the two sees the other, so no wakeup is lost,
//!   and publishing costs no shared write while nobody sleeps.

use crate::deque::{Deque, Steal};
use crate::sched::{Kernel, Meter, Report};
use crate::task::Task;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*, fence};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

const DEQUE_CAPACITY: usize = 256;
/// Failed searches for work before a worker yields, and before it sleeps.
const SPINS: u32 = 32;
const YIELDS: u32 = 64;

pub struct Pool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

struct Shared {
    threads: usize,
    /// Active jobs, highest priority first, then oldest first.
    jobs: Mutex<Vec<Arc<Job>>>,
    /// Bumped whenever `jobs` changes.
    generation: AtomicU64,
    sleepers: AtomicUsize,
    sleep: Mutex<()>,
    wake: Condvar,
    shutdown: AtomicBool,
    next_seq: AtomicU64,
}

/// The caller's kernel and cancellation flag, with their lifetimes erased. [`Pool::run`] blocks
/// until the job's remaining weight reaches zero, and workers touch neither after that: they
/// read them only while running or dropping a task, whose weight is still counted.
struct Borrowed {
    kernel: *const (dyn Kernel + 'static),
    cancel: *const AtomicBool,
}

// SAFETY: the pointees are `Sync` (`Kernel: Sync`, `AtomicBool`) and outlive every use (above).
unsafe impl Send for Borrowed {}
unsafe impl Sync for Borrowed {}

struct Job {
    borrowed: Borrowed,
    budget: u64,
    priority: u8,
    seq: u64,
    deques: Vec<Deque>,
    injector: Mutex<Vec<Task>>,
    injected: AtomicUsize,
    remaining: AtomicU64,
    meter: Meter,
    done: Mutex<bool>,
    finished: Condvar,
}

impl Job {
    fn kernel(&self) -> &dyn Kernel {
        // SAFETY: see `Borrowed`.
        unsafe { &*self.borrowed.kernel }
    }

    fn cancelled(&self) -> bool {
        // SAFETY: see `Borrowed`.
        unsafe { &*self.borrowed.cancel }.load(Relaxed)
    }

    fn push(&self, me: usize, t: Task) {
        if let Err(t) = self.deques[me].push(t) {
            let mut q = self.injector.lock().unwrap();
            q.push(t);
            self.injected.store(q.len(), Release);
        }
    }

    /// A task, and whether it came from this worker's own deque.
    fn take(&self, me: usize, rng: &mut u64) -> Option<(Task, bool)> {
        if let Some(t) = self.deques[me].pop() {
            return Some((t, true));
        }
        if self.injected.load(Acquire) > 0 {
            let mut q = self.injector.lock().unwrap();
            if let Some(t) = q.pop() {
                self.injected.store(q.len(), Release);
                return Some((t, false));
            }
        }
        let n = self.deques.len();
        *rng ^= *rng << 13;
        *rng ^= *rng >> 7;
        *rng ^= *rng << 17;
        let start = (*rng % n as u64) as usize;
        for k in 0..n {
            let v = (start + k) % n;
            if v == me {
                continue;
            }
            loop {
                match self.deques[v].steal() {
                    Steal::Task(t) => return Some((t, false)),
                    Steal::Empty => break,
                    Steal::Retry => std::hint::spin_loop(),
                }
            }
        }
        None
    }
}

impl Pool {
    pub fn new(threads: usize) -> Self {
        let shared = Arc::new(Shared {
            threads,
            jobs: Mutex::new(Vec::new()),
            generation: AtomicU64::new(0),
            sleepers: AtomicUsize::new(0),
            sleep: Mutex::new(()),
            wake: Condvar::new(),
            shutdown: AtomicBool::new(false),
            next_seq: AtomicU64::new(0),
        });
        let workers = (0..threads)
            .map(|me| {
                let sh = shared.clone();
                std::thread::Builder::new()
                    .name(format!("worker-{me}"))
                    .spawn(move || sh.work(me))
                    .expect("spawn worker")
            })
            .collect();
        Pool { shared, workers }
    }

    pub fn threads(&self) -> usize {
        self.shared.threads
    }

    /// Runs `k` to completion or cancellation; higher `priority` jobs are served first.
    pub fn run(&self, k: &dyn Kernel, budget: u64, priority: u8, cancel: &AtomicBool) -> Report {
        let sh = &self.shared;
        let n = k.domain().len();
        let meter = Meter::new(sh.threads);
        if n == 0 {
            return meter.report(0.0);
        }
        // SAFETY: only the lifetime changes; see `Borrowed` for why it is long enough.
        let kernel = unsafe {
            std::mem::transmute::<*const (dyn Kernel + '_), *const (dyn Kernel + 'static)>(k)
        };
        let job = Arc::new(Job {
            borrowed: Borrowed { kernel, cancel },
            budget,
            priority,
            seq: sh.next_seq.fetch_add(1, Relaxed),
            deques: (0..sh.threads)
                .map(|_| Deque::new(DEQUE_CAPACITY))
                .collect(),
            injector: Mutex::new(vec![Task::items(0, n)]),
            injected: AtomicUsize::new(1),
            remaining: AtomicU64::new(k.domain().weight_to(n)),
            meter,
            done: Mutex::new(false),
            finished: Condvar::new(),
        });
        {
            let mut jobs = sh.jobs.lock().unwrap();
            jobs.push(job.clone());
            jobs.sort_by_key(|j| (std::cmp::Reverse(j.priority), j.seq));
            sh.generation.fetch_add(1, SeqCst);
        }
        sh.wake_all();
        let mut done = job.done.lock().unwrap();
        while !*done {
            done = job.finished.wait(done).unwrap();
        }
        job.meter.report(0.0)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, SeqCst);
        self.shared.wake_all();
        for w in self.workers.drain(..) {
            w.join().unwrap();
        }
    }
}

impl Shared {
    fn work(&self, me: usize) {
        let mut rng = 0x9E37_79B9_7F4A_7C15 ^ (me as u64 + 1);
        let mut seen = u64::MAX;
        let mut jobs: Vec<Arc<Job>> = Vec::new();
        let mut idle = 0u32;
        // Work done but not yet subtracted from its job's remaining weight. Subtracting once
        // per run of tasks from this worker's own deque, instead of once per morsel, keeps
        // workers off the job's shared counter; it is settled before taking work from anywhere
        // else and before idling, so a job can't wait on it.
        let mut owed: Option<(Arc<Job>, u64)> = None;
        while !self.shutdown.load(Acquire) {
            let g = self.generation.load(SeqCst);
            if g != seen {
                jobs = self.jobs.lock().unwrap().clone();
                seen = g;
            }
            let found = match find(&jobs, me, &mut rng) {
                Some(x) => Some(x),
                None => {
                    self.settle(&mut owed);
                    if idle < SPINS {
                        std::hint::spin_loop();
                        None
                    } else if idle < YIELDS {
                        std::thread::yield_now();
                        None
                    } else {
                        idle = 0;
                        self.sleep_or_find(&jobs, seen, me, &mut rng)
                    }
                }
            };
            match found {
                Some((j, t, own)) => {
                    idle = 0;
                    let job = &jobs[j];
                    if !(own && owed.as_ref().is_some_and(|(o, _)| Arc::ptr_eq(o, job))) {
                        self.settle(&mut owed);
                        owed = Some((job.clone(), 0));
                    }
                    let w = self.execute(job, me, t);
                    owed.as_mut().unwrap().1 += w;
                }
                None => idle += 1,
            }
        }
    }

    fn settle(&self, owed: &mut Option<(Arc<Job>, u64)>) {
        if let Some((job, w)) = owed.take()
            && w > 0
            && job.remaining.fetch_sub(w, AcqRel) == w
        {
            self.complete(&job);
        }
    }

    /// Runs `t`, after splitting off halves for others while it is over the budget, and
    /// returns the weight it ended up with. Every task accounts for its own final weight, so
    /// the job's total is subtracted exactly once.
    fn execute(&self, job: &Job, me: usize, mut t: Task) -> u64 {
        let d = job.kernel().domain();
        if !job.cancelled() {
            while d.weight(t) > job.budget {
                let Some((a, b)) = d.split(t) else { break };
                job.push(me, b);
                self.published();
                t = a;
            }
            job.meter.time(me, || job.kernel().run(t));
        }
        d.work(t)
    }

    fn complete(&self, job: &Job) {
        {
            let mut jobs = self.jobs.lock().unwrap();
            jobs.retain(|j| !std::ptr::eq(&**j, job));
            self.generation.fetch_add(1, SeqCst);
        }
        *job.done.lock().unwrap() = true;
        job.finished.notify_all();
    }

    /// After pushing work: wakes a sleeper if there is one. The fence orders the push before
    /// the load, against the fence in `sleep_or_find`.
    fn published(&self) {
        fence(SeqCst);
        if self.sleepers.load(Relaxed) > 0 {
            let _g = self.sleep.lock().unwrap();
            self.wake.notify_one();
        }
    }

    fn wake_all(&self) {
        let _g = self.sleep.lock().unwrap();
        self.wake.notify_all();
    }

    /// Counts this worker as a sleeper, looks for work once more, and sleeps if there is none
    /// and the job list is still `seen`. Holding `sleep` until the wait starts means a notify
    /// sent after the last look reaches this worker.
    fn sleep_or_find(
        &self,
        jobs: &[Arc<Job>],
        seen: u64,
        me: usize,
        rng: &mut u64,
    ) -> Option<(usize, Task, bool)> {
        let g = self.sleep.lock().unwrap();
        self.sleepers.fetch_add(1, Relaxed);
        fence(SeqCst);
        let found = find(jobs, me, rng);
        if found.is_none() && self.generation.load(SeqCst) == seen && !self.shutdown.load(SeqCst) {
            drop(self.wake.wait(g).unwrap());
        } else {
            drop(g);
        }
        self.sleepers.fetch_sub(1, Relaxed);
        found
    }
}

/// The first task in priority order: from this worker's deque, the job's shared queue, or
/// another worker's deque.
fn find(jobs: &[Arc<Job>], me: usize, rng: &mut u64) -> Option<(usize, Task, bool)> {
    jobs.iter()
        .enumerate()
        .find_map(|(i, j)| j.take(me, rng).map(|(t, own)| (i, t, own)))
}
