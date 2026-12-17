use crate::{candidates, cases};

const VALID: &str = include_str!("../queries/valid.cypher");
const EXPECTED: &str = include_str!("../queries/valid.expected");
const INVALID: &str = include_str!("../queries/invalid.cypher");

/// Every candidate parses every valid query to the reviewed S-expression in valid.expected.
#[test]
fn valid_queries_parse_to_the_expected_tree_in_every_candidate() {
    let expected = cases(EXPECTED);
    let valid = cases(VALID);
    assert_eq!(
        valid.len(),
        expected.len(),
        "valid.cypher and valid.expected list different cases"
    );
    for (case, want) in valid.iter().zip(&expected) {
        assert_eq!(case.title, want.title);
        for (name, parse) in candidates() {
            match parse(&case.text) {
                Ok(q) => assert_eq!(
                    q.to_string().trim_end(),
                    want.text,
                    "{name}: {}",
                    case.title
                ),
                Err(e) => panic!("{name} rejects `{}`:\n{}", case.title, e.render(&case.text)),
            }
        }
    }
}

/// Every candidate rejects every malformed query, at a position inside the query.
#[test]
fn malformed_queries_are_rejected_by_every_candidate() {
    for case in cases(INVALID) {
        for (name, parse) in candidates() {
            match parse(&case.text) {
                Ok(q) => panic!("{name} accepts `{}` as {q}", case.title),
                Err(e) => assert!(
                    e.start <= case.text.len(),
                    "{name}: {}: error offset past the end",
                    case.title
                ),
            }
        }
    }
}
