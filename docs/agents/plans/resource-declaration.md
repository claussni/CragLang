# Plan: resource-declaration

Status: **BLOCKED** on the open questions at the end. Not blocked by
them: steps 1, 2, 4 and 5. Step 3 waits for Q4 to Q7, step 6 for Q9,
Q11 and Q12, step 7 for nothing of its own but step 6, step 8 for Q3.

Written from reading. Nothing was built or run for this plan: what the
programs of the fifth review do is the requester's report on a build of
`2659e4d`, and the cause of the crash in step 1 is read from the code.

## Task

Bring the compiler in line with the revised Chapter 23 (live
Specification, revision 990) and settle the fifth architect review of
`resource-forms` (implemented to `2659e4d`). A resource type gets its own
declaration, `resource Name(…) is Form`. The body checker is rebuilt
around one positional check and one release walk that refuses by default.
Rulings 16 to 19 are built. A crash of signal handlers in group tasks,
which has nothing to do with resources, is fixed first.

Milestone: M8, as a prerequisite of the Store (Plan §11.11.7). The
Implementation Plan has no component for Chapter 23.

The bundled `crates/crag-knowledge/knowledge/spec.md` has the old text of
Chapter 23. **The quotes below are the authority for every step.** Where
an older plan, ruling or test comment disagrees, the quotes win.

## Spec refs

**§23.1**
- Item 2: "`type` declares a value type and `resource` declares a
  resource type (§23.2); no type is both. A union with a resource member
  follows the rules of a resource type. No other value type has a
  resource type as a parent, field or type argument; only `Ext[T]` and
  function types may mention one. A type parameter stands for value types
  only, unless a resource form bounds it or it is the `T` of `Ext[T]` and
  its `use`. An ordinary form is never asked of a resource type, except
  that a borrow can be shown (`Show`), directly or by interpolation."
- Item 3: "A resource is second-class. An expression of a resource type
  may appear only in the positions listed here, and everywhere else it is
  a compile error:"
  - "In flight, the result of an acquirer call or a resource constructor:
    as the initializer of an `ext` binding, as the result of an acquirer,
    or as the first argument of `using` (§23.3.1, §23.4)."
  - "Owned, by an `ext` binding (§9.6): the binding is named only as the
    receiver of `use` or of a consume call, as the argument for an
    `Ext[T]` parameter, or in the result of an acquirer, which moves it
    (§23.3)."
  - "Borrowed, as a parameter of the resource type: as the argument for
    another borrowing parameter, as the receiver of a field read, as the
    subject of `case` or `is`, or to be shown."
  - "So a `let`, `var` or `ref` binding of a resource type is a compile
    error, and a resource is never stored in a data structure, a ref or a
    durable slot. The one exception is a field of a resource type that
    holds it (§23.5.4)."
- Item 6: "Nothing in this chapter applies to a type unless it is declared
  with `resource` or is a union with a resource member."

**§23.2**
- Rule 2: "A `resource` declaration names at least one resource form in
  its `is` clause, and only a `resource` declaration may name one. […]
  `resource` is a contextual keyword, valid only where a declaration
  starts (§2.5)."
- Rule 3: "A `resource` is opaque: only its own module can construct it or
  read its fields. `opaque` and `distinct` are not written on it. Its
  parents, if any, are resource types. Its module defines every function
  of its forms, except the derived `close` of `Closable` (§23.5.4)."
- Rule 8: "The automatic forms that compare or copy values, such as `Eq`,
  are switched off for it (§3.11). `Show` stays, because showing a borrow
  only reads it."

**§23.3**
- §23.3.1: "The result expression of a closure of acquirer type counts as
  the result of an acquirer, so a make closure may call an acquirer."
  "Naming an owned `ext` binding in the result of an acquirer, as the
  result itself or as a field of a resource constructor, moves it […].
  This is the only move."
- §23.3.2: "A function whose first parameter is `Ext[T]` takes the binding
  itself (§23.3.3), so it may be called on it, as `src.copyAll(dst)`."
- §23.3.3 rule 1: "A borrow appears only in the positions of §23.1, item
  3, so it is never stored, returned or given a second name by `let`,
  `var` or `ref`. […] A `case` or `is` that narrows a union with a
  resource member gives a borrow again."
- §23.3.3 rule 5: "A closure, a local function, a partial application, a
  `lazy` value or a handler that names a resource binding or a borrow
  holds it, directly or through another holder, and so does every name
  bound to a holder. A holder may be called, passed on or captured only
  while the resource is live. It never leaves the scope that owns the
  binding, or the call that received the borrow."
