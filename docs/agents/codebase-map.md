# Codebase map

As of 2026-12-23, commit `7f9ff99`. Authorities: the Crag Language
Specification (tab "Specification" for §-numbers, tab "Compiler
architecture" for A-numbers) and the Crag Implementation Plan (milestones,
§11.x components). Both are Claude Docs documents; links in `README.md`.

## Where the code stands

- M0–M7 are done, except two M7 items kept as todo for after v1: the
  two-host reproducibility check and lld linking for targets other than
  `x86_64-unknown-linux-musl`.
- M9 (agent server, Plan ch. 13 / §11.12) is largely built: `crag mcp`
  with `check`, `typeOf`, `members`, `searchStd`, `eval`, `test`,
  `explain`, `fmt`, `refactor`, `reload`; the diagnostic registry
  (`crag-diag`, 125 codes); the knowledge bundle (`crag-knowledge`).
- M8 (persistence, Plan ch. 12 / §11.11) is in progress since 2026-11-06:
  §11.11.1–11.11.6 built (storage facade, LMDB backend, STM commit core,
  list node store, front end, Storable, key encoding). §11.11.7, slots
  and type descriptors, is split into five plans in `docs/agents/plans/`,
  in build order:
  1. `slot-table`: built 2026-11-19 (`crag_abi::schema`,
     `crag_runtime::store`, `NodeStore::descriptors`). Runtime side only:
     no generated code opens a slot yet.
  2. `else-binding`: built 2026-11-20 (`else name { … }`, E0215).
  3. `resource-forms`: next, not started.
  4. `std-store`: not started; there is no `std/store.crag` yet.
  5. `dur-access`: not started.

  Then maps and stored references.

## Build and checks today

- Cargo runs on the host with the toolchain pinned in
  `rust-toolchain.toml` (Rust 1.100.1, rustfmt, clippy, the musl target).
  Host needs rustup and `musl-gcc`.
- `cargo xtask check` runs the gates: `layers`, `placeholders`,
  `escapes`, `dups` (report only), `fmt`, `clippy`, `test`. What each
  catches: `docs/agents/README.md`.
- The pre-commit hook runs `cargo xtask check --fast`; the hooks in
  `.claude/hooks/` guard agents' edits and check a crate after each one.
  Setup and rules: `docs/agents/README.md`.
- CI (`.github/workflows/ci.yml`): `cargo xtask check`, then
  `cargo test --workspace` again with `CRAG_TORTURE=1`.
- Workspace lints: `unsafe_op_in_unsafe_fn = deny`; `cfg(loom)` declared.
- A diagnostic-code check exists as a test
  (`crates/crag-driver/tests/diagnostic_codes.rs`, Plan §11.12.2). It is
  the slowest driver test by far, several minutes.
- Stress settings: `CRAG_TORTURE`, `CRAG_JITTER`, loom models,
  `CRAG_FUZZ`, `CRAG_OPT`, `CRAG_HOT` (see `README.md`).

## Tests

- Rust integration tests per crate in `crates/<crate>/tests/*.rs`; shared
  helpers in `crates/crag-runtime/tests/common` and
  `crates/crag-driver/tests/common` (watchdog, image command, project dir).
- Most Crag test programs live as strings inside those Rust tests, mostly
  in `crag-driver/tests/*` through the REPL and `crag test`. Tests cite
  spec sections in comments (e.g. `// §6.8: ...`).
- The conformance suite, `tests/spec/<chNN>/`, has just started: ch06
  (`option_handling`, 3 tests) and ch07 (`let_else`, 7 tests), run by
  `crates/crag-conformance/tests/spec.rs`.
- 22 `.crag` files in the repo: `std/` (9 modules), `examples/` (hello,
  files, web; 9 files) and `tests/spec/` (4 files).
- One `#[ignore]` (`crag-session/tests/host.rs:47`: an image the other
  tests start, not a skipped test). 16 `#[allow(clippy::…)]`, mostly
  `too_many_arguments`; no `todo!()`/`unimplemented!()`.

## Crates

Lines are `src/` only. "Depends on" lists normal workspace dependencies
(dev-dependencies in brackets) and the notable external ones.

