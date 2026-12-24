//! The corpus runner: reads every fixture under `corpus/fixtures/` and compares what ingest
//! produced with the fixture's `expected.json` (corpus/README.md describes the format).
//!
//! Ingest hands the runner an [`Ingested`]: the graph read back through logical IDs, or the
//! error, plus the resolved spec, the sniffer's findings, report counters, and rejects. The
//! runner checks only what each expectation names, the way corpus/README.md says, and reports
//! every difference rather than the first.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Areas whose fixtures need M2's readers: remote files and Kùzu exports (PLAN.md M1).
pub const DEFERRED_TO_M2: [&str; 2] = ["remote/", "kuzu/"];

/// One fixture: its ID (`dialect/bom`), directory, and parsed expectation.
#[derive(Clone, Debug)]
pub struct Fixture {
    /// The path under `corpus/fixtures/`, with `/` separators.
    pub id: String,
    /// The fixture's directory; spec paths are relative to it.
    pub dir: PathBuf,
    /// The parsed `expected.json`.
    pub expected: Expected,
}

/// A fixture's `expected.json`.
#[derive(Clone, Debug)]
pub struct Expected {
    /// What the fixture exercises.
    pub description: String,
    /// Tags from `corpus/coverage.json`.
    pub covers: Vec<String>,
    /// The authored ingest spec.
    pub spec: Value,
    /// Call-scope settings for the ingest call.
    pub settings: Map<String, Value>,
    /// Assertions about the resolved spec.
    pub sniff: Option<Sniff>,
    /// The expected graph or error.
    pub outcome: ExpectedOutcome,
    /// Report counters to check; only these are checked.
    pub report: Map<String, Value>,
    /// The rows written to rejects, in order; empty when none are.
    pub rejects: Vec<Reject>,
}

/// Sniffer assertions.
#[derive(Clone, Debug, Default)]
pub struct Sniff {
    /// JSON Pointer into the resolved spec → expected value.
    pub resolved: BTreeMap<String, Value>,
    /// Findings: must include every low-confidence one.
    pub findings: Vec<Finding>,
}

/// The expected result of the ingest call.
#[derive(Clone, Debug)]
pub enum ExpectedOutcome {
    /// A graph with these totals and contents.
    Graph {
        /// Total nodes.
        nodes: u64,
        /// Total edges; an undirected edge counts once.
        edges: u64,
        /// Node count per label, for every label.
        labels: BTreeMap<String, u64>,
        /// Namespaces, relationship types, and checked property types.
        graph: Graph,
    },
    /// An error with this code and the fields it lists.
    Error(ErrorReport),
}

/// A graph as read back through logical IDs. In an expectation, node labels and properties and
/// edge properties name only what the fixture checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    /// Every namespace with nodes.
    pub namespaces: BTreeMap<String, Namespace>,
    /// Every relationship type.
    pub relationship_types: BTreeMap<String, RelType>,
    /// Property types; in an expectation, only those the fixture checks.
    pub property_types: PropertyTypes,
}

/// A namespace and its nodes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Namespace {
    /// The logical ID type, such as `int64` or `string`.
    pub id_type: String,
    /// Every node.
    pub nodes: Vec<Node>,
}

/// A node by logical ID.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The logical ID: a JSON number or string.
    pub id: Value,
    /// The complete label set; `None` in an expectation that doesn't check labels.
    pub labels: Option<BTreeSet<String>>,
    /// Properties (in an expectation, the checked ones).
    pub properties: Map<String, Value>,
}

impl Node {
    /// A node with an ID only.
    pub fn new(id: impl Into<Value>) -> Node {
        Node {
            id: id.into(),
            labels: None,
            properties: Map::new(),
        }
    }
}

/// A relationship type and its edges.
#[derive(Clone, Debug, PartialEq)]
pub struct RelType {
    /// Whether the type is directed.
    pub directed: bool,
    /// The namespace endpoints written as bare IDs resolve in.
    pub source_namespace: String,
    /// As `source_namespace`, for targets.
    pub target_namespace: String,
    /// The complete edge multiset.
    pub edges: Vec<Edge>,
}