- §23.3.4 rule 1: "On every path out of the binding's scope, exactly one
  consume function of the form has run: normal completion, `return`,
  `break`, `continue`, `pass`, an `else` part, and an error value leaving
  the block. A move (§23.3.1) counts as a release. Traps and cancellation
  are not paths (§23.6). A `return` in a trap handler belongs to the trap:
  the resources that it leaves open go to their `Dispose` handlers."
- Rule 2: "After a consume call the binding is dead, and any later use is
  a compile error. A consume call or a move inside a loop, on a binding
  declared outside it, is a compile error."
- Rule 3: "A resource is consumed within its scope, and a block nested in
  it (an `if` or `else`, a `case` arm, the right operand of `and` or `or`,
  an inner block) is part of that scope. Only the paths count: each path
  consumes the resource exactly once (rule 1). If one arm consumes it and
  another arm that continues does not, that is a compile error, reported
  once, that names the other arm."
- Rule 4, in parts: "A nested block may release it, a nested task or
  closure never. A consume call or a move inside a closure, a local
  function, a `lazy` value, a handler, a combinator branch, a task started
  through a group, an `atomic` block or an update closure is a compile
  error, because that code may run zero times, several times or after the
  owner. An `else` part (§7.1.1) is not such a closure: it runs at most
  once, in the owner's scope, and must leave." "A task started through a
  group lives until the group ends, so it holds only a resource bound
  outside the closure of the group, or a borrow received outside it. The
  same holds for a handler that covers the start of a task (§11.3). In a
  function that is given the group as a parameter, no binding, borrow or
  Ext[T] parameter counts as bound outside. A guard of a `case` arm
  releases and moves nothing either: when it fails, the next arm runs with
  the resource already gone. A consume call refused by this rule does not
  count as the release."
- Rule 6: "An `on` handler may run at any point of what it covers, the
  rest of its block (§8.3.1, §11.3). A binding that the handler holds
  (§23.3.3, rule 5) can therefore not be released or moved there. […] A
  trap handler goes further: in what it covers, no resource bound outside
  its block is released or moved, whether the handler holds it or not."
- Rule 7: "A release is never hidden behind another name. A consume
  function is not used as a value, and it fills only a slot marked
  `consume`."

**§23.6**: "A `return` in a trap handler (§8.3.1) does the same for the
live resources of the function that it leaves."

**§23.7**: "Each violation is a compile error that names the resource, the
position and, where one applies, the way out. It says that the type is a
resource type and points to its declaration". New bullets:
- "A resource type as a parent, field or type argument of a value type,
  given for a type parameter that no resource form bounds, or asked of an
  ordinary form other than `Show`."
- "Any other expression of a resource type outside the positions of §23.1,
  item 3."
- "A holder (§23.3.3, rule 5) called, passed on or captured after the
  release, or leaving the scope of the resource. The message names the
  resource that it holds. Also a started task, or a handler that covers
  its start, that holds a resource bound inside the group. The message
  suggests binding it outside."
- "A release of a binding that an `on` handler covering the release holds.
  The message names the handler and suggests an inner block. The same for
  a release, inside what a trap handler covers, of a resource bound
  outside the handler's block."
- "A consume function used as a value, or one that would fill a slot not
  marked `consume`."
- "A release inside a closure, a local function, a `lazy` value, a
  handler, a guard of a `case` arm, a combinator branch, a group task, an
  `atomic` block or an update closure."
- "A `type` that names a resource form; a `resource` that names none, that
  does not define all functions of its forms (except a derived close,
  §23.5.4), that has a parent which is no resource type, or that is
  written with `opaque` or `distinct`."

**Other chapters** (the live text; the only changes outside Chapter 23)
- §2.5, Appendix B.1: `resource` is a contextual keyword, valid where a
  declaration starts.
- §3.9: "A `resource` declaration (§23.2) is always opaque, so neither
  `opaque` nor `distinct` is written on it."
- §11.4 rule 1 names `resource` among the nominal declarations.
- Appendix D.2: `topDecl = import | typeDecl | resourceDecl | formDecl |
  …` and `resourceDecl = "pub"? "resource" name typeParams? ("(" fields?
  ")")? clauses   // always opaque; its isClause names a resource form,
  §23.2`.
- §3.10, §11.5, §13.3, §15.7, §16.5 and §21.3 write every resource as
  `pub resource Name(…) is …`.
- Unchanged and relied on: §3.12 (bindings-only values), §8.3.1 (trap
  handlers cover the rest of their block), §11.3 (a signal handler covers
  the rest of its block and the tasks started there).

## Design: the checker

