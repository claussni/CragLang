# Status: the type system rework

State of 2027-01-02. Keep this file current: change it with every merged round
and every ruling.

## Resume here

When the maintainer says "resume" or "continue", go on from here:

1. Read `.claude/CLAUDE.md`, `docs/agents/README.md` and this file. Of the
   plans, read only the steps named under "Now".
2. Check out and pull `typesystem-rework`. If `git log` shows work newer than
   this file describes, trust the log. Set the maintainer as author in the
   clone, and enable the pre-commit hook.
3. Start items 1 to 3 of "Now" side by side: implementer and test-author, each
   in a worktree of its own, and architect-reviewer. The items are their briefs.
4. Merge each result, run the suites it touches and every program a review names
   yourself, then go on with item 4. After a rejecting review comes another
   round: tests first, then the fix, then a new review.
5. Push to `typesystem-rework` only, never to `main`; no pull request unless
   asked. The maintainer merges.

Decided by the maintainer already: finishing both fixes, then the move by its
plan, and the rulings in `decisions.md` up to 60. Ask only what the
specification leaves open, one question at a time, with a short example and the
recommended answer first. Report in plain words, without internal labels.

## Where things stand

Branch `typesystem-rework` (once `claude/hopeful-ptolemy-qfltdw`). Not
merged to `main`, no pull request; the maintainer merges.

| Work | Plan | State |
| --- | --- | --- |
| Names without a meaning in an `is` clause (ruling 59) | `plans/unknown-markers.md` | Done: approved by review and merged on 2027-01-01 |
| Parameter names of C signatures (ruling 60) | none, `decisions.md` | Done: approved by review and merged on 2027-01-02 |
| Fix A: signals, disposal, cancellation in tasks and transactions | `plans/resource-declaration.md`, step 1 | Round ten approved. Rulings 35 and 36 on the normal path are built on top and not reviewed. Rulings 56 to 58: two versions rejected by review, the second on branch `rulings-56-58` (`c86ec69`); not merged, third round under way |
| Fix B: the inferred `Resource` marker, checking of forms | same plan, steps 2 and 2a | Round ten (`4358a65`) merged, rejected by review with four faults; rounds eleven and twelve rejected too, the last on branch `marker-round-12` (`9198550`); not merged, round thirteen under way |
| The move to the new type declarations | `plans/declarations.md` | Approved (ruling 49: no fallbacks). Not started; begins when both fixes have passed review |
| Resource declarations, the rest | `plans/resource-declaration.md`, steps 3 to 10 | After the move |
| `std.store` | `plans/std-store.md` | After that |

Units of measure come from another chat; not part of this.

### Tests

`cargo xtask check --fast` passes. The full check is **red**: three tests
contradict the specification as it reads now, and are to be corrected by
test-author, not worked around (item 2 below):

- `crag-driver`, `concurrency.rs`:
  `a_consumer_reads_abandoned_when_the_producer_goes_without_closing`. **It
  waits forever**; skip it by name until corrected.
- `crag-mir`, `mir.rs`: `closures_capture_into_environments`.
- `crag-types`, `infer.rs`: `recursive_groups_are_reported_once`.

On `e2c516d` everything else passed in these suites: `forms`, `opaque`,
`resources`, `projects`, `diagnostic_codes`, `transactions`, `dispose_order`,
`concurrency` and `trap_fuzz` of `crag-driver`, and all of `crag-types`, `-mir`,
`-runtime`, `-backend` and `-abi`. The remaining suites were last run by the
implementers on their own branches, not on the merge. After ruling 58 some
cases of `dispose_order.rs` will be wrong too.

## Now, in this order

Progress of 2027-01-02. `rulings-56-58` and `marker-round-12` are on GitHub as
backups, not merged. Later rounds are local to the session until they are pushed.

- **Next: finish the next round of both** (tests first, fix, review, the review's
  programs in four modes), merge, then run the whole `cargo xtask check`.
