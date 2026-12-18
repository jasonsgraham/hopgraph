use crate::csr::Part;
use crate::deque::{Deque, Steal};
use crate::kernels::{Gather, Ranks, Triangles, TwoHop};
use crate::sched::{Kernel, Kind, Sched};
use crate::task::{Domain, ITEM_COST, Task};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const BUDGETS: [u64; 3] = [1, 200, 65_536];

/// Deterministic pseudo-random numbers below `m`.
fn rand(x: &mut u64, m: u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x % m
}

/// A skewed graph: node 0 links to everything, node 1 to half of it, and the rest to a few
/// random nodes each, so supernodes are split and their parts stolen.
fn skewed(n: u32) -> Part {
    let mut x = 7;
    let lists: Vec<Vec<u32>> = (0..n)
        .map(|u| {
            let mut l: Vec<u32> = match u {
                0 => (1..n).collect(),
                1 => (0..n).step_by(2).filter(|&v| v != 1).collect(),
                _ => (0..rand(&mut x, 12))
                    .map(|_| rand(&mut x, u64::from(n)) as u32)
                    .collect(),
            };
            l.sort_unstable();
            l
        })
        .collect();
    Part::from_lists(&lists)
}

/// Counts every visit of every item and list entry.
struct Cover {
    prefix: Vec<u64>,
    whole: Vec<AtomicU32>,
    entries: Vec<AtomicU32>,
}

impl Cover {
    fn new(lens: &[u64]) -> Self {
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
    fn run(&self, t: Task) {
        for i in t.lo..t.hi {
            let (lo, hi) = (self.prefix[i as usize], self.prefix[i as usize + 1]);
            let (a, b) = match t.part {
                None => {
                    self.whole[i as usize].fetch_add(1, Relaxed);
                    (lo, hi)
                }
                Some((a, b)) => (lo + u64::from(a), lo + u64::from(b)),
            };
            assert!(b <= hi, "a part past the end of its list");
            for e in a..b {
                self.entries[e as usize].fetch_add(1, Relaxed);
            }
        }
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
    d.push(Task::part(9, 3, 5)).unwrap();
    assert_eq!(d.pop(), Some(Task::part(9, 3, 5)));
    assert_eq!(d.pop(), Some(Task::items(2, 3)));
    assert_eq!(d.steal(), Steal::Task(Task::items(1, 2)));
    assert_eq!(d.pop(), None);
    assert_eq!(d.steal(), Steal::Empty);
}

#[test]
fn deque_hands_out_every_task_once_under_concurrent_theft() {
    const N: u32 = 200_000;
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
fn every_scheduler_covers_each_item_and_entry_exactly_once() {
    let mut x = 11;
    let mut lens: Vec<u64> = (0..20_000).map(|_| rand(&mut x, 40)).collect();
    lens[17] = 100_000;
    lens[18] = 0;
    lens[19_999] = 70_001;
    for kind in Kind::ALL {
        let s = Sched::new(kind, 4);
        for budget in BUDGETS {
            let k = Cover::new(&lens);
            s.run(&k, budget, 0, &AtomicBool::new(false));
            for (i, &len) in lens.iter().enumerate() {
                let w = k.whole[i].load(Relaxed);
                // An item is run whole once, or split into parts (len ≥ 2) and never run whole.
                assert!(
                    w == 1 || (w == 0 && len >= 2),
                    "{}, budget {budget}: item {i} run whole {w} times",
                    kind.name()
                );
            }
            let bad = k.entries.iter().filter(|c| c.load(Relaxed) != 1).count();
            assert_eq!(bad, 0, "{}, budget {budget}", kind.name());
        }
    }
}

#[test]
fn cut_respects_the_budget_and_splits_only_oversized_lists() {
    let prefix = [0u64, 5, 5, 1_000, 1_010, 1_020];
    let d = Domain::Lists(&prefix);
    let tasks: Vec<Task> = d.cut(0, 5, 200).collect();
    assert_eq!(
        tasks,
        vec![
            Task::items(0, 2),
            Task::part(2, 0, 168),
            Task::part(2, 168, 336),
            Task::part(2, 336, 504),
            Task::part(2, 504, 672),
            Task::part(2, 672, 840),
            Task::part(2, 840, 995),
            Task::items(3, 5),
        ]
    );
    assert!(tasks.iter().all(|&t| d.weight(t) <= 200));
    assert_eq!(d.weight(Task::items(0, 5)), 5 * ITEM_COST + 1_020);
}

#[test]
fn kernels_give_the_same_answer_under_every_scheduler_and_budget() {
    let g = skewed(30_000);
    // Directed: out-lists from `g`, in-lists by transposing it.
    let mut inl = vec![Vec::new(); g.nodes() as usize];
    for u in 0..g.nodes() {
        for &v in g.list(u) {
            inl[v as usize].push(u);
        }
    }
    let inn = Part::from_lists(&inl);
    let both = Part::from_lists(
        &(0..g.nodes())
            .map(|u| {
                let mut l = [g.list(u), &inl[u as usize][..]].concat();
                l.sort_unstable();
                l
            })
            .collect::<Vec<_>>(),
    );

    // References, sequentially.
    let ranks = Ranks::new(&g);
    let seq_rank: Vec<f64> = (0..inn.nodes())
        .map(|v| {
            inn.list(v)
                .iter()
                .map(|&u| 1.0 / f64::from(g.nodes()) / g.degree(u) as f64)
                .sum()
        })
        .collect();
    let seq_two: u64 = g.list(0).iter().map(|&u| g.degree(u)).sum();
    let tri = Triangles::new(&both);
    let seq_tri = {
        let o = &tri.oriented;
        let mut c = 0u64;
        for u in 0..o.nodes() {
            for &v in o.list(u) {
                c += o.list(v).iter().filter(|w| o.list(u).contains(w)).count() as u64;
            }
        }
        c
    };
    assert!(seq_tri > 0);

    let never = AtomicBool::new(false);
    for kind in Kind::ALL {
        let s = Sched::new(kind, 4);
        for budget in BUDGETS {
            let at = format!("{}, budget {budget}", kind.name());
            ranks.clear_next();
            s.run(
                &Gather {
                    inn: &inn,
                    ranks: &ranks,
                },
                budget,
                0,
                &never,
            );
            for (v, want) in seq_rank.iter().enumerate() {
                let got = f64::from_bits(ranks.next[v].load(Relaxed));
                assert!(
                    (got - want).abs() <= 1e-12 * want.abs().max(1e-300),
                    "{at}: node {v}"
                );
            }
            let two = TwoHop::new(&g, 0);
            s.run(&two, budget, 0, &never);
            assert_eq!(two.entries.load(Relaxed), seq_two, "{at}");
            tri.count.store(0, Relaxed);
            s.run(&tri, budget, 0, &never);
            assert_eq!(tri.count.load(Relaxed), seq_tri, "{at}");
        }
    }
}

/// Sleeps per item and cancels itself after its first morsel.
struct SelfCancel<'a> {
    n: u32,
    cancel: &'a AtomicBool,
    ran: AtomicU64,
}

impl Kernel for SelfCancel<'_> {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, t: Task) {
        self.ran.fetch_add(u64::from(t.hi - t.lo), Relaxed);
        std::thread::sleep(Duration::from_micros(200));
        self.cancel.store(true, Relaxed);
    }
}

