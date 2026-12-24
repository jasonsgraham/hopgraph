//! The neighbor-list oracle: checks a graph's topology against the edge multiset it was built
//! from, through logical IDs, so any layout, ID width, encoding, or `reorder` can be checked
//! against the same input (architecture §1.1, specs/bundle-format.md).
//!
//! For every relationship type it checks that:
//!
//! - **Directed**: the `out` lists, read as (source, target) pairs, are exactly the input
//!   multiset; the `in` lists are their transpose, entry for entry with the same edge IDs.
//! - **Undirected**: the `both` lists hold each edge in both endpoints' lists with one edge ID,
//!   and a self-loop once; read as unordered pairs they are exactly the input multiset.
//! - Every list is sorted by neighbor physical ID.
//! - Edge IDs are unique: within a type, and across types.
//!
//! Which edges a type should hold after `duplicates: dedupe` or `on_missing_endpoint: skip`
//! is the caller's to say: the oracle compares with the multiset it is given.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// A node's logical identity: namespace and logical ID (a JSON number's digits, or a string
/// tagged as `"text"`, as in [`crate::corpus::Endpoint`]).
pub type Key = crate::corpus::Endpoint;

/// The partitions a type has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Direction {
    /// Neighbors are targets (directed types).
    Out,
    /// Neighbors are sources (directed types).
    In,
    /// Undirected types' single partition.
    Both,
}

/// What the oracle reads from a built graph: the bundle reader implements it (M1-11), and the
/// self-tests implement it over plain vectors.
pub trait Topology {
    /// Physical node IDs are `0..nodes()`.
    fn nodes(&self) -> u64;
    /// The node's logical identity.
    fn key(&self, node: u64) -> Key;
    /// Every relationship type, with whether it is directed.
    fn types(&self) -> Vec<(String, bool)>;
    /// `node`'s entries in the type's partition, in stored order: (neighbor, edge ID).
    fn list(&self, rel_type: &str, direction: Direction, node: u64) -> Vec<(u64, u64)>;
}

/// One input edge by logical endpoints.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputEdge {
    /// The relationship type.
    pub rel_type: String,
    /// The source.
    pub source: Key,
    /// The target.
    pub target: Key,
}

/// A difference between the graph and its input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding(pub String);

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Shows at most this many differences per multiset.
const SHOWN: usize = 10;

