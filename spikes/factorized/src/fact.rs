//! Factorized batches (architecture §3.7): a batch is a tree of groups instead of a flat table.
//!
//! - Group 0 is the root: one row per bound value (a morsel of source nodes).
//! - `Expand` appends a child group. Each parent row owns a contiguous run of the child's rows,
//!   so a parent's columns are never repeated per child row.
//! - A child group is **implicit** when its rows are exactly its parent's CSR lists: nothing is
//!   stored, and reading a run means reading a list in place. It becomes **explicit** (values plus
//!   per-parent-row offsets) when a filter removes rows, or when it holds one morsel of a
//!   supernode's list (a borrowed slice of the CSR, still no copy).
//!
//! Aggregates run over the tree without enumerating rows: a row's multiplicity is the product,
//! over its child groups, of the sum of its children's multiplicities, and an implicit leaf's sum
//! is a degree. `flatten` enumerates rows only where an operator needs them.

use crate::csr::{Dir, Graph};
use std::borrow::Cow;

pub enum Rows<'g> {
    /// One row per value.
    Root(Cow<'g, [u32]>),
    /// The rows of parent row `p` are `values[offsets[p]..offsets[p + 1]]`.
    Explicit {
        values: Cow<'g, [u32]>,
        offsets: Vec<usize>,
    },
    /// The rows of a parent row with value `v` are `v`'s lists in these directions, in order.
    Implicit(Vec<Dir>),
}

pub struct Group<'g> {
    pub parent: Option<usize>,
    pub rows: Rows<'g>,
}

pub struct Batch<'g> {
    pub g: &'g Graph,
    pub groups: Vec<Group<'g>>,
    children: Vec<Vec<usize>>,
}

impl<'g> Batch<'g> {
    pub fn root(g: &'g Graph, values: Cow<'g, [u32]>) -> Self {
        Self {
            g,
            groups: vec![Group {
                parent: None,
                rows: Rows::Root(values),
            }],
            children: vec![Vec::new()],
        }
    }

    fn push(&mut self, parent: usize, rows: Rows<'g>) -> usize {
        self.groups.push(Group {
            parent: Some(parent),
            rows,
        });
        self.children.push(Vec::new());
        self.children[parent].push(self.groups.len() - 1);
        self.groups.len() - 1
    }

    /// `Expand`: an implicit child group over `dirs`. Costs nothing until read.
    pub fn expand(&mut self, parent: usize, dirs: &[Dir]) -> usize {
        self.push(parent, Rows::Implicit(dirs.to_vec()))
    }

    /// One morsel of a single-row root's list: the CSR slice itself, borrowed (degree-aware
    /// splitting of a supernode). The caller knows the slice's direction.
    pub fn expand_slice(&mut self, parent: usize, slice: &'g [u32]) -> usize {
        assert_eq!(
            self.len(parent),
            1,
            "a slice child needs a single-row parent"
        );
        let rows = Rows::Explicit {
            values: Cow::Borrowed(slice),
            offsets: vec![0, slice.len()],
        };
        self.push(parent, rows)
    }

    /// Values of an indexed group (root or explicit).
    pub fn values(&self, gi: usize) -> &[u32] {
        match &self.groups[gi].rows {
            Rows::Root(v) | Rows::Explicit { values: v, .. } => v,
            Rows::Implicit(_) => panic!("implicit groups have no row index"),
        }
    }

    /// Rows of an indexed group.
    pub fn len(&self, gi: usize) -> usize {
        self.values(gi).len()
    }

    fn value(&self, gi: usize, row: usize) -> u32 {
        self.values(gi)[row]
    }

    /// Calls `f(value, row)` for the rows of group `c` under the parent row (`pv`, `pr`).
    /// Explicit rows carry their index; implicit rows don't have one.
    pub fn for_children(
        &self,
        c: usize,
        pv: u32,
        pr: Option<usize>,
        mut f: impl FnMut(u32, Option<usize>),
    ) {
        match &self.groups[c].rows {
            Rows::Root(_) => unreachable!("the root has no parent"),
            Rows::Explicit { values, offsets } => {
                let p = pr.expect("an explicit group's parent rows are indexed");
                for (r, &v) in values
                    .iter()
                    .enumerate()
                    .take(offsets[p + 1])
                    .skip(offsets[p])
                {
                    f(v, Some(r));
                }
            }
            Rows::Implicit(dirs) => {
                for &d in dirs {
                    for &v in self.g.part(d).list(pv) {
                        f(v, None);
                    }
                }
            }
        }
    }

    /// The rows of group `c` under one parent row as slices: one per list, or one range of an
    /// explicit group. Vectorized operators read runs this way.
    pub fn child_slices(&self, c: usize, pv: u32, pr: Option<usize>, mut f: impl FnMut(&[u32])) {
        match &self.groups[c].rows {
            Rows::Root(_) => unreachable!("the root has no parent"),
            Rows::Explicit { values, offsets } => {
                let p = pr.expect("an explicit group's parent rows are indexed");
                f(&values[offsets[p]..offsets[p + 1]]);
            }
            Rows::Implicit(dirs) => {
                for &d in dirs {
                    f(self.g.part(d).list(pv));
                }
            }
        }
    }

