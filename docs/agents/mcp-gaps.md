# Gaps in the `crag` MCP server

Append-only. Add a line whenever a `crag` MCP tool you needed was missing
or failed and you fell back to `cargo xtask check` or the `crag` shell
commands. This list feeds M9 (Plan ch. 13, §11.12).

| Date | Tool wanted | Task | What happened |
| --- | --- | --- | --- |
| 2026-12-23 | `check`/`test` against a worktree's build | resource-forms (implementer) | The server runs the main checkout's `target/debug/crag`, which has no `std.resource`: `test` on `tests/spec/ch23` gave 46 errors (E0101, E0806, …) for a chapter that passes 10/10 with the worktree's own binary. No tool or parameter selects the binary; fell back to `target/debug/crag test`. |
| 2026-12-23 | `check` with `project: "tests/spec/ch23"` against this checkout's build | resource-forms review findings (test-author) | The server still runs a binary without `std.resource`: `check` of `import std.resource` gave E0101. Checked the new conformance block and the rejected programs with `target/debug/crag test` in `tests/spec/ch23` and in a scratch project. There is also no `crag check` shell command, so a rejected program is checked only through `crag test`. |
| 2026-12-23 | `check` on the chapter 23 conformance project against a worktree's build | resource-forms review findings (implementer) | As above: `check` gave E0101 for `import std.resource` and the errors that follow, while `test` on the same project passed 11/11. Verified with the worktree's `target/debug/crag test` in that project and `crag build --skip-tests` on a scratch project for the rejected programs. |
| 2026-12-23 | `fmt` on one conformance module | resource-forms rulings (test-author) | `fmt` with `project: "tests/spec/ch23"`, `file: "resources.crag"` answered "this client cannot ask the user to confirm a change; edit the files directly, or use the crag command". There is no check-only mode either (no diff returned without writing). `crag fmt` in the chapter rewrote blocks the file's earlier commits left multi-line, so the file was left in its existing layout. `check` on the chapter worked this time. |
