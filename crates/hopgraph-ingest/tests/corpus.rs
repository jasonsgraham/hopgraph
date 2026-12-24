//! The corpus runner (corpus/README.md): every fixture through ingest, compared with its
//! `expected.json`. Fixtures ingest can't run yet are pending, and `remote/` and `kuzu/` are
//! deferred to M2; the test fails only on a fixture that ran and differed. M1-34 replaces
//! `NotYet` with ingest.

use hopgraph_testkit::corpus::{self, NotYet};

#[test]
fn corpus() {
    let fixtures = corpus::fixtures(&corpus::fixtures_dir()).unwrap();
    let summary = corpus::run(&fixtures, &NotYet);
    let report = summary.render();
    eprint!("{report}");
    let [_, failed, ..] = summary.counts();
    assert_eq!(failed, 0, "{report}");
}