| Crate | Owns | Depends on | Key entry points | LoC |
| --- | --- | --- | --- | --- |
| `crag-abi` | Constants shared by generated code and runtime; host↔image protocol messages; release start table; runtime fn and trap tables (A10); the stored descriptor of a slot (§21.2) | — | `RuntimeFn`, `TypeDescriptor`, `schema::SlotSchema`, `ElementLayout`, `FuncId`, `Frame`, `protocol` | 5.0k |
| `crag-diag` | Registry of diagnostic codes, one entry per code in `diagnostics/` (Plan §11.12.2) | — | `DiagCode`, `DiagEntry` | 0.2k |
| `crag-knowledge` | Knowledge bundle: primer, principles, spec sections for agents (Plan §11.12.3) | — | `primer`, `sections`, `section`, `agents_md` | 0.2k |
| `crag-store` | Content-hashed artifact store, file lock, project roots, GC (A2 Persistence, §20.4, §20.6) | blake3 | `Store`, `ArtifactKey`, `KeyBuilder`, `StoreGuard` | 0.3k |
| `crag-budget` | Budget documents, tokens, wire bytes of code, per-process budgets (M7) | blake3, serde_json | `Document`, `Registry`, `Message`, `Grant` | 1.2k |
| **`crag-db`** | **Salsa facade** (A2): query macros, `RootDatabase`, snapshots, cancellation | **salsa** | `Db`, `RootDatabase`, `Snapshot`, `check_cancelled`, `catch_cancelled` | 0.2k |
| **`crag-codegen`** | **Cranelift facade** (A2, A10): LIR, lowering to machine code, stack-check wrapper | abi, **cranelift-codegen, cranelift-frontend**, target-lexicon [loader] | `compile`, `compile_entry_stub`, `host_target`, `target_for`, `CodegenSettings` | 2.1k |
| **`crag-dur`** | **Storage facade** of persistence and its LMDB backend, memory backend, fault injection (M8) | **heed** | `Head`, `CommitBatch`, `Durability`, `StoreError` | 1.2k |
| **`crag-mcp`** | **MCP SDK facade** for the agent server (M9) | **rmcp**, tokio, serde_json | `Catalog`, `Handler`, `ToolSpec`, `Confirm` | 0.5k |
| `crag-syntax` | Lexer, resilient parser, green/red syntax tree (A4 Parsing) | diag | `lex`, `parse`, `SyntaxNode`, `TokenKind` | 3.4k |
| `crag-fmt` | Canonical source layout (M5) | syntax | `format`, `format_to`, `Doc` | 1.7k |
| `crag-hir` | Item trees, names and imports, embeds, HIR lowering (A4, A6) | diag, db, syntax | `parse` (query), `ModuleId`, `Program`, `items`, `hir_body`, `Packages` | 6.2k |
| `crag-types` | Types, inference, recursive groups, effects, escape, decision trees (A4, A7, A8) | diag, db, hir, blake3 | `type_hash`, `decision_tree`, `EffectSet`, `Escapes`, def/group queries | 16.7k |
| `crag-package` | Manifests, versions, folder registries, resolution, SBOM (M6) | hir, syntax, blake3 | `Manifest`, `resolve`, `Sbom`, `Version` | 2.1k |
| `crag-mir` | MIR builder, liveness, RC insertion/elision, reuse, inlining (A3, A4) | abi, db, hir, types | `InstanceKey`, `insert_rc_ops`, `elide_rc`, `insert_reuse` | 12.2k |
| `crag-backend` | MIR → LIR, layouts and type descriptors, code trees (`Expr`) (A4, A11) | abi, codegen, db, hir, mir, types, blake3 [loader, runtime] | `lower_to_lir`, `layout`, `type_descriptor`, `slot_key`, `Code` | 10.8k |
| `crag-loader` | Code loader: arena, symbol, slot and cell tables (A10) | abi, libc | `load`, `load_group`, `SlotTable`, `SymbolTable`, `CodeArena` | 0.9k |
| `crag-runtime` | Fibers, stacks, heap, RC, collections, scheduler, I/O, scopes, streams, refs, STM, ext, lazy, teardown, traps, dur front end, slots of a store (A2.1, A9, A10) | abi, budget, dur, libc [codegen, loader] | `Worker`, `Fiber`, `TaskContext`, `Heap`, `encode_value`, `print_value`, `store::open_slot` | 20.6k |
| `crag-eval` | Compile-time evaluation in the metered tier (A4, §18.4) | abi, backend, codegen, db, hir, loader, mir, runtime, types | `const_eval`, `evaluate`, `EvalSite` | 0.5k |
| `crag-receive` | Receiving code: re-check, metered compile, run under policy (M7) | abi, backend, codegen, db, hir, loader, mir, runtime, types | `Receiver`, `check_received`, `Bundle` | 2.0k |
| `crag-session` | Session manager: image processes, supervision (M3) | abi, loader, receive, runtime, libc | `Image`, `serve`, `host::*` | 2.0k |
| `crag-aot` | Release builds: ELF object writer, runtime archive lookup, lld link (M7) | abi, backend, codegen, db, hir, mir, receive, object [**driver**] | `emit_object`, `link`, `Toolchain` | 0.8k |
| `crag-rt` | Runtime archive (staticlib) for release executables | abi, runtime, receive (feature `receive`) | `MAIN` | 0.2k |
| `crag-rt-receive` | Runtime archive with the code receiver | rt (+receive) | re-export `MAIN` | <0.1k |
| `crag-conformance` | Runs the conformance programs in `tests/spec/<chNN>/` through `crag test` | [driver] | `tests/spec.rs` | <0.1k |
| `xtask` | The gates: `cargo xtask check` | serde, serde_json, toml | `xtask/src/main.rs`, `xtask/layers.toml` | 1.3k |
| `crag-driver` | The `crag` binary: run, test, fmt, build, lmt, UI, REPL, hot reload, debugger, LSP, DAP, MCP server (all milestones) | every crate above except rt/rt-receive/dur; ratatui, crossterm, ropey, serde_json, libc | `src/main.rs`, `crag_run`, `crag_test`, `Repl`, `Project`, `Scratch`, `agent` | 13.7k |

