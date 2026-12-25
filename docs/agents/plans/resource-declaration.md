# Plan: resource-declaration

Status: **approved by the maintainer on 2026-12-24, not blocked.** The
rebuilt walk, the codes E0681 to E0686 and all nine steps are approved;
the open questions are answered (rulings 18 and 20 to 26, table at the
end). Updated on 2026-12-25 for these rulings, which add step 2a. The
rulings leave eight smaller questions, N1 to N8, also at the end. Each
holds up only the rows it names, never a whole step.

Written from reading. Nothing was built for this plan: what the programs
of the fifth review do is the requester's report on a build of `2659e4d`,
and the cause of the crash in step 1 is read from the code. Where the text
says "checked", a snippet was given to the `check` tool of the `crag`
server on 2026-12-25.

## Task

Bring the compiler in line with the revised Chapter 23 (live
Specification, revision 1005) and settle the fifth architect review of
`resource-forms` (implemented to `2659e4d`). A resource type gets its own
declaration, `resource Name(…) is Form`, and carries the marker
`Resource`. The body checker is rebuilt around one positional check and
one release walk that refuses by default. Rulings 16 to 26 are built. A
crash of signal handlers in group tasks, which has nothing to do with
resources, is fixed first.

Milestone: M8, as a prerequisite of the Store (Plan §11.11.7). The
Implementation Plan has no component for Chapter 23.

The bundled `crates/crag-knowledge/knowledge/spec.md` was exported on
2026-12-25 and is current; the quotes below are from it. **They are the
authority for every step.** Where an older plan, ruling or test comment
disagrees, the quotes win.

## Spec refs

**§23.1**
- Item 2: "`type` declares a value type and `resource` declares a
  resource type (§23.2); no type is both. A union with a resource member
  follows the rules of a resource type. A `type` alias may name such a
  union; it is only another name for it and follows the same rules. No
  other value type has a resource type as a parent, field or type
  argument; only `Ext[T]` and function types may mention one. Every
  resource type carries the marker `Resource` (§3.11). A type parameter
  stands for value types only, unless it is required to be a resource, by
  `where T is Resource` or by a resource form as its bound, or it appears
  in the signature only as the `T` of `Ext[T]`, which fits any type. An
  ordinary form is never asked of a resource type, except that a borrow
  can be shown (`Show`), directly or by interpolation, also in a generic
  function that requires `T is Resource` beside the bound `Show`."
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
  parents, if any, are resource types. A borrow of it may be given where a
  parent is expected, but an owned resource keeps its exact type: it is
  not bound or returned as its parent, because the parent's consume
  functions would leave the rest unreleased. Its module defines every
  function of its forms, except the derived `close` of `Closable`
  (§23.5.4)."
- Rule 8: "The automatic forms that compare or copy values, such as `Eq`,
  are switched off for it (§3.11). `Show` stays, because showing a borrow
  only reads it. `Hash` is switched off too: the content of a resource
  can't be hashed safely and repeatably, so all it could give is a hash of
  the internal handle."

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
  the resources that it leaves open go to their `Dispose` handlers. A
  resource that the handler itself binds is released in the handler like
  any other."
- Rule 2: "After a consume call the binding is dead, and any later use is
  a compile error. A consume call or a move inside a loop, on a binding
  declared outside it, is a compile error."
- Rule 3: "A resource is consumed within its scope, and a block nested in
  it (an `if` or `else`, a `case` arm, the right operand of `and` or `or`,
  an inner block) is part of that scope. Only the paths count: each path
  consumes the resource exactly once (rule 1). If one arm consumes it and
  another arm that continues does not, that is a compile error, reported
  once, that names both arms."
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
  the resource already gone. A refused consume call or move, whichever
  rule refuses it, still counts as the release for further checking, so
  one mistake gives one error."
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
  given for a type parameter that is not required to be a resource (§23.1,
  item 2), or asked of an ordinary form other than `Show`."
- "Paths that join with the binding in different states. The message names
  both: the arm that releases it and the one that does not."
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

**Other chapters**
- §3.11, table: "`Resource` | A resource type (Chapter 23): declared with
  `resource`, whichever resource form it names, or a union with such a
  member. Always inferred and never written in the `is` clause of a
  declaration; required of a type parameter with `where T is Resource`."
