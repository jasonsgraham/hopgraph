//! Morsels: what every scheduler hands to a kernel.
//!
//! A job runs over a [`Domain`]: a sequence of items (nodes, or the nodes of a frontier), each
//! with a list (its neighbors). A [`Task`] is a range of items, or part of one item's list when
//! that list alone is over the budget: that is degree-aware splitting (architecture §3.3). Work
//! is measured in list entries plus [`ITEM_COST`] per item.

/// The weight of one item, in list entries. At the default budget a morsel of items with empty
/// lists holds 2,048 of them: the morsel of architecture §3.3.
pub const ITEM_COST: u64 = 32;
/// The default morsel budget, in weight: 2,048 items, or 65,504 entries of one list.
pub const BUDGET: u64 = 2_048 * ITEM_COST;
/// Items per morsel for the node-range scheduler, which ignores list lengths.
pub const NODE_MORSEL: u32 = 2_048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Task {
    pub lo: u32,
    pub hi: u32,
    /// Entries `a..b` of item `lo`'s list, for a task that covers part of one list
    /// (`hi == lo + 1`). `None`: the whole lists of `lo..hi`.
    pub part: Option<(u32, u32)>,
}

impl Task {
    pub fn items(lo: u32, hi: u32) -> Self {
        Task { lo, hi, part: None }
    }

    pub fn part(item: u32, a: u32, b: u32) -> Self {
        debug_assert!(a < b);
        Task {
            lo: item,
            hi: item + 1,
            part: Some((a, b)),
        }
    }

    /// Two words for a deque slot. A part is never empty, so its word is never 0.
    pub fn encode(self) -> [u64; 2] {
        let w = |a: u32, b: u32| u64::from(a) | u64::from(b) << 32;
        [w(self.lo, self.hi), self.part.map_or(0, |(a, b)| w(a, b))]
    }

    pub fn decode([w0, w1]: [u64; 2]) -> Self {
        Task {
            lo: w0 as u32,
            hi: (w0 >> 32) as u32,
            part: (w1 != 0).then_some((w1 as u32, (w1 >> 32) as u32)),
        }
    }

    /// `list` restricted to this task's part, if it has one.
    pub fn slice<'a>(&self, list: &'a [u32]) -> &'a [u32] {
        match self.part {
            None => list,
            Some((a, b)) => &list[a as usize..b as usize],
        }
    }
}

#[derive(Clone, Copy)]
pub enum Domain<'a> {
    /// Item `i`'s list has `prefix[i + 1] - prefix[i]` entries.
    Lists(&'a [u64]),
    /// Items without lists.
    Items(u32),
}

impl<'a> Domain<'a> {
    pub fn len(&self) -> u32 {
        match self {
            Domain::Lists(p) => (p.len() - 1) as u32,
            Domain::Items(n) => *n,
        }
    }

    /// The weight of items `0..i`.
    pub fn weight_to(&self, i: u32) -> u64 {
        let items = u64::from(i) * ITEM_COST;
        match self {
            Domain::Lists(p) => items + (p[i as usize] - p[0]),
            Domain::Items(_) => items,
        }
    }

    pub fn list_len(&self, i: u32) -> u64 {
        match self {
            Domain::Lists(p) => p[i as usize + 1] - p[i as usize],
            Domain::Items(_) => 0,
        }
    }

    pub fn weight(&self, t: Task) -> u64 {
        match t.part {
            Some((a, b)) => ITEM_COST + u64::from(b - a),
            None => self.weight_to(t.hi) - self.weight_to(t.lo),
        }
    }

    /// The weight `t` accounts for, which splitting conserves: a part carries its entries, and
    /// the item's cost goes with the part that starts the list.
    pub fn work(&self, t: Task) -> u64 {
        match t.part {
            Some((a, b)) => u64::from(b - a) + if a == 0 { ITEM_COST } else { 0 },
            None => self.weight_to(t.hi) - self.weight_to(t.lo),
        }
    }

    /// The largest `hi` in `lo + 1..=end` with weight(`lo..hi`) ≤ `w`, and `lo + 1` if there is
    /// none.
    fn reach(&self, lo: u32, end: u32, w: u64) -> u32 {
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
    pub fn split(&self, t: Task) -> Option<(Task, Task)> {
        match t.part {
            None if t.hi - t.lo >= 2 => {
                let mid = self.reach(t.lo, t.hi - 1, self.weight(t) / 2);
                Some((Task::items(t.lo, mid), Task::items(mid, t.hi)))
            }
            None => {
                let len = u32::try_from(self.list_len(t.lo)).expect("a list over 2^32 entries");
                (len >= 2).then(|| (Task::part(t.lo, 0, len / 2), Task::part(t.lo, len / 2, len)))
            }
            Some((a, b)) if b - a >= 2 => {
                let m = a + (b - a) / 2;
                Some((Task::part(t.lo, a, m), Task::part(t.lo, m, b)))
            }
            Some(_) => None,
        }
    }

    /// Items `lo..hi` cut in order into morsels of at most `budget` weight; an item over the
    /// budget by itself becomes parts of its list.
    pub fn cut(&self, lo: u32, hi: u32, budget: u64) -> Cut<'a> {
        Cut {
            d: *self,
            at: lo,
            end: hi,
            next_entry: 0,
            budget,
        }
    }
}

pub struct Cut<'a> {
    d: Domain<'a>,
    at: u32,
    end: u32,
    /// Where the next part of item `at`'s list starts, while it is being cut into parts.
    next_entry: u32,
    budget: u64,
}

impl Iterator for Cut<'_> {
    type Item = Task;

    fn next(&mut self) -> Option<Task> {
        if self.at >= self.end {
            return None;
        }
        let i = self.at;
        let len = self.d.list_len(i);
        if ITEM_COST + len > self.budget && len >= 2 {
            let step = self.budget.saturating_sub(ITEM_COST).max(1);
            let a = self.next_entry;
            let b = (u64::from(a) + step).min(len) as u32;
            if u64::from(b) == len {
                self.at += 1;
                self.next_entry = 0;
            } else {
                self.next_entry = b;
            }
            return Some(Task::part(i, a, b));
        }
        let hi = self.d.reach(i, self.end, self.budget);
        self.at = hi;
        Some(Task::items(i, hi))
    }
}
