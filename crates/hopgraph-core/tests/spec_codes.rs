//! `ErrorCode` and `WarningCode` hold exactly the codes of the specs' code tables
//! (specs/README.md, Error codes).

use std::collections::BTreeSet;
use std::path::Path;

use hopgraph_core::{ErrorCode, WarningCode};

/// The codes of every table headed `Code`, `Warning code`, or `HTTP | Codes` in `specs/*.md`:
/// backticked snake_case words in the first column, or in the second for the HTTP table.
fn spec_codes() -> (BTreeSet<String>, BTreeSet<String>) {
    let specs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../specs");
    let (mut errors, mut warnings) = (BTreeSet::new(), BTreeSet::new());
    for entry in std::fs::read_dir(&specs).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines = text.lines();
        while let Some(header) = lines.next() {
            let (set, column) = if header.starts_with("| Warning code") {
                (&mut warnings, 0)
            } else if header.starts_with("| Code") {
                (&mut errors, 0)
            } else if header.starts_with("| HTTP | Codes") {
                (&mut errors, 1)
            } else {
                continue;
            };
            lines.next(); // the alignment row
            for row in lines.by_ref().take_while(|l| l.starts_with('|')) {
                let cell = row.trim_matches('|').split(" | ").nth(column).unwrap_or("");
                for code in cell.split('`').skip(1).step_by(2) {
                    if !code.is_empty()
                        && code
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    {
                        set.insert(code.to_owned());
                    }
                }
            }
        }
    }
    (errors, warnings)
}

#[test]
fn code_enums_match_the_specs() {
    let (errors, warnings) = spec_codes();
    let ours: BTreeSet<String> = ErrorCode::ALL
        .iter()
        .map(|c| c.as_str().to_owned())
        .collect();
    assert_eq!(
        ours, errors,
        "ErrorCode differs from the specs' code tables"
    );
    let ours: BTreeSet<String> = WarningCode::ALL
        .iter()
        .map(|c| c.as_str().to_owned())
        .collect();
    assert_eq!(
        ours, warnings,
        "WarningCode differs from the specs' warning tables"
    );
}

#[test]
fn codes_round_trip_through_their_strings() {
    for &code in ErrorCode::ALL {
        assert_eq!(ErrorCode::from_code(code.as_str()), Some(code));
    }
    for &code in WarningCode::ALL {
        assert_eq!(WarningCode::from_code(code.as_str()), Some(code));
    }
    assert_eq!(ErrorCode::from_code("no_such_code"), None);
}