**Recommendation: rebuild the walk over function bodies, keep the rules on
types.**

All seven programs of the fifth review go through code that is delayed,
skipped or repeated. None goes through a type. The walk today lists what
is forbidden and lets the rest through, so each unlisted construct is a
hole. The revised §23.1 item 3 and §23.3.4 are lists of what is allowed,
and the code should have the same shape.

1. **Positional check.** One function gives every child expression its
   position, by a `match` over `Expr` and `Stmt` without a `_` arm. An
   expression whose type has a resource member, and the name of an owned
   binding or of an `Ext[R]` parameter, is refused unless its position is
   in the list of item 3. Arguments are judged by the *declared* parameter
   type of the callee: a resource type, a union with one, `Ext[T]`, or a
   type parameter that a resource form bounds.
2. **Release walk.** One stack of *barriers* `{ kind, base }`, where
   `base` is how many owned bindings lie outside. A release of a binding
   below the base of any barrier is refused, and the barrier's kind names
   the construct in the message.
   - No barrier: only what is known to run exactly once or to join, that
     is statements in sequence, operands, `if` and `case` arms, the right
     operand of `and` and `or`, inner blocks and `else` parts.
   - A barrier: everything else. Closure (combinator branches, tasks,
     update and `use` closures are closures), local function and its
     parameter defaults, `lazy`, handler body, guard, loop body, `atomic`,
     arguments of an optional call `x?.f(…)`.
   - A trap handler's cover is a barrier over the rest of its block whose
     base is the number of bindings owned where that *block* began. A
     resource bound in the same block can still be released there.
   - A new variant of `Expr` or `Stmt` does not compile until someone
     classifies it. That is what makes refusal the default.

**What it replaces** in `crates/crag-types/src/resource.rs` (1668 lines):

| Today | Becomes |
|---|---|
| `Position` :684, `named` :1126, the position half of `call` :1179, `function_value` :1266, `bound` :1603, `captures` :1619, most of `type_arguments` :1340 | the positional check |
| `frames`, `loops`, `atomics` in `Owned` and `Walk`, `frame` :976, the list `handlers`, `release` :1393 | barriers |
| `holders`, `held` :1300, `reached` :1319, `ended` | `hold.rs`, the same idea with more kinds of holder |
| `State`, `join` :879, `exit` :922, `leave` :951, `rehearse` :1585 | kept, moved |

**What stays:** the queries (:73-552) and the declaration rules
(:556-664); `relate::widened_resource` and `leaves` (`relate.rs:35-90`);
`generic::fit_slots` and `ordinary_of_resource` (`generic.rs:926, :979`);
and `infer/resource.rs`. That last file resolves calls on a binding
(`binding_call` :217, `access_refused` :45, `consume_call` :113). A call
that resolves to nothing has no callee for a later walk to judge, so this
part has to stay in inference.

**Cost.** About 1,000 lines of walk are replaced by roughly as many. A
body is walked twice instead of once. The real risk is refusing correct
programs, which the `accepted/` half of the table guards. Rows can change
their set of codes; steps 5 and 6 list the ones known now.

**The alternative**, adding the four missing cases to the walk as it is,
is smaller now. It leaves the next unlisted construct open, which is how
rounds three to five of the review came about. Not recommended.

**Proof.** The table gets one row for each construct that can delay, skip
or repeat code (steps 6 to 8), and the exhaustive `match` ties the list
of constructs to the compiler.

## Diagnostics

No code is renumbered. `crag-diag` says that a code "never changes
meaning" and that "a retired rule keeps its code with a `retired` note",
so a rule that is gone is retired and a new rule gets a new code. Free
from E0681 on (checked in `crates/crag-diag/diagnostics/`).

| Code | What happens |
|---|---|
| E0669 ResourceTypeNotNominal | **Retired** (step 2): a `resource` is always opaque, so the rule cannot be broken. Its failing example, `type Plain(n: Int) is Closable`, is then E0681 |
| E0668, E0678 | Same rule, now of `resource` declarations |
| E0676 | Same rule. `Show` asked of a borrow is exempt |
| E0665 | Same rule. The message names the construct, and guards join |
| E0664 | Same rule. Joined by capturing a dead holder, and by a release in what a trap handler covers |
| E0660–E0663, E0666, E0667, E0670–E0675, E0677, E0679, E0680 | Meaning unchanged; examples migrated, messages in step 9 |

None merges with another. New codes, approved with this plan:

| Code | Name | Rule | Step |
|---|---|---|---|
| E0681 | ResourceDeclaration | A `type` that names a resource form, or a `resource` that names none (§23.2 rule 2) | 2 |
| E0682 | ResourceModifier | `opaque` or `distinct` on a `resource` (§23.2 rule 3) | 2 |
| E0683 | ResourceInValueType | A resource type as a parent, field or type argument of a value type (§23.1 item 2) | 3 |
| E0684 | ResourcePosition | Any other expression of a resource type outside the positions of §23.1 item 3 | 5 |
| E0685 | ConsumeFunctionValue | A consume function used as a value (§23.3.4 rule 7); today reported as E0666, whose rule is another one | 5 |
| E0686 | GroupHoldsResource | A task, or a handler covering its start, that holds a resource not bound outside the group (§23.3.4 rule 4) | 8 |

## Steps

Each step is tested, implemented and reviewed on its own, in this order.
Step 1 can go at any time.

### Step 1. Handlers that a started task inherits

*Problem.* `rv5/plain-handler`: a group task emits a signal after the
block of the covering handler has ended, and the program crashes. No
resource is involved.

*Cause, as read.* There are two faults, and fixing the first alone is not
enough.
- `crates/crag-types/src/escape.rs:526` walks the handler as `Local`, so
  `crates/crag-mir/src/build.rs:149-154` places its environment on the
  side stack. The reviewer's suspicion is right.
- `rt_signal_on` (`crates/crag-runtime/src/signals.rs:330-358`) stores the
  environment without a reference, and `Signals::inherited` (:211-221)
  copies it into the task without one. When the block ends,
  `reset_handlers` (`crates/crag-mir/src/build/cell.rs:381-391`) drops the
  closure. An environment on the heap would be freed while the task still
  points at it. By the same reading, handlers inside loops, which are on
  the heap already, have this fault today.

*Fix.* Walk signal handlers as `Scoped`, and let a task own its inherited
handlers: retain each environment in `inherited`, release it in
`Signals::clear` (:196), which `stopped` (:245) calls for every task that
ends. The inherited handlers are the first ones of the task's list and lie
below every mark it takes, so `rt_signal_reset` never cuts them off; the
list needs only their number. An environment word of 0 means there is
none. Counts are atomic (`rc.rs:141-168`), so another worker may release
them. Cost: one heap allocation for each `on` that captures something.

*Trap handlers do not have the problem*, as read: `trap_region`
(`crates/crag-mir/src/build/expr.rs:155-232`) puts the handler's code into
the frame that catches. No closure is built and no task inherits one. A
test confirms it.

*Files.* `crag-types/src/escape.rs`; `crag-runtime/src/signals.rs`,
`scope.rs:332-335`; the doc of `SignalOn` in
`crag-abi/src/runtime_fn.rs:576-584`.

*Tests.* `crates/crag-driver/tests/concurrency.rs`, beside :676-791, each
also with `CRAG_TORTURE=1`. §11.3: the handler covers the tasks started
there, so each program prints the handler's line.
- the program of `rv5/plain-handler`: prints `handler: value 1`;
- a handler inside a loop; one given by name; one given as a parameter;
- a handler that reads a captured `var`;
- a task started by a task, after both blocks have ended;
- a cancelled task, and one that never emits: nothing leaks;
- `on Trap` in the same shape: the trap of the task goes to the handlers
  around the group (§8.3.1, §10.4), and nothing crashes.

### Step 2. The `resource` declaration

*Grammar* (`crag-syntax`). `declaration` (`grammar/mod.rs:57-72`) takes
the word `resource`, after the modifiers and before an identifier, as
`form_fn` (:355-371) does with `consume`. It gets its own node kind,
`S::ResourceDecl`, with clauses and no `= T` form. Elsewhere `resource`
stays a name: `ReleaseFailed` has a field called `resource`. `crag-fmt`
prints it (`print.rs:362, :959`).

*HIR* (`crag-hir`).
- `items.rs:341`: still `ItemKind::Type`. The item's name is the
  identifier after the word `resource`, as for `consume` at :349-351.
- `lower.rs:519-618`: `TypeDecl` (`hir.rs:126-149`) gains `resource:
  bool`; `opaque` is set with it. `opaque` or `distinct` on it is a new
  `LowerError` (E0682).
- `scope.rs:680-696`, `type_shape`: gives `None` for a resource as for
  `opaque`. **Without this, two resources of the same shape merge** (§3.3).
- `body.rs:142` takes the new node.

*Types* (`crag-types`). `resource::resource_errors` (:556-664): E0681 both
ways, E0668 and E0678 for resources, E0669 no longer reported. By rules 2
and 3 a `resource` with a resource parent names its own form and defines
its functions; the parent's forms are no longer enough. This replaces
ruling 4 for declarations. `canonical.rs:80` gets a bit for `resource` in
the type's hash. `opaque type T(…) is Closable` is E0681.