## Facade discipline: findings

- Clean at the manifest level: `salsa` only in `crag-db`, `cranelift-*`
  only in `crag-codegen`, `heed` only in `crag-dur`, `rmcp` only in
  `crag-mcp`.
- Clean at the source level: no `salsa::`, `cranelift*::`, `heed::` or
  `rmcp::` path outside its facade. Query crates use the documented
  `extern crate crag_db as salsa;` alias and write `#[crag_db::tracked]`
  etc., which is the facade's intended use (see `crag-db/src/lib.rs`).
- `crag-db` re-exports Salsa's macros and `Durability`/`Setter`
  unchanged, and `#[doc(hidden)]` re-exports `plumbing`, `Database`, `Id`
  etc. for macro expansion. The facade is thin by design (A2). The
  `layers` gate refuses `crag_db::plumbing` outside `crag-db`. Of the
  other hidden items only `crag_db::Id` is named outside it, in
  `crag-types` (`def.rs`, `generic.rs`, `group.rs`, `lib.rs`).

## Duplication: findings

The three real duplicates found on 2026-11-18 are fixed. Use these
instead of writing another copy:

- **Host target**: `HOST_TRIPLE`, `host_target()` and
  `CodegenSettings::stub()` in `crag-codegen`.
- **Reading a manifest**: `read_manifest` and `read_manifest_as` in
  `crag-package/src/resolve.rs`; the driver's `read_manifest`
  (`project.rs`) is a thin caller.
- **Runtime symbol table**: `SymbolTable::with_runtime(addr)` in
  `crag-loader`, called with `crag_runtime::runtime_fn_addr`.

`cargo xtask dups` reports four near-duplicate pairs today, not yet
judged: `collection_element`/`ref_cell` (`crag-backend/src/layout.rs`),
`rebuilt_set`/`rebuilt_map` (`crag-mir/src/build/convert.rs`),
`type_node` (`crag-backend/src/tree.rs`)/`subst` (`crag-mir/src/build.rs`),
and `interest` (`crag-runtime/src/reactor.rs`)/`code`
(`crag-types/src/generic.rs`).

Not duplicates despite the same name: the three `valid_name`s (budget,
package, LSP) check different grammars; the short `name()` matches in
`crag-types/derive.rs`, `crag-hir/hir.rs` and `crag-driver/ui/state.rs`
are enum-to-string tables.

## Other anomalies

- `crag-aot` dev-depends on `crag-driver` (its link tests build through
  the driver): an upward edge, harmless for the build but it should be
  named in the allow-list rather than slip through.
- `crag-runtime` dev-depends on `crag-codegen` and `crag-loader` (its
  tests compile LIR); `crag-backend` dev-depends on `crag-runtime`. Both
  are test-only and expected.
