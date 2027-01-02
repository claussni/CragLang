# Decisions

Append-only. Add an entry for any structural choice the specification
and the architecture tab don't settle: a new module boundary, a data
representation, an API shape, a test convention. Never edit or remove an
earlier entry. Correct one with a new entry that names it.

Format:

    ## YYYY-MM-DD: <choice, in a few words>
    - Context: <task or plan, spec refs>
    - Decision: <what was chosen>
    - Alternatives: <what was not, and why>
    - By: <agent or maintainer>

## 2026-11-18: Conformance programs are per-chapter Crag projects
- Context: agent workflow setup; the spec has no test layout.
- Decision: `tests/spec/<chNN>/` holds one Crag project per chapter,
  with `test` blocks labelled by section, run by the `crag-conformance`
  crate through `crag test`.
- Alternatives: one project for every chapter (one compile error would
  hide every chapter's results); `.crag` files with expected-output
  files (`std.test` assertions already state the expected value).
- By: maintainer (approved in setup review)

## 2026-11-18: `AsId` is part of the Salsa facade
- Context: layers gate, A2 (Salsa behind a facade).
- Decision: `crag-db` re-exports `AsId` at its root. `crag_db::plumbing`
  is for macro expansions only, and the layers gate refuses it elsewhere.
- Alternatives: our own id accessor in `crag-db`. That is more code for
  the same coupling, since the ids are Salsa's either way.
- By: setup

## 2026-11-18: The stored type descriptor is `crag_abi::schema::SlotSchema`
- Context: plan `slot-table` (Plan §11.11.7 "TypeDescriptor { ty:
  CanonicalType, conditions: [u8; 32] }", Spec §21.2 "it is the schema
  of the slot", §21.8). `crag_abi::TypeDescriptor` (a box's layout for
  the runtime) and `crag_backend::layout::type_descriptor` already use
  the name.
- Decision: the descriptor a store records per slot value type is
  `SlotSchema { ty: [u8; 16], conditions: [u8; 32], name: String }` in
  a new module `crates/crag-abi/src/schema.rs`, with its byte format
  (`encode`/`decode`). `ty` is `crag_types::type_hash` of the declared
  type, `conditions` the condition fingerprint, `name` the type as the
  REPL shows it (for errors and `slots`). Its stored id stays
  `crag_dur::DescriptorId`. It lives in `crag-abi` because the backend
  writes the bytes and the runtime reads them, and `crag-abi` is the one
  crate both may depend on (`xtask/layers.toml`: the backend may not
  depend on `crag-dur`, the runtime may not reach `crag-types`).
