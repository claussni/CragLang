# Project instructions

## Authority

The Crag Language Specification (Specification tab and Compiler
architecture tab, A1–A12) and the Crag Implementation Plan are the
authority. They live in Claude Docs; ids and links are in
`docs/agents/README.md`. Never guess language semantics: if the spec
doesn't settle a behaviour, stop and ask. Cite sections (`§9.3`, `A11.4`,
`Plan §11.11.7`) in plans, tests and commit messages.

## Workflow

planner → maintainer approves the plan → test-author → implementer →
architect-reviewer → maintainer merges. Agents are in `.claude/agents/`;
janitor runs on demand.

- Map: `docs/agents/codebase-map.md`. Approved crate graph:
  `xtask/layers.toml`.
- Plans: `docs/agents/plans/<task>.md`.
- Decisions the spec leaves open: `docs/agents/decisions.md`, append-only.
- Gates: `./cargo xtask check` (`--fast` in the pre-commit hook). What
  each catches: `docs/agents/README.md`.
- Gates, hooks and agent config are the maintainer's. Hooks refuse
  agents' edits to them.

A review finding that recurs becomes a gate, not a new line in this file.

## The `crag` MCP server

- Use the `crag` MCP tools for anything that touches Crag source (`.crag`
  files, std modules, conformance programs): looking up language and std
  definitions, type-checking, evaluating snippets, running tests. Use
  them instead of guessing or grepping.
- The spec outranks the tool. The server runs the compiler under
  construction, so where its output disagrees with the spec, that is a
  compiler bug: write a failing test for it, and don't adapt the code to
  the tool's behaviour.
- The server runs the `target/debug/crag` it was started with. In a
  worktree, verify with your own build (`./cargo build -p crag-driver`,
  then `target/debug/crag test`).
- If a needed tool is missing or fails, fall back to `cargo xtask check`
  and the `crag` shell commands, and add a line to
  `docs/agents/mcp-gaps.md` (tool wanted, task, what happened). That list
  feeds M9.

## Runs

Wrap every `./cargo` run in `timeout`. Afterwards kill leftover
containers: `docker ps -q --filter ancestor=crag-dev | xargs -r docker kill`.

## Commits

Commit messages must never carry Claude attribution: no
`Co-Authored-By: Claude ...` line, no `Claude-Session` line and no
"Generated with Claude Code" line. The README already records the use of
Claude Code.
