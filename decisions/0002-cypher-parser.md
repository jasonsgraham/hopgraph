# 0002: Cypher parser

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: QRY; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #17 (M0-21)

## Context

M1 builds the Cypher front end (architecture §3.1). The parser's design fixes how good error messages can be, how cheaply Kùzu-dialect forms are added (§3.1, "Kùzu dialect"), and part of the build time and binary size of every crate that depends on `hopgraph-query`. PLAN's criterion: error-message quality, compile time, and ease of Kùzu-dialect forms.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| A: hand-written recursive descent | Precedence climbing for expressions; a hand-written lexer that splits tokens by context | Best errors; no dependencies; fastest build; context-dependent tokens (`<-` vs. `< -`) in 8 lines | 2.4× the hand-written lines of lalrpop; no build-time proof that the grammar is unambiguous |
| B: lalrpop (LR(1) generator) | Grammar file compiled to a table parser | Shortest source; conflicts found at build time; exact error positions | Errors list 10–30 expected tokens; context-free lexer can't handle `<-`; 21,000 lines of generated code |
| C: pest (PEG generator) | Scannerless ordered-choice grammar | Handles `<-` naturally | Weakest errors, four at the wrong position; ordered choice hides ambiguities |

## Measurements

One Cypher subset implemented three times ([`spikes/parser`](../spikes/parser/README.md)): 68 valid queries parsed to reviewed trees and 28 malformed ones graded 0–2. These are spike measurements, not harness runs: `ref-mac` (M2), Rust 1.100.1, 2026-12-17, commit `27861b0`; reproduced by `parser-spike errors` and `parser-spike bench`.

| Metric | A: rd | B: lalrpop | C: pest |
| :--- | ---: | ---: | ---: |
| Error grade, 28 malformed queries (max 56) | **55** | 39 | 22 |
| Errors at the wrong position | 0 | 0 | 4 |
| Parse time per query | **2.0 µs** | 17.7 µs | 10.5 µs |
| Linked dependencies | **0** | 4 | 8 |
| Edit and rebuild, dev | **0.49 s** | 1.9 s | 1.5 s |
| Stripped binary, over no parser | **+152 KB** | +1,070 KB | +534 KB |
| Lines to add `* TRAIL` and `* ACYCLIC` | 5 | 5 | 11 |

## Decision

**A: hand-written recursive descent**, with precedence climbing for expressions and a lexer that splits tokens by context. The deciding criterion is error quality (55 of 56 against 39 and 22), which the generators can approach only by mapping parser states to messages one by one. It also wins on compile time and size, and Kùzu forms are equally cheap in all three.

The ambiguity check it gives up is replaced by tests that come with it:

- a query corpus parsed to reviewed trees in CI, in the spike's format;
- the openCypher TCK's parse cases;
- fuzzing: the parser never panics, and re-parsing its printed output gives the same tree;
- nearest-name hints shared with the binder (§3.1).

## Consequences and doc changes

- [x] architecture.md §3.1: the parser is hand-written recursive descent, with the tests above
- [x] PLAN.md M0 decisions table: links this record
- [ ] M1: port the spike's lexer and expression parser into `hopgraph-query`; add the corpus, TCK, and fuzz targets to CI