*Driver.* `repl.rs:236-243` (`is_definition`) and `:1215` (completion),
`lsp/analysis.rs:698`.

*Migration.*
- `std/` and `examples/` declare no resource type. Only the comment at
  `std/resource.crag:21-22` changes.
- `tests/spec/ch23/resources.crag:11`.
- `crates/crag-driver/tests/resources.rs`: the prelude at :53, and :576,
  :586, :629, :875, :888, :908, :965-968, :1014, :1243, :1333, :1448,
  :1455-1456, :1558, :1588. The type at :229 stays an opaque type, since
  its test says that defining `close` makes no resource.
- `accepted/`: `bounded_by_two_resource_forms`,
  `fill_borrowing_slot_with_borrowing_function`,
  `protocol_with_two_consume_functions`.
- `refused/`: `acquire_two_resource_members`, `bind_let_of_subtype`,
  `bound_ordinary_form_beside_resource_form`, `declare_solid`,
  `declare_without_functions`, `fill_borrowing_slot_with_consume_function`,
  `generic_subtype`, `parent_anonymous_record`, `parent_error`,
  `parent_plain_type`, `release_borrow_in_consume_function`,
  `release_borrow_union`. In the two subtype rows, `Sub` also gets its
  form and its `close`. `declare_not_nominal` becomes the row of E0681.
- The examples in `crates/crag-diag/diagnostics/E0660–E0680.md`, and any
  text there that calls for `opaque` or `distinct` on a resource.
- The range of codes the table covers (E0660..=E0680) and the header of
  `resources.rs`.
- `docs/agents/plans/std-store.md` writes `Store` as an opaque type; it
  becomes `pub resource Store(…)`. That plan's owner changes it.

*Tests.* Conformance, `tests/spec/ch23/resources.crag`: the migrated
program runs as before (§23.2). Syntax tests in `crag-syntax`:
declaration with and without `pub`, type parameters, fields; `resource` as
the name of a field, a parameter, a `let` and a function; error recovery.
Formatter round trip. Rows, refused: `type … is Closable` and `opaque type
… is Closable` [E0681], `resource` without `is` and with only `Immediate`
[E0681], `opaque resource` and `distinct resource` [E0682], a subtype that
names no form [E0681] and one without its functions [E0668], construction
and a field read from another module [the codes of any opaque type].
Accepted: two resources of one shape stay two types; a resource with a
resource parent and its own form. REPL: a `resource` entered at the prompt
is a definition.

### Step 3. Rules on types (§23.1 item 2)

- E0683 for `type Sub(..Res)`, `type Box(r: Res)`, `(r: Res)`,
  `List[Res]`, `Ref[Res]`, `Lazy[Res]`, wherever the type is written or
  inferred. `Ext[Res]` and function types stay allowed. For a named type,
  the message says to declare it with `resource` and names the field
  (§23.5.4).
- A union with a resource member follows the rules of a resource type
  everywhere. `resource_members` does this for most queries; the step goes
  through those that test the plain type only.
- `Show` of a borrow, through `show(h)`, `h.show()` and `"{h}"`, is
  allowed. The prelude's `show[T](x: T)` is exempted from E0676 the way
  `use` is. `Hash` is switched off beside `Eq` and `Ordered`
  (`derive.rs:259`), if Q5 is confirmed.
- *Files:* `crag-types`: `resource.rs`, `generic.rs`, `derive.rs`,
  `relate.rs`.
- *Tests.* One row for each form of E0683 above. A borrow shown in both
  ways, run, prints the derived text. A union parameter released, stored
  and returned. `Hash` asked of a resource. `[T: Show]` given a resource
  stays E0676.

### Step 4. Split `resource.rs`

A pure move, with no change in behaviour, into
`crates/crag-types/src/resource/`: `mod.rs`, `types.rs` (queries),
`declare.rs`, `position.rs`, `hold.rs`, `release.rs`. No new crate and no
new edge. *Tests:* none are added; every existing one passes unchanged.

### Step 5. The positional check

- Built as in "Design", item 1. It replaces the left column of the first
  row of that table.
- A local function whose result has a resource member is an acquirer.
  Today it is walked with `acquirer: false` (:1547).
- `else` parts, `return` in closures and nested blocks pass on the
  position of the result they give.
- *Known change in the table:* `refused/after_release_cell_alias` has
  `let c = r`. That name is itself out of position now, so the row's code
  becomes E0684.
