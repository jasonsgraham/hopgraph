//! Self-tests of the corpus runner's comparison, against hand-built ingest results for a few
//! fixtures, and with one planted difference at a time.

use std::collections::{BTreeMap, BTreeSet};

use hopgraph_testkit::corpus::{
    self, Edge, Endpoint, ErrorReport, Finding, Fixture, Graph, Ingest, Ingested, Namespace, Node,
    RelType, Status, compare,
};
use serde_json::{Map, Value, json};

fn fixtures() -> Vec<Fixture> {
    corpus::fixtures(&corpus::fixtures_dir()).unwrap()
}

fn fixture(id: &str) -> Fixture {
    fixtures().into_iter().find(|f| f.id == id).unwrap()
}

fn props(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn node(id: i64, label: &str, p: Value) -> Node {
    Node {
        id: id.into(),
        labels: Some(BTreeSet::from([label.to_owned()])),
        properties: props(p),
    }
}

fn graph(g: Graph) -> Ingested {
    Ingested {
        outcome: Ok(g),
        resolved_spec: None,
        findings: Vec::new(),
        report: Map::new(),
        rejects: Vec::new(),
    }
}

/// What ingest should produce for graph/namespaces, with properties the fixture doesn't check.
fn namespaces_result() -> Ingested {
    let wrote = |a: i64, p: i64, position: i64| Edge {
        source: Endpoint::new("Author", &a.into()),
        target: Endpoint::new("Paper", &p.into()),
        properties: props(json!({"position": position, "note": "unchecked"})),
    };
    graph(Graph {
        namespaces: BTreeMap::from([
            (
                "Paper".into(),
                Namespace {
                    id_type: "int64".into(),
                    nodes: vec![
                        node(8, "Paper", json!({"title": "Networks", "year": 2001})),
                        node(7, "Paper", json!({"title": "Graph Theory", "year": 1998})),
                    ],
                },
            ),
            (
                "Author".into(),
                Namespace {
                    id_type: "int64".into(),
                    nodes: vec![
                        node(7, "Author", json!({"name": "Ada"})),
                        node(9, "Author", json!({"name": "Grace"})),
                    ],
                },
            ),
        ]),
        relationship_types: BTreeMap::from([(
            "WROTE".into(),
            RelType {
                directed: true,
                source_namespace: "Author".into(),
                target_namespace: "Paper".into(),
                edges: vec![wrote(9, 8, 1), wrote(7, 7, 1), wrote(9, 7, 2)],
            },
        )]),
        ..Graph::default()
    })
}

fn graph_mut(i: &mut Ingested) -> &mut Graph {
    i.outcome.as_mut().unwrap()
}

fn assert_finds(diffs: &[String], needle: &str) {
    assert!(
        diffs.iter().any(|d| d.contains(needle)),
        "no {needle:?} in {diffs:?}"
    );
}

#[test]
fn every_fixture_parses() {
    let all = fixtures();
    let files = walk(&corpus::fixtures_dir());
    assert_eq!(all.len(), files, "every expected.json is a fixture");
    assert!(all.len() >= 91);
    assert!(all.windows(2).all(|w| w[0].id < w[1].id), "sorted by ID");
}

fn walk(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            if p.is_dir() {
                walk(&p)
            } else {
                usize::from(p.file_name().unwrap() == "expected.json")
            }
        })
        .sum()
}

#[test]
fn a_matching_graph_passes_in_any_order_with_unchecked_properties() {
    let f = fixture("graph/namespaces");
    assert_eq!(
        compare(&f.expected, &namespaces_result()),
        Vec::<String>::new()
    );
}

#[test]
fn a_changed_edge_property_is_found() {
    let f = fixture("graph/namespaces");
    let mut got = namespaces_result();
    let wrote = graph_mut(&mut got)
        .relationship_types
        .get_mut("WROTE")
        .unwrap();
    wrote.edges[2]
        .properties
        .insert("position".into(), json!(3));
    assert_finds(
        &compare(&f.expected, &got),
        r#"type WROTE: Author:9 -> Paper:7: no edge with properties {"position":2}"#,
    );
}

#[test]
fn a_reversed_edge_is_found() {
    let f = fixture("graph/namespaces");
    let mut got = namespaces_result();
    let e = &mut graph_mut(&mut got)
        .relationship_types
        .get_mut("WROTE")
        .unwrap()
        .edges[1];
    std::mem::swap(&mut e.source, &mut e.target);
    let diffs = compare(&f.expected, &got);
    assert_finds(&diffs, "Author:7 -> Paper:7: 0 edges, expected 1");
    assert_finds(&diffs, "Paper:7 -> Author:7: 1 edges, expected 0");
}

