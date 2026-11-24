# Plan: the named `else` part, `else name { … }` (§7.1.1)

Status: no open questions. One step needs the maintainer: re-exporting
the spec into the knowledge bundle (below). Build order for the store
work: 1. `slot-table.md` (approved, under way), 2. `else-binding.md`
(this), 3. `resource-forms.md`, 4. `std-store.md`, 5. `dur-access.md`.
Maintainer decision 2026-11-18: one form only, the spec's; the closure
form becomes an error. Amended 2026-11-20 (decisions.md, same date):
`else name {` stays on the line that opens it and a long whole breaks
inside the block; any closure literal after `else`, with or without
parameters, is E0215.

## Open questions

None.

The knowledge bundle's spec (`crates/crag-knowledge/knowledge/spec.md`,
line 3: "Exported from the working draft on 2026-11-05") is a checked-in
Markdown export. The repository has no export script or `xtask` for it,
and agents in this workflow read the doc but are not set up to
regenerate the file, so **the re-export needs the maintainer** (or an
agent run the maintainer starts for it). It brings every doc change
since 2026-11-05 along, not only §7.1.1; the `crag-knowledge` and MCP
`crag://spec/…` tests that quote section text may need updating with
it. This plan's code does not depend on it; until then the bundle shows
the old form in 11 places (`spec.md:1160`, `:1537`, `:1598`, `:1850`,
`:2386`, `:3606`, `:3921`, `:3929`, `:3973`, `:3974`, `:4032`).

## Task

Make `else name { … }` the one way to receive the unmatched value of an
`else` part, as §7.1.1 and every example of the spec now write it
(doc revs 863–873), and plain `else { … }` the way not to. The parser
takes an identifier between `else` and the block; lowering binds it to
the remainder for every binding that takes an `else` part, through one
path. The closure form `else { rest -> … }`, which the compiler
accepted since commit 769d7f0 (2026-10-28), becomes a lowering error
whose message shows the new form; so does the parameterless closure
`else { -> … }`, which would be a value, never run as an else part. `crag-fmt` prints the new form. The
non-test Crag that uses the old form is rewritten (the diagnostic
entries E0807 and E0808; `std/` and `examples/` have none today); the
Rust tests' embedded Crag is rewritten by test-author. Milestone M8
prerequisite of Plan §11.11.7 (the Chapter 21 and 23 examples use the
new form); no Plan component names it.

## Where `else` parts are today (checked)

| Binding | Syntax node | Lowering | HIR |
| --- | --- | --- | --- |
| `let p: T = v else …` | `LetDecl` with a `LetElse` child, `crates/crag-syntax/src/grammar/mod.rs:419-439` | `statement`, `crates/crag-hir/src/lower.rs:768-783`, via `otherwise` (`:748`) | `Stmt::LetElse { rest, otherwise }` (`crates/crag-hir/src/hir.rs:621`) |
| `var`, `ref`, `ext`, `dur` | `VarDecl`/`RefDecl` with a `LetElse` child, `binding`, `grammar/mod.rs:443-463` | `lower.rs:785-824`, via the same `otherwise`; refused on all but `dur` (E0806, `messages.rs:139-142`) | `Stmt::Bind { otherwise: Option<(Option<PatId>, ExprId)> }` (`hir.rs:631`) |

Both parsers take `else` followed by any expression starting at `{`
(a block, or a closure whose parameter is the remainder), and both
lower through `otherwise`, which reads a closure's parameter list as the
remainder's pattern. There is no other `else`-taking binding (`if … else`
at `grammar/expr.rs:586` is an expression, not a binding). The one path
stays: both parsers call one new `else_part` function, and `otherwise`
stays the single lowering.

## Spec refs

- §7.1.1: "The `else` part is a block. To receive the unmatched value,
  name it between `else` and the block: `else rest { … }` binds `rest`,
  narrowed to the members the pattern did not match. The `else` part is
  not a closure, so a `return` in it ends the enclosing return target
  (§7.1), usually the function"; example `let u: User = lookup(id) else
  rest { return rest }  // rest: NotFound | DbError`.
- §21.2: "The `else` part follows §7.1.1"; example `dur users:
  Map[UserId, User] = db.slot(UsersKey, [:]) else e { return e }`.
