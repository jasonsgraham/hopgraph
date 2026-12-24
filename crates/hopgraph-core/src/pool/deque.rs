//! A fixed-capacity Chase-Lev work-stealing deque of tasks (Chase and Lev, SPAA 2005), with the
//! memory orderings of Lê, Pop, Cohen, and Zappa Nardelli, "Correct and Efficient Work-Stealing
//! for Weak Memory Models" (PPoPP 2013).
//!
//! The owner pushes and pops at the bottom; thieves steal from the top, so they take the oldest
//! task, which under binary splitting is the largest. Slots are atomic words: a thief that reads
//! a slot while the owner overwrites it gets a value it then discards (its CAS on `top` fails),
//! with no data race and no unsafe code. When the deque is full, `push` hands the task back and
//! the pool puts it in the job's shared queue instead, so the buffer never grows and never
//! needs reclaiming.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::*, fence};

use super::task::Task;

#[repr(align(128))]
#[derive(Debug)]
struct Pad<T>(T);

#[derive(Debug)]
pub(super) struct Deque {
    top: Pad<AtomicI64>,
    bottom: Pad<AtomicI64>,
    slots: Box<[[AtomicU64; 3]]>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Steal {
    Empty,
    /// Lost a race with the owner or another thief: try again.
    Retry,
    Task(Task),
}

impl Deque {
    /// `capacity` must be a power of two.
    pub(super) fn new(capacity: usize) -> Deque {
        assert!(capacity.is_power_of_two());
        Deque {
            top: Pad(AtomicI64::new(0)),
            bottom: Pad(AtomicI64::new(0)),
            slots: (0..capacity).map(|_| Default::default()).collect(),
        }
    }

    fn slot(&self, i: i64) -> &[AtomicU64; 3] {
        &self.slots[i as usize & (self.slots.len() - 1)]
    }

    fn read(&self, i: i64) -> Task {
        let s = self.slot(i);
        Task::decode([s[0].load(Relaxed), s[1].load(Relaxed), s[2].load(Relaxed)])
    }

    /// Owner only. Gives `t` back if the deque is full.
    pub(super) fn push(&self, t: Task) -> Result<(), Task> {
        let b = self.bottom.0.load(Relaxed);
        let top = self.top.0.load(Acquire);
        if b - top >= self.slots.len() as i64 {
            return Err(t);
        }
        let s = self.slot(b);
        for (slot, word) in s.iter().zip(t.encode()) {
            slot.store(word, Relaxed);
        }
        fence(Release);
        self.bottom.0.store(b + 1, Relaxed);
        Ok(())
    }

    /// Owner only: the newest task.
    pub(super) fn pop(&self) -> Option<Task> {
        let b = self.bottom.0.load(Relaxed) - 1;
        self.bottom.0.store(b, Relaxed);
        fence(SeqCst);
        let t = self.top.0.load(Relaxed);
        if t > b {
            self.bottom.0.store(b + 1, Relaxed);
            return None;
        }
        let x = self.read(b);
        if t == b {
            // The last task: race the thieves for it.
            let won = self
                .top
                .0
                .compare_exchange(t, t + 1, SeqCst, Relaxed)
                .is_ok();
            self.bottom.0.store(b + 1, Relaxed);
            return won.then_some(x);
        }
        Some(x)
    }

    /// Any thread: the oldest task.
    pub(super) fn steal(&self) -> Steal {
        let t = self.top.0.load(Acquire);
        fence(SeqCst);
        let b = self.bottom.0.load(Acquire);
        if t >= b {
            return Steal::Empty;
        }
        let x = self.read(t);
        match self.top.0.compare_exchange(t, t + 1, SeqCst, Relaxed) {
            Ok(_) => Steal::Task(x),
            Err(_) => Steal::Retry,
        }
    }
}
