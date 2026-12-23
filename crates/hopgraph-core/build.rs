//! Compiles the C layout probe of specs/extension-abi.h, which the extension ABI tests compare
//! with the Rust mirrors (src/ext/abi.rs). Nothing references the probe outside the tests, so
//! the linker leaves it out of every other binary.
//!
//! Cross builds (a lint of another target) skip it: they may have no C compiler for the
//! target, and run no tests. CI builds natively on every platform, so the check runs on each.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(hopgraph_layout_probe)");
    let specs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../specs");
    println!("cargo::rerun-if-changed=src/ext/layout_probe.c");
    println!(
        "cargo::rerun-if-changed={}",
        specs.join("extension-abi.h").display()
    );
    if std::env::var("TARGET") != std::env::var("HOST") {
        return;
    }
    cc::Build::new()
        .file("src/ext/layout_probe.c")
        .include(&specs)
        .warnings_into_errors(true)
        .compile("hopgraph_layout_probe");
    println!("cargo::rustc-cfg=hopgraph_layout_probe");
}
