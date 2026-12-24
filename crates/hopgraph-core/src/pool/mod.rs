//! The work-stealing pool that queries, algorithms, and ingest share (decision 0003,
//! architecture §3.3A).
//!
//! - **One pool per process** ([`Pool::global`]), started with one worker per available CPU and
//!   grown, never shrunk, when a job's [`Limit`] asks for more.
//! - **Jobs**: [`Pool::run`] runs a [`Kernel`] over its [`Domain`] and blocks until it is done.
//!   Each job has a deque per worker and a shared queue that holds its first task and overflow.
//! - **Splitting as work is taken**: a worker halves the task it takes by weight until it is
//!   within the budget, keeps the first half, and pushes the second, so idle workers steal the
//!   largest pieces first. A supernode's list is split only when someone runs it.
//! - **Priorities**: jobs are ordered by [`Priority`], then by age. After every morsel a worker
//!   looks for work in that order, so a new interactive job gets workers within one morsel.
//! - **`threads`**: a worker holds one of a [`Limit`]'s slots while it works on a job that uses
//!   the limit, and gives it back when it moves to a job with another limit or runs out of work.
//!   A session's jobs share its limit, so the session never runs more than `threads` workers
//!   (specs/settings.md).
//! - **Stopping**: cancellation and a failed morsel are checked before every morsel; the job's
//!   remaining tasks are dropped unrun, so stopping takes as long as the morsels in flight.
//! - **Completion**: a job counts the weight it has left ([`Domain`] weights, which splitting
//!   conserves) and is done when that reaches zero. Workers subtract what they did once per run
//!   of tasks from their own deque, not per morsel.
//! - **Sleeping**: idle workers spin briefly, then sleep on a condition variable. A worker going
//!   to sleep counts itself as a sleeper, then looks for work once more; a worker that publishes
//!   work checks for sleepers after publishing. One of the two sees the other, so no wakeup is
//!   lost, and publishing costs no shared write while nobody sleeps.
//!
//! The deque and the sleep protocol are to be model-checked with loom before M3 (decision 0003).

mod deque;
mod task;
#[cfg(test)]
mod tests;

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*, fence};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;

pub use task::{BUDGET, Domain, ITEM_COST, Task};

use crate::error::{Error, Result};
use crate::progress::CancellationToken;
use deque::{Deque, Steal};

/// Tasks a worker's deque holds before overflow goes to the job's shared queue.
const DEQUE_CAPACITY: usize = 256;
/// Failed searches for work before a worker yields, and before it sleeps.
const SPINS: u32 = 32;
const YIELDS: u32 = 64;
/// The most workers a pool grows to: the `threads` setting's maximum.
const MAX_WORKERS: usize = 4_096;

/// Work the pool runs in morsels.
pub trait Kernel: Sync {
    /// The items to run over. Called once per morsel; must return the same domain each time.
    fn domain(&self) -> Domain<'_>;

    /// Runs one morsel. An error stops the job: tasks not yet started are dropped, and
    /// [`Pool::run`] returns the first error.
    fn run(&self, task: Task) -> Result<()>;
}

/// The order in which workers serve jobs; among equal priorities, the oldest job first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Algorithms and ingest.
    #[default]
    Batch,
    /// Queries a user waits on: served before any batch job at the next morsel boundary.
    Interactive,
}

/// The most workers that run the jobs sharing this limit at once: a session's `threads`.
#[derive(Debug)]
pub struct Limit {
    threads: usize,
    free: AtomicUsize,
}

impl Limit {
    /// A limit of `threads` workers; `threads` is at least 1.
    pub fn new(threads: usize) -> Arc<Limit> {
        assert!(threads > 0, "a limit of zero threads");
        Arc::new(Limit {
            threads,
            free: AtomicUsize::new(threads),
        })
    }

    /// The number of workers allowed at once.
    pub fn threads(&self) -> usize {
        self.threads
    }

    fn acquire(&self) -> bool {
        let mut free = self.free.load(Relaxed);
        loop {
            if free == 0 {
                return false;
            }
            match self
                .free
                .compare_exchange_weak(free, free - 1, Acquire, Relaxed)
            {
                Ok(_) => return true,
                Err(now) => free = now,
            }
        }
    }