- Items 1 and 2, `rulings-56-58`: the three wrong tests and four older ones are
  corrected there, and its implementer reports the full check green, without the
  marker branch. Still wrong, all reproduced: `v = v.update(...)` and
  `v = v.next()` with a function field drop the old value too early; the order of
  two parameters differs with `CRAG_OPT=1`; a signal handler hears a trap handler
  written before it when another follows; `emit t` passes on another trap that the
  handler took in between; a trap in an argument of a consume call leaves the
  resource unreleased (§23.6).
- Item 3, `marker-round-12`: the solver is new (`crag-types/src/solve.rs`). Still
  wrong, all reproduced: false errors beside a mistake inside a list, map or record
  literal, in the expected type, or in a generic record; valid programs with 15 and
  32 nested error types refused (E0471); a named argument changes which overload a
  valid call means, and refuses another. Asked of the maintainer: a fixed limit of
  100 levels for inferred error types (recommended).
- The wrong order that seed 25 of `gen_dispose_order.py` once gave was a fault of
  the generator, now fixed.
- An accumulator in a tail recursion was about 5 times slower at 1.2 million
  elements with the first version, still linear. Letting the last call hand its
  value to the update needs a ruling: §13.4 allows that only for `v = f(v, …)`.

Items 1 to 3 can run side by side.

### 1. Implementer: rulings 56 to 58

Texts: `decisions.md` (2026-12-28), §5.6.3 rule 1, §8.3.1, §13.1. Code:
`crag-mir/src/build/scope.rs`, `liveness.rs`, `Statement::End`; the entry in
`decisions.md` on rulings 35 and 36 on the normal path describes it.

- **56:** the old value of a reassigned `var` goes at the assignment.
- **57:** a trap handler that takes a trap of its own block: the block's other
  values go first, then the handler runs, then the values it uses.
- **58:** a call in tail position ends the scope before it starts, in reverse
  order. What is passed goes along. What the call names but only reads stays
  until it returns (an ordinary call). In a tail recursion, where a function
  calls itself directly, the frame is reused: such a value goes once the
  arguments are computed. Functions that call each other in a circle are not
  meant: there such a call is an ordinary one. This replaces point 3 of that entry, where an unrelated held value
  made the call an ordinary one.

| Program (`Tells` has a dispose handler that prints) | Output |
| --- | --- |
| `let v = Tells("v")`, then `printLine("working")` last | `v disposed`, `working` |
| the same, last `printLine("had {v.name}")` | `had v`, `v disposed` |
| `let v = Tells("v{n}")`, last `step(n - 1)`, from 2 | `v2`, `v1`, `v0`, constant stack |

- A call with a signal or trap handler of the function still active, or inside
  `atomic`, an update closure or an `ext` access, is not in tail position.
- The run-time question `ENV_DISPOSES` may no longer be needed for tail calls.
- Measure 10,000 appends of a disposing element to a list, with a `var` and
  with an accumulator in a tail recursion, against `cbf615f`: the held old list
  may now be copied each time. If it is quadratic, report and propose.

### 2. Test-author

- Failing tests for rulings 56 to 58, including deep tail recursion with a held
  value that is unused, passed, and only read. Extend
  `crag-driver/tests/dispose_order.rs`.
- In `dispose_order.rs`, correct the cases that end in a last call and expect
  the old reading (for example `tail`). Where the last call was an accident,
  put a statement after it.
- The stream test: `main` binds the sink outside the group, so by §13.1 it
  lives until `main` ends, and §10.5.2 gives `Abandoned` when an end is
  disposed of. Make the stream inside the group's body; checked, the source
  then reads `Abandoned`.
- `mir.rs`: decide by §13.1 what a test may demand of `f = adder(k)`, whose type
  does not say whether it captures something that disposes.
- `infer.rs`: `size(1)` cannot mean `size(x: Str)`, so it makes nothing
  recursive (§5.6, §3.13.1; the newer test
  `an_overload_that_cannot_take_the_argument_makes_no_function_recursive`).

### 3. Architect-reviewer: round ten of the marker

Diff `4358a65`, tests `7ba403e`. The programs of the four reviews before behave
as ruled. Ask above all: can a user's program still reach a Salsa cycle, a
stage assertion or E0901, also through the REPL and the language server; do
growing groups end, and give the same result in every order and after an edit;
is E0472 still certain when an argument's type is unknown while solving; is
every circle of values that really runs reported (E0473)?