- §4.2: "Whether a type argument carries a marker is decided from its type
  alone, whether the marker is inferred or declared. A type parameter
  carries what its own requirements say; a marker they neither require nor
  exclude is not known, and a requirement on it is not met."
- §9.6: "`Ext[T]` itself fits any type. There is one `use` with a closure
  for `T is Resource` and one for `T is not Resource`; the other access
  functions of an `ext` require `T is not Resource`. A generic function
  that says neither can therefore take the binding and pass it on, but not
  access it."
- §3.13.3: "Ref types are invariant." Appendix B.3 lists `Ext[T]` among
  the "Compiler-owned ref types".
- §23.8 item 1: "The only calls made on the binding itself are consume
  calls and calls of functions that take an Ext[T]."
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
   type parameter required to be a resource (step 2a).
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
   - A refused release settles the binding (ruling 25): the walk goes on
     without asking for another release. How far that goes is N2.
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
their set of codes; "Changed test expectations" lists the ones known now.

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
| E0676 | **Stays**: a resource given for a type parameter that stands for value types only, or asked of an ordinary form. More parameters take a resource now: one with `where T is Resource`, and one that appears only as the `T` of `Ext[T]`. `Show` is exempt beside the marker. Its failing example, `fn count[T](c: Ext[T])`, becomes a correct program and is replaced by `fn count[T](x: T)`; the title ("no resource form bounds") and the text change with it (step 2a) |
| E0507 | Same rule (§4.2), now for `Resource` too: `where T is Resource` given a value type, `where T is not Resource` given a resource, and an access to an `Ext[T]` whose `T` says neither (step 2a) |
| E0665 | Same rule. The message names the construct, and guards join |
| E0664 | Same rule. Joined by capturing a dead holder, and by a release in what a trap handler covers |
| E0661 | Same family: what a resource never converts to. Joined by an owned resource bound or returned as its parent (ruling 22, step 5). The sentence of the entry that a resource "fits its own type and its resource parents" is limited to borrows |
| E0660, E0662, E0663, E0666, E0667, E0670–E0675, E0677, E0679, E0680 | Meaning unchanged; examples migrated, messages in step 9 |

None merges with another. New codes, approved with this plan (the second
half of E0681 came later and is N7):

| Code | Name | Rule | Step |
|---|---|---|---|
| E0681 | ResourceDeclaration | A `type` that names a resource form, or a `resource` that names none (§23.2 rule 2). Also the marker `Resource`, plain or negated, in the `is` clause of a declaration (§3.11), since the declaration is what makes a type a resource (step 2a) | 2 |
| E0682 | ResourceModifier | `opaque` or `distinct` on a `resource` (§23.2 rule 3) | 2 |
| E0683 | ResourceInValueType | A resource type as a parent, field or type argument of a value type (§23.1 item 2) | 3 |
| E0684 | ResourcePosition | Any other expression of a resource type outside the positions of §23.1 item 3 | 5 |
| E0685 | ConsumeFunctionValue | A consume function used as a value (§23.3.4 rule 7); today reported as E0666, whose rule is another one | 5 |
| E0686 | GroupHoldsResource | A task, or a handler covering its start, that holds a resource not bound outside the group (§23.3.4 rule 4) | 8 |

## Steps

Each step is tested, implemented and reviewed on its own, in this order.
Step 1 can go at any time and is being implemented. Step 2a came with
ruling 20; the other steps keep their numbers.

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

### Step 2a. The marker `Resource` (ruling 20)

Its own step, between 2 and 3: it needs the declaration of step 2, and
step 3's rule on `Show` needs the marker.

*How markers work today.*
- `hir::Marker` (`hir.rs:781`) lists them, `from_name` resolves the word
  after `is` in a `where` clause (`lower.rs:360`, :2071), and
  `generic::requirement` (:411) lowers it to a `MarkerBound` in `Bounds`.
- `marker::carries` (:666) decides from the type alone and answers yes, no
  or not known. For a type parameter it asks `param_marker` (:648).
  `generic::check_marker` (:588) turns "no" and "not known" into E0507.
  `instantiate_at` (:847) calls it for every generic call.