    fn release(&self) {
        self.free.fetch_add(1, Release);
    }
}

/// How [`Pool::run`] runs one job.
#[derive(Clone, Copy, Debug)]
pub struct JobOptions<'a> {
    /// The operation, for the cancellation error ("pagerank was cancelled.").
    pub name: &'a str,
    /// The worker limit the job counts against.
    pub limit: &'a Arc<Limit>,
    /// Checked before every morsel.
    pub cancel: &'a CancellationToken,
    /// Where the job goes in the order of service.
    pub priority: Priority,
    /// The most weight per morsel; [`BUDGET`] by default.
    pub budget: u64,
}

impl<'a> JobOptions<'a> {
    /// A batch job with the default budget.
    pub fn new(
        name: &'a str,
        limit: &'a Arc<Limit>,
        cancel: &'a CancellationToken,
    ) -> JobOptions<'a> {
        JobOptions {
            name,
            limit,
            cancel,
            priority: Priority::Batch,
            budget: BUDGET,
        }
    }
}

/// A set of worker threads shared by every job run on it.
#[derive(Debug)]
pub struct Pool {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

#[derive(Debug)]
struct Shared {
    /// Workers started; deques are indexed by worker.
    workers: AtomicUsize,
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

/// The caller's kernel with its lifetime erased. [`Pool::run`] blocks until the job's
/// remaining weight reaches zero, and workers touch the kernel only while running or dropping
/// a task, whose weight is still counted, so it outlives every use.
struct Borrowed(*const (dyn Kernel + 'static));

// SAFETY: the pointee is `Sync` (`Kernel: Sync`) and outlives every use (above).
unsafe impl Send for Borrowed {}
// SAFETY: as above.
unsafe impl Sync for Borrowed {}

impl std::fmt::Debug for Borrowed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Borrowed")
    }
}

/// Why a job stopped early.
enum Failure {
    Error(Error),
    Panic(Box<dyn Any + Send>),
}

impl std::fmt::Debug for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Error(e) => f.debug_tuple("Error").field(e).finish(),
            Failure::Panic(_) => f.write_str("Panic"),
        }
    }
}

#[derive(Debug)]
struct Job {
    kernel: Borrowed,
    cancel: CancellationToken,
    limit: Arc<Limit>,
    budget: u64,
    priority: Priority,
    seq: u64,
    deques: Vec<Deque>,
    injector: Mutex<Vec<Task>>,
    injected: AtomicUsize,
    remaining: AtomicU64,
    /// Set with the first failure; later morsels are dropped.
    failed: AtomicBool,
    failure: Mutex<Option<Failure>>,
    /// Whether cancellation dropped any task unrun.
    skipped: AtomicBool,
    done: Mutex<bool>,
    finished: Condvar,
}

thread_local! {
    /// Set on pool workers, where waiting for a job could deadlock the pool.
    static IN_WORKER: Cell<bool> = const { Cell::new(false) };
}

impl Job {
    fn kernel(&self) -> &dyn Kernel {
        // SAFETY: see `Borrowed`.
        unsafe { &*self.kernel.0 }
    }

    fn fail(&self, failure: Failure) {
        let mut slot = self.failure.lock().unwrap();
        if slot.is_none() {
            *slot = Some(failure);
            self.failed.store(true, Relaxed);
        }
    }

    fn push(&self, me: usize, t: Task) {
        let rejected = match self.deques.get(me) {
            Some(d) => d.push(t).err(),
            None => Some(t),
        };
        if let Some(t) = rejected {
            let mut q = self.injector.lock().unwrap();
            q.push(t);
            self.injected.store(q.len(), Release);
        }
    }

