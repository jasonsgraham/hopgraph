# Spike: Cypher parser (M0-21)

[#17](https://github.com/jasonsgraham/hopgraph/issues/17). This spike asks whether HopGraph's Cypher parser should be hand-written recursive descent or come from a parser generator (PLAN M0, decision "Cypher parser"). The criteria are error-message quality, compile time, and how easily Kùzu-dialect forms fit. It compares three candidates that parse the same subset into one AST, and feeds M0-41. Per [spikes/README.md](../README.md), none of this code is carried into `crates/` unless a decision record says so.

## Candidates

| Candidate | Files | How |
| :--- | :--- | :--- |
| **rd**: hand-written | [`rd.rs`](src/rd.rs) | Lexer, then recursive descent with one function per precedence level. Errors name what was expected and point at the token, and targeted hints cover nearest keywords, unclosed delimiters, reserved words used as names, chained comparisons, `==`, and arrow typos |
| **lalrpop** 0.23: LR(1) generator | [`cypher.lalrpop`](src/cypher.lalrpop), [`lalr.rs`](src/lalr.rs) | Grammar with lalrpop's own regex lexer (case-insensitive keywords in a `match` block). Actions build the AST, and fallible actions reject what the grammar over-accepts (calls on non-names, an inverted range). Conflicts are reported at build time. Expected-token lists are lalrpop's, with readable terminal names |
| **pest** 2.9: PEG generator | [`cypher.pest`](src/cypher.pest), [`peg.rs`](src/peg.rs) | Scannerless PEG with ordered choice and backtracking, plus a walk from pest's parse tree to the AST. Errors are pest's: the furthest position reached and the rules that could match there |

All three share [`ast.rs`](src/ast.rs) (the AST and its S-expression form) and [`error.rs`](src/error.rs): one error type and a rustc-style renderer, so only what each candidate knows (position, expectation, hint) differs, not its formatting.

**Subset**:
- **Clauses**: `MATCH` / `OPTIONAL MATCH … WHERE`, `UNWIND … AS`, `CALL p.q(args) YIELD … WHERE`, `WITH … WHERE`, `RETURN` with `DISTINCT`, `*`, `ORDER BY`, `SKIP` and `LIMIT`, `UNION [ALL]`.
- **Patterns**: path variables, multiple labels, property maps and parameters, directed and undirected relationships, type alternation, variable length (`*`, `*2`, `*1..3`, `*..3`, `*2..`), `shortestPath()` / `allShortestPaths()`.
- **Kùzu forms**: `* SHORTEST`, `* ALL SHORTEST`, `* WSHORTEST(w)`, `* ALL WSHORTEST(w)`, and the inline filter `(r, n | WHERE …)`, with `* TRAIL` and `* ACYCLIC` added as the extension exercise below.
- **Expressions**: the openCypher precedence levels, with `IN`, `STARTS WITH`, `ENDS WITH`, `CONTAINS` and `IS [NOT] NULL` binding tighter than comparisons, and comparisons that can't be chained. Also `CASE`, function calls including `count(*)`, `count(DISTINCT x)` and dotted names, lists, maps, index and slice, parameters, and literals with escapes.
- **Names**: keywords are case-insensitive and reserved as variables, but allowed as labels, types, and keys. Names can be backtick-quoted. `//` and `/* */` comments.

## Method

- **Same result**: [`queries/valid.cypher`](queries/valid.cypher) has 68 queries. Each candidate must parse each one to the reviewed S-expression in [`queries/valid.expected`](queries/valid.expected) (`cargo test`).
- **Errors**: [`queries/invalid.cypher`](queries/invalid.cypher) has 28 malformed queries, each with the message we'd want. Every candidate must reject every query (`cargo test`). [`errors.md`](errors.md) shows all three messages side by side (`parser-spike errors`). Grades: **2** = at the right place and it says what's wrong or what to write; **1** = at the right place, but the reader must work out the problem from a list of expected tokens or rules; **0** = the wrong place, or no statement of the problem (`invalid token`, an internal rule name such as `expected not_expr`).
- **Compile time and size**: each candidate is built alone (`--no-default-features --features rd|lalr|pest`) in its own target directory. "From scratch" includes dependencies. "Edit and rebuild" changes the grammar file (or `rd.rs`) and rebuilds: the median of 3. The binary-size delta is the stripped release binary minus one with no parser (357,264 bytes).
- **Throughput**: `parser-spike bench`: all 68 valid queries, 3,000 rounds, release build.
- **Kùzu forms**: adding `* TRAIL` and `* ACYCLIC` (Kùzu's recursive-relationship semantics) to all three, counted from the diff.

Measured on `ref-mac` (M2, macOS 26.7, Rust 1.100.1), 2026-12-17.

## Results

| | rd | lalrpop | pest |
| :--- | ---: | ---: | ---: |
| Error grade, 28 malformed queries (max 56) | **55** | 39 | 22 |
| Errors at the wrong position | **0** | 0 | 4 |
| Lexer errors that say what's wrong (unterminated string or comment, bad character) | **3 of 3** | 0 of 3 | 0 of 3 |
| Parse time per query (68 queries, 16–131 bytes) | **2.0 µs** | 17.7 µs | 10.5 µs |
| Throughput | **27 MB/s** | 3.2 MB/s | 5.3 MB/s |
| Hand-written lines (non-blank, non-comment, after `rustfmt`) | 1,026 | **422** (265 grammar + 157 glue) | 686 (152 grammar + 534 tree walk) |
| Generated code | none | 21,071 lines (738 KB) | proc-macro output, not counted |
| Linked dependencies | **none** | 4 | 8 |
| Dependencies to build (incl. build-time and proc-macro) | **none** | 45 | 20 |
| Clean build from scratch, dev / release | **0.6 s / 2.9 s** | 8.7 s / 12.4 s | 5.8 s / 11.8 s |
| Edit and rebuild, dev / release | **0.49 s / 2.8 s** | 1.9 s / 5.2 s | 1.5 s / 7.2 s |
| Stripped release binary, over no parser | **+152 KB** | +1,070 KB | +534 KB |
| Lines changed to add `* TRAIL` and `* ACYCLIC` | 5 | 5 | 11 |
| `a<-1` (is `a < -1`; the lexer sees the arrow `<-`) | Fixed in 8 lines (split the token in expression context) | Fails; a fix needs a contextual lexer or a duplicated precedence chain | **Works** (scannerless) |
| Grammar ambiguities found at build time | n/a | 0 conflicts | n/a (ordered choice hides them) |

The edit-and-rebuild time of a no-parser build is 0.38 s (dev), so rd adds about 0.1 s.

### Errors

Typical messages for `MATCH (n:Person RETURN n` (all at 1:17):

```text
rd:      expected `)`, found keyword `RETURN`
           = help: to close the `(` at 1:7
lalrpop: unexpected `RETURN`; expected one of "parameter", ")", ":", "{"
pest:    expected label, props
```

And for `CALL db.schema YIELD x RETURN x`:

```text
rd:      1:16  expected `(`, found keyword `YIELD`
lalrpop: 1:16  unexpected `YIELD`; expected one of "(", "."
pest:    1:1   expected single
```

1. **rd's lead comes from hints that know the context.** On the 12 queries where rd scores 2 and lalrpop 1, rd adds what a token list can't: the near-miss keyword (`RETRUN`), the opening delimiter's position, that `match` is reserved and how to quote it, that comparisons don't chain, and that `==` should be `=`. Each hint is a few lines at the point where the parser knows the context.
2. **lalrpop is precise but lists tokens.** Positions are always right. Where the expected set is small (`"BY"`, `"-", "->"`, `"("`), the message is as good as rd's. Where it is large (after `RETURN`, inside expressions), it lists 10–30 tokens. Its regex lexer reports `invalid token` for an unterminated string or comment, where the problem is the missing closing quote.
3. **pest is the weakest.** It reports the furthest position the parse reached with the rules that might have continued. That gives internal rule names (`expected not_expr`, `expected single`), and four errors at the wrong position: backtracking moves the reported failure to the start of an enclosing alternative (1:1 for `CALL db.schema YIELD x`) or to the next character. Renaming rules helps the wording but not the positions.
4. **Semantic checks are equal everywhere.** An inverted range, or an integer that doesn't fit, is checked in a grammar action or tree walk exactly as in rd.

**Caveats**: the grades are the author's, against the stated rubric, and rd's hints were written with these malformed queries in view. The generators can be taught some of the same messages: lalrpop by mapping error states and expected sets to custom text, pest by renaming rules. But each such message needs the parser state it applies to, which the hand-written parser has as a local variable and a generator exposes only indirectly. The gap on positions (pest) and lexer errors (lalrpop) is structural rather than a matter of effort.

### Kùzu forms and maintenance

5. **Adding Kùzu forms is cheap in all three.** `* TRAIL` and `* ACYCLIC` took 5, 5, and 11 lines, plus 6 shared lines in the AST and its printer. lalrpop confirmed at build time that the two new keywords add no conflict. The existing Kùzu forms (four shortest-path modes and the inline filter) fit without restructuring in any candidate.
6. **Context-dependent tokens favor rd and pest.** Cypher's `<-` is an arrow in patterns and `<` then `-` in expressions. pest handles it naturally (no lexer), and rd needs 8 lines. lalrpop, with a context-free lexer, would need its own lexer or duplicated grammar rules. Cypher has more such spots in the full language: keywords as names in more positions, `..` in ranges vs. lists, map projections `n {.name}`, and Kùzu's `-[* ACYCLIC]-` vs. `*`.
7. **rd costs code and loses the ambiguity check.** It is about 2.4× the hand-written lines of lalrpop, and nothing proves the grammar unambiguous. The checks it needs instead are a corpus of queries parsed to reviewed trees (as here), the openCypher TCK, and fuzzing (PLAN M1 fuzzes readers the same way). An LR grammar kept as a test oracle could restore the ambiguity check, but it would be a second grammar to keep in sync.
8. **Compile time and size favor rd clearly.** No dependencies, about 0.1 s per edit in a dev build, and 152 KB, against 1.5–1.9 s and 0.5–1.1 MB for the generators. lalrpop's generated parser is 21,000 lines of Rust that every clean build compiles. For an embedded library shipped in a Python wheel and a CLI, the size matters.
9. **Parse speed doesn't decide this, but rd is fastest.** All three parse a typical query in 2–18 µs, far below planning and execution. rd is 5–9× faster mostly because the generators' lexing is general: lalrpop's regex lexer and pest's backtracking.

## Recommendation for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| Cypher parser | **Hand-written recursive descent**, with precedence climbing for expressions and a hand-written lexer that splits tokens by context | Best errors by a wide margin (55 of 56 against 39 and 22, findings 1–3), no dependencies, the fastest builds and the smallest binary (finding 8), and the easiest handling of context-dependent tokens (finding 6). Kùzu forms are equally cheap everywhere (finding 5) |
| What has to come with it | A query corpus parsed to reviewed trees in CI (this spike's format scales); the openCypher TCK's parse cases; fuzzing of the parser, which must never panic and must agree with itself on re-parsing its printed output; nearest-name hints in errors, shared with the binder (architecture §3.1) | Finding 7: what rd gives up is build-time proof of an unambiguous grammar |

## Use

```console
$ cargo test --release                           # all three against valid.expected and invalid.cypher
$ echo 'MATCH (a)-[*1..3]->(b) RETURN b' | target/release/parser-spike parse rd    # or lalrpop, pest
$ target/release/parser-spike errors > errors.md
$ target/release/parser-spike bench --iters 3000
$ cargo build --release --no-default-features --features rd    # one candidate alone
```