### 4. Then

1. Review of ruling 35 on the normal path together with 56 to 58 (`0ce89e4`,
   `8935cdf` and what follows them).
2. The whole `cargo xtask check`, on a quiet machine.
3. Ruling 51 with the unbounded calls of §4.2, tests first (see the gaps).
4. Step 1 of `plans/declarations.md`: open records and anonymous parents go.
   Needs no answer.
5. Before commit E of step 2: ask the maintainer Q12, Q11, Q15; before step 3:
   Q16, Q10, Q9, Q8. The plan has examples and recommendations.
6. At the start of step 2, give the maintainer the lines for `xtask` and the
   hook ("The maintainer's part" in that plan).

## New in the specification, not planned

The live specification has gained rules that no plan covers (found at revision
1246):

- §9.4.1: conflicts are tracked by field and map entry; a change to a part the
  closure did not read does not make it rerun. A block that keeps losing always
  finishes in the end (today reruns are unbounded).
- §9.5, §9.6, §21: an update closure may not name a ref, dur or resource from
  outside it, an `ext` closure no other `ext`.
- §23.5.3: no nested borrow from one pool or registry; trap `NestedBorrow`.
- §23.5.4: `Ref` and `Dur` as fields of resource types.

The bundled `spec.md` stays on the older declaration syntax, with the rulings
added, until the move (`decisions.md`, 2026-12-26).

## Questions for the maintainer

Ask one at a time, with a short example and the recommended answer first.
Today's behaviour stays until answered.

*C imports*

- May a `COut` parameter be called `result`, or `errno` with `is Errno` (§16.3)?

*Transactions and signals*

- `emit fail` of an inner block that commits while the outer one aborts:
  delivered today; §11.2 suggests not. The same for an inner block that failed
  in a discarded attempt.
- After one signal's handler has trapped: are the block's later signals still
  delivered? (Today yes.)
- A cancelled task whose signal handler traps: does its trap handler run?
  (Today no.)
- A cancellation that waits at a discarded attempt: rerun first, or stop?
  (Today: stop.)
- A value written to an outer ref in `atomic` and undone by the abort: which
  signal handler hears its disposal, the inner or the outer?
- A trapped task cancelled while the handler of an `emit fail` runs: the
  cancellation replaces the trap today.
- A lazy value computed in a discarded attempt keeps its result (§6.10).
- A trap in the signal handler that hears a `TrapSignal`.
- Unheard signals show opaque contents on stderr (§11.3, §3.9).

- Which signal handler hears the old value of a variable declared before the
  `on` and assigned after it, and an older value that goes after a trap while
  the trap handler still uses one made under the handler?

*Disposal*

- A last call that is no recursion only reads one held value: do the other,
  unused ones go before it or stay until it returns (§5.6.3 rule 1)? They stay
  today.
- Are `x?.f()`, a consume call with further arguments, a last `l.value` of a
  lazy value, and a last call inside an update closure or `ext` access in tail
  position? A closure passed by name and the same one written in place differ
  today.
- `v = f(v, …)` lets go of `v` before the call (§13.4), but not if a closure has
  captured `v`. Right?
- Does a function that calls itself from the closure of `r.use { … }` keep the stack
  constant (§5.6.3)? It grows today.
- In which order do the parameters of a function go?
- In `finish(xs.append(v))`, is `v` passed to `finish` or only read (§5.6.3
  rule 1)? Only read today.

- When do values go that no binding holds, and what `_` ignores; the order among
  parameters.

*Types and forms*

- Does a parameter's default count as a use when every call gives the argument
  (E0473 today)?
- `Mark.take()` without parentheses (E0303 today).

- May an `is Pure` function build a type whose condition does I/O? The same for
  releasing a value whose handler has effects.
- `P(n: 4)` with a condition function that is false for 4: a compile error by
  §3.10.1? Today it traps at run time.
- A type's condition that chooses between `T is Solid` and `T is not Solid` of
  its own type.
- Which `show` applies when a value fits two type parameters filled with
  overlapping unions.
