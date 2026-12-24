//! Self-tests of the neighbor-list oracle: a correct build passes, and each planted fault is
//! found.

use std::collections::BTreeMap;

use hopgraph_testkit::oracle::{Direction, InputEdge, Key, MemoryTopology, check};

fn key(id: i64) -> Key {
    Key {
        namespace: "default".into(),
        id: id.to_string(),
    }
}

fn edge(t: &str, s: i64, d: i64) -> InputEdge {
    InputEdge {
        rel_type: t.into(),
        source: key(s),
        target: key(d),
    }
}

/// A directed multigraph with a self-loop and a supernode, and an undirected type with a
/// self-loop and a parallel edge.
fn input() -> (Vec<InputEdge>, BTreeMap<String, bool>) {
    let mut edges = vec![
        edge("FOLLOWS", 1, 2),
        edge("FOLLOWS", 1, 2),
        edge("FOLLOWS", 2, 1),
        edge("FOLLOWS", 3, 3),
        edge("KNOWS", 2, 3),
        edge("KNOWS", 3, 2),
        edge("KNOWS", 4, 4),
        edge("KNOWS", 1, 4),
    ];
    edges.extend((5..60).map(|v| edge("FOLLOWS", 1, v)));
    let directed = [("FOLLOWS".to_owned(), true), ("KNOWS".to_owned(), false)].into();
    (edges, directed)
}

fn findings(g: &MemoryTopology, edges: &[InputEdge]) -> Vec<String> {
    check(g, edges).into_iter().map(|f| f.0).collect()
}

fn list<'a>(
    g: &'a mut MemoryTopology,
    t: &str,
    d: Direction,
    node: u64,
) -> &'a mut Vec<(u64, u64)> {
    &mut g.types.get_mut(t).unwrap().1.get_mut(&d).unwrap()[node as usize]
}

/// Physical ID of logical ID `id` in the built topology.
fn node(g: &MemoryTopology, id: i64) -> u64 {
    g.keys.iter().position(|k| *k == key(id)).unwrap() as u64
}

#[test]
fn a_correct_build_passes() {
    let (edges, directed) = input();
    let g = MemoryTopology::build(&edges, &directed);
    assert_eq!(findings(&g, &edges), Vec::<String>::new());
}

#[test]
fn a_missing_edge_is_found() {
    let (edges, directed) = input();
    let g = MemoryTopology::build(&edges, &directed);
    let mut fewer = edges.clone();
    fewer.remove(0);
    let f = findings(&g, &fewer);
    assert!(
        f.iter()
            .any(|m| m.contains("type FOLLOWS out: 59 edges, expected 58")
                && m.contains("unexpected 1 [default:1→default:2]")),
        "{f:?}"
    );
}

#[test]
fn a_reversed_edge_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    // Flip one 1→2 into 2→1, consistently in both partitions.
    let (one, two) = (node(&g, 1), node(&g, 2));
    let out1 = list(&mut g, "FOLLOWS", Direction::Out, one);
    let i = out1.iter().position(|&(v, _)| v == two).unwrap();
    let (_, id) = out1.remove(i);
    list(&mut g, "FOLLOWS", Direction::Out, two).push((one, id));
    list(&mut g, "FOLLOWS", Direction::Out, two).sort();
    let in2 = list(&mut g, "FOLLOWS", Direction::In, two);
    let j = in2.iter().position(|&(_, e)| e == id).unwrap();
    in2.remove(j);
    list(&mut g, "FOLLOWS", Direction::In, one).push((two, id));
    list(&mut g, "FOLLOWS", Direction::In, one).sort();
    let f = findings(&g, &edges);
    assert!(
        f.iter()
            .any(|m| m.contains("missing 1 [default:1→default:2]")
                && m.contains("unexpected 1 [default:2→default:1]")),
        "{f:?}"
    );
}

#[test]
fn an_in_partition_out_of_step_with_out_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    let three = node(&g, 3);
    // The self-loop's `in` entry gets another edge's ID.
    list(&mut g, "FOLLOWS", Direction::In, three)[0].1 = 0;
    let f = findings(&g, &edges);
    assert!(
        f.iter()
            .any(|m| m.contains("in isn't the transpose of out")),
        "{f:?}"
    );
}

#[test]
fn an_unsorted_list_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    let one = node(&g, 1);
    list(&mut g, "FOLLOWS", Direction::Out, one).reverse();
    let f = findings(&g, &edges);
    assert!(f.iter().any(|m| m.contains("list isn't sorted")), "{f:?}");
}

#[test]
fn an_undirected_edge_in_one_list_only_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    let (two, three) = (node(&g, 2), node(&g, 3));
    let l = list(&mut g, "KNOWS", Direction::Both, three);
    let i = l.iter().position(|&(v, _)| v == two).unwrap();
    l.remove(i);
    let f = findings(&g, &edges);
    assert!(
        f.iter().any(|m| m.contains("type KNOWS both: edge ID")
            && m.contains("expected one self-loop or both orientations")),
        "{f:?}"
    );
}

#[test]
fn a_self_loop_stored_twice_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    let four = node(&g, 4);
    let l = list(&mut g, "KNOWS", Direction::Both, four);
    let entry = *l.iter().find(|&&(v, _)| v == four).unwrap();
    l.push(entry);
    l.sort();
    let f = findings(&g, &edges);
    assert!(
        f.iter().any(|m| m.contains("expected one self-loop")),
        "{f:?}"
    );
}

#[test]
fn an_edge_id_shared_by_two_types_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    let (two, three) = (node(&g, 2), node(&g, 3));
    // Give the KNOWS edge 2–3 the ID of FOLLOWS's first edge, in both lists.
    for (u, v) in [(two, three), (three, two)] {
        let l = list(&mut g, "KNOWS", Direction::Both, u);
        l.iter_mut().find(|e| e.0 == v).unwrap().1 = 0;
    }
    let f = findings(&g, &edges);
    assert!(
        f.iter()
            .any(|m| m.contains("edge ID 0 is used by types FOLLOWS and KNOWS")),
        "{f:?}"
    );
}

#[test]
fn a_duplicated_node_key_is_found() {
    let (edges, directed) = input();
    let mut g = MemoryTopology::build(&edges, &directed);
    g.keys[1] = g.keys[0].clone();
    let f = findings(&g, &edges);
    assert!(f.iter().any(|m| m.contains("have the same key")), "{f:?}");
}