/// An edge between two logical endpoints.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    /// The source.
    pub source: Endpoint,
    /// The target.
    pub target: Endpoint,
    /// Properties (in an expectation, the checked ones).
    pub properties: Map<String, Value>,
}

/// A node named by namespace and logical ID.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Endpoint {
    /// The namespace.
    pub namespace: String,
    /// The logical ID in canonical text form: a JSON number's digits or a string's text,
    /// tagged so `1` and `"1"` differ.
    pub id: String,
}

impl Endpoint {
    /// An endpoint from a namespace and a JSON logical ID.
    pub fn new(namespace: &str, id: &Value) -> Endpoint {
        Endpoint {
            namespace: namespace.to_owned(),
            id: id_key(id),
        }
    }
}

/// Property types by namespace (nodes) and relationship type (edges).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropertyTypes {
    /// Namespace → property → type name.
    pub nodes: BTreeMap<String, BTreeMap<String, String>>,
    /// Relationship type → property → type name.
    pub edges: BTreeMap<String, BTreeMap<String, String>>,
}

/// An error: its code and the located fields (`pointer`, `input`, `file`, `line`, `column`,
/// `text`, `expected`, `suggestion`).
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorReport {
    /// The error code.
    pub code: String,
    /// The location fields; an expectation lists only those it checks.
    pub fields: Map<String, Value>,
}

/// A sniffer finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// JSON Pointer into the resolved spec.
    pub pointer: String,
    /// `high` or `low`.
    pub confidence: String,
}

/// A row written to rejects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reject {
    /// The input's name.
    pub input: String,
    /// The file, relative to the fixture directory.
    pub file: String,
    /// The 1-based line.
    pub line: u64,
    /// The error code.
    pub reason: String,
}

/// What ingest produced for one fixture.
#[derive(Clone, Debug)]
pub struct Ingested {
    /// The graph, or the error the call failed with.
    pub outcome: Result<Graph, ErrorReport>,
    /// The resolved spec, when the sniffer ran.
    pub resolved_spec: Option<Value>,
    /// Every sniffer finding.
    pub findings: Vec<Finding>,
    /// The ingest report's counters.
    pub report: Map<String, Value>,
    /// The rows written to rejects, in order.
    pub rejects: Vec<Reject>,
}

/// The corpus fixtures directory of this repository.
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/fixtures")
}

/// Every fixture under `dir`, sorted by ID; fails on an unreadable or malformed expectation.
pub fn fixtures(dir: &Path) -> Result<Vec<Fixture>, String> {
    let mut found = Vec::new();
    for area in read_dir_sorted(dir)? {
        if !area.is_dir() {
            continue;
        }
        for fixture in read_dir_sorted(&area)? {
            let file = fixture.join("expected.json");
            if !file.is_file() {
                continue;
            }
            let id = format!(
                "{}/{}",
                area.file_name().unwrap().to_string_lossy(),
                fixture.file_name().unwrap().to_string_lossy()
            );
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{id}: {e}"))?;
            let value: Value =
                serde_json::from_str(&text).map_err(|e| format!("{id}: expected.json: {e}"))?;
            let expected = Expected::parse(&value).map_err(|e| format!("{id}: {e}"))?;
            found.push(Fixture {
                id,
                dir: fixture,
                expected,
            });
        }
    }
    Ok(found)
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut entries = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    entries.sort();
    Ok(entries)
}

// --- Parsing expected.json -------------------------------------------------------------------

fn obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} is not an object"))
}

fn str_field(m: &Map<String, Value>, key: &str) -> Result<String, String> {
    m.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing string `{key}`"))
}

fn u64_field(m: &Map<String, Value>, key: &str) -> Result<u64, String> {
    m.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing count `{key}`"))
}

