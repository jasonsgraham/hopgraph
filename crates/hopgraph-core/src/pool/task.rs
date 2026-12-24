//! Morsels: what the pool hands to a kernel.
//!
//! A job runs over a [`Domain`]: a sequence of items (nodes, rows, chunks), each optionally with
//! a list (its neighbors). A [`Task`] is a range of items, or part of one item's list when that
//! list alone is over the budget: degree-aware splitting (architecture §3.3A). Work is measured
//! in list entries plus [`ITEM_COST`] per item.

/// The weight of one item, in list entries. At the default budget a morsel of items with empty
/// lists holds 2,048 of them: the morsel of architecture §3.3A.
pub const ITEM_COST: u64 = 32;

/// The default morsel budget, in weight: 2,048 items, or 65,504 entries of one list
/// (decision 0003).
pub const BUDGET: u64 = 2_048 * ITEM_COST;

/// A morsel: items `lo..hi` with their whole lists, or entries `a..b` of item `lo`'s list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Task {
    /// The first item.
    pub lo: u64,
    /// One past the last item. `lo + 1` for a part.
    pub hi: u64,
    /// Entries `a..b` of item `lo`'s list, for a task that covers part of one list. `None`:
    /// the whole lists of `lo..hi`.
    pub part: Option<(u64, u64)>,
}

impl Task {
    /// Items `lo..hi` with their whole lists.
    pub fn items(lo: u64, hi: u64) -> Task {
        Task { lo, hi, part: None }
    }

    /// Entries `a..b` of `item`'s list; `a < b`.
    pub fn part(item: u64, a: u64, b: u64) -> Task {
        debug_assert!(a < b);
        Task {
            lo: item,
            hi: item + 1,
            part: Some((a, b)),
        }
    }

    /// Three words for a deque slot. A part is never empty, so its end is never 0, and the
    /// third word tells the two kinds apart.
    pub(super) fn encode(self) -> [u64; 3] {
        match self.part {
            None => [self.lo, self.hi, 0],
            Some((a, b)) => [self.lo, a, b],
        }
    }

    pub(super) fn decode([w0, w1, w2]: [u64; 3]) -> Task {
        if w2 == 0 {
            Task::items(w0, w1)
        } else {
            Task::part(w0, w1, w2)
        }
    }

    /// `list` restricted to this task's part, if it has one.
    pub fn slice<'a, T>(&self, list: &'a [T]) -> &'a [T] {
        match self.part {
            None => list,
            Some((a, b)) => &list[a as usize..b as usize],
        }
    }
}

/// What a job runs over.
#[derive(Clone, Copy, Debug)]
pub enum Domain<'a> {
    /// Item `i`'s list has `prefix[i + 1] - prefix[i]` entries: a CSR offsets array, whole or
    /// a slice of one.
    Lists(&'a [u64]),
    /// Items without lists.
    Items(u64),
}

impl Domain<'_> {
    /// The number of items.
    pub fn len(&self) -> u64 {
        match self {
            Domain::Lists(p) => p.len().saturating_sub(1) as u64,
            Domain::Items(n) => *n,
        }
    }

    /// Whether there are no items.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The weight of items `0..i`.
    pub(super) fn weight_to(&self, i: u64) -> u64 {
        let items = i * ITEM_COST;
        match self {
            Domain::Lists(p) => items + (p[i as usize] - p[0]),
            Domain::Items(_) => items,
        }
    }

    fn list_len(&self, i: u64) -> u64 {
        match self {
            Domain::Lists(p) => p[i as usize + 1] - p[i as usize],
            Domain::Items(_) => 0,
        }
    }

    /// A task's weight, which the budget bounds.
    pub(super) fn weight(&self, t: Task) -> u64 {
        match t.part {
            Some((a, b)) => ITEM_COST + (b - a),
            None => self.weight_to(t.hi) - self.weight_to(t.lo),
        }
    }

    /// The weight `t` accounts for, which splitting conserves: a part carries its entries, and
    /// the item's cost goes with the part that starts the list.
    pub(super) fn work(&self, t: Task) -> u64 {
        match t.part {
            Some((a, b)) => (b - a) + if a == 0 { ITEM_COST } else { 0 },
            None => self.weight_to(t.hi) - self.weight_to(t.lo),
        }
    }

    /// The largest `hi` in `lo + 1..=end` with weight(`lo..hi`) ≤ `w`, and `lo + 1` if there is
    /// none.
    fn reach(&self, lo: u64, end: u64, w: u64) -> u64 {
        let base = self.weight_to(lo);
        let (mut a, mut b) = (lo + 1, end);
        while a < b {
            let m = a + (b - a).div_ceil(2);
            if self.weight_to(m) - base <= w {
                a = m;
            } else {
                b = m - 1;
            }
        }
        a
    }

    /// Halves `t` by weight: at an item boundary, or in the middle of its one list. `None` if
    /// `t` is a single entry or a single item without a list.
    pub(super) fn split(&self, t: Task) -> Option<(Task, Task)> {
        match t.part {
            None if t.hi - t.lo >= 2 => {
                let mid = self.reach(t.lo, t.hi - 1, self.weight(t) / 2);
                Some((Task::items(t.lo, mid), Task::items(mid, t.hi)))
            }
            None => {
                let len = self.list_len(t.lo);
                (len >= 2).then(|| (Task::part(t.lo, 0, len / 2), Task::part(t.lo, len / 2, len)))
            }
            Some((a, b)) if b - a >= 2 => {
                let m = a + (b - a) / 2;
                Some((Task::part(t.lo, a, m), Task::part(t.lo, m, b)))
            }
            Some(_) => None,
        }
    }
}