    /// `Filter` on one group: keeps the rows whose value passes. The group becomes explicit; its
    /// parent must be indexed (root or explicit), because the kept rows are stored per parent row.
    pub fn filter(&mut self, gi: usize, pred: impl Fn(u32) -> bool) {
        let p = self.groups[gi]
            .parent
            .expect("filter the root by building it filtered");
        let mut values = Vec::new();
        let mut offsets = vec![0];
        for pr in 0..self.len(p) {
            self.for_children(gi, self.value(p, pr), Some(pr), |v, _| {
                if pred(v) {
                    values.push(v);
                }
            });
            offsets.push(values.len());
        }
        self.groups[gi].rows = Rows::Explicit {
            values: Cow::Owned(values),
            offsets,
        };
    }

    /// The number of flat rows a row of group `gi` stands for, counting only its subtree.
    pub fn mult(&self, gi: usize, v: u32, row: Option<usize>) -> u64 {
        self.children[gi]
            .iter()
            .map(|&c| self.child_sum(c, v, row))
            .product()
    }

    /// Σ of the multiplicities of group `c`'s rows under one parent row.
    fn child_sum(&self, c: usize, pv: u32, pr: Option<usize>) -> u64 {
        let leaf = self.children[c].is_empty();
        match &self.groups[c].rows {
            // The rule that makes a k-hop count a sum of degrees: an implicit leaf is never read.
            Rows::Implicit(dirs) if leaf => dirs.iter().map(|&d| self.g.part(d).degree(pv)).sum(),
            Rows::Explicit { offsets, .. } if leaf => {
                let p = pr.expect("indexed parent");
                (offsets[p + 1] - offsets[p]) as u64
            }
            _ => {
                let mut s = 0;
                self.for_children(c, pv, pr, |v, r| s += self.mult(c, v, r));
                s
            }
        }
    }

    /// `count(*)` over the batch.
    pub fn count(&self) -> u64 {
        (0..self.len(0))
            .map(|r| self.mult(0, self.value(0, r), Some(r)))
            .sum()
    }

    /// Calls `f(values, weight)` for the rows of `target`, where `weight` is the number of flat
    /// rows that carry each value. Decomposable aggregates over one group (sum, count by key,
    /// distinct) run on these runs without flattening. A leaf target arrives as whole runs (its
    /// CSR lists), so the aggregate's inner loop is vectorized; other targets one value at a time.
    pub fn weighted(&self, target: usize, f: &mut impl FnMut(&[u32], u64)) {
        let mut path = vec![target];
        while let Some(p) = self.groups[*path.last().unwrap()].parent {
            path.push(p);
        }
        path.pop(); // the root
        path.reverse();
        for r in 0..self.len(0) {
            self.weighted_from(0, self.value(0, r), Some(r), 1, &path, f);
        }
    }

    fn weighted_from(
        &self,
        gi: usize,
        v: u32,
        row: Option<usize>,
        w: u64,
        path: &[usize],
        f: &mut impl FnMut(&[u32], u64),
    ) {
        let Some((&next, rest)) = path.split_first() else {
            f(&[v], w * self.mult(gi, v, row));
            return;
        };
        // Sibling branches off the path multiply the weight; they are summed, never enumerated.
        let others: u64 = self.children[gi]
            .iter()
            .filter(|&&c| c != next)
            .map(|&c| self.child_sum(c, v, row))
            .product();
        if others == 0 {
            return;
        }
        if rest.is_empty() && self.children[next].is_empty() {
            // A leaf target: each of its rows stands for exactly one flat row per weight unit.
            self.child_slices(next, v, row, |s| f(s, w * others));
            return;
        }
        self.for_children(next, v, row, |u, r| {
            self.weighted_from(next, u, r, w * others, rest, f)
        });
    }

    /// `Flatten`: calls `f(row)` with one value per group (in group order) for every flat row,
    /// until `f` returns false. Siblings expand to their cross product.
    pub fn flatten(&self, f: &mut impl FnMut(&[u32]) -> bool) {
        let n = self.groups.len();
        let (mut vals, mut rows) = (vec![0u32; n], vec![None; n]);
        for r in 0..self.len(0) {
            vals[0] = self.value(0, r);
            rows[0] = Some(r);
            if !self.flatten_from(1, &mut vals, &mut rows, f) {
                return;
            }
        }
    }

    fn flatten_from(
        &self,
        gi: usize,
        vals: &mut Vec<u32>,
        rows: &mut Vec<Option<usize>>,
        f: &mut impl FnMut(&[u32]) -> bool,
    ) -> bool {
        if gi == self.groups.len() {
            return f(vals);
        }
        let p = self.groups[gi].parent.unwrap();
        let (pv, pr) = (vals[p], rows[p]);
        let mut go = true;
        self.for_children(gi, pv, pr, |u, r| {
            if go {
                vals[gi] = u;
                rows[gi] = r;
                go = self.flatten_from(gi + 1, vals, rows, f);
            }
        });
        go
    }
}