impl Expected {
    /// Parses an `expected.json` document.
    pub fn parse(v: &Value) -> Result<Expected, String> {
        let m = obj(v, "expected.json")?;
        if m.get("corpus_version") != Some(&Value::from(1)) {
            return Err("corpus_version is not 1".into());
        }
        let outcome = match m.get("outcome").and_then(Value::as_str) {
            Some("graph") => parse_expected_graph(m.get("graph").ok_or("missing `graph`")?)?,
            Some("error") => {
                let e = obj(m.get("error").ok_or("missing `error`")?, "error")?;
                let mut fields = e.clone();
                fields.remove("code");
                ExpectedOutcome::Error(ErrorReport {
                    code: str_field(e, "code")?,
                    fields,
                })
            }
            _ => return Err("outcome is neither `graph` nor `error`".into()),
        };
        let sniff = match m.get("sniff") {
            None => None,
            Some(s) => {
                let s = obj(s, "sniff")?;
                let resolved = match s.get("resolved") {
                    Some(r) => obj(r, "sniff.resolved")?
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    None => BTreeMap::new(),
                };
                let findings = match s.get("findings") {
                    Some(f) => parse_findings(f)?,
                    None => Vec::new(),
                };
                Some(Sniff { resolved, findings })
            }
        };
        let rejects = match m.get("rejects") {
            Some(r) => parse_rejects(r)?,
            None => Vec::new(),
        };
        Ok(Expected {
            description: str_field(m, "description")?,
            covers: m
                .get("covers")
                .and_then(Value::as_array)
                .ok_or("missing `covers`")?
                .iter()
                .map(|c| c.as_str().map(str::to_owned).ok_or("a non-string tag"))
                .collect::<Result<_, _>>()?,
            spec: m.get("spec").cloned().ok_or("missing `spec`")?,
            settings: match m.get("settings") {
                Some(s) => obj(s, "settings")?.clone(),
                None => Map::new(),
            },
            sniff,
            outcome,
            report: match m.get("report") {
                Some(r) => obj(r, "report")?.clone(),
                None => Map::new(),
            },
            rejects,
        })
    }
}

fn parse_findings(v: &Value) -> Result<Vec<Finding>, String> {
    v.as_array()
        .ok_or("findings is not an array")?
        .iter()
        .map(|f| {
            let f = obj(f, "finding")?;
            Ok(Finding {
                pointer: str_field(f, "pointer")?,
                confidence: str_field(f, "confidence")?,
            })
        })
        .collect()
}

fn parse_rejects(v: &Value) -> Result<Vec<Reject>, String> {
    v.as_array()
        .ok_or("rejects is not an array")?
        .iter()
        .map(|r| {
            let r = obj(r, "reject")?;
            Ok(Reject {
                input: str_field(r, "input")?,
                file: str_field(r, "file")?,
                line: u64_field(r, "line")?,
                reason: str_field(r, "reason")?,
            })
        })
        .collect()
}