#[test]
fn cancelled_jobs_stop_within_the_morsels_in_flight() {
    for kind in Kind::ALL {
        let s = Sched::new(kind, 4);
        let cancel = AtomicBool::new(false);
        let k = SelfCancel {
            n: 2_000_000,
            cancel: &cancel,
            ran: AtomicU64::new(0),
        };
        s.run(&k, 2_048 * ITEM_COST, 0, &cancel);
        // At most a morsel per worker after the flag, plus the one that set it.
        let ran = k.ran.load(Relaxed);
        assert!(ran <= 2 * 4 * 2_048, "{}: ran {ran} items", kind.name());
    }
}

/// One item per morsel, each sleeping `ms`.
struct Sleepy {
    n: u32,
    ms: u64,
}

impl Kernel for Sleepy {
    fn domain(&self) -> Domain<'_> {
        Domain::Items(self.n)
    }
    fn run(&self, t: Task) {
        std::thread::sleep(Duration::from_millis(self.ms * u64::from(t.hi - t.lo)));
    }
}

#[test]
fn a_high_priority_job_overtakes_a_running_one_in_the_custom_pool() {
    let s = Sched::new(Kind::Custom, 2);
    let never = AtomicBool::new(false);
    let long_done = AtomicBool::new(false);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            s.run(&Sleepy { n: 400, ms: 2 }, ITEM_COST, 0, &never);
            long_done.store(true, Relaxed);
        });
        std::thread::sleep(Duration::from_millis(40));
        let t = Instant::now();
        s.run(&Sleepy { n: 4, ms: 1 }, ITEM_COST, 1, &never);
        let short = t.elapsed();
        assert!(!long_done.load(Relaxed), "the long job finished first");
        assert!(
            short < Duration::from_millis(100),
            "short job took {short:?}"
        );
    });
}