- Two overloads that require a marker and its absence are
  `Specificity::Disjoint` (`overload.rs:186-208`), so declaring both is no
  error. The test is `infer.rs:2100`.

*A bug to fix first.* A call of such a pair is ambiguous when the closure
settles one of the type parameters. Checked:

```crag
fn act2[T, U](x: T, f: (T) -> U) -> U where T is Secret { f(x) }
fn act2[T, U](x: T, f: (T) -> U) -> U where T is not Secret { f(x) }
fn g() -> Int { act2(1, { v -> v + 1 }) }   // E0305: fits 2 functions
```

`bounds_hold` (`infer/select.rs:483-508`) checks nothing while any type
argument is open, here `U`. This is the shape of the two `use`, so without
the fix every `n.use { … }` on an `ext` becomes E0305. *Fix:* the marker
requirements of the type arguments that are known are checked even when
others are open. This is right by §4.2 for every marker.

*The marker.*
- `Marker::Resource` in `hir.rs`; the list in the message of E0517
  (`result.rs:1129`) gets it.
- `carries`: yes when a member of the type is a resource type, so **a
  union with a resource member carries it**, also through an alias. No for
  every other type, `Ext[Res]` and `(Res) -> Int` included: they mention a
  resource and are none.
- A resource form as a bound implies it: `generic::bounds` adds the
  `MarkerBound` for the parameters it already collects at :668-676.
- `resource_type` (:211) is true for a parameter that carries the marker;
  it no longer follows from `forms_of` being non-empty. `refuse_ordinary`
  (:957) gets the marked parameters as well.
- A parameter with the marker alone has no known consume function. An
  `ext x = mk()` of it can only end in E0663, whose message then says to
  bound it by a resource form.
- `is Resource` and `is not Resource` on a declaration are E0681 (N7). Today
  any unknown name in an `is` clause is accepted silently (checked:
  `type Bogus(n: Int) is Nonsense`), so this needs a check of its own in
  `resource_errors`. The silence about other names is a separate matter.

*What a type parameter stands for.* One query in `resource.rs`,
`param_kind`, with three answers that every later step uses:

| Kind | When | Takes |
|---|---|---|
| `Resource` | it carries the marker, by `where` or by a form | resource types only |
| `Either` | no requirement, and it appears in the signature only as the `T` of `Ext[T]` | any type |
| `Value` | all others, also with `T is not Resource` | value types only |

- `type_arguments_of` (:1347) uses it in place of `bounding_forms` and the
  exemption of `use_with_closure`: a resource, or a type argument that is
  itself an `Either`, given for a `Value` is E0676. So `fn f[T](c: Ext[T])
  { through(c) }` is refused in `f` when `through` returns its `T`.
- `carries` answers "not known" for an `Either`. For an unmarked `Value`
  see N1.
- In a body, an `Ext[T]` with an `Either` is treated as a cell that holds
  a resource by the positional check, the holders and the group rule
  (steps 5, 7, 8). Otherwise `fn bg[T](g: Group, c: Ext[T], f: (Ext[T]) ->
  ())` would start a task over the caller's resource. No value of `T` can
  come up in such a body.

*`std/core.crag:582-586`.*

```crag
pub fn use[T](r: Ext[T]) -> T where T is not Resource
pub fn use[T, U](r: Ext[T], f: (T) -> U) -> U where T is Resource
pub fn use[T, U](r: Ext[T], f: (T) -> U) -> U where T is not Resource
pub fn update[T, R](r: Ext[T], f: (T) -> R) -> () | Errs[R] where T is not Resource
pub fn swap[T](r: Ext[T], new: T) -> T where T is not Resource
pub fn empty[T](r: Ext[Option[T]]) -> Option[T] where T is not Resource
```

- `ref` and `dur` keep their signatures: there `T` appears outside
  `Ext[T]`, so it stands for value types anyway.
- The effect walk (`effect.rs:287`) and the MIR (`cell.rs:158`) recognise
  the access functions by name and number of parameters, so both `use` run
  as today.