fn parse_expected_graph(v: &Value) -> Result<ExpectedOutcome, String> {
    let g = obj(v, "graph")?;
    let mut graph = Graph::default();
    for (name, ns) in obj(
        g.get("namespaces").ok_or("missing namespaces")?,
        "namespaces",
    )? {
        let ns = obj(ns, "namespace")?;
        let nodes = ns
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("namespace {name}: missing nodes"))?
            .iter()
            .map(|n| match n {
                Value::Object(o) => Ok(Node {
                    id: o.get("id").cloned().ok_or("a node without `id`")?,
                    labels: match o.get("labels") {
                        Some(l) => Some(
                            l.as_array()
                                .ok_or("labels is not an array")?
                                .iter()
                                .map(|x| x.as_str().map(str::to_owned).ok_or("a non-string label"))
                                .collect::<Result<_, _>>()?,
                        ),
                        None => None,
                    },
                    properties: match o.get("properties") {
                        Some(p) => obj(p, "properties")?.clone(),
                        None => Map::new(),
                    },
                }),
                id => Ok(Node::new(id.clone())),
            })
            .collect::<Result<Vec<_>, String>>()?;
        graph.namespaces.insert(
            name.clone(),
            Namespace {
                id_type: str_field(ns, "id_type")?,
                nodes,
            },
        );
    }
    let rels = obj(
        g.get("relationship_types")
            .ok_or("missing relationship_types")?,
        "relationship_types",
    )?;
    for (name, rt) in rels {
        let rt = obj(rt, "relationship type")?;
        let ns = |key: &str| {
            rt.get(key)
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_owned()
        };
        let (source_namespace, target_namespace) = (ns("source_namespace"), ns("target_namespace"));
        let endpoint = |v: &Value, default: &str| -> Result<Endpoint, String> {
            match v {
                Value::Object(o) => Ok(Endpoint::new(
                    o.get("namespace")
                        .and_then(Value::as_str)
                        .ok_or("an endpoint without `namespace`")?,
                    o.get("id").ok_or("an endpoint without `id`")?,
                )),
                id => Ok(Endpoint::new(default, id)),
            }
        };
        let edges = rt
            .get("edges")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("type {name}: missing edges"))?
            .iter()
            .map(|e| {
                let e = e.as_array().ok_or("an edge is not an array")?;
                if !(2..=3).contains(&e.len()) {
                    return Err("an edge is not [source, target] or [source, target, {…}]".into());
                }
                Ok(Edge {
                    source: endpoint(&e[0], &source_namespace)?,
                    target: endpoint(&e[1], &target_namespace)?,
                    properties: match e.get(2) {
                        Some(p) => obj(p, "edge properties")?.clone(),
                        None => Map::new(),
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        graph.relationship_types.insert(
            name.clone(),
            RelType {
                directed: rt
                    .get("directed")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| format!("type {name}: missing directed"))?,
                source_namespace,
                target_namespace,
                edges,
            },
        );
    }
    if let Some(pt) = g.get("property_types") {
        let pt = obj(pt, "property_types")?;
        let nested = |key: &str| -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
            let Some(v) = pt.get(key) else {
                return Ok(BTreeMap::new());
            };
            obj(v, key)?
                .iter()
                .map(|(owner, props)| {
                    let props = obj(props, "property types")?
                        .iter()
                        .map(|(p, t)| {
                            Ok((p.clone(), t.as_str().ok_or("a non-string type")?.to_owned()))
                        })
                        .collect::<Result<_, String>>()?;
                    Ok((owner.clone(), props))
                })
                .collect()
        };
        graph.property_types = PropertyTypes {
            nodes: nested("nodes")?,
            edges: nested("edges")?,
        };
    }
    let labels = obj(g.get("labels").ok_or("missing labels")?, "labels")?
        .iter()
        .map(|(l, n)| Ok((l.clone(), n.as_u64().ok_or("a label count is not a count")?)))
        .collect::<Result<_, String>>()?;
    Ok(ExpectedOutcome::Graph {
        nodes: u64_field(g, "nodes")?,
        edges: u64_field(g, "edges")?,
        labels,
        graph,
    })
}

// --- Comparison ------------------------------------------------------------------------------

/// A logical ID's canonical form: numbers by value, strings tagged, so `1` ≠ `"1"`.
fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => format!("\"{s}\""),
        Value::Number(n) => n
            .as_i64()
            .map(|i| i.to_string())
            .or_else(|| n.as_u64().map(|u| u.to_string()))
            .unwrap_or_else(|| n.to_string()),
        other => other.to_string(),
    }
}

/// Value equality with numbers compared by value (`2` = `2.0`) and floats to 1e-9 relative.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(x), Some(y)) = (x.as_i64(), y.as_i64()) {
                return x == y;
            }
            if let (Some(x), Some(y)) = (x.as_u64(), y.as_u64()) {
                return x == y;
            }
            match (x.as_f64(), y.as_f64()) {
                (Some(x), Some(y)) => x == y || (x - y).abs() <= 1e-9 * x.abs().max(y.abs()),
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| values_equal(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| values_equal(v, w)))
        }
        _ => a == b,
    }
}

/// `checked` ⊆ `actual`, value by value; names the first difference.
fn props_match(checked: &Map<String, Value>, actual: &Map<String, Value>) -> Result<(), String> {
    for (k, v) in checked {
        match actual.get(k) {
            Some(w) if values_equal(v, w) => {}
            Some(w) => return Err(format!("property {k} is {w}, expected {v}")),
            None => return Err(format!("property {k} is missing, expected {v}")),
        }
    }
    Ok(())
}