- *Tests, refused* [E0684 unless noted]: the owned binding as the value of
  `let`, `var` and `ref`, as a list element, a record field, an operand,
  the subject of `case`, in `"{r}"` (Q13), as a statement; an `Ext[R]`
  parameter in the same places; a borrow as an operand, a statement, a
  loop's iterable; a consume function as a value [E0685]; an acquirer call
  as the subject of `case` and `is` [E0662].
- *Tests, accepted:* every position of item 3 once, among them a field
  read, `case` and `is` on a borrow, both ways of showing, an `Ext[T]`
  argument in both call forms, the result of a closure and of a local
  function of acquirer type, after `return` too.

### Step 6. The release walk (rulings 16, 17, 19)

- Built as in "Design", item 2. Ruling 16 is the guard barrier [E0665],
  ruling 17 the trap cover [E0664]. Ruling 19 is right as built.
- A release refused by rule 4 leaves the binding live. The path then also
  lacks its release, and both errors are reported, as the rule says. Where
  a row should show one fault, the owner releases afterwards, as the rows
  of today do.
- *Tests, refused:* `rv5/1-guard`; a guard with `and`; `rv5/2-trap-path`;
  a release in a closure that is called, a local function, a local
  function's default, `lazy`, the body of a signal handler and of a trap
  handler, `atomic`, an update closure, the `use` closure of another
  `ext`, a combinator branch, the closure of a group, a task (`all`,
  `firstResult`), a loop body [E0670], an argument of `?.`, a partial
  application; a signal handler's cover with a held binding; each kind of
  join released on one side only: `if` with and without `else`, `case`
  arm, right operand of `and` and of `or`; each exit left open: end,
  `return`, `pass`, `else` part, error value.
- *Tests, accepted:* a release in an inner block, in both arms, in an
  `else` part; under a trap handler, a resource bound in the handler's
  block; a release after the block of either kind of handler; and
  `rv5/5-trap-return`, run, where the `Dispose` handler runs and `close`
  does not.
- `break` and `continue` are exits by rule 1, but the grammar does not
  have them yet. The exhaustive `match` asks for them when they come.

### Step 7. Holders

- `hold.rs`: partial applications, `lazy` values and local functions hold
  as closures do. So does a closure that names a holder. Capturing or
  passing on a dead holder is E0664, as calling one is.
- `rv5/4-list`: `bindings_only` (`escape.rs:573-618`) follows only the
  value of a simple `let`. It must follow every value a binding can get
  (`var` and its assignments, patterns) and look into `if`, `case` and
  blocks. This closes the same hole for closures over plain refs (§3.12).
- *Tests, refused:* for each of closure, local function, partial
  application and `lazy`: used after the release, passed on after it,
  captured after it [E0664]; returned and stored in a list [E0603]; a
  holder of a holder; `rv5/4-list`, with `var`, `if`, `case` and a block
  [E0603]; the same four with a plain ref; a holder of a borrow that
  leaves `use` [E0661]. *Accepted:* each kind used before the release.

### Step 8. Tasks and the handlers over them (ruling 18)

- A parameter of type `Group` of the closure given directly to a function
  of `std.task` that opens a group (`all`, `firstResult`) has that
  closure's depth. For every other value of type `Group` (parameter,
  alias, field, call result) nothing counts as outside.
- A call is checked when a group is reachable from its callee, receiver or
  one argument, and *another* argument holds a resource or a borrow. What
  is held must be bound outside that group's closure, else E0686. So
  `spawn({ -> r.use … })` is checked too, where `spawn` is a closure that
  names `g`. A closure literal that names both is checked in its body.
- An `on` handler that holds a resource not bound outside a group is
  E0686 when the rest of its block mentions that group.
- `EscapeLevel` alone cannot decide this: the body of `all` and a started
  task are both `Scoped`.
- *Tests, refused:* `rv5/3a-task`, `3b-task-borrow`, `3c-task-handler`;
  the same with `firstResult`; the task given by name, by partial
  application and as a local function; through a function that takes the
  group; through an alias of the group; through `spawn`; in a function
  given the group, with each of an own binding, a borrow and an `Ext[T]`
  parameter; an outer group used inside an inner one; `on Trap` as well as
  a signal handler. *Accepted:* `group_tasks_borrow`; a borrow received
  around `all`; a resource bound and released inside the task; a handler
  that holds an outer resource; a handler whose cover starts no task.

### Step 9. Messages (§23.7)

- Every message says that the type is a resource type and where it is
  declared. `Diagnostic` (`crag-driver/src/diagnostics.rs:35`) has one
  range and no second place. This step writes the module and line into the
  text: "`Res` is a resource type, declared at app.crag:6". A second,
  clickable place in the language server would be a task of its own.