- `use_with_closure` loses its role as the exemption of E0676.
  `access_refused` stays: on a resource binding, `r.use()`, `update`,
  `swap` and `empty` keep E0675, which names the way out. E0507 comes only
  where `T` is an `Either`. That needs a case in `resolve`
  (`call.rs:445`): when only the marker keeps the candidates from fitting,
  it is E0507 with the text "say `where T is Resource` or `where T is not
  Resource`" and not E0303.

*`Ext` is covariant today, a bug.* `relate.rs:150` leaves `Ext` out of the
invariant types. Checked: an `Ext[Int]` is accepted for `Ext[Int | Str]`,
and the callee then writes a `Str` into it; for `Ref` the same program is
E0301. §3.13.3 settles it. `Builtin::Ext` joins the list. Whether a
resource is an exception is N3.

*What breaks.* `std/`, `examples/` and `tests/spec/` have no function over
a generic `Ext[T]` beside the prelude's own. The functions of the test
table that access one write `T: Closable`, which implies the marker. So
two places change:
- `refused/generic_cell_handed_out` and `resources.rs:736`, `fn through[T](c:
  Ext[T]) -> T { use(c) }`: see "Changed test expectations";
- the failing example of E0676.

The small preludes in `crag-types/tests/infer.rs:54-64` and
`crag-backend/tests/run.rs:85-90` know no resources and can stay.

*Files.* `crag-hir`: `hir.rs`. `crag-types`: `marker.rs`, `generic.rs`,
`resource.rs`, `relate.rs`, `result.rs`, `infer/select.rs`,
`infer/call.rs`, `infer/resource.rs`. `std/core.crag`. `crag-diag`: E0507,
E0517, E0676, E0681.

*Tests.*
- `infer.rs`: the three lines above give no error; the same pair with a
  named and with a plain function as the argument; `Ext` invariant, as
  `Ref` is.
- Accepted rows: `twice[T]` with `where T is Resource` and `c.use(f)`,
  called with a resource; the same with `T: Closable` and no marker; the
  unmarked `pass[T](c: Ext[T], f: (Ext[T]) -> ())` called with a resource
  and with a plain `ext n = 0`; an unmarked function that calls another;
  one function each for `T is Resource` and `T is not Resource` under one
  name; `where T is Resource` given a union with a resource member.
- Refused rows: `c.use(f)`, `c.use()`, `c.update`, `c.swap` and `c.empty()`
  with an unmarked `T` [E0507]; `where T is Resource` given `Int` and
  given `Ext[Res]` [E0507]; `where T is not Resource` given `Res` and
  given `Res | MakeError` [E0507]; an unmarked `T` that also appears as `x:
  T`, as a result, in `List[T]` and in `f: (T) -> ()`, given `Res`
  [E0676]; an unmarked `T` passed on to such a function [E0676]; `type
  X(n: Int) is Resource`, `is not Resource`, and `resource … is {
  Closable, Resource }` [E0681]; an unmarked `Ext[T]` returned [E0603].
- Run: `ext n = 0` with `update`, `use { … }` and `use()` as before
  (§9.3), also in `tests/spec/ch23/resources.crag` beside a resource.

### Step 3. Rules on types (§23.1 item 2)

- E0683 for `type Sub(..Res)`, `type Box(r: Res)`, `(r: Res)`,
  `List[Res]`, `Ref[Res]`, `Lazy[Res]`, wherever the type is written or
  inferred. An inferred one is reported only when nothing else is reported
  at that expression, so `[p]` stays E0661 alone. `Ext[Res]` and function
  types stay allowed. For a named type, the message says to declare it
  with `resource` and names the field (§23.5.4).
- A union with a resource member follows the rules of a resource type
  everywhere. `resource_members` does this for most queries; the step goes
  through those that test the plain type only.
- **Aliases** (ruling 23). `type Opened = File | OpenError` is neither
  E0681 nor E0683, and neither is `type F = File`. E0681 asks for a
  resource form in the `is` clause, and E0683 looks at parents, fields and
  type arguments, not at the target of an alias. A generic alias is judged
  by what it stands for: `type Or[T] = T | OpenError` given `File` is
  allowed, `type Many[T] = List[T]` given `File` is E0683.
- **`Show`** (ruling 21). `show(h)`, `h.show()` and `"{h}"` on a borrow are
  allowed. `ordinary_of_resource` (`generic.rs:926`) lets the prelude's
  form `Show` pass when its argument is itself a resource type, or a type
  parameter with the marker; `Show[List[Res]]` stays E0676. `[T: Show]`
  without the marker takes no resource (E0676).
- Because `Show` is let through, *what fills it* must be checked: only the
  prelude's derived `show`, or a function whose parameter takes a resource
  (`show(r: Res)`, or a generic one of kind `Resource`). A caller's own
  `fn show[U](x: U)` would get the borrow as a plain value, the hole that
  ruling 13 closed. It is E0676.
- As for every opaque type, the derived `show` is not available outside
  the module of the resource (`derive.rs:288`). A resource that others
  show defines its own `show`.
- **`Hash`** joins `Eq` and `Ordered` in `derive.rs:259` (ruling 21).
  `h.hash()` is E0303, as `==` is. A `hash(r: Res)` that the module
  defines itself is an ordinary borrowing function, but `[T: Hash]` takes
  no resource (E0676).
- *Files:* `crag-types`: `resource.rs`, `generic.rs`, `derive.rs`,
  `relate.rs`.
- *Tests.* One row for each form of E0683 above. A borrow shown in all
  three ways, run, prints the derived text. `fn logUse[T: Show](c: Ext[T])
  -> () where T is Resource` called with a resource, run. The same without
  the marker, `Show[List[Res]]`, and a generic `show` of the caller as
  filler [E0676]. `h.hash()` [E0303]; `[T: Hash]` with the marker given a
  resource [E0676]. An alias of a union with a resource member as an
  acquirer's result, with `ext … else`, accepted; under `let` [E0660]; as
  a field [E0683]. A union parameter released, stored and returned.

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
- **Owned keeps its exact type** (ruling 22) [E0661, as another case of
  `ErrorKind::ResourceWidened`]. Two places:
  - In flight: the resource member of an acquirer call or a constructor
    must itself be a member of the type that takes it, the annotation of
    the `ext` or the result of the acquirer. Checked at the call itself,
    so it holds in the arms of `if` and `case`, after `return`, and where
    an inferred result absorbs `Sub` into `Res` (§3.6.1). With `else`,
    `ext_bind` (`infer/stmt.rs:303`) compares the resource member with the
    annotation before it refines.
  - Function types: a `() -> Sub` does not fit a `() -> Res`, though §3.13.3
    lets results widen, because calling it would return a `Sub` as its
    parent. `relate::subtype` (:173) and the results that `generic::fill`
    compares ask that the resource members are equal. Parameters stay as
    they are: `(Res) -> Int` fits `(Sub) -> Int`, a borrow.
- *Tests, refused* [E0661]: `ext p: Res = sub()`, also with `else`;
  `sub()` and `Sub(…)` as the result of an acquirer of `Res`, as the tail,
  after `return`, in one arm; an inferred result over `sub()` and
  `fresh()`; `let mk: () -> Res = sub`. *Accepted:* `read(s)` with a
  borrow of `Sub`; `(Res) -> Int` given for `(Sub) -> Int`; `T: Closable`
  given `Sub`, released by its own `close` (run).
- *Tests, refused* [E0684 unless noted]: the owned binding as the value of
  `let`, `var` and `ref`, as a list element, a record field, an operand,
  the subject of `case`, in `"{r}"` (Q13; the message suggests `r.use { h
  -> "{h}" }`), as a statement; an `Ext[R]` parameter in the same places,
  and an `Ext[T]` with an unmarked `T`; a borrow as an operand, a statement, a
  loop's iterable; a consume function as a value [E0685]; an acquirer call
  as the subject of `case` and `is` [E0662].
- *Tests, accepted:* every position of item 3 once, among them a field
  read, `case` and `is` on a borrow, both ways of showing, an `Ext[T]`
  argument in both call forms, the result of a closure and of a local
  function of acquirer type, after `return` too.

### Step 6. The release walk (rulings 16, 17, 19, 24 to 26)

- Built as in "Design", item 2. Ruling 16 is the guard barrier [E0665],
  ruling 17 the trap cover [E0664]. Ruling 19 is right as built.
- **A trap handler's own resource** (ruling 24) is released in the handler
  on every path, `return` included [E0663]. By reading this is so today:
  the handler's body is a frame of its own, and `leave` (:951) asks for
  what is bound in the frame.
- **One mistake, one error** (ruling 25). `release` (:1393) changes the
  state only for a release under a handler; after E0665 and E0670 the
  binding stays live, and E0663 follows. Now every refused release of a
  binding changes it. The plan sets `State::Unknown`, which reports
  nothing more about that binding: no E0663, no E0667 where paths join, no
  E0664 for a later use or release. The text can also be read as setting
  `Released`; that is N2.
- A refused release of a *borrow* (E0666) settles nothing: the call names
  the borrow and not the binding, and the owner still releases.
- **Both arms** (ruling 26). `join` (:879) already lists the arms that
  release and those that do not; the test asserts both.
- *Tests, one error:* each refused release below exactly once and without
  a release by the owner, the program of the question among them, `for i
  in 1..3 { r.close() }` [E0670]; a refused release in one arm of an `if`
  [no E0667].
- *Tests, ruling 24:* a resource bound in a trap handler, with a `return`
  before its release [E0663], the program of the question; the same with
  the release [accepted].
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

Done: `crates/crag-knowledge/knowledge/spec.md` was exported again on
2026-12-25. If an answer to N1 to N8 changes the text, it is exported once
more, as a commit of its own. `crag-driver/tests/mcp.rs`,
`diagnostic_codes.rs` and the unit tests of `crag-knowledge` read it.

## Changed test expectations

Rows are in `crates/crag-driver/tests/resources/refused/`. The migration
to `resource` (step 2) is not repeated here; it changes programs, and of
the codes only that of `declare_not_nominal` (E0669 to E0681).

**Ruling 25**, step 6. These rows release a second time in the owner's
scope, which the old text asked for. Column A is the plan (`Unknown`),
column B the other reading of N2 (`Released`).

| Row | Today | A | B, program unchanged |
|---|---|---|---|
| `release_in_closure` | E0665 | E0665 | E0665, E0664 |
| `release_in_called_closure` | E0665 | E0665 | E0665, E0664 |
| `release_in_group_task` | E0665 | E0665 | E0665, E0664 |
| `release_in_loop` | E0670 | E0670 | E0670, E0664 |
| `release_in_atomic_block` | E0665, E0601 | the same, or E0665 (N8) | with E0664 |
| `release_in_update_closure` | E0665, E0601 | the same, or E0665 (N8) | with E0664 |

In A no code changes. In both, the comments that say why the owner
releases again are out of date, and each row gets a twin without that
release. The twin gives E0663 as well today, and only the code of column A
afterwards.

| Test in `resources.rs` | Change |
|---|---|
| :481, a release in a loop | reports E0670 and E0663 today, and asserts only that E0670 is there. Becomes "exactly E0670" |
| :491, a release outside the owner's scope (four programs) | the same with E0665 and E0663. Becomes "exactly E0665", for `atomic` and `update` as N8 says |
| :430, a release on one arm only | asserts `else`. Asserts both arms (ruling 26) |

The rows and tests about handlers (`handler_*`, :1347) keep E0664: there
the refused release counts already.

**Ruling 20**, step 2a.

| Where | Today | Then |
|---|---|---|
| `generic_cell_handed_out` | E0676 | E0676 with the recommendation of N1, else E0676 and E0507 |
| `resources.rs:736` | contains E0676 | unchanged, comment cites the new text |
| E0676, failing example | reports E0676 | no longer an error, replaced |

The other `generic_*` and `bound_*` rows keep E0676. Their `T` is the type
of a value parameter, a result or a closure's parameter, or has an
ordinary or named bound (for `bound_named_type` see N5). Comments that
quote ruling 1 or 11 cite §23.1 item 2 instead.

**Ruling 22**: no row binds or returns a subtype as its parent, so none
changes. **Ruling 21**: none asks for `Hash`; `bound_form_as_parameter_type`
(`x: Show`, no marker) keeps E0676.

**Steps 3 and 5**, found while updating:

| Where | Today | Then | Why |
|---|---|---|---|
| `ordinary_form_asked_of_list_of_resource` | E0676 | E0676, E0683 | `List[Res]` is written in a signature |
| `bounded_stores_borrow` | E0661 | E0661, E0683 | the result type is `List[T]` with `T: Closable` |
| `resources.rs:1264`, exactly E0676 | E0676 | E0676, E0683 | `hold` returns `List[Res]` |
| `after_release_cell_alias` | E0664 | E0684 | `let c = r` names the binding out of position |

## Files to touch

Per step above. Crates: `crag-abi` (a doc comment), `crag-diag` (entries),
`crag-runtime`, `crag-syntax`, `crag-fmt`, `crag-hir`, `crag-types`,
`crag-driver`; `std/core.crag` (step 2a) and `std/resource.crag` (a
comment). `crag-mir` and
`crag-backend` are not expected to change. **No new crate and no new
edge** in `xtask/layers.toml`.

## Existing code to reuse

- `Parser::at_word` (`crag-syntax/src/parser.rs:161`), `form_fn`
  (`grammar/mod.rs:355`), and the "last identifier is the name" rule of
  `crag-hir/src/items.rs:349`.
- `resource_members`, `contains_resource`, `consume_functions`,
  `declared_forms`, `fills_own` in `crag-types/src/resource.rs:73-552`.
- `join`, `exit`, `leave`, `reached`, `rehearse` in the same file, and
  `State::Unknown` (:705) for a refused release.
- `marker::carries` and `param_marker` (`marker.rs:648-713`),
  `check_marker` (`generic.rs:588`), `contradicts` (`overload.rs:186`) for
  the marker.
- `Escapes::captures` (`escape.rs`) for what a closure names.
- `rc::retain` (`rc.rs:141`) and `rc::drop_box` (:175) for step 1.
- The table `crates/crag-driver/tests/resources/{refused,accepted}` and
  the helpers in `resources.rs:82-180`.

## New public APIs

- `crag_syntax`: the node kind `ResourceDecl`.
- `crag_hir::TypeDecl::resource: bool`: "Whether it is declared with
  `resource` (§23.2); it is then opaque as well."
- `crag_hir::LowerError::ResourceModifier { modifier, range }`.
- `crag_hir::Marker::Resource`: "A resource type, or a union with one
  (§3.11). Inferred, never declared."
- `crag_diag`: six constants, from the entries E0681 to E0686.
- Inside `crag-types` only (`pub(crate)`): `ParamKind { Value, Resource,
  Either }` and `param_kind(db, program, owner, index)`, "What a type
  parameter stands for (§23.1 item 2)"; `Place`, the positions of §23.1
  item 3; and `Barrier { kind: BarrierKind, base: usize }`, "Code that may
  run zero times, several times or after the owner: a release of a binding
  below `base` is refused in it (§23.3.4)."

The implementer logs in `docs/agents/decisions.md`: the barrier model, the
group rule, the codes, the ownership of inherited handlers, the three
kinds of type parameter, E0661 for ruling 22 and E0681 for a written
`is Resource`.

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

### Answered

| Question | Answer | Ruling | Step |
|---|---|---|---|
| Q1 Calls on the binding | Consume calls and calls of functions that take an `Ext[T]`; §23.8 item 1 is aligned | with 20 to 26 | 5 |
| Q2 Code for a cycle of parents | **Open**, blocks nothing. The compiler reports the provisional E0901. Recommended: a code of its own, as aliases have with E0410, in a separate task | – | – |
| Q3 Group given as a parameter | Nothing counts as bound outside | 18, confirmed | 8 |
| Q4 The `T` of `Ext[T]` | The marker `Resource`; `Ext[T]` fits any type, `use` decides | 20 | 2a |
| Q5 `Hash`, and `Show` as a bound | `Hash` is off; `Show` may stand beside `T is Resource` | 21 | 3 |
| Q6 Owned subtype as its parent | No; a borrow fits the parent | 22 | 5 |
| Q7 Alias of a union with a resource member | Allowed, as a mere name | 23 | 3 |
| Q8 Moves | A plan of their own after step 6; an error until then | as recommended, not separately confirmed | – |
| Q9 A trap handler's own resource | Released in the handler | 24 | 6 |
| Q10 `break` and `continue` | Checked when they exist | as recommended, not separately confirmed | – |
| Q11 Which refused releases count | All: one mistake, one error | 25 | 6 |
| Q12 Which arm the message names | Both | 26 | 6, 9 |
| Q13 Showing the owned binding | An error [E0684]; the way out is `use` | as recommended, not separately confirmed | 5 |

### New

From the updated text. Each has a recommendation; none is decided here.
Until an answer comes, the rows a question names are left out.

**N1. Access to an `ext` in a function whose `T` is a value type anyway.**
`fn f[T](x: T) -> T { ext n = x; n.use() }` says nothing about the marker.
§23.1 item 2: such a `T` "stands for value types only". §4.2: "a marker
they neither require nor exclude is not known, and a requirement on it is
not met", and §9.6: "A generic function that says neither can therefore
take the binding and pass it on, but not access it." By the first, `T is
not Resource` holds; by the other two, `n.use()` is E0507. *Recommend:* it
holds, because the signature already excludes resources; §4.2 would get
half a sentence. Only an unmarked `T` that appears just in `Ext[T]` is
"not known". Otherwise correct generic code that has no resource in sight
must name the marker. Rows: `generic_cell_handed_out` [E0676, or E0676 and
E0507], and the program above.

**N2. A later release by the owner after a refused one.** §23.3.4 rule 4:
"A refused consume call or move, whichever rule refuses it, still counts
as the release for further checking, so one mistake gives one error." Rule
2: "After a consume call the binding is dead, and any later use is a
compile error." Taken literally, a correct `r.close()` after a refused one
is E0664, a second error for one mistake. *Recommend:* after a refused
release the compiler reports nothing more about that binding. Rows: the
six in the first table of "Changed test expectations", with both results.

**N3. `Ext[Sub]` for a parameter `Ext[Res]`.** §3.13.3: "Ref types are
invariant." §23.2 rule 3: "A borrow of it may be given where a parent is
expected, but an owned resource keeps its exact type". The binding itself
is neither a borrow nor bound again. *Recommend:* no exception,
`Ext[Sub]` does not fit. The way out is `[T: Closable]` or a borrowing
parameter `Res`. Row: that call [E0301, as for `Ref`].

**N4. The marker required by a generic type.** §4.2 lets a type have
`where` requirements, and §23.1 item 2 says that no value type has a
resource type "as a parent, field or type argument". So nothing can be
given for the `T` of `type Box[T](x: T) where T is Resource`. The item
also speaks of a "signature", which a type declaration does not have.
*Recommend:* `where T is Resource` and a resource form as a bound are
allowed on a `resource` only, as `Pool[T: Closable]` (§23.5.3), and are
E0683 on a `type`. An unmarked `T` of any type declaration stands for
value types only, `Ext` itself excepted. Rows: one of each.

**N5. A named resource type as a bound.** §4.2: "`[S: Shape]` admits
`Shape` and every type that spreads it". §23.1 item 2 lets a parameter
take a resource only "by `where T is Resource` or by a resource form as
its bound". *Recommend:* `[T: Res]` alone stays E0676, and `[T: Res] where
T is Resource` is allowed, which loosens ruling 11 ("resource forms
only"). Rows: `bound_named_type` stays; the second form is new.

**N6. `typeInfo[Res]`.** §18.4: "`typeInfo[T]` is a `Solid` descriptor of
`T`: its name, […] markers, conditions". By §23.1 item 2 its `T` would
stand for value types only, so the marker `Resource` could never show in a
descriptor. *Recommend:* allow it, as it receives no value of `T`, and say
so in §18.4. `typeInfo` is not implemented, so this blocks nothing.

**N7. The code for a written `is Resource`.** §3.11: "Always inferred and
never written in the `is` clause of a declaration". No code was approved
for it. The plan puts it under E0681, whose approved meaning is narrower.
*Recommend:* confirm. The alternative is a code of its own, E0687. Rows:
the three with `is Resource` and `is not Resource` in step 2a.

**N8. A release in `atomic` or an update closure.** §23.6: "A resource
cannot be used in an `is Pure` function, an `atomic` block or an update
closure" [E0601]; §23.3.4 rule 4 refuses the release there as well
[E0665], and ends "so one mistake gives one error". Today both are
reported. *Recommend:* only E0665 for a release; E0601 stays for every
other use. Rows: `release_in_atomic_block`, `release_in_update_closure`,
and two programs of `resources.rs:491`.

Wording only, no question: §23.6 still says "the opaque type that wraps
one declares the form, as `Db` above does". It should say "the resource
type".