/// Checks `graph` against `edges`; returns every finding, empty when the graph is right.
pub fn check(graph: &dyn Topology, edges: &[InputEdge]) -> Vec<Finding> {
    let mut out = Vec::new();
    let nodes = graph.nodes();
    let keys: Vec<Key> = (0..nodes).map(|n| graph.key(n)).collect();
    {
        let mut seen = HashMap::new();
        for (n, k) in keys.iter().enumerate() {
            if let Some(first) = seen.insert(k, n) {
                out.push(Finding(format!(
                    "nodes {first} and {n} have the same key {}:{}",
                    k.namespace, k.id
                )));
            }
        }
    }
    let types = graph.types();
    let mut want: BTreeMap<&str, Vec<(Key, Key)>> = BTreeMap::new();
    for e in edges {
        want.entry(&e.rel_type)
            .or_default()
            .push((e.source.clone(), e.target.clone()));
    }
    for name in want.keys() {
        if !types.iter().any(|(t, _)| t == name) {
            out.push(Finding(format!(
                "type {name} has input edges but no partitions"
            )));
        }
    }
    // Edge ID → the type that holds it, across every type.
    let mut owner: HashMap<u64, &str> = HashMap::new();
    for (name, directed) in &types {
        let want = want.get(name.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        let ids = if *directed {
            check_directed(graph, name, nodes, &keys, want, &mut out)
        } else {
            check_undirected(graph, name, nodes, &keys, want, &mut out)
        };
        for id in ids {
            if let Some(other) = owner.insert(id, name)
                && other != name
            {
                out.push(Finding(format!(
                    "edge ID {id} is used by types {other} and {name}"
                )));
            }
        }
    }
    out
}

/// Reads every list of one partition: (node, neighbor, edge ID) per entry, checking order.
fn entries(
    graph: &dyn Topology,
    name: &str,
    dir: Direction,
    nodes: u64,
    out: &mut Vec<Finding>,
) -> Vec<(u64, u64, u64)> {
    let mut all = Vec::new();
    for u in 0..nodes {
        let list = graph.list(name, dir, u);
        if list.windows(2).any(|w| w[0].0 > w[1].0) {
            out.push(Finding(format!(
                "type {name} {dir:?}: node {u}'s list isn't sorted"
            )));
        }
        for (v, id) in list {
            if v >= nodes {
                out.push(Finding(format!(
                    "type {name} {dir:?}: node {u} lists {v}, past the last node"
                )));
                continue;
            }
            all.push((u, v, id));
        }
    }
    all
}

/// Compares two multisets of pairs and reports what is missing and what is extra.
fn same_multiset(
    at: &str,
    mut want: Vec<(Key, Key)>,
    mut got: Vec<(Key, Key)>,
    out: &mut Vec<Finding>,
) {
    want.sort();
    got.sort();
    if want == got {
        return;
    }
    let (mut missing, mut extra) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < want.len() || j < got.len() {
        match (want.get(i), got.get(j)) {
            (Some(a), Some(b)) if a == b => (i, j) = (i + 1, j + 1),
            (Some(a), Some(b)) if a < b => {
                missing.push(a);
                i += 1;
            }
            (Some(a), None) => {
                missing.push(a);
                i += 1;
            }
            (_, Some(b)) => {
                extra.push(b);
                j += 1;
            }
            (None, None) => unreachable!(),
        }
    }
    let show = |v: &[&(Key, Key)]| {
        v.iter()
            .take(SHOWN)
            .map(|(a, b)| format!("{}:{}→{}:{}", a.namespace, a.id, b.namespace, b.id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    out.push(Finding(format!(
        "{at}: {} edges, expected {}; missing {} [{}], unexpected {} [{}]",
        got.len(),
        want.len(),
        missing.len(),
        show(&missing),
        extra.len(),
        show(&extra)
    )));
}

fn check_directed(
    graph: &dyn Topology,
    name: &str,
    nodes: u64,
    keys: &[Key],
    want: &[(Key, Key)],
    out: &mut Vec<Finding>,
) -> Vec<u64> {
    let outs = entries(graph, name, Direction::Out, nodes, out);
    let ins = entries(graph, name, Direction::In, nodes, out);
    let pairs = |e: &[(u64, u64, u64)], flip: bool| -> Vec<(Key, Key)> {
        e.iter()
            .map(|&(u, v, _)| {
                let (s, t) = if flip { (v, u) } else { (u, v) };
                (keys[s as usize].clone(), keys[t as usize].clone())
            })
            .collect()
    };
    same_multiset(
        &format!("type {name} out"),
        want.to_vec(),
        pairs(&outs, false),
        out,
    );
    // `in` must be the transpose of `out`, edge ID for edge ID.
    let by_id = |e: &[(u64, u64, u64)], flip: bool| -> BTreeMap<u64, Vec<(u64, u64)>> {
        let mut m: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
        for &(u, v, id) in e {
            m.entry(id)
                .or_default()
                .push(if flip { (v, u) } else { (u, v) });
        }
        m
    };
    let (o, i) = (by_id(&outs, false), by_id(&ins, true));
    for (id, ends) in &o {
        if ends.len() > 1 {
            out.push(Finding(format!(
                "type {name} out: edge ID {id} appears {} times",
                ends.len()
            )));
        }
    }
    if o != i {
        let differ: Vec<_> = o
            .keys()
            .chain(i.keys())
            .filter(|id| o.get(id) != i.get(id))
            .take(SHOWN)
            .collect();
        out.push(Finding(format!(
            "type {name}: in isn't the transpose of out; edge IDs {differ:?} differ"
        )));
    }
    o.into_keys().collect()
}

fn check_undirected(
    graph: &dyn Topology,
    name: &str,
    nodes: u64,
    keys: &[Key],
    want: &[(Key, Key)],
    out: &mut Vec<Finding>,
) -> Vec<u64> {
    let both = entries(graph, name, Direction::Both, nodes, out);
    // Each edge ID: a self-loop once, any other edge as u→v and v→u.
    let mut by_id: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
    for &(u, v, id) in &both {
        by_id.entry(id).or_default().push((u, v));
    }
    let mut got = Vec::new();
    for (id, ends) in &by_id {
        let ok = match ends.as_slice() {
            [(u, v)] => u == v,
            [(u, v), (x, y)] => u != v && (u, v) == (y, x),
            _ => false,
        };
        if !ok {
            out.push(Finding(format!(
                "type {name} both: edge ID {id} has entries {ends:?}; expected one self-loop or \
                 both orientations of one edge"
            )));
            continue;
        }
        let (u, v) = ends[0];
        let (a, b) = (keys[u as usize].clone(), keys[v as usize].clone());
        got.push(if a <= b { (a, b) } else { (b, a) });
    }
    let want = want
        .iter()
        .map(|(a, b)| {
            if a <= b {
                (a.clone(), b.clone())
            } else {
                (b.clone(), a.clone())
            }
        })
        .collect();
    same_multiset(&format!("type {name} both"), want, got, out);
    by_id.into_keys().collect()
}

/// A topology over plain vectors: what the self-tests use, and a reference CSR built straight
/// from an edge list, for kernels' tests.
#[derive(Clone, Debug, Default)]
pub struct MemoryTopology {
    /// Node keys by physical ID.
    pub keys: Vec<Key>,
    /// Type → directed, and its partitions.
    pub types: BTreeMap<String, (bool, Partitions)>,
}

/// Per direction, each node's list of (neighbor, edge ID).
pub type Partitions = BTreeMap<Direction, Vec<Vec<(u64, u64)>>>;

impl MemoryTopology {
    /// Builds the topology `edges` should produce: nodes in key order, edge IDs in input order
    /// per type with types' ranges one after another, lists sorted by neighbor.
    pub fn build(edges: &[InputEdge], directed: &BTreeMap<String, bool>) -> MemoryTopology {
        let mut keys: Vec<Key> = edges
            .iter()
            .flat_map(|e| [e.source.clone(), e.target.clone()])
            .collect();
        keys.sort();
        keys.dedup();
        let index: HashMap<&Key, u64> = keys.iter().zip(0..).collect();
        let n = keys.len();
        let mut types = BTreeMap::new();
        let mut next_id = 0u64;
        for (name, &dir) in directed {
            let mut lists = Partitions::new();
            let parts: &[Direction] = if dir {
                &[Direction::Out, Direction::In]
            } else {
                &[Direction::Both]
            };
            for d in parts {
                lists.insert(*d, vec![Vec::new(); n]);
            }
            for e in edges.iter().filter(|e| &e.rel_type == name) {
                let (u, v) = (index[&e.source], index[&e.target]);
                let id = next_id;
                next_id += 1;
                let mut add = |d: Direction, a: u64, b: u64| {
                    lists.get_mut(&d).unwrap()[a as usize].push((b, id));
                };
                if dir {
                    add(Direction::Out, u, v);
                    add(Direction::In, v, u);
                } else {
                    add(Direction::Both, u, v);
                    if u != v {
                        add(Direction::Both, v, u);
                    }
                }
            }
            for per_node in lists.values_mut() {
                for l in per_node {
                    l.sort();
                }
            }
            types.insert(name.clone(), (dir, lists));
        }
        MemoryTopology { keys, types }
    }
}

impl Topology for MemoryTopology {
    fn nodes(&self) -> u64 {
        self.keys.len() as u64
    }
    fn key(&self, node: u64) -> Key {
        self.keys[node as usize].clone()
    }
    fn types(&self) -> Vec<(String, bool)> {
        self.types
            .iter()
            .map(|(n, (d, _))| (n.clone(), *d))
            .collect()
    }
    fn list(&self, rel_type: &str, direction: Direction, node: u64) -> Vec<(u64, u64)> {
        self.types
            .get(rel_type)
            .and_then(|(_, l)| l.get(&direction))
            .map(|l| l[node as usize].clone())
            .unwrap_or_default()
    }
}