    /// A task, and whether it came from this worker's own deque.
    fn take(&self, me: usize, rng: &mut u64) -> Option<(Task, bool)> {
        if let Some(t) = self.deques.get(me).and_then(Deque::pop) {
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

static GLOBAL: OnceLock<Pool> = OnceLock::new();

impl Pool {
    /// The process's pool, started on first use with one worker per available CPU.
    pub fn global() -> &'static Pool {
        GLOBAL.get_or_init(|| Pool::new(crate::system::available_cpus()))
    }

    /// A pool of `threads` workers (at least 1). Tests and benchmarks use their own; everything
    /// else uses [`Pool::global`].
    pub fn new(threads: usize) -> Pool {
        let pool = Pool {
            shared: Arc::new(Shared {
                workers: AtomicUsize::new(0),
                jobs: Mutex::new(Vec::new()),
                generation: AtomicU64::new(0),
                sleepers: AtomicUsize::new(0),
                sleep: Mutex::new(()),
                wake: Condvar::new(),
                shutdown: AtomicBool::new(false),
                next_seq: AtomicU64::new(0),
            }),
            workers: Mutex::new(Vec::new()),
        };
        pool.grow(threads.max(1));
        pool
    }

    /// The number of workers started.
    pub fn threads(&self) -> usize {
        self.shared.workers.load(Acquire)
    }

    /// Starts workers until there are `threads` of them, up to 4,096.
    fn grow(&self, threads: usize) {
        let mut workers = self.workers.lock().unwrap();
        while workers.len() < threads.min(MAX_WORKERS) {
            let me = workers.len();
            let shared = Arc::clone(&self.shared);
            let handle = std::thread::Builder::new()
                .name(format!("hopgraph-worker-{me}"))
                .spawn(move || shared.work(me))
                .expect("starting a pool worker");
            workers.push(handle);
            self.shared.workers.store(workers.len(), Release);
        }
    }

    /// Runs `kernel` over its domain and returns when every morsel has run or been dropped.
    ///
    /// Errors: the first error a morsel returned; `cancelled` if the token was cancelled and a
    /// morsel was dropped for it. A morsel that panics stops the job, and the panic resumes in
    /// the caller once the job has stopped.
    ///
    /// # Panics
    ///
    /// When called from a pool worker (from inside a kernel): the worker would wait on work that
    /// may need it.
    pub fn run(&self, kernel: &dyn Kernel, options: JobOptions<'_>) -> Result<()> {
        assert!(
            !IN_WORKER.get(),
            "Pool::run called from a pool worker: a kernel can't wait on another job"
        );
        let domain = kernel.domain();
        let items = domain.len();
        if items == 0 {
            return Ok(());
        }
        if self.threads() < options.limit.threads() {
            self.grow(options.limit.threads());
        }
        let sh = &self.shared;
        // SAFETY: only the lifetime changes; see `Borrowed` for why it is long enough.
        let kernel_ptr = unsafe {
            std::mem::transmute::<*const (dyn Kernel + '_), *const (dyn Kernel + 'static)>(kernel)
        };
        let job = Arc::new(Job {
            kernel: Borrowed(kernel_ptr),
            cancel: options.cancel.clone(),
            limit: Arc::clone(options.limit),
            budget: options.budget.max(1),
            priority: options.priority,
            seq: sh.next_seq.fetch_add(1, Relaxed),
            deques: (0..self.threads())
                .map(|_| Deque::new(DEQUE_CAPACITY))
                .collect(),
            injector: Mutex::new(vec![Task::items(0, items)]),
            injected: AtomicUsize::new(1),
            remaining: AtomicU64::new(domain.weight_to(items)),
            failed: AtomicBool::new(false),
            failure: Mutex::new(None),
            skipped: AtomicBool::new(false),
            done: Mutex::new(false),
            finished: Condvar::new(),
        });
        {
            let mut jobs = sh.jobs.lock().unwrap();
            jobs.push(Arc::clone(&job));
            jobs.sort_by_key(|j| (std::cmp::Reverse(j.priority), j.seq));
            sh.generation.fetch_add(1, SeqCst);
        }
        sh.wake_all();
        let mut done = job.done.lock().unwrap();
        while !*done {
            done = job.finished.wait(done).unwrap();
        }
        drop(done);
        match job.failure.lock().unwrap().take() {
            Some(Failure::Panic(payload)) => resume_unwind(payload),
            Some(Failure::Error(error)) => Err(error),
            None if job.skipped.load(Relaxed) => options.cancel.check(options.name),
            None => Ok(()),
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, SeqCst);
        self.shared.wake_all();
        for w in self.workers.get_mut().unwrap().drain(..) {
            w.join().unwrap();
        }
    }
}

/// A worker's view of its slot: the job whose limit it holds a slot of.
type Held = Option<Arc<Job>>;

fn release(held: &mut Held) {
    if let Some(job) = held.take() {
        job.limit.release();
    }
}

impl Shared {
    fn work(&self, me: usize) {
        IN_WORKER.set(true);
        let mut rng = 0x9E37_79B9_7F4A_7C15 ^ (me as u64 + 1);
        let mut seen = u64::MAX;
        let mut jobs: Vec<Arc<Job>> = Vec::new();
        let mut idle = 0u32;
        let mut held: Held = None;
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
            let found = match find(&jobs, me, &mut rng, &mut held) {
                Some(x) => Some(x),
                None => {
                    release(&mut held);
                    self.settle(&mut owed);
                    if idle < SPINS {
                        std::hint::spin_loop();
                        None
                    } else if idle < YIELDS {
                        std::thread::yield_now();
                        None
                    } else {
                        idle = 0;
                        self.sleep_or_find(&jobs, seen, me, &mut rng, &mut held)
                    }
                }
            };
            match found {
                Some((j, t, own)) => {
                    idle = 0;
                    let job = &jobs[j];
                    if !(own && owed.as_ref().is_some_and(|(o, _)| Arc::ptr_eq(o, job))) {
                        self.settle(&mut owed);
                        owed = Some((Arc::clone(job), 0));
                    }
                    let w = self.execute(job, me, t);
                    owed.as_mut().unwrap().1 += w;
                }
                None => idle += 1,
            }
        }
        release(&mut held);
        self.settle(&mut owed);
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
    /// the job's total is subtracted exactly once. A stopped job's tasks are dropped unrun.
    fn execute(&self, job: &Job, me: usize, mut t: Task) -> u64 {
        let d = job.kernel().domain();
        if job.failed.load(Relaxed) {
            return d.work(t);
        }
        if job.cancel.is_cancelled() {
            job.skipped.store(true, Relaxed);
            return d.work(t);
        }
        while d.weight(t) > job.budget {
            let Some((a, b)) = d.split(t) else { break };
            job.push(me, b);
            self.published();
            t = a;
        }
        match catch_unwind(AssertUnwindSafe(|| job.kernel().run(t))) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => job.fail(Failure::Error(error)),
            Err(payload) => job.fail(Failure::Panic(payload)),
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
        held: &mut Held,
    ) -> Option<(usize, Task, bool)> {
        let g = self.sleep.lock().unwrap();
        self.sleepers.fetch_add(1, Relaxed);
        fence(SeqCst);
        let found = find(jobs, me, rng, held);
        if found.is_none() && self.generation.load(SeqCst) == seen && !self.shutdown.load(SeqCst) {
            drop(self.wake.wait(g).unwrap());
        } else {
            drop(g);
        }
        self.sleepers.fetch_sub(1, Relaxed);
        found
    }
}

/// The first task in priority order, from a job whose limit has a slot for this worker: from
/// this worker's deque, the job's shared queue, or another worker's deque. A slot of the same
/// limit carries over between jobs; moving to a job with another limit gives the old slot back.
fn find(
    jobs: &[Arc<Job>],
    me: usize,
    rng: &mut u64,
    held: &mut Held,
) -> Option<(usize, Task, bool)> {
    for (i, job) in jobs.iter().enumerate() {
        let has_slot = held
            .as_ref()
            .is_some_and(|h| Arc::ptr_eq(&h.limit, &job.limit));
        if !has_slot && !job.limit.acquire() {
            continue;
        }
        match job.take(me, rng) {
            Some((t, own)) => {
                if !has_slot {
                    release(held);
                }
                *held = Some(Arc::clone(job));
                return Some((i, t, own));
            }
            None if !has_slot => job.limit.release(),
            None => {}
        }
    }
    None
}