- Runtime layer reaches persistence (`crag-runtime → crag-dur`) and
  budgets (`crag-runtime → crag-budget`), never the compiler. The release
  archive pulls the compiler only through `crag-rt`'s `receive` feature.

## Layer allow-list (approved 2026-11-18)

The authoritative form is `xtask/layers.toml`, checked by `cargo xtask
layers`. It numbers layers more finely than the table below (0–12), so
that every allowed edge points strictly downward: `crag-fmt` sits above
`crag-syntax`, `crag-types` above `crag-hir`, and so on. Since approval
it also lists `crag-conformance` (layer 11, dev-dependency on
`crag-driver`) and `xtask` (layer 12, no workspace dependencies). The
gate also refuses `crag_db::plumbing` outside `crag-db`; `AsId`, the only
item taken from there, is now re-exported at the facade's root.

Layers, lowest first. A crate may depend on crates in lower layers or on
the named crates in its row; nothing else. External crates in the last
column are exclusive: no other crate may name them directly.

| Layer | Crate | May depend on (normal) | Extra dev-deps | Exclusive externals |
| --- | --- | --- | --- | --- |
| 0 base | `crag-abi`, `crag-diag`, `crag-knowledge` | — | — | — |
| 0 base | `crag-store` | — | — | — |
| 0 base | `crag-budget` | — | — | — |
| 1 facade | `crag-db` | — | — | `salsa` |
| 1 facade | `crag-codegen` | abi | loader | `cranelift-*`, `target-lexicon` |
| 1 facade | `crag-dur` | — | — | `heed` |
| 1 facade | `crag-mcp` | — | — | `rmcp`, `tokio` |
| 2 front | `crag-syntax` | diag | — | — |
| 2 front | `crag-fmt` | syntax | — | — |
| 2 front | `crag-hir` | diag, db, syntax | — | — |
| 2 front | `crag-types` | diag, db, hir | — | — |
| 2 front | `crag-package` | hir, syntax | — | — |
| 3 middle | `crag-mir` | abi, db, hir, types | — | — |
| 4 back | `crag-loader` | abi | — | — |
| 4 back | `crag-backend` | abi, codegen, db, hir, mir, types | loader, runtime | — |
| 4 runtime | `crag-runtime` | abi, budget, dur | codegen, loader | — |
| 5 exec | `crag-eval` | abi, backend, codegen, db, hir, loader, mir, runtime, types | — | — |
| 5 exec | `crag-receive` | abi, backend, codegen, db, hir, loader, mir, runtime, types | — | — |
| 6 host | `crag-session` | abi, loader, receive, runtime | — | — |
| 6 host | `crag-aot` | abi, backend, codegen, db, hir, mir, receive | driver | `object` |
| 6 archive | `crag-rt` | abi, runtime, receive (optional) | — | — |
| 6 archive | `crag-rt-receive` | rt | — | — |
| 7 tool | `crag-driver` | any crate in layers 0–6 except rt, rt-receive | — | `ratatui`, `crossterm`, `ropey` |
| tools | `xtask` (new) | no workspace crates | — | — |

Two invariants the gate would add beside the table:

- **Runtime never sees the compiler**: `crag-runtime`, `crag-dur`,
  `crag-budget`, `crag-loader` and `crag-abi` may not depend, even
  transitively through normal deps, on `crag-db`, `crag-codegen` or any
  layer 2–3 crate.
- **Front end never sees code generation**: layers 2–3 may not depend,
  even transitively, on `crag-codegen`, `crag-loader` or `crag-runtime`.

The table is the current graph exactly, so the gate passes on day one;
every row change afterwards is a reviewed edit to `xtask/layers.toml`.

## Review outcome (2026-11-18)

1. Allow-list accepted for now, `crag-dur`/`crag-mcp` as facades and
   `crag-aot`'s dev-dependency on `crag-driver` included.
2. Conformance tests: a new crate, `crag-conformance`, runs
   `tests/spec/<chNN>/` (see `docs/agents/README.md`).
3. Pre-commit runs `cargo xtask check --fast`; CI runs the full check.
4. Existing `#[allow]`s are grandfathered; the `escapes` gate refuses new
   ones in a diff.
5. The duplicates are fixed on `janitor/*` branches (merged 2026-12-10).