- The names and ways out that §23.7 asks for: exit and consume functions,
  the earlier consume call, the held resource, the handler and the inner
  block, the arms, "bind it outside the group".
- The table asserts for every row with a code of this chapter that its
  message has the phrase and the declaration's place; a row can add words
  it must contain.
- *Files:* `crag-types/src/result.rs:1266-1483`,
  `crag-driver/src/diagnostics.rs`.

### Beside the steps: `spec.md`

`crates/crag-knowledge/knowledge/spec.md` is a Markdown export of the live
document, made by hand ("Exported from the working draft on 2026-11-25").
No script or `xtask` makes it. The maintainer re-exports it, or starts a
session with the Claude Docs connector that does, as a commit of its own,
and changes the date.

- *Whole document, not only Chapter 23:* §2.5, §3.9, §3.10, §11.4, §11.5,
  §13.3, §15.7, §16.5, §21.3 and Appendices B and D changed too.
- *What reads it:* `crag-knowledge/src/lib.rs:28`, which splits it at the
  headings; the unit tests there and `crag-driver/tests/mcp.rs:319-347`,
  which name some headings and phrases of Chapter 8 and Appendix D;
  `crag-driver/tests/diagnostic_codes.rs:51-67`, where every section a
  diagnostic names must exist; and `crag://spec/<section>`, which agents
  read. No code of the compiler depends on it. Section numbers did not
  change, so these tests should pass; run them after the export.
- *When:* best before step 2, because until then agents that ask the
  `crag` server for §23 get the old rules. No step needs it.

## Files to touch

Per step above. Crates: `crag-abi` (a doc comment), `crag-diag` (entries),
`crag-runtime`, `crag-syntax`, `crag-fmt`, `crag-hir`, `crag-types`,
`crag-driver`; `std/resource.crag` (a comment). `crag-mir` and
`crag-backend` are not expected to change. **No new crate and no new
edge** in `xtask/layers.toml`.

## Existing code to reuse

- `Parser::at_word` (`crag-syntax/src/parser.rs:161`), `form_fn`
  (`grammar/mod.rs:355`), and the "last identifier is the name" rule of
  `crag-hir/src/items.rs:349`.
- `resource_members`, `contains_resource`, `consume_functions`,
  `declared_forms`, `fills_own` in `crag-types/src/resource.rs:73-552`.
- `join`, `exit`, `leave`, `reached`, `rehearse` in the same file.
- `Escapes::captures` (`escape.rs`) for what a closure names.
- `rc::retain` (`rc.rs:141`) and `rc::drop_box` (:175) for step 1.
- The table `crates/crag-driver/tests/resources/{refused,accepted}` and
  the helpers in `resources.rs:82-180`.

## New public APIs

- `crag_syntax`: the node kind `ResourceDecl`.
- `crag_hir::TypeDecl::resource: bool`: "Whether it is declared with
  `resource` (§23.2); it is then opaque as well."
- `crag_hir::LowerError::ResourceModifier { modifier, range }`.
- `crag_diag`: six constants, from the entries E0681 to E0686.
- Inside `crag-types` only (`pub(crate)`): `Place`, the positions of §23.1
  item 3, and `Barrier { kind: BarrierKind, base: usize }`, "Code that may
  run zero times, several times or after the owner: a release of a binding
  below `base` is refused in it (§23.3.4)."

After approval, the implementer logs the barrier model, the group rule,
the codes and the ownership of inherited handlers in
`docs/agents/decisions.md`.

## Tests to add

Listed with each step. Rejected programs are rows of the table, each with
its quote from "Spec refs" and its codes in brackets. Programs that run
are in `tests/spec/ch23/`, or `run` tests in `resources.rs` where `close`
and `Dispose` print. The MCP server runs the build it was started with, so
verify with your own `target/debug/crag`.

## Out of scope

- `using` (§23.4), and with it the third position in flight.
- §23.5: containers, derived `close`, and resource fields as owned
  bindings. A `resource` with a resource field can be declared, but not
  constructed until moves exist.
- Moves of an owned binding (Q8).
- The I/O types of §15.7, and `Store`, which has its own plan.
- `:resources`, `:close` and session bindings at the REPL.
- `break` and `continue` (§7.1), which the grammar lacks.

## Open questions

For the maintainer. Each has a recommendation; none is decided here.

