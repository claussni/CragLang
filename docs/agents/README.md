# Agent workflow: reference

`CLAUDE.md` holds the rules. This file holds the details they point to.

**Resuming work? Read [`status.md`](status.md) first.** It says where the work
stands, what comes next and how to go on.

## Sources of truth

- **The Crag Language Specification (Working Draft)**:
  https://claude.ai/artifact/F6igCJwVvKV8YEpCjbAeYt. Read it with the
  Claude Docs connector: doc id `722c57fc-aae6-4170-875d-4c48a9728275`,
  tab "Specification" (body node `05b3c3bf-3aac`), tab "Compiler
  architecture", A1–A12 (body node `d1da314d-4642`).
- **Crag Implementation Plan**: https://claude.ai/artifact/8pd9u6ieT65wez3S2hiU5N,
  doc id `3f563549-058f-4935-b4d2-dafabd61c891`, body node
  `19242de6-9407`. It holds the milestones (M0–M9) and components (§11.x),
  and each milestone's status paragraph.
- The `crag` MCP server's `crag://spec/<section>` resource serves the spec
  as exported into `crag-knowledge`. It can lag behind the doc, so the doc
  wins whenever they differ.
- Section numbers are stable. Cite them as `§9.3` (Specification), `A11.4`
  (architecture) or `Plan §11.11.7` in plans, tests, decisions and commit
  messages.
- Agents never edit these documents. A change to the spec goes to the
  maintainer as a proposal.

## Files

| Path | What | Who writes it |
| --- | --- | --- |
| `docs/agents/codebase-map.md` | Crates, what each owns, dependencies, entry points | maintainer (janitor proposes) |
| `docs/agents/status.md` | Where the work stands and what comes next | the session, after each merge and ruling |
| `docs/agents/generators/` | Random program generators with reference models | implementer |
| `docs/agents/plans/<task>.md` | One plan per task | planner |
| `docs/agents/decisions.md` | Append-only log of structural choices the spec leaves open | any agent, append only |
| `docs/agents/mcp-gaps.md` | Missing or failing `crag` MCP tools, input to M9 | any agent, append only |
| `xtask/layers.toml` | The approved crate graph | maintainer only |
| `tests/spec/<chapter>/` | Conformance programs | test-author |

## Gates: `cargo xtask check`

Cargo runs on the host, with the toolchain pinned in
`rust-toolchain.toml`. Wrap long runs in `timeout`.

| Gate | Fails on |
| --- | --- |
| `layers` | A workspace dependency missing from `xtask/layers.toml`, or pointing to the same or a higher layer. A crate missing from the table. `salsa`, `cranelift-*`, `target-lexicon`, `heed`, `rmcp` or `tokio` named by a crate other than its facade. A forbidden transitive path (runtime → compiler, front end → codegen). `salsa::`, `cranelift_*`, `heed::`, `rmcp::` or `crag_db::plumbing` named in Rust code outside the owning crate. |
| `placeholders` | `todo!()` or `unimplemented!()` without a milestone tag on its line or the line before: `// M8: slots (Plan §11.11.7)`. |
| `escapes` | An `#[allow]`, `#[expect]` or `#[ignore]` attribute (also inside `cfg_attr`) that the change adds, measured from `XTASK_BASE` or the merge base with `main`. Existing ones stay. |
| `dups` | Never fails. Lists near-duplicate function bodies (token-shape similarity ≥ 0.75 across crates, ≥ 0.9 within one). |
| `fmt` | `cargo fmt --all --check`. |
| `clippy` | `cargo clippy --workspace --all-targets -- -D warnings`. |
| `test` | `cargo test --workspace`, including the conformance suite. Skipped with `--fast`, and skipped when an earlier gate failed. |

- `cargo xtask check --fast` runs from the pre-commit hook
  (`.githooks/pre-commit`; enable with `git config core.hooksPath .githooks`).
- CI runs the full check, then the suite again with `CRAG_TORTURE=1`.
- Single gates: `cargo xtask layers|placeholders|escapes|dups`.

## Conformance tests

- One directory per spec chapter: `tests/spec/ch06/`, `tests/spec/ch19/`.
  Each directory is a Crag project: a `package.crag`
  (`package conformance.chNN 0.1`, `runtime 0.0`) next to its modules.
- One module per section or topic. Each `test` block states one rule. Its
  label starts with the section number (`test "6.8 an Empty receiver gives
  Empty"`), and a comment above it quotes the sentence it checks.
- The expected result is the one the spec states, never what the compiler
  happens to do. If the spec doesn't state one, don't write the test: ask.
- `crates/crag-conformance/tests/spec.rs` runs every chapter through
  `crag test` as part of `cargo test --workspace`.
- Not yet supported: programs the spec says must be rejected. Until the
  runner can check an expected diagnostic code, such rules are tested in
  Rust, in `crates/crag-driver/tests/`.

## Hooks (`.claude/settings.json`, `.claude/hooks/`)

- Before an edit (any session, any agent): edits to `xtask/`,
  `layers.toml`, `.claude/`, `CLAUDE.md`, `.github/`, `.githooks/`,
  `.cargo/config.toml` and `.mcp.json` are refused, and so are shell
  commands that write to them. `git commit --no-verify` is refused for
  every agent except test-author. `decisions.md` and `mcp-gaps.md` accept
  appends only.
- Per agent: planner writes only plans, decisions and MCP gaps.
  test-author writes only tests (`crates/*/tests/`, `tests/spec/`) and
  those logs. implementer and janitor may not touch tests.
  architect-reviewer can't write at all, and its shell is limited to
  `git` reads and the static gates.
- After an edit to a `.rs` file: `cargo fmt` and `cargo clippy
  --all-targets -D warnings` run on that crate, and failures come back to
  the agent.