- Alternatives: `StoredType` (says less than the spec's own word,
  schema); `TypeDescriptor` in `crag-dur` (a second `TypeDescriptor` in
  the runtime's dependency graph, and the backend could not build it);
  a Rust type in `crag-runtime` (the backend could not build it).
- By: planner (proposed in `docs/agents/plans/slot-table.md`; pending
  maintainer approval)

## 2026-11-18: Slots and the Store resource: maintainer answers for Plan §11.11.7
- Context: plans `slot-table`, `resource-forms`, `std-store`,
  `dur-access` (Plan §11.11.7; Spec §21.1–§21.8, Chapter 23). Answers
  the open questions of those plans' first drafts.
- Decision:
  - The entry above (`crag_abi::schema::SlotSchema`, id
    `crag_dur::DescriptorId`) is approved.
  - Opening a slot whose key holds nothing writes nothing; the default
    and the descriptor reach the store with the first commit (§21.4
    leaves it open).
  - `KeyTypeClash` holds only while a binding of the first value type
    is alive in the process (the Plan's `Weak<DurCell>` entry).
  - One slot table per `DurStore` (keys are per store), standing for the
    Plan's per-process table.
  - A runtime one-store violation is recorded at the access and returned
    by the commit as `MixedStores` (§21.6), not at the access as the
    Plan words it.
  - A durable cell is told from a ref cell by a reserved type index,
    `crag_abi::DUR_CELL_INDEX`, in the header-shaped word before its
    cell, so the ref entry points keep their signatures.
  - Slot value types are, for now, those `ref_storage` holds without
    references; any other is E0901 at compile time.
  - The commit's wait for the store's writer may block the worker
    thread for now; suspending the fiber is a follow-up.
  - The condition fingerprint covers the names and normalized texts of
    the conditions of every declared type reachable from the value
    type, not the bodies of functions they call.
  - `SchemaMismatch.stored`/`declared` and `NoMigration.stored` hold
    type names as the REPL shows them.
  - `memory()` is not `io` (§21.3 declares `fn memory() -> Store`);
    `open`, `slot` and `close` are.
  - `StoreError` and its members stay in the prelude
    (`std/core.crag`).
  - `Store` is a real resource type (Chapter 23); a forgotten `close`
    is a compile error. The Chapter 23 parts it needs are built first,
    in plan `resource-forms`. Shipping `Store` as a plain handle was
    rejected.
  - `close(s: Store) -> () | CloseError`, the `Closable` form's consume
    function (§23.2); a failed final sync is a `CloseError`.
  - The `Dispose` backstop `abandonStore` runs only on a trap or
    cancellation (§23.6): a best-effort final sync, then release; a
    failed sync emits a signal (§13.3).
  - §21.1's `close(s) -> () | StoreError` and §21.3's "the store closes
    in its `Immediate` `Dispose` handler" go to the maintainer as a spec
    proposal; the plans follow the answers above.
- Alternatives: as listed in the plans' first drafts (writing the
  default at once; `KeyTypeClash` for the life of the process; failing
  the access on a second store; separate `rt_dur_*` entry points;
  `Store` as a plain handle until Chapter 23).
- By: maintainer, 2026-11-18 (recorded by planner)

## 2026-11-18: `CloseError`, `abandonStore`'s signal, and one `else` form
- Context: plans `resource-forms`, `std-store`, `else-binding`
  (Spec §7.1.1, §19 table, §23.2, §23.8 item 6). Answers the second
  round of open questions.
- Decision:
  - `pub type CloseError(..Error, message: Str)` in `std.resource` (the
    spec lists the type there without fields).
  - When `abandonStore`'s best-effort final sync fails it emits
    `ReleaseFailed(resource: "Store", error: <the CloseError>)`.
  - The `else` part of a binding has one form, the spec's `else name {
    … }` (§7.1.1, doc revs 863–873), besides plain `else { … }`. The
    closure form `else { rest -> … }` (compiler since commit 769d7f0,
    2026-10-28) becomes a lowering error, E0215, whose message shows the
    new form. Built by plan `else-binding`, ordered before
    `resource-forms`; `let`, `var`, `ref`, `ext` and `dur` share one
    parse and lowering path.
- Alternatives: keeping both `else` forms (rejected: the spec has one,
  and says why: the `else` part is not a closure); `CloseError` as a
  distinct parent with members (no member is needed yet);
  `StoreSyncFailed` for the backstop's failure (that signal is for a
  `Buffered` sync failing after a commit returned, §21.7).
- By: maintainer, 2026-11-18 (recorded by planner)

## 2026-11-19: Stores written before the slot table do not open
- Context: plan `slot-table` (Plan §11.11.7; `open_slot` step 3:
  "`DescriptorId(0)` or an unknown id → `StoreFault`"). Until this plan
  `DurStore::slot_words` committed heads with `DescriptorId(0)`
  (`crates/crag-runtime/src/dur.rs`), so a store file written by that
  code has no stored descriptor for its slots.
- Decision: opening a slot whose head names `DescriptorId(0)` or an id
  with no stored descriptor returns `StoreFault`. No compatibility code
  reads such stores: M8 is unreleased, so none exist outside tests.
  Tested by `a_head_without_a_stored_descriptor_is_a_store_fault`
  (`crates/crag-runtime/tests/slots.rs`).
- Alternatives: treating `DescriptorId(0)` as the raw-words schema of
  the old `slot_words` (compatibility code for files nobody has).
- By: maintainer, 2026-11-19 (recorded by test-author)

## 2026-11-19: Slot table, structural choices of the implementation
- Context: plan `slot-table` (Plan §11.11.7; Spec §21.4, §21.6, §21.8),
  where the plan leaves the structure open.
- Decision:
  - `SlotSchema::decode` reports an unknown format byte, and bytes
    behind the name, as a new `crag_abi::wire::Malformed::Format`
    (`Short` and `NotUtf8` say something else). A stored descriptor is
    exactly what `encode` wrote.
  - The slot table prunes dead `Weak`s on lookup and sweeps them when
    the table doubled; `DurCell` has no `Drop` (the plan allows either;
    a `Drop` that locks the table could run under the table's lock).
  - The descriptor table of a `DurStore` is read from the backend at the
    first open of a slot, not in `DurStore::new`, which returns no
    error. It keys a schema's id by the exact stored bytes; `open_slot`
    compares type hash and fingerprint only. A stored descriptor that
    does not decode fails the slots whose heads name it (`StoreFault`),
    not the store. An id the table does not hold is looked up in the
    backend before it is a `StoreFault`.
  - `revalidate` starts over as a probe: when the head is gone or moved
    it answers `Empty` or `Check` like `open_slot` with
    `SlotDefault::Probe`.
  - `DurStore::slot_words` opens with the fixed schema of type hash
    zero, fingerprint zero and name "two raw words"; its key is the
    stored key as given.
  - `FaultStore` gets `Fault::Descriptors` (the plan's "injectable").
  - `TxLog::write_dur` returns nothing: the one-store violation is
    recorded (`mixed`) and `TxLog::store_durable` returns `MixedStores`,
    also for a block that only read. The fibers' `commit`
    (`stm.rs`, status `TX_OK`/`TX_CONFLICT`) is unchanged: no durable
    access reaches it before plan `dur-access`, which gives the entry
    points their `StoreError` results.
- Alternatives: a `Drop` on `DurCell`; loading descriptors in
  `DurStore::new` with a `Result`; a status code for `MixedStores` in
  the fibers' commit now (an ABI change outside this plan).
- By: implementer, 2026-11-19

## 2026-11-20: A long `else` part breaks inside its block
- Context: plan `else-binding` (Spec §7.1.1, §20.9). The plan claimed
  the formatter "still moves" a long `else` part to its own line; it
  does not, and §20.9 says "`{` stays on the line that opens it".
- Decision: `else name {` and plain `else {` stay on the line of the
  binding they belong to. When the whole does not fit in 100 columns,
  the formatter breaks inside the block, as it already does for the
  plain form. The test
  `a_named_else_part_moves_to_its_own_line_when_the_whole_does_not_fit`
  (`crates/crag-fmt/tests/rules.rs`) is replaced by one that expects
  the break inside the block.
- Alternatives: moving the `else` part to a continuation line, as the
  §21.2 example's source is laid out (rejected: that example is source,
  not the formatter's rule, and it would put the line break before
  `else` rather than inside the block `{` opens).
- By: maintainer, 2026-11-20 (recorded by planner)

## 2026-11-20: Any closure after `else` is E0215
- Context: plan `else-binding` (Spec §7.1, §7.1.1, Appendix D.2). The
  plan refused only a closure with parameters (`else { rest -> … }`).
- Decision: any closure literal written as the `else` part of a
  binding, including the parameterless `else { -> … }`, is E0215.
  Appendix D.2 allows only `"else" name? block`, and a closure is a
  value and its own return target (§7.1), so it would never run as the
  else part. The fix drops the arrow: `else { … }`, or `else name { … }`
  when the closure had a parameter. `LowerError::ClosureElse.name` stays
  `Option<String>`: `Some` for a single plain-name parameter, `None`
  otherwise, including no parameter.
- Alternatives: accepting `else { -> … }` as a block whose value is a
  closure (it type-checks only by accident and never runs); refusing
  only closures with parameters (the plan's first version).
- By: maintainer, 2026-11-20 (recorded by planner)

## 2026-11-20: A received tree's `else` remainder must be a name
- Context: plan `else-binding` (Spec §7.1.1, Appendix D.2). The plan's
  file list does not name `crates/crag-receive/src/check.rs`, which
  prints a received tree's `LetElse` back as source and wrote the
  closure form `else { pat ->`, now E0215.
- Decision: the receiver prints `else lN {` when the tree's `rest` is a
  `Bind` without a sub-pattern, and refuses the tree ("an `else` part
  whose remainder is not a name") for any other pattern there: such a
  tree has no source form under `"else" name? block`. The wire shape
  (`rest` as an optional pattern) is unchanged; lowering now only
  produces a plain binding for it.
  Also: the parser reports "expected a block" when a name follows
  `else` and no `{` does, and "expected a name or a block" otherwise;
  a closure parameter with a type annotation (`else { e: T -> … }`)
  still counts as a plain name for the fix shown by E0215; the refused
  closure lowers to a missing expression, so no "must leave" error
  follows E0215.
- Alternatives: narrowing the wire field to a local index (a wire
  format change outside this plan); printing any pattern after `else`
  and letting the re-check fail with a syntax error.
- By: implementer, 2026-11-20

## 2026-12-23: Diagnostic codes of Chapter 23
- Context: plan `resource-forms` (Spec §23.7). The plan says "E06NN, a
  free run after E0659" and leaves the numbers open; the tests in
  `crates/crag-driver/tests/resources.rs` assert codes, so the numbers
  are fixed here, one per error kind, following the bullets of §23.7.
- Decision:

  | Code | Name | Rule | Section |
  | --- | --- | --- | --- |
  | E0660 | ResourceBinding | A `let`, `var` or `ref` binding of a resource type. The message suggests `ext`. | §23.1 item 1, §23.7 bullet 1 |
  | E0661 | ResourceEscape | A borrowed resource stored in a data structure or a ref, returned (also by an acquirer: "an acquirer that returns a borrow"), or captured by a closure that escapes. | §23.3.3 rules 1 and 3, §23.7 bullets 2 and 10 |
  | E0662 | AcquirerPosition | An acquirer call or the constructor of a resource type that is neither the initializer of an `ext` binding nor the result expression of an acquirer. | §23.3.1, §23.7 bullet 3 |
  | E0663 | ResourceNotReleased | A resource not released on some path out of its owner's scope. The message names the exit (a `return` or the end of the scope) and lists the consume functions. | §23.3.4 rule 1, §23.7 bullet 4 |
  | E0664 | ResourceUsedAfterRelease | A resource used after its release, or released twice. The message names the earlier consume call. | §23.3.4 rule 2, §23.7 bullet 5 |
  | E0665 | ReleaseOutsideOwner | A consume call inside a closure, a combinator branch, a group task, an `atomic` block or an update closure. | §23.3.4 rule 4, §23.7 bullet 6 |
  | E0666 | ReleaseOfBorrow | A consume call on a borrow: a parameter of the resource type or of `Ext[T]`. | §23.3.3 rules 2 and 4, §23.7 bullet 7 |
  | E0667 | ResourceStatesDiffer | Paths that join with the binding in different states. The message names the arms: the one that releases (§23.7) and the other (§23.3.4 rule 3). | §23.3.4 rule 3, §23.7 bullet 8 |
  | E0668 | ResourceFormFunctions | A type that declares a resource form without defining every function of the form in its own module. | §23.2 rule 3, §23.7 bullet 9 |
  | E0669 | ResourceTypeNotNominal | A type that declares a resource form and is neither `opaque` nor `distinct`. | §23.2 rule 3, §23.7 bullet 9 |
  | E0670 | ReleaseInLoop | A consume call inside a loop, on a binding declared outside it. | §23.3.4 rule 2, §23.7 bullet 10 |
  | E0671 | ResourceFormParameters | A resource form without exactly one type parameter. | §23.2 rule 4, §23.7 bullet 10 |
  | E0672 | ConsumeResult | A consume function whose result contains a resource type (the form's type parameter included). | §23.2 rule 6, §23.7 bullet 10 |
  | E0673 | ExtInitializerElse | An `ext` initializer whose type has other members than the resource, without an `else` part. | §23.3.1, §23.7 bullet 10 |
  | E0674 | DisposeHandlerCall | A direct call of the function a resource type names in `on Dispose`. | §23.2 rule 3, §23.7 bullet 10 |
  | E0675 | ResourceBindingCall | A call on a resource binding that is neither `use` with a closure nor a consume call: a borrowing call (`f.read(16)`), the closure-less `use()`, `update`, `swap`, `empty`. | §23.3.2, §23.8 item 1 (no bullet in §23.7) |

  Existing codes keep their rules for resources: E0601 for a resource
  used in an `is Pure` function, an `atomic` block or an update closure
  (§23.6, §23.3.2); E0607 for a resource type asserted `is Solid` (§23.2
  rule 8); E0806 for an `else` part on `var` and `ref`, no longer on
  `ext`. Where a program breaks two rules (`let r = make(1)` is both a
  `let` of a resource type and an acquirer call outside an `ext`
  initializer; a consume call in an `atomic` block is both E0665 and
  E0601), the tests ask only for the code of the rule they state.
  No code is assigned yet to the parts of §23.7 outside the plan: a type
  with a resource field that declares no resource form (§23.5.4), the
  `using` errors (§23.4) and moves.
- Alternatives: one code for bullets 6 and the loop of bullet 10
  (rejected: §23.3.4 gives them different rules, 4 and 2, with different
  fixes); separate codes for a stored, a returned and a captured borrow
  (rejected: one rule, §23.3.3 rule 1); separate codes for the borrowing
  call on the binding and the missing access functions (rejected: both
  say what a resource binding offers, §23.3.2); reusing E0603
  (bindings-only escape) for E0661 (rejected: a borrowed value is not a
  binding, and §23.7 asks that the message name the resource).
- By: test-author, 2026-12-23

## 2026-12-23: How resource forms are built (structure)
- Context: plan `resource-forms` (Spec §23.1–§23.3, §23.6, §23.8). The
  plan names the pieces and leaves their shape open.
- Decision:
  1. `consume` adds no token and no syntax kind: before the name of a
     form's function it stays an identifier token, so a `FormFn` node
     has two identifiers and the name is the last one (§23.2 rule 1,
     §2.5). HIR carries it as `SlotDecl::consume`.
  2. `crag_types::resource` holds the queries (`resource_form`,
     `resource_forms`, `resource_type`, `resource_members`,
     `contains_resource`, `consume_functions`, `consumed_by`), the
     declaration rules (`resource_errors`, per module, beside
     `marker_errors`) and the body checker (`resource::Checker`), which
     runs after the escape walk because §23.3.3 rule 1 needs the
     closures that escape. A type is a resource type only by its own
     `is` clause: a parent's resource form is not inherited (no spec
     sentence says it is; a subtype of a resource type is not treated
     as a resource).
  3. One walk over the HIR checks positions (§23.3.1), borrows
     (§23.3.3) and release (§23.3.4). A binding is Live, Released or,
     after a reported join, Unknown, which silences further errors on
     it. Closures, `lazy` bodies, local functions and trap handlers are
     walked where they are written, one frame deeper: a use after the
     release inside them is E0664, a consume call inside them E0665.
     E0667 names the paths as "the `if` arm", "the `else` arm", "the
     `else` arm, which is not written", "arm N of the `case`", "the
     right operand" of `and`/`or` and "the path that skips it".
  4. A consume call is recognised on the binding in method form,
     `r.close()` or `r.close`, in inference: the receiver has type
     `Ext[T]`, the call is resolved with `T` as the receiver's type and
     recorded in `InferenceResult::consumes`. The plain-call form
     `close(r)` is not recognised and stays a type error (E0303);
     §23.3.4 writes only the method form.
  5. Where one statement breaks two rules, one error: a `let`, `var`
     or `ref` of a resource type reports E0660 and no E0662 for its
     value. E0674 is reported only for the `on Dispose` handler of a
     resource type (§23.1 item 4). E0666 is not reported inside a
     consume function of the same type, which owns its parameter
     (§23.5.4).
  6. `ext x = v else e { … }` on an initializer without a resource
     member follows `let x = v else e { … }` with the plain name as
     its pattern: everything matches and `e` has type Never. With an
     annotation, the annotation is the type test, as in `let … else`.
     An initializer with several resource members binds their union.
  7. Runtime (§23.2 rule 5): the MIR intrinsic `ExtReleased` clears the
     word of the dispose code in the resource's box before the consume
     function is called, inside the binding's lock, so a trap in the
     function leaves nothing for `Dispose`. The cell itself is freed by
     reference counting when the binding dies, not by the call.
  8. Automatic forms (§23.2 rule 8, "that compare or copy values, such
     as Eq"): `Eq` and `Ordered` are switched off for a resource type;
     `Hash` and `Show` are left, since they neither compare nor copy.
     The maintainer may want this confirmed.
  9. `LowerError::BindElse` keeps its field `ext`, now always false:
     `crates/crag-hir/tests/hir.rs` matches on it and tests are not the
     implementer's to edit.
  10. The effect walk now also walks the `else` part of a `dur` or
      `ext` binding (it walked only the initializer).
- Alternatives: a `Consume` syntax kind or token (rejected: nothing but
  lowering reads it, and the formatter prints the two identifiers as
  they are); a release check on MIR (rejected: the messages need the
  arms and exits of the source); freeing the cell in the consume call
  (rejected: `Ext[T]` parameters and captures still hold counted
  references to it until the scope ends, §10.1).
- By: implementer, 2026-12-23

## 2026-12-23: Open: a resource binding at the REPL prompt is not a session binding yet
- Context: plan `resource-forms`, task 10 and its `repl.rs` row (Spec
  §23.8 item 7, §5.5 "Bindings entered at the REPL prompt are session
  bindings"). The plan asks only that top-level input be exempt from
  the release check. That is built: `ext r = fresh()` at the prompt is
  accepted without a release. The test
  `a_resource_binding_at_the_prompt_has_the_session_as_its_scope` also
  uses `r` in the next input, and fails there with E0201.
- Finding: the REPL wraps every input that is not a definition in a
  function of its own (`SessionModule::layout`), so no `var`, `ref` or
  `ext` entered at the prompt outlives its input today; only `let`
  does, as a module-level value of the session module. A session
  `ext` needs a mechanism the plan does not have, and the spec leaves
  its behaviour open: when the initializer runs (at the input, or on
  first use as a module-level `let` does), and what an `else` part may
  do at the prompt, where `return` has no function to leave.
- Decision: none taken; stopped and reported to the maintainer.
- Alternatives seen: module-level `ext` declarations accepted only in
  the session module (a new item kind through hir, types, mir and the
  REPL); rewriting the input into a session `let` that holds the cell,
  which needs E0603 lifted for session values and evaluates lazily.
- By: implementer, 2026-12-23

## 2026-12-23: Resource forms after the review (structure)
- Context: plan `resource-forms`, the architect-reviewer's findings on
  `0361ab5` (Spec §23.3.2, §23.3.4 rule 1, §23.8 item 7). It changes
  items 2 and 4 of "How resource forms are built (structure)" where
  said; the rest of that entry stands.
- Decision:
  1. A `pass` arm is an exit of its own, `Exit::Pass`, beside
     `Exit::Return` and `Exit::End`, checked as a `return` is: every
     binding of the function or closure it is written in must be
     released (§23.3.4 rule 1, "an error value leaving the block";
     §8.2). E0663 keeps its code; its message says "is not released
     where this `pass` hands a value on" and points at the `pass`.
     §23.7 gives no wording for this exit.
  2. E0675 for the access functions is decided where a call is
     resolved (`Infer::access_refused`, called from `resolve`), so the
     plain form `use(r)` and the method form `r.use()` take one path.
     A call is refused when its first argument has type `Ext[T]` with
     a resource `T`, a binding or a parameter alike, and the function
     it resolves to is the prelude's `use`, `update`, `swap` or `empty`
     on `Ext` (`effect::ext_access`), unless it is `use` with one more
     positional argument, the closure. When no candidate fits
     (`empty(r)` on an `Ext[Res]`, which is no `Ext[Option[T]]`), the
     call is refused if any candidate is such an access function, so
     the error is E0675 and not E0303. A function of the program that
     takes `Ext[T]` and happens to be named `update` is still called
     with the binding (§23.3.3 rule 4). `binding_call` keeps only what
     resolution cannot see: the consume call, resolved on the resource,
     and the borrowing call `r.read()`, which is E0675 there. The
     plain-call form of a consume call, `close(r)`, stays E0303 (item 4
     of the earlier entry).
  3. The REPL exemption is a flag the driver passes: the input
     `Program::prompt`, the module and name of the function the REPL
     wraps an input in, set once in `Repl::new`
     (`crates/crag-driver/src/repl.rs`). The release check passes over
     the end of the root block of that function only; every other body
     of the session module is checked as any (§23.8 item 7). The driver
     cannot filter the error out instead: `crag_mir` builds no MIR for
     a body with type errors (`crates/crag-mir/src/build.rs`), so the
     input would be refused all the same.
  4. `crag_types` exports `resource_form` and `resource_type` only, as
     the plan lists; `resource_type` is a tracked query. The other
     queries of `crag_types::resource` are `pub(crate)`, and
     `resource_cell` there is the one function that says which resource
     an `Ext[T]` holds.
  5. `effect::Walker::new` takes what inference found as one value,
     `effect::Inferred` (types of expressions and bindings, callees,
     consume calls), in place of a `consumes` field set after it: an
     eighth argument would need a lint exemption.
- Alternatives: a constant for the input function's name in `crag-hir`
  beside `SESSION` (rejected: the type checker would know the REPL's
  naming, and the plan puts the exemption in `repl.rs`); checking the
  access functions in the release walk, after inference (rejected:
  `empty(r)` does not resolve, so there is no callee to look at, and
  the call would keep a resource type that later checks report again).
- By: implementer, 2026-12-23

## 2026-12-23: Chapter 23 rulings after the two reviews
- Context: plan `resource-forms`. Two architect reviews (of `0361ab5`
  and `5d7a306`) found behaviour the spec does not settle. The
  maintainer accepted the session's recommendation on each point on
  2026-12-23; rulings 6 to 9 had no recommendation on the table when
  the maintainer answered and are the session's choice under that
  answer, so they are the first to revisit. The spec text is to be
  brought in line by the maintainer.
- Decision:
  1. Generics. A type parameter of a function may be instantiated
     with a resource type only when it is bounded by a resource form
     (as `Pool[T: Closable]`, §23.5.3); inside that function the
     parameter counts as a resource type and every rule of Chapter 23
     applies to it. The one exception is the prelude's `use` with a
     closure, `use[T, U](r: Ext[T], f: (T) -> U)`, whose `T` takes the
     resource type of the binding (§23.3.2); its `U` does not. This
     closes `fn through[T](c: Ext[T]) -> T { use(c) }` and
     `fn same[T](x: T) -> T { x }` (§23.3.3 rule 3: "Only an acquirer
     can have a resource type in its result").
  2. Method form. A function whose first parameter is `Ext[T]` may be
     called on the binding in method form, `r.f(…)`, as §23.5.2 and
     §23.5.3 write it (`listener.serve(…)`, `p.borrow { … }`); the
     function's name does not matter. §23.8 item 1 ("The only calls
     made on the binding itself are consume calls") is read as
     excluding borrowing functions, whose first parameter is the
     resource type: `r.read()` stays E0675. The prelude's access
     functions stay as §23.3.2 says: only `use` with a closure.
  3. A closure that captures a resource binding is dead once the
     binding is released: calling or passing it afterwards is E0664
     (§23.3.4 rule 2, "any later use is a compile error").
  4. A type whose parent is a resource type is a resource type, with
     its parent's resource forms.
  5. An `ext` initializer with more than one resource member is
     refused (§23.3.1: "the resource member").
  6. An `else` part on an `ext` whose initializer has no other member
     stays as built: it follows `let … else` (§23.3.1, §7.1.1).
  7. §23.2 rule 8 switches off `Eq` and `Ordered` only, the forms
     that compare; `Hash` and `Show` stay, as built.
  8. No exemption from E0666 inside a consume function: a consume
     call on a parameter is a release of a borrow there too (§23.3.3
     rule 2). Holders (§23.5.4), which need one, are out of scope.
  9. The REPL. Session bindings for `ext` at the prompt are not part
     of this plan. The test
     `a_resource_binding_at_the_prompt_has_the_session_as_its_scope`
     is narrowed to what the plan lists: the binding is accepted at
     the prompt without a release. Using it in a later input needs a
     follow-up plan and spec answers (when the initializer runs, what
     an `else` part may do at the prompt); until then §23.8 item 7 is
     met only in part.
- Alternatives: 1: allowing any instantiation and tracking borrows
  through generic results. 2: the literal §23.8 item 1. 4: a subtype
  is no resource (the first implementation). 5: binding the union.
  8: exempting the first parameter. 9: building session bindings now.
- By: maintainer, 2026-12-23 (recorded by the session)

## 2026-12-23: Diagnostic codes of Chapter 23: the rulings
- Context: plan `resource-forms`; "Chapter 23 rulings after the two
  reviews" adds two rules that have no code. It extends the table of
  "Diagnostic codes of Chapter 23"; the tests in
  `crates/crag-driver/tests/resources.rs` assert these numbers.
- Decision:

  | Code | Name | Rule | Section |
  | --- | --- | --- | --- |
  | E0676 | ResourceTypeArgument | A type parameter of a function instantiated with a resource type without being bounded by a resource form. The `T` of the prelude's `use` with a closure is exempt; its `U` is not. | Ruling 1; §23.3.3 rule 3, §23.3.2 |
  | E0677 | ExtInitializerResources | An `ext` initializer whose type has more than one resource member. | Ruling 5; §23.3.1 |

  The other rulings keep existing codes: E0664 for a closure that
  captured the binding, called after the release (ruling 3); E0660 for
  a `let` of a type whose parent is a resource type (ruling 4); E0666
  for a consume call on a parameter inside a consume function (ruling
  8); E0303 for `==` on a resource type (ruling 7). Where a program
  breaks ruling 1 and hands a borrow out as well (`fn steal(p: Res) ->
  Res { same(p) }`), the tests accept E0676 or E0661.
- Alternatives: reusing E0661 for ruling 1 (rejected: `through(r)` on
  a binding returns no borrow of the caller's, and the fix differs:
  bound the parameter); reusing E0673 for ruling 5 (rejected: an `else`
  part does not help).
- By: test-author, 2026-12-23

## 2026-12-23: Building the Chapter 23 rulings (structure)
- Context: plan `resource-forms`, third round: the nine rulings of
  "Chapter 23 rulings after the two reviews" and the second review's
  findings on `5d7a306`. It replaces items 2 (last sentence), 4 (the
  E0666 exemption of item 5) and 6 (last sentence) of "How resource
  forms are built (structure)" and item 2 of "Resource forms after the
  review (structure)" where said; the rest of both entries stands.
- Decision:
  1. Ruling 1, what "instantiated with a resource type" means
     (`resource::holds_resource`). A type argument holds a resource
     when one of its members (the type itself, or a member of the
     union it is) is a resource type, or is `Ext[X]` with an `X` that
     holds one. So `Res`, `Res | MakeError`, `Option[Res]`, `Ext[Res]`
     and a type parameter bounded by a resource form are refused for
     an unbounded parameter; a function type that mentions a resource
     (`(Res) -> Int`, `() -> Res`), `List[Res]`, `Lazy[Res]` and a
     record type with a resource field are not, since no value of them
     is a resource and the rules on storing, capturing and acquirer
     positions already refuse building one. A parameter bounded by a
     resource form takes a resource type itself and nothing else that
     holds one (`Ext[Res]` and unions stay E0676, if the bound has not
     refused them already).
  2. Ruling 1, where it is checked: after inference, in
     `resource::Walk::type_arguments`, over every instance of a generic
     function the body records as a callee: calls in every form
     (plain, method, named arguments, explicit type arguments, lifted
     over a union) and generic functions named as values or partially
     applied. The exemption is the first type parameter of the
     function `resource::use_with_closure` recognises: the prelude's
     two-parameter `use` on `Ext`. Not checked: the functions that fill
     the slots of a bound, and the type arguments of generic types
     (`Box[Res]`), which the ruling does not name; building a value of
     one is refused by E0661 or E0662.
  3. Ruling 1, "the parameter counts as a resource type":
     `resource_type` is true for a type parameter that a resource form
     bounds (`bounds(owner).forms`), and `consume_functions` gives the
     consume functions of those forms. So inside
     `fn f[T: Closable](…)` a `T` is bound only with `ext`, is a borrow
     as a parameter, makes `() -> T` an acquirer type, and
     `x.close()` on an owned `ext x` of `T` is the consume call, through
     the slot. A consume call is recognised by its callee
     (`Walk::consume_of`): a consume function of a declared type, the
     slot of a resource form's consume function, or a lifted call one
     of whose arms is one. The escape walk takes the consume calls and
     keeps the receiver of one Local, since a slot has no summary and
     the cell would count as passed to an unknown function (E0603).
  4. Open, seen while building ruling 1 and not built: §23.2 rule 2
     ("A resource form is nominal. A type fits it only by declaring it
     with `is`") is not enforced on a bound. A type that only defines
     `close` fits `T: Closable` where the call is written; the function
     then treats a plain value as a resource, which refuses nothing
     wrongly. No code is assigned to it.
  5. Ruling 2, replacing item 2 of "Resource forms after the review".
     A call on a resource binding, or on an `Ext[T]` parameter, that is
     not a consume call by its name is resolved on the cell like a call
     on any `ext` binding, in method form and plain form alike, so a
     function whose first parameter is `Ext[T]` is called whatever its
     name. `Infer::access_refused`, called from `resolve`, then decides
     by the function the call resolves to: E0675 when it is the
     prelude's `use` without a closure, `update`, `swap` or `empty` on
     `Ext`; `use` with a closure passes, positional or named `f:`.
     When no candidate fits, the call is E0675 if a candidate is one of
     the prelude's access functions on `Ext` or takes the resource
     itself first (a borrowing call, `r.read()` or `read(r)`), unless a
     function of the program takes the binding first and failed for
     another reason, which keeps its own error (E0303). `r.n`, a field
     of the resource, stays E0675. A name that is a consume function of
     the resource's form is always the consume call, in method form;
     the plain form `close(r)` stays E0303.
  6. `use` with its closure by name is lowered: `crag-mir` puts the
     named arguments of an access function of `ref` and `ext` in the
     order of its parameters (`access_args`); before, any access
     function called with a named argument trapped as unsupported code,
     for a plain `ext r = 5` too.
  7. Ruling 3. A local binding holds a resource binding when it is a
     `let` or `var` of a function, `lazy` or `Ext` type, or a local
     function, and its value contains a closure that captures the
     resource binding (`Escapes::captures`) or names it or another
     holder; an assignment to a `var` adds to what it holds, without
     following which value it has. A use of a holder after the release
     is E0664 with the message "`g` holds the resource `r` and is used
     after `r.close()` released it". Not followed: a holder bound by a
     pattern of a `case` arm or by a closure parameter; the use of the
     holder that hands it there is checked.
  8. Ruling 4. `resource_forms` of a declared type are those of its
     own `is` clause and of its parents (`type_parent`, which makes a
     conditioned alias of a resource type one too). E0668 and E0669 ask
     only about the forms a type declares itself. Open, not decided by
     the ruling and not checked: whether a subtype of a resource type
     must itself be `opaque` or `distinct`, whether it may or must
     define the form's functions for itself, and which `on Dispose`
     handler it has. As built, `s.close()` on an `ext s` of the subtype
     calls the parent's `close`, or the subtype's own when its module
     defines one.
  9. Ruling 5. An `ext` initializer whose type has more than one
     resource member is E0677, with or without an annotation or an
     `else` part; its binding gets the error type, so no E0663 and no
     error at its uses follows. For that, a call one of whose arguments
     failed to type no longer reports E0305 (several candidates fit),
     as it already reported no E0303.
  10. Ruling 8. E0666 has no exemption: `Walk::consuming` is gone. A
      consume function named as a value (`r.use(close)`,
      `let c = close`) is E0666 where it is named: it is called only on
      the binding that owns the resource (§23.3.4), so as a value it
      could only be applied to a borrow (§23.3.3 rule 2), and
      `r.use(close)` would release the resource under a live binding.
      The maintainer may want this confirmed: the spec has no sentence
      on consume functions as values.
  11. `Program::prompt` is `Program::session_scope`. It goes when
      session bindings are built (ruling 9): the REPL will then own the
      bindings of its inputs, and the release check will need no
      exemption for a wrapped input.
- Alternatives: 1: `contains_resource`, any depth (rejected: it would
  refuse `apply[F](f: F)` on a borrowing function, which hands nothing
  out). 2: checking in `generic_call` (rejected: function values,
  lifted calls and partial applications instantiate elsewhere). 5: the
  second review's shape is the one built. 7: an error where the closure
  is made (rejected: ruling 3 allows it before the release). 10:
  leaving consume functions as values alone (rejected: a second
  release).
- By: implementer, 2026-12-23

## 2026-12-23: Chapter 23, closing by restriction (rulings 10 to 12)
- Context: plan `resource-forms`. The third architect review (of
  `3a700c1`) found five more ways around the rules, three of them
  through language features the checker does not follow: parent types,
  form bounds, structural fitting. The maintainer chose on 2026-12-23
  to close these by restricting what a resource type may take part
  in, as the session recommended, rather than by following every
  route. The spec text is to be brought in line by the maintainer.
- Decision:
  10. Parents and widening. A resource type has only resource types
      as parents: declaring one with a parent that is not a resource
      type is an error. A value of a resource type is never converted
      to a type that does not have that resource type as a member;
      such a conversion is an escape of the borrow (E0661, §23.3.3
      rule 1).
  11. Bounds. A type parameter that is instantiated with a resource
      type may be bounded by resource forms only, in its bound and in
      `where` clauses alike. Any other bound on it makes the
      instantiation E0676. So no function that fills a slot of an
      ordinary form ever receives a resource. This narrows ruling 1.
  12. Fitting. A resource form is fitted only by a type that declares
      it with `is` (§23.2 rule 2: "A type fits it only by declaring it
      with `is`; defining the functions is not enough"), by a type
      whose parent does (ruling 4), or by a type parameter bounded by
      it. This holds for bounds and `where` clauses too.
  Without a ruling, as plain fixes of the same review: whether a call
  on the binding is a consume call is decided by the function the
  call resolves to, never by its name; a holder of a resource binding
  (ruling 3) is dead once that binding's scope has ended, and a
  `let … else`, a `case` arm pattern and a `for` pattern that bind a
  holder make holders.
- Alternatives: following widening, slot fillers and structural
  fitting in the checker (the route of the first three rounds);
  merging with the gaps recorded; a new design that tracks resource
  values rather than types and call forms.
- By: maintainer, 2026-12-23 (recorded by the session)

## 2026-12-23: Diagnostic codes of Chapter 23: rulings 10 to 12
- Context: plan `resource-forms`; "Chapter 23, closing by restriction
  (rulings 10 to 12)" adds two rules that have no code. It extends the
  tables of "Diagnostic codes of Chapter 23" and "Diagnostic codes of
  Chapter 23: the rulings"; the tests in
  `crates/crag-driver/tests/resources.rs` assert these numbers.
- Decision:

  | Code | Name | Rule | Section |
  | --- | --- | --- | --- |
  | E0678 | ResourceParent | A resource type declared with a parent that is not a resource type: a named type, an anonymous record (§3.8), `Error` or `Signal`. | Ruling 10; §23.3.3 rule 1 |
  | E0679 | ResourceFormNotDeclared | A type argument given for a type parameter that a resource form bounds, in brackets or in a `where` clause, when the type does not declare the form with `is`, has no parent that does, and is no type parameter bounded by it. | Ruling 12; §23.2 rule 2 |

  The rest of the entry keeps existing codes: E0661 for a resource
  value converted to a type without that resource type as a member
  (ruling 10; the tests reach it through the open record types of
  §3.8.1, the one such route found that needs no parent); E0676 for a
  resource type given to a parameter with a bound that is not a
  resource form (ruling 11); E0675 for a call on the binding that
  resolves to a function which is no consume function and does not
  take `Ext[T]` first, whatever its name; E0664 for a holder used
  after its binding's scope has ended, and for one bound by a
  `let … else` or a `case` arm pattern.
- Alternatives: E0502 (FormMissing) for ruling 12 (rejected: its entry
  says "Fitting is structural: nothing is declared on the type, so the
  only way to fit is to have the functions", the opposite rule, and its
  fix, defining the function, does not help here); E0501 (FitBound) for
  ruling 12 (rejected: it is the rule of a named type as a bound,
  §4.2); E0669 for ruling 10 (rejected: the type is nominal; the fix is
  to drop the parent or make it a resource type).
- By: test-author, 2026-12-23

## 2026-12-23: Ruling 10 of Chapter 23, a clarification
- Context: the test-author read ruling 10's second sentence ("never
  converted to a type that does not have that resource type as a
  member") as also refusing a subtype of a resource type used as its
  parent, against ruling 4.
- Decision: the sentence is about leaving the resource types. A value
  of a resource type converted to a type that is not a resource type
  and has no resource member (an open record of §3.8.1, a
  non-resource parent) is the escape. A subtype of a resource type
  used as its resource parent stays a resource value and a borrow
  where it was one; the rules of Chapter 23 go on applying to it.
- By: the session, 2026-12-23, wording of its own recommendation; for
  the maintainer to confirm with rulings 6 to 9.

## 2026-12-23: Building rulings 10 to 12 of Chapter 23 (structure)
- Context: plan `resource-forms`, fourth round: "Chapter 23, closing by
  restriction (rulings 10 to 12)", its clarification, and the plain
  fixes recorded with them. It replaces item 4 of "Building the Chapter
  23 rulings (structure)" (bound fitting is now nominal) and the last
  sentences of its items 5 and 7 where said; the rest stands.
- Decision:
  1. Ruling 10, widening, is in the relation itself:
     `relate::is_subtype` lets a declared resource type take a step
     only to a resource type. It does not fit an open record type
     (§3.8.1) and does not follow a parent that is no resource type, so
     overload resolution, lifted calls, bounds, slot filling, narrowing
     and absorption all refuse the conversion without a rule of their
     own. Consequences: `Res | (n: Int, ..)` is a union of two members
     (it was E0409, absorbed); a candidate over open records is not
     viable for a resource argument. The diagnostic is found
     afterwards: `relate::widened_resource` asks the relation once more
     without the rule, and where that alone makes the value fit, a
     mismatch (E0301), a named bound that does not fit (E0501) and a
     call no candidate takes (E0303) are reported as E0661
     (`resource::widenings`, one pass over the errors of a body, and
     `Infer::widened_argument` where a call has no candidate). A type
     parameter is not asked whether it is a resource type inside the
     relation: its bounds are lowered with the relation, which would be
     a cycle, and a parameter with a named bound takes no resource type
     anyway (ruling 11).
  2. Ruling 10, parents: E0678 is reported on a type that declares a
     resource form in its own `is` clause and has a parent, of any
     kind, that is no resource type: a named type, an alias of one, an
     anonymous record, a type parameter, `Error`, `Signal`.
  3. Ruling 11, what "any other bound" is (`resource::other_bound`): a
     named type as the bound; an ordinary form whose arguments mention
     the parameter at any depth (`Keeper[T]`, `Pairs[T, Int]`,
     `Peeks[Ext[T]]`), also one a resource form requires in its `where`
     clause, and a bound alias (§4.2), which is an ordinary form even
     when it requires resource forms only; a union of forms that
     mentions the parameter. A marker requirement (`where T is
     Immediate`) is not counted: §4.2 calls it a requirement, brackets
     "take forms and named types only", and no function receives a
     value through it. The maintainer may want this confirmed.
  4. Ruling 12 is in `generic::fit_slots`, which bounds, `where`
     clauses and unions of forms all go through: a resource form asks
     first that its type argument declares it (`resource::declares`:
     its own `is` clause, a parent's, or a type parameter the form
     bounds), else E0679 (`FitError::NotDeclared`). In addition the
     function that fills a slot of a resource form is the type's own,
     the one §23.2 rule 3 has it define in its module, or a slot of the
     generic caller; when the lookup at the call finds another function
     (the type's `close` is not visible there and a generic `close` of
     the calling module is), the bound does not hold and the error is
     E0502. The ruling does not spell this out; without it a generic
     owner released through a function that is no consume function.
     The maintainer may want this confirmed.
  5. What a consume function is (`resource::defines`,
     `resource::consumed_by`): the function in the type's module with
     the name of a consume function of a form of the type, that takes
     the type first and has the parameters the form's function has,
     each fitting with the type for the form's parameter. E0668 asks
     the same question, so an overload with other parameters no longer
     counts as the form's function there either.
  6. A call on the binding (`Infer::binding_call`): whether it is
     resolved on the resource is decided by a selection among the
     functions of its name with the receiver as the resource and the
     arguments not yet typed (`consume_call`); it is, when that comes
     down to consume functions only. After the call is resolved with
     its arguments typed, it is recorded as a consume call only when
     its callee is a consume function or a consume slot
     (`resource::consume_callee`, which the release walk uses too);
     when it came to a borrowing function instead, it is E0675.
     Otherwise the call is resolved on the cell (ruling 2). So of a
     consume function `close(r: Res)` and a function `close(c:
     Ext[Res])` with the same arguments, the method form `r.close()` is
     the release.
  7. Holders (ruling 3). The walk keeps the bindings whose scope has
     ended with the consume function that released them
     (`Walk::ended`); a holder of one is dead. The bindings of a
     `let … else` pattern and of its `else` name, of a `case` arm's
     pattern and of a `for` pattern hold what their value, subject or
     iterable holds. The body of an outermost loop is walked twice, the
     first time only for the holders it makes and the scopes that end
     in it (`Walk::rehearse`, its errors dropped), so that a use at the
     top of the body sees what an earlier pass left. A closure body is
     not walked twice: a closure cannot assign a captured `var`
     (E0210).
  8. `resource_forms` and `resource_type` have cycle results (no forms,
     no resource type): subtyping asks them while a type's parent is
     lowered. `bounding_forms` takes the parameter's index and is the
     one place that says which resource forms bound a type parameter.
- Alternatives: 1: an error where each expression form converts
  (rejected by the maintainer's choice of this round; overloads and
  slot filling would still take the conversion); recording the
  conversion where `Infer::fits` accepts it (rejected: `fits` is asked
  for candidates that are then not chosen). 4: filling the slot with
  the type's own function whether it is visible or not (rejected: it
  would call a function the calling module cannot name). 6: typing the
  arguments twice, on the resource and on the cell (rejected: errors
  and recorded callees would double). 7: collecting the loop's holders
  by a scan of its assignments (rejected: it repeats `holds` without
  the bindings the walk knows).
- By: implementer, 2026-12-23

## 2026-12-24: Chapter 23, rulings 13 to 15 after the fourth review
- Context: plan `resource-forms`. The fourth architect review (of
  `0a6665a`) found two routes still open, both confirmed by running:
  an ordinary form asked of the resource type itself
  (`where Keeper[Res]`) or a non-consume slot filled by the type's
  consume function, and an `on` handler that names a resource binding
  and runs after the release. The maintainer accepted the session's
  recommendations on 2026-12-24.
- Decision:
  13. Ordinary forms. An ordinary form (one that is no resource form)
      is not asked of a type that holds a resource type: neither
      through a type parameter (ruling 11) nor written out in a bound
      or `where` clause (`where Keeper[Res]`, `Keeper[List[Res]]`).
      It is E0676. So no function that fills a slot of an ordinary
      form receives a resource.
  14. Fillers. A consume function of a type fills only a consume
      slot. Where a bound is fitted and a slot that is not marked
      `consume` would be filled by a consume function of the type
      (the function a resource form of the type declares `consume`),
      the fit is refused. Together with the implementer's rule,
      confirmed here: the filler of a resource form's slot is the
      type's own function or the generic caller's slot of the same
      form, else the fit is refused (E0502).
  15. Handlers. An `on` handler (§11.3, signal or trap) that names a
      resource binding is a holder of it (ruling 3) that may run at
      any point of what the handler covers. A release of that binding
      inside what the handler covers is refused with E0664.
  Confirmed as built: a marker requirement (`where T is Immediate`)
  is no bound for ruling 11 (§4.2). Kept as built for now: a bound
  alias that requires only resource forms is an ordinary form and so
  refused for a resource type.
- Alternatives: following fillings in the release check; merging with
  the gaps recorded.
- By: maintainer, 2026-12-24 (recorded by the session)

## 2026-12-24: Diagnostic codes of Chapter 23: ruling 14
- Context: plan `resource-forms`; "Chapter 23, rulings 13 to 15 after
  the fourth review". Ruling 13 names E0676 and ruling 15 names E0664;
  the first sentence of ruling 14 ("the fit is refused") names no code.
  It extends the tables of the three earlier code entries; the tests in
  `crates/crag-driver/tests/resources.rs` assert this number.
- Decision:

  | Code | Name | Rule | Section |
  | --- | --- | --- | --- |
  | E0680 | ConsumeFunctionFillsSlot | A slot of a form that is not marked `consume` would be filled by a consume function of the type: the function that a resource form of the type declares `consume` (`close` of `Closable`, for a second resource form of the type with a borrowing `close`). The message names the two forms and the function. | Ruling 14; §23.2 rule 7, §23.3.3 rule 2 |

  The tests assert the code and not the place: the ruling says "where
  a bound is fitted", and the type's own `is` clause is the other
  place it can be seen, since a resource form is fitted only by a type
  that declares it (ruling 12). The second sentence of ruling 14 keeps
  E0502, as the ruling says. Where a bound breaks ruling 13 and its
  slot would also be filled by a consume function (`where Shut[Res]`
  with a slot `close`), the tests ask for E0676 and take E0680 beside
  it.
- Alternatives: E0668 (ResourceFormFunctions) (rejected: its entry asks
  the type to "define every function of the form in its own module",
  and its fix, defining the function, cannot be followed: a function of
  that name and those parameters exists and is the consume function;
  the fix is to rename the slot or drop one form); E0502 (FormMissing)
  (rejected for the same reason as for ruling 12: its entry's fix is to
  declare or import the missing function, and here a function fits by
  name and type); E0676 (rejected: the form is a resource form and the
  type declares it, so no ordinary form is asked of a resource type).
- By: test-author, 2026-12-24

## 2026-12-24: Building rulings 13 to 15 of Chapter 23 (structure)
- Context: plan `resource-forms`, fifth round: "Chapter 23, rulings 13
  to 15 after the fourth review", "Diagnostic codes of Chapter 23:
  ruling 14", and the fourth review's findings on `0a6665a`. It
  replaces item 3 of "Building rulings 10 to 12 of Chapter 23
  (structure)" (`resource::other_bound` is gone) and the last sentence
  of item 7 of "Building the Chapter 23 rulings (structure)" where
  said; the rest of both stands.
- Decision:
  1. Ruling 13 sits where bounds pass, not in the walk.
     `generic::ordinary_of_resource` is asked in two places.
     `generic::fit_slots`, which every bound that is fitted goes
     through (bounds, `where` clauses, what a form requires, the slots
     of fillers; the unions of forms ask it before they try their
     members), refuses an ordinary form whose arguments contain a
     resource type: `FitError::OrdinaryForm`, E0676. So a candidate
     with such a bound is not viable, an overload without it is
     chosen, and a lone candidate reports E0676. And the lowering of
     bounds (`generic::bounds`, `generic::form_def`, through
     `refuse_ordinary`) reports the same error at the bound as written,
     whether or not anything is called: for a declared resource type
     in its arguments, and for a type parameter that a resource form
     bounds, which is a resource type inside its function (so
     `fn hold[T: Closable](x: T) where Keeper[T]` and a resource form
     that requires an ordinary form of its type are refused where they
     are declared, not only where they are called).
  2. Ruling 13, "holds": at any depth (`resource::contains_resource`),
     as the ruling's own `Keeper[List[Res]]` asks: `List[Res]`,
     `Ext[Res]`, `Box[Res]`, `(Res) -> Int` and `() -> Res` as an
     argument of an ordinary form are all refused. Ruling 1 keeps its
     narrower `holds_resource` for a type parameter without a bound
     (`apply[F](f: F)` still takes a borrowing function).
  3. Ruling 13, beyond its letter, from its last sentence ("So no
     function that fills a slot of an ordinary form receives a
     resource"): an ordinary form is also refused when a parameter of
     one of its functions, with the bound's arguments, contains a
     resource type, though no argument of the form does:
     `form Odd[T] { keep(x: Res) -> List[Res] }` asked of `Int`.
     Without it the caller's generic `keep` filled the slot and stored
     the borrow (run: "read after close"). The result of a slot is not
     asked: a slot that returns a resource is an acquirer, and its call
     stands under §23.3.1. The maintainer may want this confirmed.
  4. The walk keeps ruling 1 and the named bound of ruling 11
     (`resource::named_bound`): an instance whose type parameter has no
     resource form as its bound, or a named type as one.
  5. Ruling 14 is in `generic::fit_slots` too: a filling that is a
     consume function (`resource::consume_filler`: the function a
     resource form of its type declares `consume`, or a consume slot of
     the generic caller) for a slot that is not marked `consume`, of
     any form, is `FitError::ConsumeFills`, E0680. A slot of the caller
     fills a slot of a resource form only when it is the same slot of
     the same form (`resource::fills_own`), else E0502, as the ruling's
     second sentence has it. In addition `resource_errors` reports
     E0680 at the type that declares both forms, as the test-author
     recommends: by ruling 12 the conflict is visible there, also when
     no bound is fitted.
  6. Ruling 15. The walk keeps the bindings that the `on` handlers
     covering a point capture or name (`Walk::handlers`), dropped where
     the handler's block ends. A consume call on a binding that one of
     them reaches is E0664 (`ErrorKind::ReleaseUnderHandler`) at the
     call; the binding counts as released afterwards, so no E0663
     follows. Consequence, for the maintainer to see: a block that
     owns the binding and installs a handler that names it has no
     place to release it; the handler goes into an inner block.
  7. Holders are followed when they are used, not when they are bound
     (`Walk::reached`): a holder keeps the bindings its value captures
     or names, and what those hold is looked up at the use and at the
     release. A closure sees what a `var` it captured is assigned
     later, so `let k = { -> g() }` over a `var g` that is assigned a
     closure over `r` afterwards is dead after the release, and a
     handler that names `g` holds `r` (both ran "read after close"
     before).
  8. Parent cycles (`type Loop(..Loop, n: Int)`, also through other
     types; plain types too): the compiler did not end, since
     `marker::spreads` and other walks follow `relate::parent` without
     a bound and nothing reported the cycle. `def::type_parent` now is
     None for a type whose written parents lead back to it, as its
     comment promised, so every walk ends, and `type_def` declares the
     type without a parent and reports E0901 "parents that lead back
     to the type itself are not supported yet" at the spread. Open: the
     specification names no rule and no code for a parent cycle
     (§3.8). E0901 is the existing code for what the compiler does not
     take; its entry says "the program is not wrong", which a cycle
     is. A code of its own (as E0410 for aliases) is the maintainer's
     and the test-author's to decide.
  9. One statement, one error (item 5 of "How resource forms are
     built"): a module-level `let` of a resource type is E0660 beside
     its E0608 and no E0662 for its value; a consume call on an
     acquirer call (`fresh().close()`) is E0662 for where the resource
     is made and no E0666, since the value is no borrow.
  10. `Infer::widened_argument` relabels a call no candidate takes to
      E0661 only when the conversion is the one obstacle: with the
      widened arguments taken as fitting, the candidate's plan and its
      other arguments must fit.
  11. Outside Chapter 23, found by the table: a generic function named
      with its type arguments as a value (`let g = tally[Int]`) had
      every effect for the effect walk, so calling it in an `ext`
      closure was E0606. `effect::Walker::value` reads its callee as it
      does for a plain name. (Calling such a value still traps as
      unsupported code at run time; not touched.)
- Alternatives: 1: the check in the walk over recorded instances
  (the fourth round; rejected by the review: fillers of fillers and
  bounds never called are not seen). 3: refusing the form where it is
  declared with such a slot (rejected: a form that only returns or
  takes resources through a resource-bounded use is not ruled out by
  any ruling; the fit is where a filler is chosen). 5: the type's `is`
  clause only (rejected: an ordinary form with a slot over the
  resource type is fitted without the type's `is` clause). 6: resolving
  what a handler names when it is installed (rejected: a captured
  `var`). 8: E0410 with another message (rejected: its entry is about
  aliases); a bound in each walk (rejected: six walks, and the cycle
  stays unreported).
- By: implementer, 2026-12-24

## 2026-12-24: Chapter 23 revised in the live specification
- Context: after five reviews the maintainer revises Chapter 23 so that
  it states what a resource may do instead of listing what it may not.
- Decision: the live Specification tab (revision 979 and later) has new
  text in §23.1, §23.2, §23.3 and §23.7, and declares resources with
  `resource Name(…) is Form` in place of `opaque type`. It takes up
  rulings 1 to 15. New against them, each accepted by the maintainer:
  - a union with a resource member follows the rules of a resource type;
  - partial applications, `lazy` values and local functions hold a
    resource as closures do, and capturing a dead holder is an error
    (§23.3.3 rule 5);
  - `break`, `continue` and `pass` are exits (§23.3.4 rule 1);
  - nested blocks belong to the scope and closures do not; an uneven
    release is one error (rule 3);
  - a release that rule 4 refuses does not count as the release;
  - a consume function is not a value (rule 7).
  `crates/crag-knowledge/knowledge/spec.md` is older than this text.
  The `resource` declaration needs a plan of its own.
- By: maintainer, 2026-12-24 (recorded by the session)

## 2026-12-24: Chapter 23, rulings 16 to 19 after the fifth review
- Context: plan `resource-forms`. The fifth architect review (of
  `2659e4d`) found routes through code that is delayed, skipped or
  repeated; all seven of its programs were confirmed by running. The
  maintainer decided each on 2026-12-24, and the live specification
  has the text (§23.3.4 rules 1, 4 and 6, §23.6, §23.7).
- Decision:
  16. Guards. A guard of a `case` arm releases and moves nothing.
  17. Trap handlers. In what a trap handler covers, no resource bound
      outside the handler's block is released or moved, whether the
      handler holds it or not.
  18. Tasks. A resource is released only in the task that binds it: a
      nested block may release it, a nested task or closure never. A
      started task holds only a resource bound outside the closure of
      the group, or a borrow received outside it, and so does a
      handler that covers the start of a task. The session's reading,
      for the maintainer to confirm: in a function that is given the
      group as a parameter, no binding, borrow or `Ext[T]` parameter
      counts as bound outside.
  19. A `return` in a trap handler belongs to the trap: resources it
      leaves open go to `Dispose`. So the review's fifth finding is
      correct behaviour as built, not a hole.
  A plain fix, no ruling needed: a closure over the binding that is
  held by a `var`, or chosen by an `if`, and then stored in a data
  structure is refused like any bindings-only closure (§3.12).
- Alternatives: for 17, allowing it when the handler leaves; for 18,
  a release by the group itself; for 19, refusing the `return`.
- By: maintainer, 2026-12-24 (recorded by the session)

## 2026-12-25: Chapter 23, rulings 20 to 26, and ruling 18 confirmed
- Context: the open questions of the plan `resource-declaration`,
  answered one by one. The live specification has the text (revision
  1005: §3.11, §4.2, §9.6, §19.1, §23.1 to §23.3, §23.7, §23.8,
  Appendices A and B.3).
- Decision:
  18. Confirmed as read by the session (Q3): in a function that is
      given the group as a parameter, no binding, borrow or `Ext[T]`
      parameter counts as bound outside.
  20. The marker `Resource` (Q4). Every resource type carries it,
      whichever form it names; it is inferred and never written on a
      declaration. `where T is Resource` requires it, like any marker.
      `Ext[T]` fits any type. `use` with a closure exists once for `T
      is Resource` and once for `T is not Resource`; the other access
      functions of an `ext` require `T is not Resource`. A generic
      function that says neither can pass the binding on, not access
      it. A resource form as a bound implies the marker. The session's
      reading: an unmarked `T` takes a resource only if it appears in
      the signature only as the `T` of `Ext[T]`.
  21. `Hash` is off for resources, which changes ruling 7: the content
      can't be hashed safely and repeatably. `Show` may be required of
      a type parameter beside `T is Resource` (Q5).
  22. An owned resource keeps its exact type; it is not bound or
      returned as its parent. A borrow of it fits the parent (Q6).
  23. A `type` alias may name a union with a resource member (Q7).
  24. A resource that a trap handler binds itself is released in the
      handler; ruling 19 covers only resources from outside (Q9).
  25. A refused consume call or move counts as the release for further
      checking, whichever rule refuses it, so one mistake gives one
      error (Q11). This reverses the last sentence of §23.3.4 rule 4.
  26. The message about joining paths names both arms (Q12).
  Also aligned: §23.8 item 1 (Q1) and the glossary entry.
- Alternatives: for 20, a permission `T may be Resource`, and `ext` for
  resources only; for 25, always two errors, or as built.
- By: maintainer, 2026-12-25 (recorded by the session)

## 2026-12-25: Chapter 23, no `resource` keyword; rulings 27 to 30
- Context: the maintainer reversed the keyword of the entry "Chapter 23
  revised in the live specification", so that resolution works the same
  for all types. The live specification is changed (revision 1045:
  §2.5, §3.9 to §3.11, §11.4, §20.8.6, §23.1, §23.2, §23.5.4, §23.7,
  Appendices A, B.1 and D.2, and every declaration).
- Decision:
  27. No `resource` declaration. A type is a resource type when its
      `is` clause names a resource form; the compiler infers the marker
      `Resource`. It must be `opaque` or `distinct`. A type with a
      resource as a parent or field is itself a resource type and must
      name a form; this also answers N4, for generic types too. The
      language server shows the marker: a hint at the declaration and
      a semantic token modifier wherever the name appears (§20.8.6, the
      session's wording). `Closable` and `Transaction` stay forms.
  28. A type parameter that stands for value types only counts as `not
      Resource` without saying so (N1).
  29. No exception from invariance: `Ext[TlsConn]` is not an
      `Ext[Conn]` (§3.13.3, N3).
  30. A resource type may be a bound beside `where T is Resource`; alone
      it stays an error (N5, loosens ruling 11).
  By ruling 25, one mistake gives one error, so the session reads: no
  further report about a binding after a refused release (N2), and only
  E0665 for a release in `atomic` or an update closure (N8). N7 falls
  away with the codes E0681 and E0682; N6 (`typeInfo`) stays open.
- Alternatives: writing the marker `Resource` in the `is` clause;
  keeping the keyword.
- By: maintainer, 2026-12-25 (recorded by the session)

## 2026-12-25: Handlers a started task inherits (resource-declaration, step 1)
- Context: plan `resource-declaration`, step 1; §11.3, §10.2.1, §13.3. A
  handler covers a task also after its block has ended. The plan has the
  handler walked as `Scoped`, and the task owning its handlers.
- Decision:
  1. A handler stays `Local`, on the side stack, when no binding from
     outside the rest of its block has a type that may hold a task group:
     `Group` itself, a function, a `lazy` value, a type parameter, an open
     record, or a type with such a part. Tasks of a scope opened inside
     the block end before the block does (§10.2.1); a task that outlives
     it is started through a group from outside. The test is on types
     alone, so a function that has a closure parameter and a handler
     takes the heap also when that closure starts nothing.
  2. A task gives its handlers up when it stops, where no code of it can
     run a dispose handler any more. What is then due waits in the scope,
     and the parent runs it: `rt_scope_next` gives `SCOPE_DISPOSE`, and
     the generated code drains the queue and asks again. That holds for
     everything a stopping task leaves, so the values of a cancelled or
     trapped task are disposed before its scope ends too.
  3. Delivery gives the handler's code a reference to its environment. The
     code releases it, as that of any function value does, which the plan
     did not see: on the side stack it does not count.
- Alternatives: 1: `Scoped` for every handler (rejected: an allocation
  for each `on` in programs without groups); a "starts tasks" effect
  solved with the others (rejected: more machinery, and `all` inside the
  block would count, though its tasks end in time). 2: leaving the queue
  to whatever the worker runs next (rejected: the handler then runs after
  the group, or never); a fiber for each handler (rejected: the scope
  would have to wait for it).
- By: implementer, 2026-12-25

## 2026-12-25: Chapter 23, rulings 31 and 32
- Context: questions of the plan `resource-declaration` after ruling 27.
- Decision:
  31. A type has only the resource forms it names itself. It does not
      inherit its parent's (§23.2 rules 2 and 3): `close` of the parent
      `Conn` does not end a `Tls(..Conn)` that names `Transaction`.
      Replaces rulings 4 and 12 where they speak of parents.
  32. "Writing out an inferred type is never an error" (the
      maintainer's words). So `is Resource` may be written where it is
      true, as `is Solid` may (§3.11, revision 1046). Only a false claim
      is an error; the session reads the same for `is not Resource`.
- Alternatives: inheriting forms; refusing a written `is Resource`.
- By: maintainer, 2026-12-25 (recorded by the session)

## 2026-12-25: Chapter 23, ruling 33, and readings for steps 2 and 2a
- Context: questions of the test author of the plan
  `resource-declaration`.
- Decision:
  33. The derived `close` of `Closable` (§23.5.4, revision 1048) is for
      types that hold resources in fields. A type with a resource
      parent writes its own; a missing one is E0668.
  The session's readings, for the maintainer to correct:
  - `is Resource` on a type that holds a resource and names no form is
    E0683 alone, since one mistake gives one error.
  - `where T is not Resource` given a resource is E0507, as the plan's
    test list says; its text on `param_kind` follows.
  - `c.empty()` on an `Ext[T]` with an unmarked `T` may be E0303 or
    E0507; no test fixes it.
  - Passing an `Ext[T]` to a function value stays E0603, as for every
    `ext` today; no sentence settles it.
- Alternatives: for 33, deriving it by way of the parent's `close`.
- By: maintainer, 2026-12-25 (33; recorded by the session)

## 2026-12-25: Who runs dispose handlers (resource-declaration, step 1, round 2)
- Context: §13.3, §10.2.1, §10.4, §8.3.1. Corrects point 2 of the entry
  "Handlers a started task inherits". The queue of values to dispose of
  belonged to a worker's heap, so what a fiber had queued stayed behind
  when a dispose handler suspended and the fiber went on elsewhere.
- Decision:
  1. The queue belongs to the fiber. The heap holds it only while the
     fiber runs; `Worker::resume` swaps it in and out.
  2. A stopping task runs the dispose handlers of what it still held
     itself, returned, cancelled or trapped: the worker restarts the same
     fiber for each, before the scope learns that the task stopped. The
     first starts on the thread that dropped the values. `SCOPE_DISPOSE`
     is gone. The same holds for `main`.
  3. Such a task keeps the signal handlers it inherited until then, and
     gives them up from the innermost on, since a dispose handler may
     emit (§11.3).
  4. While a dispose handler runs, the values queued behind its own are
     set aside, so a handler that is cut short does not take others with
     it, and cancellation waits (§10.4), also for groups it opens.
  5. Code that a trap leaves queues what it releases, and the handlers
     run at the block of the trap handler, before that one (§8.3.1), or
     at the task's end. By then the signal handlers of the blocks left are
     gone: their environments may be released before the other values. So
     what such a dispose handler emits goes to the handlers around them.
  6. `may_hold_group` says yes for a type with subtypes that
     `record_subtypes` does not list.
- Alternatives: 2: a fiber for each handler (rejected: the scope would
  have to wait for it); the scope's parent, as before (rejected: another
  thread, and later than the drop). 5: ordering the releases on each trap
  path after a reset of the handlers (rejected: the checks are inserted
  where the marks are not known).

## 2026-12-25: Building step 2 of resource-declaration (structure)
- Context: plan `resource-declaration`, step 2; §23.1 item 2, §23.2
  rules 2 and 3, §23.5.3, §23.5.4; rulings 27, 31 and 33.
- Decision:
  1. E0683 ResourceInValueType is reported by `resource::resource_errors`
     at the written type of the parent, or of the first field that holds a
     resource. The type is then no resource type for the rest of the
     compiler, so nothing follows for its values. A type that spreads such
     a type gets no error of its own while the parent is wrong, neither
     E0678 nor E0683.
  2. A conditioned alias of a resource type (`type Small = Res where …`)
     is a subtype of its target (§3.10.1), so it holds the resource as a
     parent does: E0683. A plain alias is another name and holds nothing.
  3. A type has only the forms it names (`resource_forms`). A call on a
     binding counts as a release only when the consume function is one of
     the binding's own type (`Infer::ends`), also where the parent's fits
     by subtyping.
  4. The function of a generic resource type is matched with
     `generic::bind`. Whether it takes every instance is asked at the
     declaration only (`generic::bounds_follow`): each requirement of the
     function on the type's parameters must be one the type makes itself.
     Fitting the bounds is not enough there, since a derived form such as
     `Ordered` counts as fitted for a type parameter that says nothing.
- Alternatives: 1: treating the type as a resource type without
  functions (rejected: every binding of it would be E0663 as well). 4:
  `generic::instantiate` with the type as the caller (rejected: it
  accepts `close[T: Ordered]` for an unbounded `Box[T]`).
- By: implementer, 2026-12-25

## 2026-12-25: Building step 2a of resource-declaration (structure)
- Context: plan `resource-declaration`, step 2a; §4.2, §4.7, §9.6,
  §23.1, §23.2; rulings 27 to 30 and 32.
- Decision:
  1. A type parameter has one of three kinds (`resource::param_kind`):
     it requires a resource, stands for either (only as the `T` of
     `Ext[T]`, nothing said), or for values. The written signature
     decides. A result left to inference is asked at the call instead
     (`Infer::inferred_result`): if it names `T` outside `Ext[T]`, a
     resource for `T` is E0676. Without that, a function could hand out
     a closure `(T) -> List[T]` for a resource.
  2. A `where` requirement that names `T` makes it a value parameter,
     also under `Ext[T]`. The parameters of a type declaration are
     never "either".
  3. A resource form as a bound implies `T is Resource`. When it does not
     hold, the form's error (E0679) is reported, not the marker's (E0507).
  4. Where arguments fit several overloads and only a marker keeps the
     call from all of them, the error is E0507 with the missing marker,
     not E0303. This holds for every marker, not only `Resource`.
  5. Written type arguments, as `Holder[Res]`, are checked where the type
     is written: E0676 when the parameter is a value parameter.
  6. A false `is Resource` or `is not Resource` is E0687. It is not
     reported beside E0683, nor in a module that declares a `Resource` of
     its own, where the name means that declaration. A plain alias is
     judged by its target.
  7. A function used as a value is chosen among overloads by the markers
     too, as a call is.
- Alternatives: 1: inferring the kind from the body (rejected: a change
  in a body would change what callers may pass, and the kind would need
  a fixpoint over recursive functions).
- By: implementer, 2026-12-25

## 2026-12-26: Signals of a dispose handler that a trap runs (ruling 34)
- Context: §11.3, §13.3, §8.3.1; second review of step 1 of the plan
  `resource-declaration`. Replaces point 5 of the entry "Who runs
  dispose handlers", as far as signals are concerned.
- Decision: a signal handler stays active until every value created
  under it is gone, however the block is left. A dispose handler that
  runs because of a trap or a cancellation is heard by the same
  handlers as at the block's normal end (§11.3, revision 1049).
- Alternatives: switching off the handlers of the blocks left before
  the values are cleaned up.
- By: maintainer, 2026-12-26 (recorded by the session)

## 2026-12-26: Known gap against §13.3 rule 5
- Context: "A trap inside a dispose handler emits a trap signal (§8.3),
  and teardown continues."
- Decision: for a value dropped in normal code this isn't built: the
  trap spreads into the code that dropped it. It was so before the plan
  `resource-declaration` and gets a task of its own. At the block of an
  `on Trap`, and at a task's end, the rule holds within that plan.
- Alternatives: none.
- By: session, 2026-12-26, for the maintainer to confirm

## 2026-12-26: When and in what order dispose handlers run (rulings 35 and 36)
- Context: §13.1, §13.3, §11.3; tests of round three of step 1 of the
  plan `resource-declaration`. §13.1 held a value to the end of the
  scope but let the optimizer remove counts; no order was given.
- Decision:
  - 35: a dispose handler runs at the end of the binding's scope, never
    earlier because of the last use. The optimizer may release early only
    values that neither have nor contain a dispose handler.
  - 36: the bindings of a scope let go of their values in reverse order
    of creation, at the normal end as after a trap or a cancellation. A
    handler of the scope ends at its place in that order, so a value
    created before the `on` of the same block is heard further out.
- Alternatives: disposal at the last use; order of creation; leaving the
  order open.
- By: maintainer, 2026-12-26 (recorded by the session; §13.1, revision
  1050)

## 2026-12-26: How a trap gives up what the code held (structure)
- Context: plan `resource-declaration`, step 1, third round; §8.3.1,
  §10.4, §11.3, §13.1, §13.3; ruling 34. Replaces the parts of "Who runs
  dispose handlers" that say how the queue is kept and when the handlers
  of a task that stopped are forgotten.
- Decision:
  1. The unwinder frees nothing out of turn. It takes the frames'
     references, innermost first, into a list of steps on the fiber
     (`crag-runtime/src/leave.rs`), with the points between them where
     signal handlers end. The list is worked off where the trap or the
     rerun lands (`rt_unwound`), or by the worker once the fiber has
     stopped. A dispose handler that runs sets the rest aside in constant
     time.
  2. MIR says which references the unwinding gives up: `Statement::Leave`
     instead of `Release`, wherever only code that runs nothing else comes
     before the trap or the landing. The backend no longer guesses it from
     the shape of blocks. The text of MIR shows both as `release`, as the
     tests of `crag-mir` expect; it doesn't tell them apart.
  3. The unwinder takes its own references to what the environments of the
     signal handlers hold, also to what one on the side stack borrows. So
     no order of the other values can free what a handler still needs.
     `Statement::Hold` keeps a registered handler's function value alive
     up to a trap.
  4. A value that was there before a handler of its own function is named
     by its boxes (`Statement::Outlive`), and goes once the handler has
     ended. Only functions with an `on` for a signal do this, and only for
     types that may have a dispose handler to run. The names decide who
     hears a value, never whether memory is safe.
  5. Emitting a signal ends a block (`Terminator::Deliver`), as a call
     does, so that a trap in a signal handler has drop edges.
  6. The call of a dispose handler at a landing has a handler of a kind of
     its own (`HandlerKind::Dispose`): a trap there is reported, and the
     original trap stays the one that is handled.
- Alternatives: 1: landing pads in every frame with signal handlers
  (rejected: every runtime call that may trap or stop would need an
  exception edge). 4: the creation order of the locals in the stack maps
  (rejected for now: they list slots without identity, and it would cost
  every function).
- By: implementer, 2026-12-26

## 2026-12-25: One check for resources as type arguments (resource-declaration, steps 2 and 2a, round 2)
- Context: plan `resource-declaration`, steps 2 and 2a, and the review of
  both; §4.2, §23.1 item 2, §23.2 rule 3, §23.3.4 rule 7; rulings 25 and
  28. Replaces points 2 and 5 of the entry "Building step 2a of
  resource-declaration" where they differ.
- Decision:
  1. That a type parameter for value types takes no resource is asked in
     one function, `resource::refused_arguments`. `generic::instantiate`
     asks it last, so calls, function values, constructions, `on Dispose`
     handlers and whatever fills a slot, at any depth, pass it. The other
     callers are `check_markers` (choice among overloads), `bounds_follow`
     (a form's function at its type's declaration), `fit_slots` (the
     arguments of the type that is to fit) and `written_arguments`. The
     check in the walk over the body is gone, since it saw calls only.
  2. The error is `FitError::ValueParameter` (E0676), so
     `ErrorKind::ResourceTypeArgument` is gone. A call refused for it alone
     keeps its function and result type, so nothing follows from it.
  3. `written_arguments` lowers the written types itself instead of
     taking those that inference met.
  4. A type parameter named in any bound or requirement other than as the
     `T` of `Ext[T]` stands for value types only; one named there only as
     that `T` may still stand for any type.
  5. The result left to inference is asked of what fills a slot too
     (`resource::refused_by_result`).
  6. A form that does not fit because the type's module lacks the
     function is reported at the type alone (E0668), not at the calls that
     ask for the form.
  7. The derived `show` that writes an interpolated borrow is built
     without this check, since showing only reads it. An explicit `show`
     of a borrow stays E0676 until step 3.
- Alternatives: 1: a check of `Instance::fillings` in the walk (rejected:
  one more route to remember, and handlers and declarations are not in the
  walk). 6: a kind of `FitError` found while the slot is filled (rejected:
  whether the module defines the function is itself decided by fitting,
  so it does not end).
- By: implementer, 2026-12-25

## 2026-12-26: A consume function is written for its type (ruling 37)
- Context: §23.2 rule 3, §23.3.4 rule 7; tests for the review of steps 2
  and 2a of the plan `resource-declaration`.
- Decision: the first parameter of a consume function names the resource
  type. A function that takes a type parameter there, whatever its bound
  or marker, is no consume function of any type (E0668 at a type that has
  no other). `close[T](g: Guard[T])` names its type and stays allowed.
  The functions of a form that only borrow may be generic, when their
  type parameter takes a resource.
- Alternatives: one generic consume function for several types of a
  module.
- By: maintainer, 2026-12-26 (recorded by the session; §23.2)

## 2026-12-26: The bundled specification stays behind the live one
- Context: the live specification was at revision 1183 on 2026-12-26. It
  now has sets (`in`), `has`, forms with fields, `protocol` and record
  types in braces, and neither parents nor open records.
- Decision: `spec.md` stays on the state of revision 1050, with ruling 37
  added, until a plan for the new declarations is approved. Steps 1, 2
  and 2a are finished against that state.
- Alternatives: importing the export now (rejected: `std`, the parser and
  every test are written in the old syntax).
- By: session, 2026-12-26, for the maintainer to confirm

## 2026-12-26: The order inside one value stays open (ruling 38)
- Context: §13.1, ruling 36, which orders only the bindings of a scope.
- Decision: the order in which the parts of one value are disposed of,
  such as the elements of a list or the fields of a record, is not fixed.
- Alternatives: reverse order; first to last.
- By: maintainer, 2026-12-26 (recorded by the session; §13.1)

## 2026-12-26: Fitting a resource form, and errors left out (resource-declaration, steps 2 and 2a, round 3)
- Context: plan `resource-declaration`, steps 2 and 2a, and the second
  review of the markers; §3.2, §3.3, §4.2, §23.1 item 2, §23.2 rule 3,
  §23.3.4 rule 7; rulings 25 and 37. Corrects the entry "One check for
  resources as type arguments": point 1 claimed every route, and point 6
  is replaced by point 2 here.
- Decision:
  1. Whether a type fits a resource form is known from its declaration
     (`generic::nominal_fit`). Only the instance of a generic function
     looks for the form's functions, and only among the type's own and the
     slots of the caller (`Lookup::Own`).
  2. A function that the type's module lacks leaves the slot open: the
     type fits, and the instance has no fillings. So the call resolves, is
     chosen among overloads and releases as if the function were there, and
     E0668 at the type is the one error. `resource::lacks_function` asks
     what `resource_errors` reports, with the same function. A function
     that is there and doesn't fit for another reason, such as its result,
     keeps its error at the call.
  3. A function may have the form it belongs to as its bound (`look[U:
     Looks]`). Its instance would hold itself without end, so the inner one
     has no fillings. That is enough unless the body calls the form's
     functions back in a circle, or through more than three such functions
     in a row. The call is then refused as not supported yet (E0901,
     `crate::circle`), since there is no code to call.
  4. The routes by which a type parameter gets a type are listed at
     `resource::refused_arguments`. New are the name of a tag or a unit
     record, the target of a conversion `A[…](x)`, and the types inside the
     target of a plain alias. They also check the bounds of the type's
     parameters, as a construction does (§4.7).
  5. One place doesn't ask: the check of a conditioned alias, `A[…](x)`,
     and the alias written as a type. An alias of a resource type is
     refused itself (E0683). What is missed is a value type that the
     alias names with a wrong type inside, as `Few[Res]` for `type Few[T] =
     Q[Token[T]] where …`.
  6. `bounds_follow` asks the result left to inference too
     (`refused_by_result`): such a function is missing at the type (E0668).
- Alternatives: 2: leaving out the errors that follow, one by one, as
  before (rejected: each new way to use the type is one more to remember,
  and an error left out by mistake hides a fault). 3: fillings that refer
  back to an outer instance (rejected for now: instances are trees that
  `crag-mir` interns, and another task changes that crate); refusing the
  bound (rejected: §23.2 rule 3 allows it).

## 2026-12-26: What identifies the things a trap gives up (structure)
- Context: plan `resource-declaration`, step 1, fourth round; §8.3.1,
  §10.4, §11.3, §13.1, §13.3; rulings 34 to 36. Replaces in points 2, 3 and
  4 of "How a trap gives up what the code held" what differs, and takes up
  the alternative rejected there under 4.
- Decision:
  1. A depth on the stack names a frame only among code that is on the
     stack at the same time. A dispose handler can run where frames lay that
     were left and still have signal handlers. So it starts a floor
     (`leave::Floor`), the counts of what was registered, hidden and handed
     over before it, and nothing of its own code searches or cuts below it.
  2. A registered signal handler is alive because liveness says so: every
     terminator borrows the handlers registered before it (`Handlers`), so
     one that inlining or another pass makes is covered. `Statement::Hold`
     is gone.
  3. The rules for exits are checked, not only followed: `check_exits` runs
     on every body `mir` gives in builds with debug assertions. It refuses a
     statement that runs something else before `Unwound`, a `Release` where
     code is left, a `Leave` where it goes on, and the release of a
     registered handler or of what it captured. `Leaving::end` names every
     terminator. The text of MIR shows `leave`.
  4. Code generation gives each tracked register that lives across a call a
     slot of its own, in the order of the registers (`homes.rs`), instead of
     Cranelift's spilling for stack maps, which goes by value. So a stack
     map tells the order of creation, and two bindings of one box are two
     references. `rt_leave` takes no pointer: the stack map of its call
     lists the slot.
  5. A word that holds a reference for some values only (a union with a
     number as a member) has an owner, a tracked register that holds the
     reference or zero (`lower/owners.rs`). Before, a trap lost such values.
  6. The entry's stack check comes after the instructions that take the
     parameters into tracked registers, since it may stop the task.
- Alternatives: 1: numbering the frames (rejected: every call would pay).
  4: an address computed for `rt_leave` (rejected: Cranelift may compute it
  before a call that moves the stack). 5: a bitmap or a test in the stack
  maps (rejected: their format would change).
- Cost: larger frames, so unbounded recursion traps after fewer calls (in
  a small function 11.1 instead of 13.3 million in the baseline tier). No
  difference in run time was measured beyond the noise.
- By: implementer, 2026-12-26

## 2026-12-26: No function of a form is generic over that form (ruling 39)
- Context: §23.2 rule 3, ruling 37; third review of steps 2 and 2a of the
  plan `resource-declaration`, which found a missing function at run time,
  an endless recursion and very slow compilation in the mechanism for it.
- Decision: a function doesn't serve as a type's function for a resource
  form if its own requirements ask for that form of the type, neither
  directly (`look[U: Looks]` for `Looks`) nor through another function of
  the type (E0668 at the type). `look[U](x: U) where U is Resource`, or
  another form without such a circle, stays allowed. Replaces the reading
  behind the row `fill_borrowing_slot_with_own_form_bound`, and the limit
  recorded with the mechanism goes with it.
- Alternatives: keeping and repairing the mechanism.
- By: maintainer, 2026-12-26 (recorded by the session; §23.2)

## 2026-12-26: The new declarations, first answers (rulings 40 to 45)
- Context: the questions Q1 to Q6 of the plan `declarations`; §3.2, §3.10,
  §4.4, Appendix D.2 of the live specification, revision 1211.
- Decision:
  - 40: a `where` before the body holds only requirements, never a
    condition (session's reading of §3.10, not asked).
  - 41: requirements may be grouped in braces like conditions.
  - 42: a requirement names a type parameter of the declaration, never a
    specific type.
  - 43: a type without fields is written only by its name. `Done()` and
    `type Done {}` are errors with a fix.
  - 44: `has` of a form may start a new line, and `is { }` may hold line
    breaks, as `has { }` does.
  - 45: the rewriter lives in `xtask`, as Plan §11.13.2 says. The
    maintainer adds the dependencies and the exception. Tests whose
    subject is gone (open records, an anonymous parent, E0211, a
    requirement on a specific type) are removed, not rewritten.
- By: maintainer, 2026-12-26 (recorded by the session)

## 2026-12-26: A trap in a dispose handler never reaches the code that dropped the value (ruling 46)
- Context: §8.3, §8.3.1, §13.3 rule 5; the tests for the fourth review of
  step 1 of the plan `resource-declaration`. §13.3 let teardown continue,
  §8.3 named only `Deferred` handlers, and §8.3.1 lets a trap handler cover
  everything called in its block.
- Decision: the trap ends the dispose handler, whether `Immediate` or
  `Deferred`, and becomes a trap signal. What the value held is still given
  up, the code that dropped it goes on, and no `on Trap` around the drop
  takes the trap. This closes the gap recorded earlier, which left a normal
  drop to a task of its own: it belongs to step 1 now.
- Alternatives: the trap reaches the nearest trap handler around the drop.
- By: maintainer, 2026-12-26 (recorded by the session; §8.3, §13.3 of the
  live specification, revision 1215)

## 2026-12-26: Which functions serve a resource type (resource-declaration, steps 2 and 2a, round 4)
- Context: plan `resource-declaration`, steps 2 and 2a, third review; §4.2,
  §13.3, §23.1 item 2, §23.2 rule 3, §23.3.4 rule 7; rulings 25, 37 and 39.
  Corrects the entry "Fitting a resource form, and errors left out": its
  point 3 (instances without fillings that end a circle, the limit of three
  and E0901) is gone with `crate::circle`, and so is the last sentence of
  its point 2.
- Decision:
  1. `serving::serving` says once for each type which functions of its
     module serve it for its forms, from declarations alone. The forms are
     taken in the order in which they can be fitted, and a function serves if
     all it asks for comes before its own form. So `qa(t: Two)` lets `pa[U:
     Q]` serve `Two`, and not `qa[U: P]` beside it. A slot without any
     function is refused for that alone. A function that asks for a form
     whose own functions go in a circle is reported with them (E0668). One
     beside a function that asks for less may be left out without a circle;
     that changes the choice only where it would win by a further parameter.
  2. This also follows the forms of other types, and ordinary forms
     through the functions visible in the type's module. A circle through
     two types is refused at both (E0668), though ruling 39 speaks of
     functions of one type: no instance could be made either way. For a
     type inside another, as in `Looks[Jar[Box[T]]]`, all its forms count.
  3. The declaration of a type asks only whether the types fit resource
     forms by their declarations (`Within::declared`) and looks up none of
     their functions, so asking it doesn't come back to itself.
  4. A function with the wrong result is not the form's function, so it is
     reported at the type (E0668) and calls stay silent. Where a type has
     one function for a slot, a call doesn't ask its inferred errors: the
     declaration does. So a function may call through its own form.
  5. The candidates for a slot of a resource form are the type's own
     functions, whether they are visible where the form is asked or not,
     and only without one the same slot of the generic caller. What an own
     function requires is looked up in its module first, then where the
     form is asked, so a type fits its form everywhere by the same
     functions.
  6. In a type's `on Dispose` handler, the resource forms that bound the
     type's parameters count as given. Ordinary forms don't (E0654 as
     before): the handler runs where the value dies, and the module of the
     type may not see the functions of the type argument.
  7. MIR lowering stops with an internal error when nothing fills a slot
     and no module has a type error. With one, the call traps as before.
- What remains of the last round: `nominal_fit`, the open slot of a type
  whose module lacks a function (ruling 25), and `MAX_DEPTH`, which is older
  and limits how deep generic functions fill each other's slots.
- Alternatives: 1: refusing each function in a circle (rejected: two types
  that each define one of two forms by the other would be refused); the
  strongly connected components of the forms first (rejected: more code for
  the last two sentences of 1). 5:
  looking where the form is asked first (rejected: another module could
  change what the type's own functions call).
- By: implementer, 2026-12-26

## 2026-12-26: Every function of a resource form is written for its type (ruling 47)
- Context: §23.2 rule 3; fourth review of steps 2 and 2a of the plan
  `resource-declaration`: the check for circles of ruling 39 refused correct
  programs and chose other functions.
- Decision: a generic function never counts as a type's function for a
  resource form, whether it consumes or borrows; its first parameter names
  the type, as `fn look[T: Show](b: Box[T])`. A function of the type may
  call a generic one. This replaces ruling 39 and the part of ruling 37 on
  borrowing functions, and the check for circles goes with them, points 1
  and 2 of the entry on `serving`.
- Alternatives: rewriting the check so that it follows real circles only.
- By: maintainer, 2026-12-26 (recorded by the session; §23.2)

## 2026-12-26: A function may return less than the form it fills says (ruling 48)
- Context: §4, §3.13.3, §23.2 rule 3. `fn close(c: Conn) -> ()` for a slot
  that gives `() | CloseError` was accepted, and crashed when it was called
  through the form.
- Decision: it fits, for ordinary and resource forms. The call through the
  form converts the result; a direct call has the narrower one.
- Alternatives: exactly the form's result.
- By: maintainer, 2026-12-26 (recorded by the session; §4.1 of the live
  specification, revision 1218)

## 2026-12-26: A cancellation that waited for a dispose handler (§10.4)
- Context: §10.4 lets a cancellation wait for a dispose handler and says
  that it "takes effect when that finishes". With `CRAG_OPT=1` a task ran
  on until its next call.
- Decision: read as written: the task stops at the drop, once the handler
  has finished. So a drop can still leave the code, by a cancellation
  though never by a trap (ruling 46), and no two live locals may share a
  reference there either.
- By: the session, from the text of §10.4

## 2026-12-26: The move to the new declarations has no fallbacks (ruling 49)
- Context: the plan `declarations`; Plan §11.13, whose order reads both
  syntaxes for a while.
- Decision: no intermediate fallbacks. The parser reads one syntax at a
  time, and no step builds something that a later one takes back. A module
  is reimplemented whole where that is the shorter path. This departs from
  the order in Plan §11.13.
- Alternatives: the plan's steps 1a to 2e with both syntaxes side by side.
- By: maintainer, 2026-12-26 (recorded by the session)

## 2026-12-26: Functions written for a resource type, and narrower results (resource-declaration, steps 2 and 2a, round 5)
- Context: plan `resource-declaration`, steps 2 and 2a; §3.13.3, §4, §4.6,
  §5.6.1, §23.2 rule 3, §23.3.4 rule 7; rulings 47 and 48. Corrects the
  entry "Which functions serve a resource type": points 1 and 2 are gone
  with `crate::serving`, and point 5 is replaced by points 1 and 2 here.
  Its points 3, 4, 6 and 7 remain.
- Decision:
  1. Whether a type has the functions of a form is read from the
     declarations of its module: the functions with the slot's name whose
     first parameter names the type (`resource::defined_with`), the same for
     every slot. At the declaration one of them must take every instance
     (`defines_for_every`).
  2. What such a function requires is looked up where the call is written,
     through the form as in a direct call, and nowhere else. So a call from
     another module is refused if it doesn't see what fills the
     requirement, though the type's module does.
  3. A requirement of a resource form on a declared type (`where
     Looks[Two]`, `FormBound::of_declared`) is answered by the declaration
     of the type. It brings the function no slots and asks for none to be
     filled, so filling a slot never comes back to a type this way, and no
     limit is needed. In the body, the type's own functions stand for the
     slots, visible there or not (`generic::declared_functions`).
  4. So such a function must require itself what the type's functions
     require: `fn peek[U](b: Box[U]) where Looks[Box[U]]` can't call a
     `look[T: Key](b: Box[T])` without `U: Key` (E0502). It was accepted
     before. Ruling 42 removes these requirements altogether.
  5. A call of a slot has the type of the function that fills it until its
     value is converted to what the form says (`MirBuilder::call`), so every
     kind of call converts, a consume call included. The same holds for an
     arm of a lifted call, a built-in function used as a value, and
     `compare` where the compiler calls it itself, in a `for` over a range
     and in the derived functions. Such a call is no tail call, as for any
     call whose result is converted.
  6. A type's own `show`, `equals`, `compare` or `hash` that may also give
     an error left to inference is not used by the derived functions: it
     gives more than the form says.
- Alternatives: 3: remembering which requirements are being asked (rejected:
  one that grows, as `Looks[Box[List[U]]]`, needs a limit as well). 5:
  converting at each place that calls (rejected: one more route to
  remember).
- By: implementer, 2026-12-26

## 2026-12-26: Ruling 42 applies before the move
- Context: fifth review of steps 2 and 2a of the plan
  `resource-declaration`: a requirement on a specific type (`where
  Looks[Box[U]]`) chose another function than a direct call, and refused a
  correct program; `form P[T] where P[List[T]]` overflowed the compiler's
  stack.
- Decision: such requirements are refused now, in the present syntax: what a
  `where` requires, it requires of a type parameter, the first type of the
  form. The code for them goes, and so do the tests listed for ruling 45
  whose subject they are.
- Known gaps, older than these steps: two functions of a type for one slot,
  one of which calls through its own form, give E0311 at the call.
- By: the session, applying rulings 42 and 45 of the maintainer early

## 2026-12-26: How a drop goes on after a trap (resource-declaration, step 1, round 5)
- Context: plan `resource-declaration`, step 1; ruling 46 and the reading of
  §10.4 at a drop; §8.3, §11.3, §13.3 rule 5. Closes "Known gap against
  §13.3 rule 5" and replaces what earlier entries say of a normal drop that a
  trap leaves.
- Decision:
  1. The dispose code of a type covers its handler as a block with `on Trap {
     t -> emit TrapSignal(trap: t) }` would. So the signal is emitted once
     what the handler held is given up, around the drop, and the same holds at
     a normal drop, where a trap or a cancellation landed, after a task's end
     and in deferred teardown. One piece of code, `Entry::TrapSignal`, makes
     the signal for all types.
  2. Each place that runs dispose code also has a handler of kind `Dispose`,
     normal drops too. It takes what the dispose code cannot: a stack without
     room for that code itself, and a trap in the signal handler that hears
     the `TrapSignal`. Neither has a signal: they are written to stderr, and
     the code goes on. The specification doesn't say what becomes of the
     second (open).
  3. `rt_disposal` and `rt_unwound` raise a cancellation that waited, once the
     last handler is through. An update of a collection runs the dispose
     handlers of what it replaced or removed at once, not at the next drop.
     What `Ref` updates and transactions free still waits for the next drop.
  4. The root writes every signal that no one hears with its automatic `Show`
     (§11.3), not only its type's name. A signal's static data has the
     type's shapes for that (protocol 39).
  5. With debug assertions, `crag_mir::points` checks that each counted local
     alive where the code can be left owns one reference, and `crag_backend`
     that the entry check lists the references a function takes over. Their
     comments say what they don't see.
  6. The wrapper of a function with a large frame runs the start of the
     function itself up to the check, so both checks list the same.
  7. An assignment to a `var` whose value may have a dispose handler keeps
     the old value until the new one is there, so a cancellation that waits
     for that handler gives up both. If the new value's expression uses the
     variable, the old value still goes with its last use (ruling 35 on the
     normal path has a task of its own).
  8. A trap or cancellation that starts clears the request to raise one, so
     the dispose code it runs can use that request itself. This also ends a
     group's caught trap being raised again at the next suspending call.
  9. `crag-codegen` computes the address of a stack slot at each use, after
     Cranelift's optimizer: a call may move the stack, and the optimizer
     kept such an address in a register across one.
  10. `ModuleIndex` holds its modules in the order of their paths. Types get
     their numbers in the order in which something walks them, and the
     numbers are part of the compiled code and of its key in the cache.
- Alternatives: 1: building the signal in the runtime (rejected: it has no
  layouts of Crag types and calls no Crag code); 2: only the dispose code's
  own cover (rejected: a full stack would leave the drop).
- By: implementer, 2026-12-26

## 2026-12-27: An interpolated value must fit `Show` (ruling 50)
- Context: §19.11, §4.2; tests for the fifth review of steps 2 and 2a of the
  plan `resource-declaration`. `"{x}"` wrote the structure of any value,
  also of an `opaque` type of another module, of one that is `not Show`, and
  of an unbounded `T`.
- Decision: interpolation follows the rules of every other call of `show`.
  In a generic function `x: T` needs `T: Show`; without it, it is an error.
- Alternatives: every value can be interpolated, as before.
- By: maintainer, 2026-12-27 (recorded by the session; §19.11)

## 2026-12-26: Diagnostic code of ruling 42
- Context: ruling 42, applied before the move; §4.2, §4.4. The tests in
  `crates/crag-driver/tests/resources.rs` assert the code.
- Decision: E0525, a requirement on a specific type: a `where` clause that asks
  a form of a first type, or a marker of a subject, that is no type parameter
  of the declaration. The same code for functions, types and forms, and no
  other code beside it.
- Alternatives: E0508 (rejected: its rule is that the entry names no form, and
  `Looks[Two]` names one); E0518, the first number after E0517 (rejected: the
  plan `declarations` names E0518 to E0524 for its rules); E0212 and E0515,
  which a marker of a specific type gives today (rejected: a type stands there
  and `Solid` stands in a requirement, so neither rule is broken).
- By: test-author, 2026-12-26

## 2026-12-27: Diagnostic codes of ruling 50
- Context: ruling 50; §4.6.1, §19.11. `crates/crag-driver/tests/opaque.rs`
  took E0303 or E0505 for an interpolated value that does not fit `Show`.
- Decision: an interpolation is a call of `show` on the value, so it gives
  the code of that call, once. E0303 when no `show` takes the value, an
  unbounded type parameter included. E0301 when one takes it but may also
  give an error, itself or by lifting over a union, since a `Str` is written.
- Alternatives: E0505 (rejected: it is about the derived function used as a
  value); E0502 (rejected: the interpolation has no bound of its own).
- By: test-author, 2026-12-27

## 2026-12-27: Known gap: direct calls of the prelude's forms on an unbounded parameter (§4.2)
- Context: tests for ruling 50. `x.show()`, `x == x`, `x < x`, `x.hash()`,
  `xs.sort()` and passing `x: T` on to `T: Show` are accepted without a
  bound, since the prelude's functions take any `T`. So they open an
  `opaque` type as interpolation did.
- Decision: §4.2 settles that they are errors. A task of its own, after
  steps 1, 2 and 2a of the plan `resource-declaration`.
- By: the session, from the text of §4.2

## 2026-12-27: Regions where cancellation waits (resource-declaration, step 1, round 6)
- Context: plan `resource-declaration`, step 1; §10.4, §9.5, §9.6, §8.3.1.
  Adds to "How a drop goes on after a trap (resource-declaration, step 1,
  round 5)".
- Decision:
  1. `atomic` blocks and update closures hold a cancellation back from their
     start to their end, a transaction's reruns included. Nothing counts
     them: they are the blocks that hold signals (`Signals::in_block`), which
     every way out already closes. `ext` closures and scopes keep the count
     `no_cancel`.
  2. The cancellation takes effect in the runtime call that ends the outermost
     block: the commit, the abort, the end of the update, or `rt_unwound` where
     a trap landed. An update that conflicted wrote nothing, so there it
     takes effect before the rerun. The signals of a block that committed
     are not delivered then: their handlers are code after the block.
     The specification doesn't say (open).
  3. A trap that a handler takes leaves all regions entered since the
     handler's block began: `rt_regions` and `rt_leave_regions` replace
     `rt_tx_depth` and `rt_tx_unwind` (protocol 40). Before, a trap in an
     update closure left its signals held for good, and one in an `ext`
     closure the lock.
  4. A fiber records all locks it holds, as a dispose handler that runs in
     an `ext` closure may take one of its own. Such a handler in an update
     closure doesn't end the outer read's pin either.
  5. A foreign call has no check inside, so a cancellation takes effect at the
     first one after it. The call itself does not raise it: a resource it
     gave would be lost before anything owned it.
  6. `rt_release` says whether boxes wait for their dispose handlers, and
     code asks for those (`rt_disposal`) only then.
- Alternatives: 1: raising `no_cancel` in `rt_tx_begin` and `rt_ref_read`
  (rejected: a second count to keep right on every way out); 6: not
  running queued handlers at drops of types without any (rejected: what
  the runtime freed itself would wait longer, for at most 2 % in speed).
- By: implementer, 2026-12-27

## 2026-12-27: A transaction that runs alone and suspends (resource-declaration, step 1, round 6)
- Context: §9.5.1, §10.4, §13.3; Plan §11.7.7. Adds to "Regions where
  cancellation waits (resource-declaration, step 1, round 6)". After 8
  reruns a block runs alone, and the writes of others wait on their worker
  threads. A dispose handler in the block may suspend: with all workers
  waiting, none was left to go on with the block, and the program hung.
- Decision: a fiber that suspends in its block gives up running alone
  (`stm::suspends`; not at `rt_yield`, which waits for nothing and which no
  Crag code calls), so the attempt may conflict again. As such a block may
  then rerun without a bound, a cancelled task is given up at a conflict
  after 16 reruns: the attempts wrote nothing, so the block isn't split.
  A task that is not cancelled goes on rerunning (open).
- Alternatives: letting the waiting writes suspend their fibers (rejected
  here: the runtime calls that write would all have to suspend, and a
  handler that waits for one of those writes would still never end).

## 2026-12-27: Which function writes or compares a part (resource-declaration, steps 2 and 2a, round 6)
- Context: rulings 47, 48 and 50; §3.9, §4, §4.2, §5.6.1, §19.11. Inference
  and MIR each decided which function of a part the derived `show`, `equals`,
  `compare` and `hash` call, and disagreed on one that may give an error.
- Decision: `crag_types::derive` answers both whether a type fits a derived
  form and which functions its parts call, in one walk. MIR looks the answer
  up. A function that gives more than the form says does not count, so a
  part of another module's `opaque` type then does not fit; in the type's own
  module the structure serves.
- Errors left to inference are known only once every body is typed. While a
  body is inferred, a function counts by its written result; `Infer::settle`
  asks again at the end of `body_types`, resolves a call anew whose callee
  does not fit after all, and decides what writes each interpolated value.
  No type of another body depends on it, so it makes no cycle.
- An unbounded type parameter does not fit `Show`, for a direct call as for
  an interpolation. `Eq`, `Ordered` and `Hash` still accept one: std's
  collections compare elements without a bound. That part of the known gap of
  this date stays open.
- An overloaded function used as a value is ranked by specificity against the
  parameters of the expected function type, as in a call (§5.6.1). Without
  it `xs.map(show)` was ambiguous for every type with a `show` of its own and
  for `T: Show`, the only spelling left.
- The REPL still writes a value that does not fit `Show`, but one of another
  module's `opaque` type in it as `<a value of type Locked>`. The driver
  replaces the shapes by name, so a visible type of the same name is closed
  too.
- Alternatives: asking for inferred errors while inferring (rejected: a
  `show` that writes its own parts asks for its own result); a protocol
  message with a second table for the REPL (rejected: more than it needs).
- By: implementer, 2026-12-27

## 2026-12-27: Generic code never sees the fields of an `opaque` type (ruling 51)
- Context: §3.9, §18.2, §19.11; proposed by the maintainer. In its own
  module an `opaque` type derived `show`, `equals`, `hash` and `compare`.
- Decision: it derives none of them, in its own module or outside, and
  `Fields` never holds for it. It fits these forms only through functions
  written for it; which ones count is decided where the call is written
  (§4.6), and they need not be `pub`. Other types stay as they are. A form
  that asks for a field by name is different: an `opaque` type fits it in
  its own module, as `StreamEnd` (§10.5) needs.
- Alternatives: the same for every type; fields private for every type; no
  form with fields for `opaque` types.
- Not built yet: goes with the task on unbounded calls of the prelude's
  forms (§4.2), after steps 1, 2 and 2a of `resource-declaration`.
- By: maintainer, 2026-12-27 (recorded by the session; §18.2, §19.11 of the
  live specification, revision 1221)

## 2026-12-27: A function fills a form by its written signature (ruling 52)
- Context: §4, §5.6.1, §3.14; sixth review of steps 2 and 2a of the plan
  `resource-declaration`. A type's own `show` with an inferred error was
  passed over silently, which chose functions before the errors were known
  and again after, and so refused a correct program and let an `is Pure`
  function print.
- Decision: functions are chosen by their written signatures alone, for
  every form. If the chosen one can also give an error that its signature
  doesn't state, the use that needs the form is an error that names it.
  Nothing takes its place, neither another overload nor the derived
  function. A result that is written and wider than the form's still
  doesn't fit.
- Alternatives: passing over it, as before.
- By: maintainer, 2026-12-27 (recorded by the session; §4.1 of the live
  specification, revision 1222)

## 2026-12-27: Refs and dispose handlers in a transaction (resource-declaration, step 1, round 7)
- Context: §6.10, §8.3.1, §9.1, §9.2, §9.5.1, §10.4, §13.1, §13.3; Plan §11.7.7.
  The transaction log named refs whose scope had ended, and counted the refs
  of dispose handlers as part of the attempt.
- Decisions:
  1. A ref made in a block needs no log. No other task can have it (§9.2),
     so nothing about it can conflict, and it is gone or made again when the
     attempt is. Generated code stamps its cell with the block it was made in
     (`REF_VERSION_OFFSET`, protocol 41); reads and writes go to the cell, and
     what a write replaces is disposed of at that write, as outside a block.
     Only an inner block that fails must undo what it wrote to the refs of
     the blocks around it. For that the log keeps the old value and the cell.
  2. A dispose handler is no part of the transaction it runs in. It gets
     only a value, and a value holds no ref (§9.2), so every ref it reaches is
     its own; and it runs once for each value, whatever becomes of the attempt
     (§13.3). So the transaction is set aside while it runs: its refs change
     at once, for its tasks too, and a block in it conflicts, reruns and
     commits on its own. Its signals stay with the block around (§9.5.1).
  3. One rule says whether a cancellation waits (`cancel::held_back`), for
     checks and waits alike. Only the task's own fiber can know, so a wait
     records the answer for the threads that cancel. A group waited for in an
     `ext` closure is then not cancelled before the closure ends either.
  4. On a conflict, locks and counted regions go where it is found, before
     dispose handlers run, as after a trap.
  5. A lazy value whose computation a taken trap or a rerun left is given up
     there (`lazy::left`), not only when the task ends: after a trap it keeps
     the trap, after a rerun it is computed anew. Before, the next read by
     the same task reported a value that needs itself.
  6. What an outcome of an update or a commit gave up is disposed of right
     after it, before the held signals are delivered.
  7. Whether a type has a dispose or codec handler is read off its `on`
     clauses while bodies are inferred. `type_handlers` needs the handler's
     inferred result, which made a cycle.
- Alternatives: 1: the log keeps the cells alive (rejected: their values
  would be disposed of at the commit, not at the end of the scope), or
  forgets a ref when its scope ends (rejected: every end of a ref would call
  the runtime); 2: marking a handler's refs as its own in the shared log
  (rejected: its tasks have logs of their own, and its blocks need their
  own reruns).
- By: implementer, 2026-12-27

## 2026-12-27: Known gap: a type's own bound in its handlers and conditions
- Context: §4.2, §4.6, §13.3; sixth review of steps 2 and 2a of the plan
  `resource-declaration`. `opaque type Box[T: Show](item: T) on Dispose
  drop` with `drop[T: Show]` is E0654, a closure as handler or a condition
  that shows `item` E0303. For `Show` it passed before ruling 50, through
  the gap that opened `opaque` types; other forms were always refused.
- Decision: the text allows it. It is built after the move to the new
  declarations, as a task of its own: the value has to carry the functions
  seen where it was built. Until then it stays an error.
- Alternatives: building it before the move.
- By: maintainer, 2026-12-27 (recorded by the session)

## 2026-12-27: Diagnostic code of ruling 52
- Context: ruling 52; §4 item 3, §19.11, §23.2 rule 3. The tests in
  `crates/crag-driver/tests/forms.rs`, `opaque.rs` and `resources/` assert the
  code.
- Decision:
  1. E0526, a function that fills a form and can also give an error its
     signature does not state. It is reported at the use that needs the form,
     once, with no error that follows from it; the message names the function,
     its type and the error. The same code for a bound, a derived function
     called on what holds the part, a function used as a value, and an
     interpolation.
  2. A direct call of the function needs no form and has the inferred result.
     So `let s: Str = x.show()` stays E0301, and an interpolation of the same
     value is E0526. This replaces E0301 in the entry "Diagnostic codes of
     ruling 50" for an error that is not stated; one that is stated keeps it.
  3. For a resource form too the use is the error, not the declaration: by its
     written signature the function is there, so E0668 does not apply.
- Alternatives: E0502 and E0668 (rejected: no function is missing), E0505
  (rejected: it is about the structure), E0301 (rejected: it names two types,
  not the function), E0518 (rejected: the plan `declarations` names E0518 to
  E0524).
- By: test-author, 2026-12-27

## 2026-12-27: No dispose handler runs inside a transaction (ruling 53)
- Context: §9.5, §10.4, §11.2, §13.3; seventh review of step 1 of the plan
  `resource-declaration`. A dispose handler may do I/O, wait and start
  tasks, which §9.5 forbids in an `atomic` block or update closure, yet it
  ran "at the drop" in the middle of one.
- Decision: what is dropped inside an `atomic` block or update closure is
  disposed of when the outermost one is over: after its commit or abort, or
  after a trap, and for an attempt that is discarded, before the next one
  starts. Each value once, in the order of the drops. A waiting
  cancellation takes effect after these handlers. An `ext` closure isn't
  meant: there the handler runs at the drop. Ruling 34 stands: a signal
  handler of the block stays until these values are gone.
- This replaces the points on dispose handlers in the entries "Regions
  where cancellation waits" and "Refs and dispose handlers in a
  transaction" (a transaction set aside, a block that suspends in a dispose
  handler, one that gives up running alone).
- Open: whether these handlers or the signals the block emitted (§11.2) come
  first.
- Alternatives: running them in the block, as before; refusing such drops.
- By: maintainer, 2026-12-27 (recorded by the session; §9.5, §13.3 of the
  live specification, revision 1224)

## 2026-12-27: An unstated error that the form allows fits (refines ruling 52)
- Context: §4 item 3, §23.2. `fn close(c: Conn) -> ()` whose body can also
  give `CloseError`, which `Closable` allows.
- Decision: the use is an error only if the function can give something
  the form doesn't allow. The function is still chosen by its written
  signature alone.
- Alternatives: every unstated error is an error at the use.
- By: maintainer, 2026-12-27 (recorded by the session; §4.1 of the live
  specification)

## 2026-12-27: Functions of a form are chosen once, and checked afterwards (resource-declaration, steps 2 and 2a, round 7)
- Context: §3.9, §3.13.3, §4 item 3, §4.6, §4.6.1, §5.6.1, §18.2, §19.11;
  ruling 52; sixth review of steps 2 and 2a of the plan
  `resource-declaration`.
- Decision:
  1. A function fills a form, a slot of a call and a function value by what
     its signature states (`group::stated_result`): the written result, or
     without one what its body gives without the errors. It is chosen while
     the body is inferred and never again. `Infer::check_forms` then reports
     each use whose function gives more (E0526). `infer/settle.rs` is gone,
     and with it a body whose types came from another function than the one
     called.
     One rule still reads the errors a function leaves to inference: whether
     a type parameter may stand for a resource (§23.1 item 2), which E0668
     asks at the declaration, not where a body is inferred.
  2. An error that is not stated is reported also where the form itself allows
     that error: §4 item 3 makes no exception.
  3. An error reported at such a use itself, or at the call made of its
     value, is left out: it follows from E0526.
  4. A call of `show` with a union goes by the members (§4.6.1) when one has a
     `show` of its own, although the derived function takes the union whole.
     The text is the same, and an error of that `show` is then the caller's,
     as for any direct call. `equals`, `compare` and `hash` of a union stay
     with the derived function, which tells the members apart.
  5. The parts of a derived function are kept by their type and, for a type
     parameter in a union, by that union: what stands for the parameter may
     be a union, whose members are then members of the one around it
     (`Part`). MIR looks up a member of a union by both, any other part by
     its type.
  6. MIR asserts that the walk of a derived function opens no `opaque` type of
     another module than that of the call (`crag_types::opens`), so the
     instance carries the module. Three things are not covered: a type that
     names a type parameter without the bound (the known gap of §4.2 for `Eq`,
     `Ordered` and `Hash`), a type asked for around itself, and a value of a
     hidden subtype behind the type of its parent.
  7. Every part of a type is asked, also after one that doesn't fit, since a
     subtype that doesn't fit is still walked with the functions its parts
     have.
- Corrects: in the entry "Which function writes or compares a part" of round 6
  the second choice by `Infer::settle` and "No type of another body depends on
  it": the callers of an unwritten result did depend on it. In the round 4
  entry "Which functions serve a resource type", point 6, "Ordinary forms
  don't": the bound of a type is given for no form there, by ruling 50 and the
  known gap "a type's own bound in its handlers and conditions".
- Alternatives: 4: reporting `u.show()` as E0526 (rejected: a direct call needs
  no form); 5: normalizing the parts by all unions around them (rejected: the
  walk meets unions that no part names); 6: a silent walk, as before.

## 2026-12-27: What a transaction drops (resource-declaration, step 1, round 8)
- Context: ruling 53; §9.5, §10.4, §11.2, §11.3, §13.1, §13.3; seventh
  review of step 1. How the runtime keeps what a block drops, and what the
  old behaviour needed.
- Decision:
  1. Order: the dispose handlers come first, then the signals the block
     emitted, then a cancellation that waited. A signal with `fail` of an
     inner block takes its turn among the drops, where that block failed.
     Until now it was delivered in the open block around, whose attempt its
     handler could see and which could still rerun. A cancelled task runs the
     dispose handlers and delivers none of the signals, since it stops there.
  2. In a block the runtime gives generated code no dispose handler to run.
     What is dropped becomes a list of steps (`dropped`), which the end of the
     outermost block puts before those that a trap left (`leave`). A signal
     handler that ends in the block is registered again for the drops it
     covered, so its closure is always on the heap. A handler under which
     nothing was dropped costs nothing.
  3. The handler of a signal that a block delivers runs like a dispose
     handler as to what is left to do after it: that is set aside. Code in it
     that ran a block took up the rest before, without the handler it hid.
  4. A discarded attempt ends in a runtime call of its own, `rt_tx_discard`.
     The handlers and `retry` signals follow, and `rt_tx_retry` then starts
     the next attempt. Protocol version 42.
  5. The stamp of a ref made in an attempt names the attempt, not only the
     depth of its block. To any other code, and to the same task later, the
     ref is an ordinary one that was last written before every other. So no
     stamp has to be taken off before a handler runs.
  6. A trap undoes the attempt before it gives up what the frames held, so
     that the values of refs around an inner block go in the order of ruling
     36.
  7. A read of a ref whose values may have a dispose handler takes references
     of its own, and a write gives up the replaced value at once. The type
     decides, so other refs are read as before. Such a read costs about 20 to
     25 ns more.
  8. A lazy value's trap goes to a trap handler of the function that reads it,
     as the trap of a check does.
- Gone: the transaction set aside during a dispose handler, the end of a
  cancelled task's block after 16 reruns, and the analysis of which signal
  handlers may lie on the side stack. A block still gives up running alone when
  it waits for a lazy value that another task computes.
- Alternatives: signals before the dispose handlers (rejected: a signal
  handler would run before values dropped ahead of the emission are gone, and
  the signals would need a place in the list); clearing the stamps when the
  attempt ends (rejected: the list of the cells would keep them alive);
  keeping a value's memory while its handler runs (rejected: the handler gets
  the value, and a reader that takes a reference then would revive it).
- By: implementer, 2026-12-27

## 2026-12-27: Signals and dispose handlers after a transaction run in the order they happened (ruling 54)
- Context: §9.5, §11.2, §13.3; left open by ruling 53. Eighth review of
  step 1 of the plan `resource-declaration`: signals and drops kept in two
  places lost their order or their handler.
- Decision: what waits for the end of the outermost `atomic` block or
  update closure runs in the order in which it happened inside, signals and
  dispose handlers alike. `emit ok`, `emit fail` and `emit retry` keep the
  place of their `emit`, if the outcome lets them be delivered. Each goes
  to the handlers that were active at that place (ruling 34).
- This replaces "dispose handlers first, then the block's signals" in the
  implementer's entry on ruling 53.
- Alternatives: dispose handlers first, as built; signals first.
- By: maintainer, 2026-12-27 (recorded by the session; §11.2 of the live
  specification, revision 1227)

## 2026-12-27: A cancelled task still delivers the signals of its last block (ruling 55)
- Context: §10.4, §11.2. A cancellation that waited for an `atomic` block
  or update closure.
- Decision: the block's signals are delivered and its dispose handlers run,
  in the order of ruling 54, and only then does the cancellation take
  effect. State and signals always match.
- Alternatives: stopping right after the commit, which loses the signals.
- By: maintainer, 2026-12-27 (recorded by the session; §10.4 of the live
  specification, revision 1227)

## 2026-12-27: Corrects what E0526 reports (resource-declaration, steps 2 and 2a, round 7)
- Context: §4 item 3, §23.2; the entries "An unstated error that the form
  allows fits", "Diagnostic code of ruling 52" and "Functions of a form are
  chosen once, and checked afterwards".
- Decision: replaces point 2 of the last of these, and the part of point 1 of
  the second that calls every error not stated E0526.
  `Infer::check_forms` reports a function only for errors that neither its
  signature states nor the form allows, and the message names only those. What
  the form allows is the result of the slot, its type arguments in place; for
  the derived forms, an interpolation and `for` over a range or a map, what
  their function gives there. Which function is chosen does not change. A call
  through the form gets the function's whole result, converted to the form's.
- Alternatives: reporting every error that is not stated, as before.
- By: implementer, 2026-12-27

## 2026-12-27: How recursive groups, effects and the uses of forms are solved (resource-declaration, steps 2 and 2a, round 8)
- Context: §3.13.1, §3.13.2, §3.14, §4 item 3, §4.7, §7.4, §11.4; Plan
  §11.5.2, §11.5.7; ruling 52; seventh review of steps 2 and 2a of the plan
  `resource-declaration`.
- Decision:
  1. A group is found on a graph of everything the inference of a body may ask
     for (`group::reaches`): the functions and module-level values it names,
     and every function by a name that an interpolation, a range, a loop, a
     bound or a derived function may look up. It has more edges than the
     program has calls, so no query waits for one that is being answered. The
     calls really made, which the solution records (`GroupMember::uses`), say
     whether a function is recursive (E0472) or a value depends on itself
     (E0473).
  2. A group is solved in rounds. Errors, effects and escapes start empty, a
     success type that is not written starts unknown, and all bodies of a
     round see what the round before found. So neither the order of
     declaration nor that of the queries matters. Lookups inside a group read
     the solution so far (`CallSite::solving`). What does not settle by itself
     after a number of rounds only grows from then on.
  3. A module-level value is a member of a group like a function.
  4. E0472 at a link through a form is reported at the expression that uses
     the form.
  5. An instance has the effects of what fills its slots and writes its parts;
     an interpolation and a loop have those of the functions they call. A
     generic or lifted function used as a value is Pure when it has none.
  6. A union of forms is an error at the use only if each form that fits has a
     function with an error that is neither stated nor allowed. The first of
     them is named.
  7. A range expression is a use of `next` and `compare`. Both are looked up as
     for any form, so a derived `compare` is enough for `Discrete`, whose form
     asks for `Ordered`.
  8. The errors that follow from E0526 are found by inferring the body again
     with the results of the refused calls left open: an error that is gone
     then is left out. No others are.
  9. A lifecycle handler is chosen by its signature; of several that fit one
     member of the form, the most specific one (§5.6.1). E0526 is reported at
     the clause.
- Corrects: in the entry "Functions of a form are chosen once, and checked
  afterwards" the last paragraph of point 1: the errors left to inference are
  read also while a body is inferred, for that one rule (§23.1 item 2), but
  from the solution of the group, never from an unfinished one; and point 3,
  which left out every error at the use and at the call around it.
- Open: a circle through the condition of a type, whose body has its own query,
  is still refused (E0471, at the calls of the function), also where every
  function states its result: `type P(n: Int) where good(n)` with a `good` that
  asks whether `P` is `Solid`. Nothing is taken from it: its functions have no
  type and any effect.
- Alternatives: 1: adding edges only for the calls found, which needs types and
  so the solution itself (rejected: circular), or Salsa's cycle iteration
  (rejected: every query in between, such as `result_type`, would have to
  join, and the outcome would depend on where the cycle is entered); 8:
  dropping errors by their place, as before.

## 2026-12-27: One list for what waits for the end of a block (step 1 of `resource-declaration`, round nine)
- Context: rulings 53 to 55; §8.3.1, §9.3, §9.5, §9.5.1, §10.4, §11.2, §11.3,
  §13.3; Plan §11.7.10. Signals and drops of a block were kept in two places and
  asked for by two loops, which only the code after a block ran.
- Decision:
  1. An `emit` in a block is a step of `dropped`, like a drop and the end of a
     signal handler, with its qualifier. Each open block knows where its steps
     begin. Its end keeps, settles or gives up its signals in place, so an
     inner commit has nothing to do.
  2. A signal comes with the address of code that delivers it, one per signal
     type (`Entry::Deliver`), as a box comes with that of its dispose code. So
     `rt_disposal` and `rt_unwound` give out both in the same way, and
     `dispose::next` is the one place that works the list off: after a block,
     where a trap lands, and for a fiber that stopped. An `emit` outside a block
     calls the same code. Protocol version 43.
  3. The functions that end a block no longer stop a cancelled task. The next
     call that finds nothing left to do does.
  4. A signal's handler lets a trap out to the trap handlers around the code
     that asked. Where a trap has landed, that is the same landing: the new trap
     takes the place of the one that landed. In a task whose code has stopped,
     it takes the place of the trap that stopped it.
  5. An `update` closure in an `atomic` block opens a block for its signals.
- Open, not settled by the text; what is built is:
  - `emit fail` in an inner block that commits while the outer one aborts is
    delivered, with the outer block's.
  - `emit fail` of an inner block that failed in a discarded attempt is
    delivered.
  - The block's later signals are delivered, and its dispose handlers run, after
    the handler of an earlier signal trapped, before the trap handler goes on.
  - A trap handler of a cancelled task does not run when the handler of one of
    the block's signals traps: the rest of the list is worked off, then the task
    stops.
  - A waiting cancellation stops a discarded attempt before its rerun, once the
    attempt's `retry` signals and dispose handlers are through.
- Alternatives: a second loop for signals at a trap's landing (rejected: the
  worker, which ends a stopped fiber, has no such loop); the runtime calling a
  signal's handler through a stub (rejected: it needs a second kind of entry
  stub in every image).
- By: implementer, 2026-12-27

## 2026-12-27: Each step has the handlers of its place, and one place saves a task's state (step 1 of `resource-declaration`, round ten)
- Context: rulings 34, 36, 53 to 55; §8.3.1, §9.5, §10.4, §11.2, §11.3, §13.3;
  Plan §11.4.14, §11.7.10. Which signal handlers are active when a step is
  worked off was found by replaying steps that end, add and set aside handlers.
  Three reviews in a row found an order in which the replay went wrong.
- Decision:
  1. The registered handlers are a list that never changes, shared and counted
     (`signals::Place`). A step of what is left to do has the place it belongs
     to, and a handler's environment is given up with the last place that has
     it. No step says that handlers end or are hidden, so nothing is replayed
     and no step depends on those before it.
  2. A signal's handler runs at the place below its block. What the code had
     that called it is kept in a list of calls, by their depth on the stack, and
     comes back when the handler returns or is left.
  3. `dispose::Saved` is the one place that takes and gives back what a handler
     run in between may change: signal handlers with the notes about them,
     steps and values handed over, the whole transaction log, the side stack's
     position, the trap taken last, the number of regions. Its documentation
     says why the rest of the fiber's fields need no saving; `Saved::idle`
     asserts that in builds with debug assertions.
  4. The code after a release or a runtime call that frees asks with
     `rt_disposal`, which never gives out a signal of a finished block: that
     code has no trap handlers. It stops before the first one, and what it freed
     goes behind that. The end of a block asks with a function of its own,
     `rt_drain`, and carries the trap handlers of its place. `rt_unwound` is told
     whether a trap landed, and only then has trap handlers and gives out such
     signals. Protocol version 44.
  5. The signals that a dispose handler left when a trap ended it are marked: a
     trap in their handlers ends only that delivery, as one in the dispose
     handler does. So any caller may work them off.
- Alternatives: keeping the replay with an assertion at every step (rejected:
  the assertion needs the places anyway); trap handlers at every release
  (rejected: code size, and the trap would leave a block that is not due yet);
  copying the handlers into each step (rejected: cost by the number of
  handlers).
- By: implementer, 2026-12-27

## 2026-12-27: Types with conditions are solved with the functions they need (resource-declaration, steps 2 and 2a, round 9)
- Context: §3.10, §3.10.1, §3.11, §3.13.1, §3.13.2, §5.5, §5.6; Plan §11.5.2;
  eighth review of steps 2 and 2a of the plan `resource-declaration`.
- Decision:
  1. A type whose declaration has something to infer (conditions, field
     defaults, closures as handlers) is a member of a group, like a function or
     a module-level value. The solution records the effects of its conditions
     and which functions they call. `Solid` and `Storable` read those effects,
     and the check of a literal against a condition reads those calls, so
     neither asks for the types of the type's body.
  2. A body has an edge to every such type that a value there may hold: among
     the types it mentions, their parts, their aliases, their subtypes and the
     functions of the forms it mentions. What a value gets by a call or from
     another value is mentioned where that is declared, so the graph leads
     there.
  3. `T(x)` names the functions `T.convert(x)` would name, for the graph and for
     E0472. A conversion whose `convert` lacks a written success type in a
     recursive group reports only E0472, and gives `T`.
  4. A circle that inference needs only for a marker, an effect or a default is
     no recursive group in the sense of §3.13.1: no success type flows through
     a type, so its functions need not state theirs. E0472 is for calls.
     A module-level value that is built of a type whose condition needs the
     value depends on itself (E0473).
  5. No fallback for a circle of queries is silent. A declaration whose group
     has no solution, a body or the handlers of a type that wait for
     themselves, a type or a bound whose lowering asks for itself get E0901 at
     the declaration, and a conditioned alias of itself E0410. A use of a
     function or value without a solution gets E0901 too, never E0471 or E0473.
- Corrects: in the entry "How recursive groups, effects and the uses of forms
  are solved" point 1, whose graph had no edges for conversions and types,
  though it says that no query waits for one that is being answered; and the
  open point there, which is closed. A comment in `lib.rs` said that a query in
  a circle keeps its result once it is complete: Salsa gives the fallback to
  every query of the circle that has one, the first included.
- Alternatives: 1: leaving the bodies of types out of `Solid` (rejected: §3.11
  makes a type `Solid` only when its conditions are Pure, which their inferred
  effects decide); 5: a diagnostic code of its own (rejected: the registry
  needs a program that reports it, and none is known).

## 2026-12-27: Signal handlers end one by one at a block's normal end (step 1 of `resource-declaration`, after round ten)
- Context: rulings 34 and 36; §11.3, §13.1. All handlers of a block ended
  together, and what they had captured was disposed of after that. The trap path
  was right.
- Decision:
  1. Each handler has a mark of its own, and every normal way out ends the
     handlers from the last to the first (`end_handlers`), each with its function
     value and what goes with it before the next.
  2. A captured value is given up after the handlers that were registered since
     it was made, also those before the one that captured it. For that a handler
     holds what later ones hold and was there before it (`liveness::holds`).
  3. What dies at one statement goes in the reverse order of creation.
- Alternatives: the reset consuming the function values (rejected: a captured
  value that was there before an earlier handler would go with the later one,
  against ruling 36).
- Not part of this: a binding that no handler captures still goes with its last
  use on the normal path (ruling 35, a task of its own).
- By: implementer, 2026-12-27

## 2026-12-27: Solutions no longer depend on a complete graph (resource-declaration, steps 2 and 2a, round 10)
- Context: §3.8, §3.10.1, §3.13.1, §5.5, §5.6, §5.6.1, §11.5, §18.4.1, §18.6,
  §21.7, §23.3.3; Plan §11.5.2; ninth review of steps 2 and 2a of the plan
  `resource-declaration`. Three rounds had each found a query that `reaches`
  lacked an edge for.
- Decision:
  1. While declarations are solved, the inference of a body asks for others only
     through `Solving`. It gives what is known of a member, and the solution of
     another group. A query for a final answer asserts the stage it is asked in
     (`Stage`), whether its answer is there or not, and names itself.
  2. A group that asks for one that waits for it stays open, and so does what
     asks for an open one. The open declarations of a module are solved together,
     with each open one that they ask for taken in and the solution begun
     again, until none is missing (`open_solution`). This asks only for closed
     groups, so nothing waits for it. `reaches` only keeps groups small.
  3. What only gives errors runs once everything is solved: the checks of `Expr`
     literals now too. The check of a body asks for the types of no other body;
     whether a function is a `Dispose` handler is read from the clause.
  4. What a body uses decides whether it depends on itself, never the graph.
     For §3.13.1 a use is a function whose result inference asks for, which of
     several overloads are those that can take the arguments, for every kind of
     call and for a function used as a value.
  5. A value depends on itself (E0473) through what building a value runs of the
     type: its conditions and those of its parents, the defaults of the fields
     left out, and the `Dispose` handler unless the type is a resource, as no
     module-level value holds one that has a handler (§3.11); for an `embed`, its
     `on Embed` handler. No other default or handler counts.
- Corrects: in the entry "Types with conditions are solved with the functions they
  need" (round 9) point 2, whose edges missed the errors that the language adds
  and which no answer rests on any more; point 3, which counted every `convert`
  for E0472 (point 4 here); in point 4, that every part of a type counts for
  E0473 (point 5 here); and point 5, whose E0901 for a declaration without a
  solution is gone, as `solution` finds one for each. E0901 stays for a body, the
  handlers of a type and a use that would wait for themselves all the same.
- Alternatives: 2: more edges (rejected: it can't be shown that none is missing);
  Salsa's fixed-point iteration (rejected: its rounds depend on who asks first,
  and which function a call means may change with the errors of an argument); no
  graph at all (rejected: it gives the same answers, but a single recursive
  function would open every declaration that leads to it, and a change of one
  would solve all of them again).

## 2026-12-27: A handler's place is its `on` (step 1 of `resource-declaration`)
- Context: ruling 36; §13.1. Corrects "Signal handlers end one by one at a
  block's normal end": its point 2 went by where the handler's function value was
  made, so a value made after that and before the `on` was heard inside.
- Decision: an `on` that names a function value registers a copy, numbered there.
  The value that it names, and what its closure captured, count as held by the
  handler.
- Also corrects that entry's "Not part of this": besides bindings that no signal
  handler captures, those that only a trap handler captures still go with their
  last use, and at a place that the optimizer changes, against §13.1.
- Goes with ruling 35 on the normal path, which holds the bindings themselves.
- By: implementer, 2026-12-27

## 2026-12-27: Scopes hold what may have a dispose handler until their end (step 1 of `resource-declaration`)
- Context: rulings 35 and 36 on the normal path; §13.1, §11.3, §13.3, §5.6.3,
  §9.5. Bindings went with their last use there, and where that was depended on
  the optimizer.
- Decision:
  1. The MIR builder keeps one list of what the open scopes hold, bindings and
     signal handlers, in source order (`build/scope.rs`). Each way out ends them
     from the last to the first. For a binding that is `Statement::End`, a use
     that no pass moves and that costs nothing: liveness gives the value up
     there, unless it was handed on. On a way into a trap it keeps the value for
     the trap to give up.
  2. `may_dispose` says which bindings count. A function value that is known,
     from its only definition, to capture nothing that has a dispose handler
     does not. When the optimizer removes a function value, the end of its
     binding becomes that of what it captured.
  3. A tail call ends the frame before its callee's, so it needs that nothing
     with a dispose handler is left in it, or goes along in an order the callee
     would end in reverse. For function values whose type does not say, the code
     asks at run time: a bit in the environment (`ENV_DISPOSES`), set where the
     closure is made. Otherwise the call is an ordinary one, and the stack grows.
  4. In an `atomic` block or update closure, a signal or a handler's end that
     waits keeps the function values it needs. A value given up after that, which
     those may hold in whole or in part, waits in the same list of steps
     (`rt_release_waiting`), or it would go at the place of the earlier step. A
     word of the task context (`waits`) tells the code whether to ask. Not in the
     list: a box whose own handler is due, which waits in the heap's queue, and a
     function value without `ENV_DISPOSES`. A container of function values waits
     even where none disposes: its memory is held until the block ends.
  5. Where a trap handler takes a trap of its block, that block's bindings are
     given up before it runs, as so far. What it captured itself goes after its
     last use; what a signal handler that is still registered must not hear goes
     at the end.
- Replaces: `liveness::holds` for handlers in general (it is left for what side
  stack closures and handlers borrow or keep), and "Not part of this" in "Signal
  handlers end one by one at a block's normal end".
- Alternatives: lengthening lifetimes in liveness by scope tables (rejected: the
  optimizer renames and splits locals, and a statement follows them); no tail
  call with any function value in scope (rejected: continuations would grow the
  stack, against §5.6.3).
- Open, as so far: values without a name and `_`, the old value of a reassigned
  `var`, a trap handler's own captures, the order among parameters and among the
  parts of one value.
- By: implementer, 2026-12-27

## 2026-12-28: The old value of a variable goes at the assignment (ruling 56)
- Context: §13.1, §13.3. A `var` whose value has a dispose handler is assigned
  a new one.
- Decision: the old value is let go at the assignment, not at the end of the
  scope.
- Alternatives: every value the variable held stays until the scope ends.
- By: maintainer, 2026-12-28 (recorded by the session; §13.1 of the live
  specification, revision 1246)

## 2026-12-28: What a trap handler uses stays until it is done (ruling 57)
- Context: §8.3.1, §13.1. A trap handler captures a value of its own block and
  takes a trap of that block.
- Decision: the block's other values are disposed of first, then the handler
  runs, then the values it uses go.
- Alternatives: the values go first, as all others; a compile error.
- By: maintainer, 2026-12-28 (recorded by the session; §8.3.1 of the live
  specification, revision 1246)

## 2026-12-28: What a call in tail position leaves behind (ruling 58)
- Context: §5.6.3 rule 1 released the caller's bindings before the jump; §13.1
  (ruling 35) holds them to the end of the scope.
- Decision: a call in tail position ends the scope before it starts, in reverse
  order. A value passed to the call goes along. A value the call names but only
  reads to compute what it passes, such as `f` in `readAll(f.handle)`, stays
  until the call returns, so that call is an ordinary one and the stack may
  grow. In a tail recursion the frame is reused: such a value goes once the
  arguments are computed. The session reads "tail recursion" as a function that
  calls itself directly or through others.
- Replaces: point 3 of the entry on rulings 35 and 36 on the normal path, where
  a call with a held value left behind was an ordinary one.
- Alternatives: every held value stays during the last call; none does.
- By: maintainer, 2026-12-28 (recorded by the session; §5.6.3 and §13.1 of the
  live specification, revision 1246)

## 2026-12-28: Tail recursion means the same function (corrects ruling 58)
- Context: §5.6.3 rule 1. The entry on ruling 58 read "tail recursion" as a
  function that calls itself directly or through others.
- Decision: only a function that calls itself directly. Where functions call
  each other in a circle, a call in tail position that only reads a value with a
  dispose handler is an ordinary one, and the value stays until it returns.
- Alternatives: the whole recursive group.
- By: maintainer, 2026-12-28 (recorded by the session; §5.6.3 of the live
  specification, revision 1247)

## 2026-12-28: How rulings 56 to 58 are built (step 1 of `resource-declaration`)
- Context: rulings 56 to 58; §5.6.3, §6.3, §8.3.1, §9.5, §9.6, §11.3, §13.1,
  §13.4, §23.6.
- Decision:
  1. Ruling 56: a variable's old value ends by `Statement::End` at the
     assignment, whatever way the new value took there. Only in `v = f(v, …)`
     and `v = v.f(…)`, where the function takes `v` itself as an argument, does
     the variable let go of it before the call, so that an update finds it held
     once (§13.4). `v.f(…)` with a field `f` passes no `v` (§6.3), nor does a
     record's `update`, which reads at most some of its fields; that one lets go
     of the old record early only where no dispose handler can tell
     (`updates_unseen`). None of this holds for a variable that a closure
     captured: it lives in a cell, and its old value goes only after the call.
     A closure of a variable
     that is assigned again goes on the heap if it captured something with a
     dispose handler: on the side stack it would borrow that until the variable
     ends.
  2. Ruling 57: where a trap lands, the code first asks for the kind, which says
     what handler runs, and only then gives up what was left. The block's
     signal handlers end there too, each value being heard by those of its
     place, and are registered again for what the trap handler uses and for the
     handler itself: only those before the `on` of the one that runs, since a
     signal handler covers the rest of its block (§11.3). What an earlier trap
     handler of the block uses stays
     as well, since it covers the later one. A trap that a handler passes on, or
     that occurs in it, goes past its own landing and those of the handlers after
     it to the next one before. A last call in a trap handler is an
     ordinary one while something waits for the handler to be done.
  3. Ruling 58: one function, `last_call` in `build/scope.rs`, ends the scopes
     before a call in tail position, whatever the call becomes: a tail call, one
     whose result is converted, a lifted one, one of `std`'s operations, an access
     to a ref or an `ext` (`use`, `update`, `swap`, `empty`), a consume call. A
     value is passed if it is an argument as it is, or
     goes into one in a record, a list, a map or a closure that the code of the
     arguments makes. What else that code uses is only read. For function values
     whose type does not say, the code still asks at run time (`ENV_DISPOSES`),
     but only for those that the call reads and does not pass.
  4. A parameter that a function ends before the last thing it does is owned,
     not borrowed from the caller (`ended_early` in `borrow.rs`). One that it
     ends at the very end stays borrowed, and the caller gives it up after the
     call, in the order of its locals. Inlined code keeps to that: a borrowed
     parameter ends where the copy returns, after all else of the callee, and an
     owned one has a local of its own, so that a trap gives it up with what the
     callee made (`end_lent` and `copy_in` in `inline.rs`).
  5. The arguments of an access to a ref or an `ext` and of a consume call are
     computed before the read and before the lock is taken: the scopes end
     between the two. A resource counts as released right before its consume
     function runs (§23.6), after the defaults of parameters that are left out,
     which get the resource and so are computed under the lock. A trap or a
     cancellation in an argument, or a trap in a default, leaves it live.
  6. The optimizer keeps a record's release where it is, past code with effects,
     if a field of it may have a dispose handler to run. It went with the field's
     last use before, against §13.1.
  7. `emit t` raises the trap that the value `t` tells of, not the one that the
     task took last: its message says the kind, and the code hands that, the
     origin and what the trap names to the runtime (`TrapGiven`). So it also holds
     in a function, a closure or a task that got `t`, and for one of several nested
     handlers. To report the frames where the trap began, a fiber keeps the last
     32 traps whose handlers ran with them (`TrapKeep`), by the handler's frame; a
     trap that isn't there, as in another task, is reported from the `emit` on.
- Open, for the maintainer, with what the code does until then and where:
  - Where a last call only reads one value, whether the others that it doesn't
    use go before it: they stay (`last_call`, where `only_read` gives none).
  - Whether `v` in a last call `finish(xs.append(v))` is passed or only read:
    only read, so an ordinary call, and the same in a circle of functions, whose
    stack grows (`given_since`, which doesn't look into calls).
  - Whether `x?.f()` is a call in tail position: no, the scope ends after it
    (`eval` in `build/expr.rs`).
  - In which order two parameters go when a function is over: first those it
    owns, the last one first, then those it borrowed, the first one first. Lists,
    maps and sets are borrowed if the function only reads them; records, and
    function values that it calls, aren't (`borrows` in `borrow.rs`). It is the order of the
    unoptimized build, in every mode.
  - When the old value of a variable that a closure captured goes in
    `v = f(v, …)`: after the call, at the assignment, so an update in the call
    copies (`calls_with` counts, but the variable lives in a cell).
  - Whether the old record in `v = v.update(…)` may go before the assignment where
    a dispose handler could tell. It doesn't, so a field that the update
    transforms is copied if it, or another field given, may have one.
  - Whether a function that calls itself from the closure of `r.use { … }` runs in
    constant stack (§5.6.3): no, the stack grows with each call.
  - Whether the read of a lazy value is: no (`call_function` in `build/call.rs`).
  - Whether a last call in the closure given to `use` or `update` of a ref or an
    `ext` is: no in a closure written there for an `update`, or for the `use` of
    an `ext`; yes in one written there for the `use` of a ref, and in the same
    closure passed by name (`in_tail_position` and `is_access_closure`).
  - Which signal handler hears the values of a variable that is declared before
    an `on` and assigned after it, unchanged by this step: the one of that `on`
    hears the old value at the assignment (`drop_replaced`), and the new one
    after a trap, which the handler registered before its value was made
    (`Outlive` in `liveness.rs`); at the normal end the one around it does, by
    the place of the variable (`end_held`).
- Replaces: points 3 and 5 of "Scopes hold what may have a dispose handler until
  their end".
- Alternatives: 1: lengthening what a closure on the side stack borrows by
  statement (rejected: liveness goes by locals). 2: one landing for all handlers
  (rejected: what only another handler uses would go after the one that runs). 3:
  an ordinary call for every held value (ruled out).
- By: implementer, 2027-01-02