**Q1. Calls on the binding.** §23.8 item 1: "The only calls made on the
binding itself are consume calls." §23.3.2: "A function whose first
parameter is `Ext[T]` takes the binding itself (§23.3.3), so it may be
called on it, as `src.copyAll(dst)`." *Recommend:* strike the sentence in
§23.8. The compiler already follows §23.3.2. Blocks nothing.

**Q2. Cycle of parents.** §3.8 names no rule for a type that is its own
ancestor, and the compiler reports the provisional E0901.
*Recommend:* a code of its own, as aliases have with E0410, in a small
separate task, since it concerns every type. Blocks nothing.

**Q3. Group given as a parameter.** §23.3.4 rule 4 now says: "In a
function that is given the group as a parameter, no binding, borrow or
Ext[T] parameter counts as bound outside." `decisions.md` still marks this
as the session's reading, to be confirmed. *Recommend:* confirm. It
refuses some correct programs, such as a helper whose caller passes an
outer `Ext[T]`, and their way out is to start the task in the caller.
Blocks step 8.

**Q4. The `T` of `Ext[T]`.** §23.1 item 2: a type parameter stands for
value types only, "unless a resource form bounds it or it is the `T` of
`Ext[T]` and its `use`". Does this let a resource stand for the `T` of any
`fn f[T](c: Ext[T])`? *Recommend:* no, as in ruling 1: it means the type
`Ext` itself and the prelude's `use`. Otherwise `f` could do with the cell
what a resource binding does not offer. Blocks step 3.

**Q5. `Hash`, and `Show` as a bound.**
- §23.1 item 2: "An ordinary form is never asked of a resource type,
  except that a borrow can be shown (`Show`)". Ruling 7 let `Hash` stay as
  well. *Recommend:* follow the text and switch `Hash` off.
- May `Show` be asked in a bound beside a resource form, as `[T: {
  Closable, Show }]`? "directly or by interpolation" can be read either
  way. *Recommend:* yes, since the function can only show a borrow.
  `[T: Show]` alone takes no resource, by the sentence before it.

Blocks step 3.

**Q6. An owned subtype under its parent's type.** With `resource Sub(..Res,
m: Int) is Closable`, `ext p: Res = sub()` would release a `Sub` by the
`close` of `Res`. The chapter does not say whether that is allowed.
*Recommend:* refuse it for an owned resource and allow it for a borrow.
(That `Sub` names its own form and defines its functions is settled by
§23.2 rules 2 and 3, against ruling 4.) Blocks step 3.

**Q7. Aliases.** "`type` declares a value type", but `type Opened = File |
OpenError` names a union with a resource member. Is such an alias allowed?
*Recommend:* yes. An alias is another name for a type (§3.5) and declares
none, so it follows the rules of the union it names. Blocks step 3.

**Q8. Moves.** Naming an owned binding in an acquirer's result (§23.3.1)
is in the revised list of positions, was out of scope in `resource-forms`,
and is not named in this task. Today it is a type error. *Recommend:* a
plan of its own after step 6, as it needs inference and MIR: first the
binding itself as the result, then, with §23.5.4, a field of a
constructor. The walk treats a move as a release, so nothing here is done
twice. Until then it stays an error. Blocks nothing.

**Q9. A trap handler's own resource.** §23.3.4 rule 1: "A `return` in a
trap handler belongs to the trap: the resources that it leaves open go to
their `Dispose` handlers." Does this cover a resource that the handler's
own body bound? §23.6 speaks of "the live resources of the function that
it leaves". *Recommend:* no. The handler's body is ordinary code by then,
so a resource bound in it is released on every path, `return` included
[E0663]. Blocks step 6, for that one row.

**Q10. `break` and `continue`** are exits in rule 1 and are in §7.1, but
the parser lacks them. *Recommend:* check them when they are built. Blocks
nothing.

**Q11. Which refused releases count.** Rule 4: "A consume call refused by
this rule does not count as the release." Rules 2 (loops) and 6 (handlers)
say nothing. *Recommend:* as built. In a loop it does not count, so the
owner still releases after the loop. Under a handler it counts, since it
stands on the owner's own path, and the program gets one error instead of
two. Blocks step 6.

**Q12. Which arm the message names.** §23.3.4 rule 3: an error "that names
the other arm", the one that does not release. §23.7: "The message names
the arm that releases it." *Recommend:* name both, as the compiler does
today, and align the two sentences. Blocks step 6, for the wording only.

**Q13. Showing an owned binding.** Item 3 lists "to be shown" only for
borrows, so `"{r}"` on the binding itself is an error. The plan follows
the text [E0684] and suggests `r.use { h -> "{h}" }`. *Recommend:*
confirm. Blocks nothing.
