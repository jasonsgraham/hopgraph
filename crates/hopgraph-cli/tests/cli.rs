//! End-to-end checks of the `hopgraph` binary.

use std::process::Command;

fn hopgraph(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_hopgraph"))
        .args(args)
        .output()
        .expect("failed to run the hopgraph binary")
}

#[test]
fn version_flag_prints_workspace_version() {
    let out = hopgraph(&["--version"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("hopgraph {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_argument_fails_with_usage() {
    let out = hopgraph(&["ingest"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("'ingest' is not implemented yet"));
    assert!(stderr.contains("Usage: hopgraph"));
}
