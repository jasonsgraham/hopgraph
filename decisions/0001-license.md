# 0001: License

- **Status**: accepted
- **Date**: 2026-12-11
- **Owner**: ARCH (Jason Graham); sign-off: ARCH
- **Issue**: #5 (M0-05)

## Context

HopGraph needs a license before anything is published (crates, wheels, binaries) and before outside contributions arrive. The criterion from PLAN.md M0 is adoption: data scientists and companies must be able to embed HopGraph in their own products, the way they embed DuckDB, SQLite, and Apache Arrow.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| MIT | Short permissive license | Maximum simplicity; used by DuckDB and Kùzu | No explicit patent grant or patent-retaliation clause |
| Apache-2.0 | Permissive license with an explicit patent grant | Patent grant and retaliation clause; contribution terms built in (Section 5); standard across data infrastructure (Apache Arrow, DataFusion, simdjson) | Longer; derivative works must keep the NOTICE file |
| MIT OR Apache-2.0 | Rust-ecosystem dual license | Users choose | Two texts to maintain; the MIT option drops the patent protection |
| GPL / AGPL | Copyleft | Keeps derivatives open | Blocks the embedding the product depends on |

## Measurements

Not applicable: this is a policy decision, judged against the adoption criterion rather than a harness run.

## Decision

**Apache-2.0.** It is permissive enough for unrestricted embedding, and its explicit patent grant matters for a database engine whose performance techniques are an active patent area. Under Section 5, contributions are licensed under Apache-2.0 without a separate contributor agreement.

## Consequences and doc changes

- [x] `LICENSE` (canonical Apache-2.0 text) and `NOTICE` at the repository root
- [x] `license = "Apache-2.0"` in the Cargo workspace (inherited by every crate), `python/pyproject.toml`, and `web/package.json`; the wheel ships the license file
- [x] README, CONTRIBUTING, and the decisions index updated
- [ ] Every third-party dependency must have an Apache-2.0-compatible license (MIT, BSD, ISC, Zlib, Apache-2.0, Unicode, and similar). CI gains a license check (e.g. `cargo-deny`) with the first third-party Rust dependency.
- [ ] GPL-licensed baselines (e.g. Neo4j GDS Community Edition) stay separate processes and are never linked or vendored (CONTRIBUTING.md rules).
- Publishing stays off (`publish = false`) until 0.1; that is a release decision, not a licensing one.
