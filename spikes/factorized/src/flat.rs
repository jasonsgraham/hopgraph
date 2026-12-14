//! The flat baseline: a vectorized pipeline whose intermediate results are flat chunks of up to
//! 2,048 rows, one u32 column per pattern variable. `Expand` copies each input row's columns once
//! per neighbor, which is what factorization avoids. Filters are pushed down to the hop they
//! constrain, so rows that fail are never produced; chunks are reused, not reallocated.

use crate::csr::{Dir, Graph};

pub const CHUNK: usize = 2048;

/// A flat chunk: `cols[i][r]` is variable i of row r.
pub struct Chunk {
    pub cols: Vec<Vec<u32>>,
    pub len: usize,
}

impl Chunk {
    fn new(vars: usize) -> Self {
        Self {
            cols: (0..vars).map(|_| vec![0; CHUNK]).collect(),
            len: 0,
        }
    }
}

/// Consumes full chunks; returns false to stop the pipeline (LIMIT).
pub trait Sink {
    fn consume(&mut self, chunk: &Chunk) -> bool;
}

/// One hop of a path pattern: the lists it follows, and an optional predicate on the node it binds.
pub struct Hop<'a> {
    pub dirs: Vec<Dir>,
    pub filter: Option<&'a (dyn Fn(u32) -> bool + Sync)>,
}

/// A path pattern `(v0)-(v1)-…-(vk)` from bound sources. With `unique`, a row may not use the
/// same edge for two adjacent hops (Cypher's relationship uniqueness; exact for graphs without
/// parallel edges, where an edge is its (source, target) pair).
pub struct PathPattern<'a> {
    pub hops: Vec<Hop<'a>>,
    pub unique: bool,
}

/// Runs the pattern for one source, starting from a slice of its first hop's list in direction
/// `d0` (a morsel), and pushes chunks into `sink`. Returns false if the sink stopped.
pub fn run_path(
    g: &Graph,
    p: &PathPattern,
    source: u32,
    first: &[u32],
    d0: Dir,
    sink: &mut impl Sink,
) -> bool {
    let vars = p.hops.len() + 1;
    let mut chunk = Chunk::new(vars);
    let mut row = vec![0u32; vars];
    let mut dirs = vec![Dir::Out; vars];
    row[0] = source;
    let mut go = true;
    for &v in first {
        if !go {
            break;
        }
        if p.hops[0].filter.is_some_and(|f| !f(v)) {
            continue;
        }
        row[1] = v;
        dirs[1] = d0;
        go = expand(g, p, 2, &mut row, &mut dirs, &mut chunk, sink);
    }
    if go && chunk.len > 0 {
        go = sink.consume(&chunk);
    }
    go
}

/// Same edge for hops reaching `b` (from `a`, direction `d1`) and `c` (from `b`, direction `d2`)?
fn same_edge(a: u32, b: u32, d1: Dir, c: u32, d2: Dir) -> bool {
    let e1 = if d1 == Dir::Out { (a, b) } else { (b, a) };
    let e2 = if d2 == Dir::Out { (b, c) } else { (c, b) };
    e1 == e2
}

fn expand(
    g: &Graph,
    p: &PathPattern,
    depth: usize,
    row: &mut [u32],
    dirs: &mut [Dir],
    chunk: &mut Chunk,
    sink: &mut impl Sink,
) -> bool {
    if depth == row.len() {
        // Materialize the row: every column copied, the cost the factorized form avoids.
        for (col, &v) in chunk.cols.iter_mut().zip(row.iter()) {
            col[chunk.len] = v;
        }
        chunk.len += 1;
        if chunk.len == CHUNK {
            let go = sink.consume(chunk);
            chunk.len = 0;
            return go;
        }
        return true;
    }
    let hop = &p.hops[depth - 1];
    let u = row[depth - 1];
    if depth == row.len() - 1 && hop.filter.is_none() && !p.unique {
        // The last hop, vectorized as a flat engine would: neighbor values copied in bulk into
        // the last column, the bound prefix broadcast into the others.
        let last = depth;
        for &d in &hop.dirs {
            let mut list = g.part(d).list(u);
            while !list.is_empty() {
                let k = list.len().min(CHUNK - chunk.len);
                let (head, rest) = list.split_at(k);
                for (i, col) in chunk.cols.iter_mut().enumerate() {
                    let dst = &mut col[chunk.len..chunk.len + k];
                    if i == last {
                        dst.copy_from_slice(head);
                    } else {
                        dst.fill(row[i]);
                    }
                }
                chunk.len += k;
                list = rest;
                if chunk.len == CHUNK {
                    let go = sink.consume(chunk);
                    chunk.len = 0;
                    if !go {
                        return false;
                    }
                }
            }
        }
        return true;
    }
    for &d in &hop.dirs {
        for &v in g.part(d).list(u) {
            if hop.filter.is_some_and(|f| !f(v)) {
                continue;
            }
            if p.unique && same_edge(row[depth - 2], u, dirs[depth - 1], v, d) {
                continue;
            }
            row[depth] = v;
            dirs[depth] = d;
            if !expand(g, p, depth + 1, row, dirs, chunk, sink) {
                return false;
            }
        }
    }
    true
}

/// The star `(b)-[d1]-(a)-[d2]-(c)` from one source, over a slice of its first list; `c` follows
/// the lists in `dirs2`, in order.
pub fn run_star(g: &Graph, a: u32, first: &[u32], dirs2: &[Dir], sink: &mut impl Sink) -> bool {
    let mut chunk = Chunk::new(3);
    for &b in first {
        for &d2 in dirs2 {
            for &c in g.part(d2).list(a) {
                chunk.cols[0][chunk.len] = a;
                chunk.cols[1][chunk.len] = b;
                chunk.cols[2][chunk.len] = c;
                chunk.len += 1;
                if chunk.len == CHUNK {
                    if !sink.consume(&chunk) {
                        return false;
                    }
                    chunk.len = 0;
                }
            }
        }
    }
    chunk.len == 0 || sink.consume(&chunk)
}