- Does an opaque type with only its own `compare` fit `Ordered`?
- `on Dispose end` with a concrete and a generic overload (E0305 today; §5.6.1
  suggests it is correct).
- A closure as handler with an unstated error: E0656 or E0301?
- May an `is Never` function fill a slot that has a result? May a form's
  function take the resource in a later position, or as `Two | Int`?
- What a value prints that is returned as its parent type.
- Which reads of a circular module value are errors besides the one in the
  circle.
- A circle that only a marker, an effect or a default needs is accepted without
  written results (§3.13.1). Right?

## Known gaps, each a task of its own

- The language server shows each E0110 twice when a file has two or more:
  `module_diagnostics` reports them by `check_shadowing` and again with the lowering
  errors, and the server drops only neighbouring duplicates.
- `lift(u)` with a union argument is lifted (§4.6.1), `lift(x: u)` is refused.
- Plain `CPtr` (`void*`, §16.2): an import with it is accepted, but a call traps
  with "reached code the compiler does not support yet". So type errors in C
  signatures are not reported (`module_type_errors`); that exception goes with
  this gap.
- `CPtr[T].null` (§16.1) is refused (E0314).
- A condition on a type declared without parentheses (`type Mark where 1 > 2`)
  is ignored without a word. Belongs to the revision of `declarations.md`.
- The `close` that §23.5.4 derives for a `Closable` type that holds a resource
  is missing (E0668).
- Seed 337 of `gen_shapes.py` traps with "reached code the compiler does not
  support yet".
- Ruling 51 (generic code never sees the fields of an `opaque` type), with the
  unbounded calls of §4.2 (`==`, `<`, `.hash()`, `.sort()`, `x.show()`).
- A type's own bound in its `Dispose` handler or condition
  (`opaque type Box[T: Show] … on Dispose drop`): after the move, by the
  maintainer's decision.
- `break` and `continue` (§7) are unknown to the compiler (E0201).
- A function that starts tasks, called from `atomic`, is accepted (§9.5).
- `emit` of a union-typed value is not supported.
- Types and form aliases that grow without end, and polymorphic recursion,
  overflow the compiler's stack. `fn f[T: U, U: T]` is accepted.
- Records as map keys trap; `Set` literals; nested `ext` access through a slot;
  ranges of own discrete types as `(a..b).toList()`.
- A signal handler is lost for `Keep[Res]`; Chapter 23's walk may not visit
  closures as `on` handlers.
- Inside `atomic`, containers of function values wait for the block's end after
  a signal even if nothing in them disposes (memory).
- `IoError` and `UnknownHost` in `std` differ from §15.7.
- Proposed gate: MIR never opens a foreign opaque type.
- Offered, unanswered: `opt-level = 1` for the dev profile.

## Practical

- The pre-commit hook has to be enabled in each new clone; `README.md` in this
  folder says how. It was not enabled in the clone this was written in, so
  commits there were not checked automatically.
- Commits carry the maintainer as author and committer, and no attribution
  lines. Set name and address in the clone.
- Implementers and test-authors each work in their own worktree. Merges mostly
  conflict only in `decisions.md`, where both sides are kept.
- The link and build tests need `musl-gcc` (`apt-get install musl-tools`) and the
  target `x86_64-unknown-linux-musl`.
- Build with `CARGO_INCREMENTAL=0`: several worktrees fill the disk.
- Reviewers may not run programs. They put complete programs in their report,
  and the session runs each in four modes: with and without `CRAG_OPT=1` and
  `CRAG_TORTURE=1`.
- `forms`, `transactions`, `dispose_order` and `concurrency` take 2 to 8 minutes
  each. Build once with `--no-run` and start the binaries side by side, two at a
  time on 4 cores.
- `docs/agents/generators/` holds random program generators with a reference model.
  Copy them out of the repository before running, for they write beside
  themselves, and run one at a time:
  - `gen_dispose_order.py SEED DIR BINARY`: signals, disposal and cancellation,
    exact order in four modes. Its model does not know rulings 56 to 58 yet.
  - `gen_shapes.py` and `gen_circles.py BINARY FIRST COUNT`: circles through
    forms, conditions, defaults and conversions, in several orders each.