/// Every difference between the expectation and what ingest produced; empty when they agree.
pub fn compare(expected: &Expected, actual: &Ingested) -> Vec<String> {
    let mut out = Vec::new();
    match (&expected.outcome, &actual.outcome) {
        (ExpectedOutcome::Graph { .. }, Err(e)) => {
            out.push(format!(
                "expected a graph, got error {} {:?}",
                e.code, e.fields
            ));
        }
        (ExpectedOutcome::Error(e), Ok(_)) => {
            out.push(format!("expected error {}, got a graph", e.code));
        }
        (ExpectedOutcome::Error(want), Err(got)) => compare_error(want, got, &mut out),
        (
            ExpectedOutcome::Graph {
                nodes,
                edges,
                labels,
                graph,
            },
            Ok(got),
        ) => compare_graph(*nodes, *edges, labels, graph, got, &mut out),
    }
    if let Some(sniff) = &expected.sniff {
        compare_sniff(sniff, actual, &mut out);
    }
    for (counter, want) in &expected.report {
        match actual.report.get(counter) {
            Some(got) if values_equal(want, got) => {}
            Some(got) => out.push(format!("report {counter} is {got}, expected {want}")),
            None => out.push(format!("report has no {counter}, expected {want}")),
        }
    }
    if expected.rejects != actual.rejects {
        out.push(format!(
            "rejects are {:?}, expected {:?}",
            actual.rejects, expected.rejects
        ));
    }
    out
}

fn compare_error(want: &ErrorReport, got: &ErrorReport, out: &mut Vec<String>) {
    if want.code != got.code {
        out.push(format!(
            "error code is {}, expected {}",
            got.code, want.code
        ));
    }
    for (field, v) in &want.fields {
        match got.fields.get(field) {
            Some(w) if values_equal(v, w) => {}
            Some(w) => out.push(format!("error {field} is {w}, expected {v}")),
            None => out.push(format!("error has no {field}, expected {v}")),
        }
    }
}

fn compare_sniff(want: &Sniff, actual: &Ingested, out: &mut Vec<String>) {
    for (pointer, v) in &want.resolved {
        match actual
            .resolved_spec
            .as_ref()
            .and_then(|s| s.pointer(pointer))
        {
            Some(w) if values_equal(v, w) => {}
            Some(w) => out.push(format!("resolved {pointer} is {w}, expected {v}")),
            None => out.push(format!("resolved spec has no {pointer}, expected {v}")),
        }
    }
    for f in &want.findings {
        if !actual.findings.contains(f) {
            out.push(format!(
                "no {} finding at {}; findings: {:?}",
                f.confidence, f.pointer, actual.findings
            ));
        }
    }
    for f in &actual.findings {
        if f.confidence == "low" && !want.findings.contains(f) {
            out.push(format!(
                "unexpected low-confidence finding at {}",
                f.pointer
            ));
        }
    }
}