- §23.3.1: "The initializer follows `let … else` (§7.1.1), as the
  initializer of a `dur` binding does (§21.2)"; example `ext f =
  File.open(path) else e { return e }`.
- The other examples in the new form: §16.5 (`let name: CStr =
  CStr(path) else { return DbError(code: -1) }` beside the `ext` uses),
  §23.3.4 (`firstLine`: `let line: Str = f.use { … } else e { … }`),
  §23.5.1 (`dbOwner`), §23.5.4 (`openLogger`), and the `all(…) else e
  { return e }` and `dashboard` examples of the task-group and signal
  chapters.
- §23.8 item 8: "Appendix D.2 allows it in form bodies and an `else`
  part on `ext` initializers" (the grammar of the `else` part is
  Appendix D.2's).
- Appendix D.2: `"else" name? block`. Only a block follows `else` (or
  the name); a closure literal is not a block, with or without
  parameters.
- §7.1 (with §7.1.1 "The `else` part is not a closure, so a `return` in
  it ends the enclosing return target (§7.1)"): a closure is a value
  and its own return target, so a closure written as the `else` part
  would be the block's value and never run. Hence E0215 for every
  closure literal there (decision 2026-11-20).
- §20.9: "`{` stays on the line that opens it"; "The line length
  threshold is 100 columns: a construct is broken only when it does not
  fit". The `else` part's `{` opens on the `else` line, so a long whole
  breaks inside the block (decision 2026-11-20).

## Facts that bound this plan

- Crag has no `break` or `continue` today. A separate spec proposal is
  under way; it is not part of this plan, and no test here uses them.
- `ext … else e { … }` stays out of this plan: `ext` with an `else` part
  is still E0806 here; `resource-forms.md` lifts it.

## Files to touch

| Path | Crate | Change |
| --- | --- | --- |
| `crates/crag-syntax/src/grammar/mod.rs:419-463` | crag-syntax | One `else_part(p)` for `let_decl` and `binding`: after `else`, an optional `Ident` token, then a block (`{`); else the error "expected a name or a block". A closure after `else` still parses (as the block's content would), so lowering can name it. |
| `crates/crag-hir/src/lower.rs:748-764` | crag-hir | `otherwise` takes the `LetElse` node: a name token binds the remainder (a `Let` binding pattern, as now), the block lowers as a block. Any closure literal in the block's place, with parameters or without (`else { -> … }`), → `LowerError::ClosureElse`, and the closure is not lowered as the else part. `name` is `Some(n)` when the closure's single parameter is a plain name `n`, else `None` (no parameter, a pattern, or several); nothing else changes. |
| `crates/crag-hir/src/lower.rs:2085-2109` (`let_parts`) | crag-hir | Hands over the `LetElse` node itself, not its first child. |
| `crates/crag-hir/src/hir.rs:618-640` | crag-hir | Doc comments of `LetElse` and `Bind` say `else rest { … }`. |
| `crates/crag-hir/src/messages.rs` | crag-hir | The message: "the `else` part is a block, not a closure"; the fix: drop the arrow, "`else n { … }`" with the user's name when `name` is `Some(n)`, "`else { … }`" when it is `None`. And its code. |
| `crates/crag-diag/diagnostics/E0215.md` (new) | crag-diag | `ClosureElse`, spec 7.1.1, D.2: rule (any closure literal after `else` is refused, with or without parameters), rationale (D.2 allows only `"else" name? block`; a closure is a value and its own return target, §7.1, so it would never run as the else part), failing `let u: User = lookup(id) else { e -> return e }`, fixed `… else e { return e }`; a second note that `else { -> return 0 }` is fixed as `else { return 0 }`. |
| `crates/crag-diag/diagnostics/E0807.md`, `E0808.md` | crag-diag | Examples rewritten to `else e { return e }`. |
| `crates/crag-fmt/src/print.rs:1003-1016` | crag-fmt | `let_decl` prints `else name {` with single spaces; check the `LetElse` row prints the name token (it is generic over tokens). `else name {` and `else {` stay on the line that opens them (§20.9); when the whole does not fit, the break comes inside the block, as `let_decl` already does for the plain form (it concatenates head, a space and the `LetElse` element, no line break). Correct the doc comment at `:1003-1004`, which says the `else` part "moves to the next line": it does not. No rewrite of the old form: it is an error. |
| `crates/crag-knowledge/knowledge/primer.md:77-82` | crag-knowledge | Mention `else e { … }` beside `else { return d }`. |
| `crates/crag-knowledge/knowledge/spec.md` | crag-knowledge | Re-export (maintainer, see above). |

Layers: no new edge; each change stays in its crate.

## Existing code to reuse

- `otherwise` and `scoped`/`pattern_or_missing`
  (`crates/crag-hir/src/lower.rs:748-764`), `BindElse` as the model for a
  lowering error (`lower.rs:130`, `messages.rs:139`, `:190`).
- The type checker needs no change: `Stmt::LetElse.rest` and
  `Stmt::Bind.otherwise.0` keep their shape
  (`crates/crag-types/src/infer/stmt.rs:226-291` for `dur`; the `let`
  path beside it), as does MIR (`crates/crag-mir/src/build/stmt.rs:57-78`).

## New public APIs

- `LowerError::ClosureElse { name: Option<String>, range }` and its
  diagnostic code `E0215` (`CLOSURE_ELSE`). Doc comment: a closure
  literal written as the `else` part of a binding; `name` is the
  closure's single plain-name parameter, for the fix `else name { … }`,
  and `None` for a parameterless closure (fix: `else { … }`) or any
  other parameter list. The `Option` keeps the existing test
  `the_closure_form_of_the_else_part_is_an_error`
  (`crates/crag-hir/tests/hir.rs:435`), which renders `None` as `_`,
  valid unchanged.

## Tests to add (test-author)

Rewrite the embedded Crag that uses the old form to the new one, so it
keeps testing what it tested: `crates/crag-driver/tests/expressions.rs:163-183`
(the §7.1.1 tests; `else { rest -> 5 }` becomes `else rest { 5 }`, still
the must-leave error), `crates/crag-fmt/tests/comments.rs:33`,
`crates/crag-syntax/tests/parser.rs:70`, `:481`,
`crates/crag-types/tests/infer.rs:1656`, `:1673`, `:1694-1695`, and
any `crates/crag-hir/tests/hir.rs` case that builds one.

New:

- Conformance `tests/spec/ch07/` (new project, `package
  conformance.ch07 0.1`), `let_else.crag`:
  - "7.1.1 else rest binds the unmatched value": `let u: User =
    lookup(1) else rest { return rest }` in a function returns the
    `NotFound` that `lookup` gave.
  - "7.1.1 rest is narrowed to the members the pattern did not match":
    inside `else rest { … }`, `case rest { NotFound -> 0; d: DbError ->
    d.code }` is exhaustive and selects by member.
  - "7.1.1 a return in it ends the enclosing return target … usually
    the function": a `return 7` in `else rest { … }` in a function body
    makes the function return 7. (Other return targets: only as §7.1
    defines them; test-author quotes §7.1 for any such case.)
  - "7.1.1 the else part is a block": `else { return 0 }` still works.
- Rust, `crates/crag-driver/tests/expressions.rs` or a new file:
  - `let … else { e -> return e }` → E0215, whose message contains
    `else e {`; the same on a `dur` binding.
  - `let … else { -> return 0 }` → E0215, whose fix shows `else {`
    (D.2: `"else" name? block`; a closure is its own return target,
    §7.1); the same on a `dur` binding.
  - `dur n: Int = s else e { return e }` checks clean (the §21.2 form;
    the existing E0807 tests move to it).
  - `var x = 1 else e { … }` is still E0806 (only the form changed).
  - `else 1 { … }`, `else e` without a block → syntax errors.
- `crates/crag-hir/tests/hir.rs`: beside
  `the_closure_form_of_the_else_part_is_an_error` (kept as is), a test
  that `let name: Str = parse("x") else { -> return 0 }` and `dur n:
  Int = parse("x") else { -> return 0 }` each give one error, `line 2:
  closure else _` (`name` is `None`).
- `crag-fmt`: `let x: Int = f() else   e   {return e}` formats to
  `let x: Int = f() else e { return e }` (exists:
  `the_name_of_an_else_part_stands_between_else_and_its_block`).
- `crag-fmt`, `crates/crag-fmt/tests/rules.rs`: **replace**
  `a_named_else_part_moves_to_its_own_line_when_the_whole_does_not_fit`
  with a test that, when the whole does not fit in 100 columns, `else e
  {` stays on the `let` line and the formatter breaks inside the block:
  `<head> else e {` / `    return e` / `  }` (§20.9: "`{` stays on the
  line that opens it"; "a construct is broken only when it does not
  fit"). The same for plain `else {`, which already formats so. The
  replaced test's comment cites the §21.2 example's layout; that example
  shows a source line, not formatter output, and is not the rule.
- `crates/crag-driver/tests/diagnostic_codes.rs` covers E0215's failing
  and fixed examples on its own.

## Out of scope

- `ext … else` itself, including `ext … else e { … }` (still E0806
  here; `resource-forms.md` lifts it).
- `break` and `continue`: Crag has none today; their spec proposal is
  separate.
- Automatic migration of old code (a fix-it or `crag fmt` rewrite);
  `std/` and `examples/` have none to migrate.
- The spec re-export (maintainer).