#[test]
fn a_wrong_label_and_a_string_id_are_found() {
    let f = fixture("graph/namespaces");
    let mut got = namespaces_result();
    let g = graph_mut(&mut got);
    let authors = &mut g.namespaces.get_mut("Author").unwrap().nodes;
    authors[1].labels = Some(BTreeSet::from(["Person".to_owned()]));
    authors[0].id = json!("7");
    let diffs = compare(&f.expected, &got);
    assert_finds(
        &diffs,
        r#"label counts are {"Author": 1, "Paper": 2, "Person": 1}"#,
    );
    assert_finds(
        &diffs,
        r#"node Author:9: labels Some({"Person"}), expected {"Author"}"#,
    );
    assert_finds(
        &diffs,
        r#"namespace Author node IDs: missing ["7"], unexpected ["\"7\""]"#,
    );
}

#[test]
fn undirected_edges_compare_as_unordered_pairs_and_report_counters_are_checked() {
    let f = fixture("graph/self-loops-undirected");
    let edge = |a: i64, b: i64| Edge {
        source: Endpoint::new("default", &a.into()),
        target: Endpoint::new("default", &b.into()),
        properties: Map::new(),
    };
    let mut got = graph(Graph {
        namespaces: BTreeMap::from([(
            "default".into(),
            Namespace {
                id_type: "int64".into(),
                nodes: vec![node(1, "Node", json!({})), node(2, "Node", json!({}))],
            },
        )]),
        relationship_types: BTreeMap::from([(
            "LOOP".into(),
            RelType {
                directed: false,
                source_namespace: "default".into(),
                target_namespace: "default".into(),
                edges: vec![edge(2, 1), edge(1, 1)],
            },
        )]),
        ..Graph::default()
    });
    got.report = props(json!({"self_loops": 1, "duplicates_dropped": 2, "implicit_nodes": 2}));
    assert_eq!(compare(&f.expected, &got), Vec::<String>::new());
    got.report.insert("duplicates_dropped".into(), json!(1));
    graph_mut(&mut got)
        .relationship_types
        .get_mut("LOOP")
        .unwrap()
        .directed = true;
    let diffs = compare(&f.expected, &got);
    assert_finds(&diffs, "report duplicates_dropped is 1, expected 2");
    assert_finds(&diffs, "type LOOP: directed true, expected false");
}

#[test]
fn errors_compare_by_code_and_listed_fields() {
    let f = fixture("errors/parse-error-type");
    let error = |line: i64| Ingested {
        outcome: Err(ErrorReport {
            code: "parse_error".into(),
            fields: props(json!({
                "input": "edges", "file": "edges.csv", "line": line, "column": 3,
                "text": "x", "expected": "int32", "message": "wording is free"
            })),
        }),
        ..graph(Graph::default())
    };
    assert_eq!(compare(&f.expected, &error(3)), Vec::<String>::new());
    assert_finds(
        &compare(&f.expected, &error(4)),
        "error line is 4, expected 3",
    );
    assert_finds(
        &compare(&f.expected, &graph(Graph::default())),
        "expected error parse_error, got a graph",
    );
}

#[test]
fn every_low_confidence_finding_must_be_expected() {
    let f = fixture("dialect/header-ambiguous");
    let finding = |pointer: &str, confidence: &str| Finding {
        pointer: pointer.into(),
        confidence: confidence.into(),
    };
    let mut got = Ingested {
        outcome: Err(ErrorReport {
            code: "ingest_ambiguous".into(),
            fields: props(json!({"pointer": "/inputs/0/csv/header"})),
        }),
        findings: vec![
            finding("/inputs/0/csv/header", "low"),
            finding("/inputs/0/csv/delimiter", "high"),
        ],
        ..graph(Graph::default())
    };
    assert_eq!(compare(&f.expected, &got), Vec::<String>::new());
    got.findings.push(finding("/inputs/0/role", "low"));
    assert_finds(
        &compare(&f.expected, &got),
        "unexpected low-confidence finding at /inputs/0/role",
    );
    got.findings.retain(|x| x.pointer != "/inputs/0/csv/header");
    assert_finds(
        &compare(&f.expected, &got),
        "no low finding at /inputs/0/csv/header",
    );
}

/// Passes graph/namespaces with its hand-built result; everything else is pending.
struct OnlyNamespaces;

impl Ingest for OnlyNamespaces {
    fn ingest(&self, f: &Fixture) -> Option<Ingested> {
        (f.id == "graph/namespaces").then(namespaces_result)
    }
}

#[test]
fn the_runner_reports_pass_pending_and_deferred() {
    let all = fixtures();
    let summary = corpus::run(&all, &OnlyNamespaces);
    let [pass, fail, pending, deferred] = summary.counts();
    assert_eq!((pass, fail, deferred), (1, 0, 6));
    assert_eq!(pending, all.len() - 7);
    assert!(summary.results.iter().all(|(id, s)| {
        (*s == Status::Deferred("M2")) == (id.starts_with("remote/") || id.starts_with("kuzu/"))
    }));
    assert!(summary.render().ends_with(&format!(
        "corpus: 1 passed, 0 failed, {pending} pending, 6 deferred\n"
    )));
}