fn compare_graph(
    nodes: u64,
    edges: u64,
    labels: &BTreeMap<String, u64>,
    want: &Graph,
    got: &Graph,
    out: &mut Vec<String>,
) {
    let got_nodes: u64 = got.namespaces.values().map(|n| n.nodes.len() as u64).sum();
    let got_edges: u64 = got
        .relationship_types
        .values()
        .map(|t| t.edges.len() as u64)
        .sum();
    if got_nodes != nodes {
        out.push(format!("{got_nodes} nodes, expected {nodes}"));
    }
    if got_edges != edges {
        out.push(format!("{got_edges} edges, expected {edges}"));
    }

    let mut got_labels: BTreeMap<String, u64> = BTreeMap::new();
    for n in got.namespaces.values().flat_map(|ns| &ns.nodes) {
        for l in n.labels.iter().flatten() {
            *got_labels.entry(l.clone()).or_default() += 1;
        }
    }
    if &got_labels != labels {
        out.push(format!(
            "label counts are {got_labels:?}, expected {labels:?}"
        ));
    }

    names_match(
        "namespaces",
        want.namespaces.keys(),
        got.namespaces.keys(),
        out,
    );
    for (name, w) in &want.namespaces {
        let Some(g) = got.namespaces.get(name) else {
            continue;
        };
        if w.id_type != g.id_type {
            out.push(format!(
                "namespace {name}: id_type {}, expected {}",
                g.id_type, w.id_type
            ));
        }
        let by_id: BTreeMap<String, &Node> = g.nodes.iter().map(|n| (id_key(&n.id), n)).collect();
        if by_id.len() != g.nodes.len() {
            out.push(format!("namespace {name}: a logical ID appears twice"));
        }
        let want_ids: BTreeSet<String> = w.nodes.iter().map(|n| id_key(&n.id)).collect();
        names_match(
            &format!("namespace {name} node IDs"),
            want_ids.iter(),
            by_id.keys(),
            out,
        );
        for n in &w.nodes {
            let key = id_key(&n.id);
            let Some(actual) = by_id.get(&key) else {
                continue;
            };
            if let Some(labels) = &n.labels
                && actual.labels.as_ref() != Some(labels)
            {
                out.push(format!(
                    "node {name}:{key}: labels {:?}, expected {labels:?}",
                    actual.labels
                ));
            }
            if let Err(e) = props_match(&n.properties, &actual.properties) {
                out.push(format!("node {name}:{key}: {e}"));
            }
        }
    }

    names_match(
        "relationship types",
        want.relationship_types.keys(),
        got.relationship_types.keys(),
        out,
    );
    for (name, w) in &want.relationship_types {
        let Some(g) = got.relationship_types.get(name) else {
            continue;
        };
        if w.directed != g.directed {
            out.push(format!(
                "type {name}: directed {}, expected {}",
                g.directed, w.directed
            ));
        }
        for (what, a, b) in [
            ("source_namespace", &g.source_namespace, &w.source_namespace),
            ("target_namespace", &g.target_namespace, &w.target_namespace),
        ] {
            if a != b {
                out.push(format!("type {name}: {what} {a}, expected {b}"));
            }
        }
        compare_edges(name, w.directed, &w.edges, &g.edges, out);
    }

    for (kind, want_types, got_types) in [
        (
            "node",
            &want.property_types.nodes,
            &got.property_types.nodes,
        ),
        (
            "edge",
            &want.property_types.edges,
            &got.property_types.edges,
        ),
    ] {
        for (owner, props) in want_types {
            for (p, t) in props {
                match got_types.get(owner).and_then(|m| m.get(p)) {
                    Some(g) if g == t => {}
                    Some(g) => out.push(format!(
                        "{kind} property {owner}.{p}: type {g}, expected {t}"
                    )),
                    None => out.push(format!(
                        "{kind} property {owner}.{p}: no type, expected {t}"
                    )),
                }
            }
        }
    }
}

fn names_match<'a>(
    what: &str,
    want: impl Iterator<Item = &'a String>,
    got: impl Iterator<Item = &'a String>,
    out: &mut Vec<String>,
) {
    let (want, got): (BTreeSet<_>, BTreeSet<_>) = (want.collect(), got.collect());
    let missing: Vec<_> = want.difference(&got).collect();
    let extra: Vec<_> = got.difference(&want).collect();
    if !missing.is_empty() || !extra.is_empty() {
        out.push(format!("{what}: missing {missing:?}, unexpected {extra:?}"));
    }
}

/// The edges between one pair of endpoints, as a sorted key; unordered when undirected.
fn pair(directed: bool, e: &Edge) -> (Endpoint, Endpoint) {
    if directed || e.source <= e.target {
        (e.source.clone(), e.target.clone())
    } else {
        (e.target.clone(), e.source.clone())
    }
}

/// Compares edge multisets: the same number of edges between each pair of endpoints, and each
/// expected edge matched to a distinct actual one whose properties include the checked ones.
/// Expected edges naming more properties are matched first, which is exact when every edge of
/// a pair names the same properties, as the corpus's do.
fn compare_edges(name: &str, directed: bool, want: &[Edge], got: &[Edge], out: &mut Vec<String>) {
    type Group<'a> = (Vec<&'a Edge>, Vec<&'a Edge>);
    let mut groups: BTreeMap<(Endpoint, Endpoint), Group<'_>> = BTreeMap::new();
    for e in want {
        groups.entry(pair(directed, e)).or_default().0.push(e);
    }
    for e in got {
        groups.entry(pair(directed, e)).or_default().1.push(e);
    }
    for ((a, b), (mut w, g)) in groups {
        let show = |e: &Endpoint| format!("{}:{}", e.namespace, e.id);
        let arrow = if directed { "->" } else { "--" };
        let at = format!("type {name}: {} {arrow} {}", show(&a), show(&b));
        if w.len() != g.len() {
            out.push(format!("{at}: {} edges, expected {}", g.len(), w.len()));
            continue;
        }
        w.sort_by_key(|e| std::cmp::Reverse(e.properties.len()));
        let mut used = vec![false; g.len()];
        for e in w {
            let found = g.iter().enumerate().find(|(i, cand)| {
                !used[*i] && props_match(&e.properties, &cand.properties).is_ok()
            });
            match found {
                Some((i, _)) => used[i] = true,
                None => out.push(format!(
                    "{at}: no edge with properties {}",
                    Value::Object(e.properties.clone())
                )),
            }
        }
    }
}

// --- The runner ------------------------------------------------------------------------------

/// How a fixture fared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Ingest met the expectation.
    Pass,
    /// Ingest ran and differed; every difference is listed.
    Fail(Vec<String>),
    /// Ingest can't run this fixture yet.
    Pending,
    /// Out of this milestone's scope (remote and Kùzu fixtures before M2).
    Deferred(&'static str),
}

/// Ingest as the runner calls it: `None` while ingest can't handle the fixture yet.
pub trait Ingest {
    /// Ingests `fixture.expected.spec` with `fixture.expected.settings`, from `fixture.dir`.
    fn ingest(&self, fixture: &Fixture) -> Option<Ingested>;
}

/// Ingest before it exists (M1-34): every fixture is pending.
#[derive(Clone, Copy, Debug, Default)]
pub struct NotYet;

impl Ingest for NotYet {
    fn ingest(&self, _: &Fixture) -> Option<Ingested> {
        None
    }
}

/// Every fixture's status, in fixture order.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    /// Fixture ID → status.
    pub results: Vec<(String, Status)>,
}

impl Summary {
    /// The number of fixtures with each kind of status: pass, fail, pending, deferred.
    pub fn counts(&self) -> [usize; 4] {
        let mut c = [0; 4];
        for (_, s) in &self.results {
            c[match s {
                Status::Pass => 0,
                Status::Fail(_) => 1,
                Status::Pending => 2,
                Status::Deferred(_) => 3,
            }] += 1;
        }
        c
    }

    /// A report: one line per fixture that isn't passing, then the totals.
    pub fn render(&self) -> String {
        let mut s = String::new();
        for (id, status) in &self.results {
            match status {
                Status::Pass => {}
                Status::Fail(diffs) => {
                    let _ = writeln!(s, "FAIL     {id}");
                    for d in diffs {
                        let _ = writeln!(s, "           {d}");
                    }
                }
                Status::Pending => {
                    let _ = writeln!(s, "pending  {id}");
                }
                Status::Deferred(to) => {
                    let _ = writeln!(s, "deferred {id} (to {to})");
                }
            }
        }
        let [pass, fail, pending, deferred] = self.counts();
        let _ = writeln!(
            s,
            "corpus: {pass} passed, {fail} failed, {pending} pending, {deferred} deferred"
        );
        s
    }
}

/// Runs every fixture through `ingest` and compares the result with its expectation.
pub fn run(fixtures: &[Fixture], ingest: &dyn Ingest) -> Summary {
    let results = fixtures
        .iter()
        .map(|f| {
            let status = if DEFERRED_TO_M2.iter().any(|a| f.id.starts_with(a)) {
                Status::Deferred("M2")
            } else {
                match ingest.ingest(f) {
                    None => Status::Pending,
                    Some(actual) => match compare(&f.expected, &actual) {
                        diffs if diffs.is_empty() => Status::Pass,
                        diffs => Status::Fail(diffs),
                    },
                }
            };
            (f.id.clone(), status)
        })
        .collect();
    Summary { results }
}
