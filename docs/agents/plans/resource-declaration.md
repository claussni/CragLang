# Plan: resource-declaration

Status: **not blocked.** The rebuilt walk, the codes E0683 to E0686 and
steps 1 to 9 were approved on 2026-12-24. Updated on 2026-12-25 for
rulings 27 to 30, which drop the `resource` keyword. New since the
approval, for the maintainer to confirm: the content of step 2, and step
10. The questions P1 to P6 at the end hold up only the rows they name,
never a whole step.

Written from reading. Nothing was built for this plan: what the programs
of the fifth review do is the requester's report on a build of `2659e4d`,
and the cause of the crash in step 1 is read from the code. Where the text
says "checked", a snippet was given to the `check` tool of the `crag`
server on 2026-12-25.

## Task

Bring the compiler in line with the revised Chapter 23 (live
Specification, revision 1045) and settle the fifth architect review of
`resource-forms` (implemented to `2659e4d`). A type is a resource type
when its `is` clause names a resource form, and it then carries the
inferred marker `Resource`. The body checker is rebuilt around one
positional check and one release walk that refuses by default. Rulings 16
to 30 are built. A crash of signal handlers in group tasks, which has
nothing to do with resources, is fixed first.

Milestone: M8, as a prerequisite of the Store (Plan §11.11.7). The
Implementation Plan has no component for Chapter 23.

The bundled `crates/crag-knowledge/knowledge/spec.md` was exported on
2026-12-25 and is current; the quotes below are from it. **They are the
authority for every step.** Where an older plan, ruling or test comment
disagrees, the quotes win.

## Spec refs

**§23.1**
- Item 2: "A type is a resource type when it names a resource form in its
  `is` clause (§23.2); every other type is a value type. No keyword
  separates them: the compiler infers the marker `Resource` (§3.11) for
  every resource type, and editors show it (§20.8.6). A union with a
  resource member follows the rules of a resource type. A `type` alias may
  name such a union; it is only another name for it and follows the same
  rules. A type with a resource as a parent or field is itself a resource
  type and must name a form (§23.5.4), so no value type contains one. As a
  type argument only `Ext[T]`, function types and other resource types
  take one. A type parameter stands for value types only, unless it is
  required to be a resource, by `where T is Resource` or by a resource
  form as its bound, or it appears in the signature only as the `T` of
  `Ext[T]`, which fits any type. A type parameter that stands for value
  types only counts as `not Resource` without saying so. A resource type
  may itself be a bound, as in `[T: Conn]`, beside `where T is Resource`.
  An ordinary form is never asked of a resource type, except that a borrow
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
- Item 6: "Nothing in this chapter applies to a type unless it names a
  resource form or is a union with a resource member."

**§23.2**
- Rule 2: "A resource form is nominal. A type fits it only by naming it
  with `is`; defining the functions is not enough […]. From the form the
  compiler infers the marker `Resource`."
- Rule 3: "A resource type must be `opaque` or `distinct`, since a type
  with structural identity could merge with a same-shaped declaration. Its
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
- "A type with a resource field or parent that names no resource form; a
  resource type that is neither `opaque` nor `distinct`, that does not
  define all functions of its forms (except a derived close, §23.5.4), or
  that has a parent which is no resource type."

**§23.5**
- §23.5.3: "`pub opaque type Pool[T: Closable](handle: RuntimePool) is
  Closable`" and "`close[T: Closable](p: Pool[T]) -> () | CloseError`".
- §23.5.4: "A type with a resource field is itself a resource type. It
  must be nominal and must name a resource form, and it is a compile error
  that names the field otherwise."

**Other chapters**
- §3.11, table: "`Resource` | A resource type (Chapter 23): one that names
  a resource form, whichever it is, or a union with such a member. Always
  inferred and never written in the `is` clause of a declaration; required
  of a type parameter with `where T is Resource`."
- §20.8.6: "**Resource hints.** A type that is a resource (Chapter 23)
  shows the inferred marker `Resource` as a hint after its name in the
  declaration. Wherever the name of a resource type appears, in signatures
  and bindings too, its semantic token carries the modifier `resource`, so
  an editor can set it apart, and hover lists the marker with the consume
  functions of its forms."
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
- §3.9: "`opaque` implies `distinct`: a type that reveals nothing cannot
  merge by accident with a same-shaped declaration."
- §3.10, §11.5, §13.3, §15.7, §16.5 and §21.3 write every resource as
  `pub opaque type Name(…) is …`.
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
   - A refused release settles the binding (ruling 25): the walk reports
     nothing more about it.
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
so a new rule gets a new code. The registry ends at E0680. E0681 and
E0682 were planned for the keyword and never released; they stay unused.

| Code | What happens |
|---|---|
| E0669 ResourceTypeNotNominal | **Live, as it is.** Rule, examples and message fit §23.2 rule 3; nothing to change |
| E0668 | Same rule. The fault with generic types is fixed (step 2) |
| E0678 | Same rule. The entry says that a subtype of a resource "is a resource type too"; it adds that the subtype names its own form (step 2) |
| E0676 | **Stays**: a resource given for a type parameter that stands for value types only, or asked of an ordinary form. More parameters take a resource now: one with `where T is Resource`, also beside a resource type as its bound (ruling 30), and one that appears only as the `T` of `Ext[T]`. `Show` is exempt beside the marker. Its failing example, `fn count[T](c: Ext[T])`, becomes a correct program and is replaced by `fn count[T](x: T)`; the title ("no resource form bounds") and the text change with it (step 2a) |
| E0507 | Same rule (§4.2), now for `Resource` too: `where T is Resource` given a value type, `where T is not Resource` given a resource, and an access to an `Ext[T]` whose `T` is not known (step 2a) |
| E0665 | Same rule. The message names the construct, and guards join. It replaces the E0601 of the same call in `atomic` and update closures (step 6) |
| E0664 | Same rule. Joined by capturing a dead holder, and by a release in what a trap handler covers |
| E0661 | Same family: what a resource never converts to. Joined by an owned resource bound or returned as its parent (ruling 22, step 5). The sentence of the entry that a resource "fits its own type and its resource parents" is limited to borrows |
| E0660, E0662, E0663, E0666, E0667, E0670–E0675, E0677, E0679, E0680 | Meaning unchanged; messages in step 9 |

None merges with another. New codes, approved with this plan. After
ruling 27 each still has a rule:

| Code | Name | Rule | Step |
|---|---|---|---|
| E0683 | ResourceInValueType | A resource type as a parent, field or type argument of a type that names no resource form (§23.1 item 2) | 2, 3 |
| E0684 | ResourcePosition | Any other expression of a resource type outside the positions of §23.1 item 3 | 5 |
| E0685 | ConsumeFunctionValue | A consume function used as a value (§23.3.4 rule 7); today reported as E0666, whose rule is another one | 5 |
| E0686 | GroupHoldsResource | A task, or a handler covering its start, that holds a resource not bound outside the group (§23.3.4 rule 4) | 8 |

**E0683, case by case.** No case moves to an existing code. Checked: the
compiler reports nothing today for a parent or field without a form, nor
for `(r: Res)`, `List[Res]` or `Holder[Res]` in a signature.

| Program | Code |
|---|---|
| `opaque type Sub(..Res, m: Int)`, `opaque type Holder(r: Res)`: names no form | E0683. No existing code has this rule: E0668 is about the functions of a form that *is* named, E0669 about the modifier, E0678 about a parent that is *no* resource. Confirm with P1 |
| The same without `opaque` or `distinct` | E0683 alone; its message asks for the modifier and the form |
| `type Holder(r: Res) is Closable` | E0669, as today |
| `(r: Res)`, an anonymous record: can name no form | E0683 |
| `List[Res]`, `Ref[Res]`, `Lazy[Res]`, and `Phantom[Res]` of a declared value type | E0683 |
| `Holder[Res]` for `opaque type Holder[T](x: T) is Closable`: a resource type whose `T` stands for value types | E0676 (P3) |

## Steps

Each step is tested, implemented and reviewed on its own.

| Step | Ready | Needs |
|---|---|---|
| 1 | being implemented | – |
| 2 | **now**, items 2 and 3; item 1 with the answer to P1 | nothing; touches no file of step 1 |
| 2a | after 2 | 2, as both change `resource.rs` |
| 3 | after 2a | the marker |
| 4 to 9 | in this order | the step before |
| 10 | any time after 2a | the marker; holds up nothing |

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

### Step 2. What a resource type declares (ruling 27)

No grammar, HIR or migration: resources are written as today. What is left
are rules of the declaration, in `crag-types/src/resource.rs` and, for
item 2, `infer/resource.rs`.

1. **A form must be named** (§23.1 item 2, §23.5.4) [E0683]. In
   `resource_errors` (:556): a type without a form of its own whose parent
   is a resource type, or that has a field with a resource member, also a
   `T` bounded by a resource form. The message names the parent or field.
   Such a type is reported once, here, and gives no further error of this
   chapter for its values.
2. **Only the type's own forms count** (§23.2 rules 2 and 3).
   `resource_forms` (:112) adds the forms of the parents (ruling 4), and
   `own_function` (:402) accepts the parent's function for them. Checked:
   with `Tls(..Conn, …) is Txn`, where `Conn is Closable`, `t.close()`
   ends an owned `Tls` through its parent's `close`, and `[T: Closable]`
   takes it. Rule 3 says why that is wrong. Both functions stop at the
   type itself, and `binding_call` (`infer/resource.rs:217`) takes a
   consume function only of the resource's own type; `t.close()` is then a
   call that the binding does not offer [E0675], and the bound is not met
   [E0679]. The handling of cycles in `resource_forms` is no longer
   needed. This replaces rulings 4 and 12 where they speak of parents.
3. **Generic resource types** (a fault, checked). `opaque type Box[T](item:
   T) is Closable` with `fn close[T](b: Box[T]) -> () | CloseError` is
   E0668, though §23.5.3 declares `Pool` this way; `Pool[T: Closable]` and
   two parameters fail alike. *Cause:* `defines` (:355) compares the
   function's first parameter with the type by `==`, and the `T` of `close`
   is not the `T` of `Box`. `own_function` has the same fault at `Box[Int]`,
   so `[T: Closable]` does not take it. *Fix:* match the first parameter
   against the type with `generic::bind` (`generic.rs:1275`), as
   `handler::fit` (`handler.rs:409`) does for `on Dispose`, and compare the
   rest with those arguments. The function must take *every* instance of
   the type: when the declaration is checked, a `close(b: Box[Int])`, or a
   `close[T: Closable]` for an unbounded `Box[T]`, is still E0668.

*Diagnostics.* E0683 is added; E0678 gets its half sentence.

*Tests, refused.* A subtype of `Res` that names no form, a type with a
field `r: Res`, one with `r: Res | Int`, one with only `is Immediate`, the
same as a plain `type`, and `type Box[T: Closable](x: T)` [E0683]; `type
Holder(r: Res) is Closable` with its `close` [E0669]; a subtype that names
`Closable` and has no `close` of its own [E0668]; a second form in the
clause whose functions are missing [E0668]; the two programs of item 2,
each with a `t.commit()` at the end [E0675; E0679]; the two functions at
the end of item 3 [E0668].

*Tests, accepted.* A subtype with its own form and `close`, released by it
(run); `Box[T]`, two type parameters, also in another order and with other
names in `close`, and `Guard[T: Closable]`; `Box[Int]` given for `[T:
Closable]` and released (run); a resource type without fields; two modules
with a resource of the same name and shape, each released by its own
`close` (run, §23.2 rule 3; `type_shape`, `crag-hir/src/scope.rs:680`,
keeps nominal types apart already).

*From the reverted commit `3ce4fbd`*, with `opaque type` for `resource`:
the two modules with same-named, same-shaped resources, the resource
parent, the type parameters, the resource without fields, and the second
form without functions. Its tests of the grammar, the formatter, E0681 and
E0682 are not taken over. The planner has no `git` and names these from
the requester's list; test-author checks their quotes against §23.2 as it
reads now.

### Step 2a. The marker `Resource` (rulings 20, 28 to 30)

Between 2 and 3: step 3's rule on `Show` needs the marker.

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
- **A resource type as a bound** (ruling 30). `[T: Conn] where T is
  Resource` takes `Conn` and its subtypes: `type_arguments_of` drops the
  refusal by `named_bound` (:173) when `T` has the marker. Without it,
  `[T: Conn]` stays E0676. In the body a borrow of `T` fits `Conn`. `T` has
  no known consume function, since a subtype may name another form (§23.2
  rule 2).
- `is Resource` and `is not Resource` on a declaration are accepted
  silently today, as any unknown name is (checked). §3.11 forbids them;
  the code is P2.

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
- `carries` answers "not known" for an `Either` and "no" for a `Value`
  (ruling 28), so `fn bump[T](x: T, f: (T) -> T) -> T { ext n = x … n.use()
  }` needs no `where` clause.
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
E0301. §3.13.3 settles it. `Builtin::Ext` joins the list. Resources are no
exception (ruling 29): an `Ext[Sub]` does not fit `Ext[Res]`.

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
E0517, E0676.

*Tests.*
- `infer.rs`: the three lines above give no error; the same pair with a
  named and with a plain function as the argument; `Ext` invariant, as
  `Ref` is.
- Accepted rows: `twice[T]` with `where T is Resource` and `c.use(f)`,
  called with a resource; the same with `T: Closable` and no marker; the
  unmarked `pass[T](c: Ext[T], f: (Ext[T]) -> ())` called with a resource
  and with a plain `ext n = 0`; an unmarked function that calls another;
  one function each for `T is Resource` and `T is not Resource` under one
  name; `where T is Resource` given a union with a resource member; `bump`
  above, called with an `Int` (ruling 28); `pump[T: Res](c: Ext[T]) where T
  is Resource`, called with a `Res` and a subtype (ruling 30).
- Refused rows: `c.use(f)`, `c.use()`, `c.update`, `c.swap` and `c.empty()`
  with an unmarked `T` [E0507]; `where T is Resource` given `Int` and
  given `Ext[Res]` [E0507]; `where T is not Resource` given `Res` and
  given `Res | MakeError` [E0507]; an unmarked `T` that also appears as `x:
  T`, as a result, in `List[T]` and in `f: (T) -> ()`, given `Res`
  [E0676]; an unmarked `T` passed on to such a function [E0676]; an
  unmarked `Ext[T]` returned [E0603]; an `Ext[Sub]` for a parameter
  `Ext[Res]` [E0301, ruling 29]; an owned `ext x = mk()` of `T: Res` with
  the marker, never released [E0663].
- Run: `ext n = 0` with `update`, `use { … }` and `use()` as before
  (§9.3), also in `tests/spec/ch23/resources.crag` beside a resource.

### Step 3. Rules on types (§23.1 item 2)

- E0683 beyond declarations, which step 2 covers: `(r: Res)`, `List[Res]`,
  `Ref[Res]`, `Lazy[Res]` and `Phantom[Res]` of a declared value type,
  wherever the type is written or inferred. An inferred one is reported
  only when nothing else is reported at that expression, so `[p]` stays
  E0661 alone. `Ext[Res]` and function types stay allowed.
- A resource type takes a resource argument where its parameter is one:
  `Guard[Res]` for `Guard[T: Closable]`. For an unmarked `T` it is E0676
  (P3), also in a written type, where type arguments are not checked
  today.
- A union with a resource member follows the rules of a resource type
  everywhere. `resource_members` does this for most queries; the step goes
  through those that test the plain type only.
- **Aliases** (ruling 23). `type Opened = File | OpenError` is no error,
  and neither is `type F = File`: E0683 looks at parents, fields and type
  arguments, not at the target of an alias. A generic alias is judged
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
- As for every `opaque` type, the derived `show` is not available outside
  the module of the resource (`derive.rs:288`). A resource that others
  show defines its own `show`. A `distinct` one is shown everywhere.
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
  binding sets `State::Unknown`, which reports nothing more about that
  binding: no E0663, no E0667 where paths join, no E0664 for a later use
  or release.
- **`atomic` and update closures.** A release refused there is E0665
  alone. The effect walk reports E0601 at the same call today; it is
  dropped where the release walk refuses that call. Every other use there
  stays E0601, and so does a release of a resource bound in the block
  itself.
- A refused release of a *borrow* (E0666) settles nothing: the call names
  the borrow and not the binding, and the owner still releases.
- **Both arms** (ruling 26). `join` (:879) already lists the arms that
  release and those that do not; the test asserts both.
- *Tests, one error:* each refused release below exactly once and without
  a release by the owner, and once with a correct one after it, the
  program of the question among them, `for i in 1..3 { r.close() }`
  [E0670]; a refused release in one arm of an `if` [no E0667].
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

### Step 10. Resource types in the language server (ruling 27, §20.8.6)

*Today* (`crates/crag-driver/src/lsp/`; there is no crate of its own).
`initialize` (`server.rs:287-301`) offers hover, definition, references,
highlights, rename, completion, formatting and document symbols. **There
are no inlay hints and no semantic tokens**, for anything. Hover
(`analysis.rs:497`) shows a type's declaration and comment, but no
markers.

- *Hover.* On the name of a resource type: a line with the marker and the
  consume functions, as "`Resource`, ended by `close`". The built-in
  editor uses the same function (`ui/state/editor.rs:202`) and gets it
  too.
- *Hint.* `textDocument/inlayHint`, new: `Resource` after the name in the
  declaration. The other hints of §20.8.6 are not part of this.
- *Semantic tokens.* `textDocument/semanticTokens/full`, new, with the
  token type `type` and the modifier `resource`, for type names only, in
  declarations, signatures and bodies. `references` (`analysis.rs:286`,
  the types at :382) shows how to find them. The editor colours the rest
  as before.
- *API.* `crag-types` exports `consume_functions` (`resource.rs:334`)
  beside `resource_type`.
- *Tests* in `crates/crag-driver/tests/lsp.rs`: the three requests on a
  module with a resource and a value type, the resource also imported from
  another module; the capabilities; no hint and no modifier for the value
  type, nor for one that only defines `close`.

*Milestone.* The language server is M5, and the codebase map calls M0 to
M7 done, so the general hints and tokens of §20.8.6 are open there or
later. The Implementation Plan was not readable for this update. The Store
(M8) needs none of this step, so it should not hold up M8 (P5).

### Beside the steps: `spec.md`

`crates/crag-knowledge/knowledge/spec.md` is current. If an answer to P1
to P6 changes the text, it is exported once more, as a commit of its own.
`crag-driver/tests/mcp.rs`,
`diagnostic_codes.rs` and the unit tests of `crag-knowledge` read it.

## Changed test expectations

Rows are in `crates/crag-driver/tests/resources/refused/`. No program is
migrated: all of them write `opaque type`, and `declare_not_nominal` keeps
E0669.

**Ruling 27**, step 2. A subtype names its own form.

| Where | Today | Then |
|---|---|---|
| `bind_let_of_subtype` | E0660 | E0660; `Sub` gets `is Closable` and its `close`, else it is E0683 |
| `generic_subtype` | E0676 | E0676; the same change |
| `resources.rs:869`, a subtype under `let` | contains E0660 | the same change; the comment cites §23.1 item 2 in place of ruling 4 |
| `resources.rs:1434`, parent cycles | any error | unchanged |
| `of_chapter_23`, `OTHER_CODES` (:1661, :1669) | to E0680; five codes | to E0686; E0301 and E0507 join (step 2a) |

**Ruling 25**, step 6. These rows release a second time in the owner's
scope, which the old text asked for.

| Row | Today | Then |
|---|---|---|
| `release_in_closure`, `release_in_called_closure`, `release_in_group_task` | E0665 | E0665 |
| `release_in_loop` | E0670 | E0670 |
| `release_in_atomic_block`, `release_in_update_closure` | E0665, E0601 | E0665 |

The comments that say why the owner releases again are out of date, and
each row gets a twin without that release. The twin gives E0663 as well
today, and only the code of the last column afterwards.
`effect_atomic_block` is a use, not a release, and keeps E0601.

| Test in `resources.rs` | Change |
|---|---|
| :481, a release in a loop | reports E0670 and E0663 today, and asserts only that E0670 is there. Becomes "exactly E0670" |
| :491, a release outside the owner's scope (four programs) | the same with E0665 and E0663, and E0601 for `atomic` and `update`. Becomes "exactly E0665" for all four |
| :430, a release on one arm only | asserts `else`. Asserts both arms (ruling 26) |

The rows and tests about handlers (`handler_*`, :1347) keep E0664: there
the refused release counts already.

**Rulings 20 and 28 to 30**, step 2a.

| Where | Today | Then |
|---|---|---|
| `generic_cell_handed_out` | E0676 | E0676 alone: `T` is also the result, so it counts as `not Resource` and `use(c)` is fine (ruling 28) |
| `bound_named_type`, `[T: Res]` without the marker | E0676 | E0676; the comment cites §23.1 item 2 in place of ruling 11 |
| `resources.rs:736` | contains E0676 | unchanged, comment cites the new text |
| E0676, failing example | reports E0676 | no longer an error, replaced |

The other `generic_*` and `bound_*` rows keep E0676. Their `T` is the type
of a value parameter, a result or a closure's parameter, or has an
ordinary bound. Comments that quote ruling 1 or 11 cite §23.1 item 2
instead.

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
`crag-runtime`, `crag-hir` (the marker), `crag-types`, `crag-driver`;
`std/core.crag` (step 2a). `crag-syntax`, `crag-fmt`, `crag-mir` and
`crag-backend` are not expected to change. **No new crate and no new
edge** in `xtask/layers.toml`.

## Existing code to reuse

- `generic::bind` (`generic.rs:1275`) and `handler::fit` (`handler.rs:409`)
  for generic consume functions; `handler::declaring` (:402).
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

- `crag_hir::Marker::Resource`: "A resource type, or a union with one
  (§3.11). Inferred, never declared."
- `crag_diag`: four constants, from the entries E0683 to E0686.
- `crag_types::consume_functions`, public for step 10.
- Inside `crag-types` only (`pub(crate)`): `ParamKind { Value, Resource,
  Either }` and `param_kind(db, program, owner, index)`, "What a type
  parameter stands for (§23.1 item 2)"; `Place`, the positions of §23.1
  item 3; and `Barrier { kind: BarrierKind, base: usize }`, "Code that may
  run zero times, several times or after the owner: a release of a binding
  below `base` is refused in it (§23.3.4)."

The implementer logs in `docs/agents/decisions.md`: the barrier model, the
group rule, the codes, the ownership of inherited handlers, the three
kinds of type parameter, E0661 for ruling 22, and that a type has only its
own forms (step 2 item 2).

## Tests to add

Listed with each step. Rejected programs are rows of the table, each with
its quote from "Spec refs" and its codes in brackets. Programs that run
are in `tests/spec/ch23/`, or `run` tests in `resources.rs` where `close`
and `Dispose` print. The MCP server runs the build it was started with, so
verify with your own `target/debug/crag`.

## Out of scope

- `using` (§23.4), and with it the third position in flight.
- §23.5: containers, derived `close`, and resource fields as owned
  bindings. A type with a resource field can be declared with a form and a
  written `close`, but not constructed until moves exist. The `Logger` of
  §23.5.4, which defines no `close`, stays E0668 until `close` is derived.
- **Opacity (§3.9), a separate task.** It is enforced for no `opaque`
  type: another module can construct one and read its fields (reported by
  the test author; as read, no check in `infer` asks for the module).
  §3.9: "`opaque` hides the whole type (its fields and constructor)
  outside its module." It needs
  - a code of its own; E0411 is free, beside E0401 NoField;
  - a variant of `relate::fields_of` (`relate.rs:280`) that takes the
    asking module and gives nothing for an `opaque` type of another one,
    as `derive.rs:283-288` does for derived forms. MIR and backend keep
    `fields_of`;
  - that variant wherever source names fields: `construct`
    (`infer/construct.rs:27`), `field_ty` (:752), spreads and updates
    (:341-564), patterns (`infer/pattern.rs:65`, `case.rs:339`), a record
    built from the last arguments (`infer/call.rs:757`), the fit to an
    open record (`relate.rs:198`), and completion (`lsp/analysis.rs:614`).

  Until then a caller could read the handle out of a resource such as
  `Store` and build a second one on it.
- **Bounds of a type declaration where the type is written.** For `type
  R[T: Closable](n: Int)` a parameter of type `R[Int]` is accepted
  (checked); only a construction is checked. A separate fault, for every
  bound and marker.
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
| N1 Access to an `ext` where `T` is a value type anyway | Counts as `not Resource` | 28 | 2a |
| N2 The owner's release after a refused one | No further report | read from 25 | 6 |
| N3 `Ext[Sub]` for `Ext[Res]` | Does not fit | 29 | 2a |
| N4 The marker required by a generic type | A type with a resource field names a form; the rest is P3 | 27 | 2 |
| N5 A resource type as a bound | Beside `where T is Resource` | 30 | 2a |
| N7 Code for a written `is Resource` | Fell away with E0681; the rest is P2 | – | 2a |
| N8 Release in `atomic` or an update closure | E0665 alone | read from 25 | 6 |

### New

From the updated text. Each has a recommendation; none is decided here.
Until an answer comes, the rows a question names are left out.

**P1. The code for a type that holds a resource and names no form.**
§23.1 item 2 opens with "A type is a resource type when it names a
resource form […]; every other type is a value type", and later says "A
type with a resource as a parent or field is itself a resource type and
must name a form". So `opaque type Holder(r: Res)` is a value type by the
first sentence and a resource type by the second, and §23.7 lists it
twice, under "parent, field or type argument of a value type" and under "A
type with a resource field or parent that names no resource form".
*Recommend:* one code, E0683, as the plan has it, and drop "parent, field
or" from the first bullet of §23.7. The alternative is a code of its own,
E0687, for the second bullet; E0683 then keeps anonymous records and type
arguments. Rows: the E0683 rows of step 2.

**P2. A written `is Resource`.** §3.11: "Always inferred and never written
in the `is` clause of a declaration". Its code went with E0681 (N7), but
the sentence is still there, and today the compiler accepts `is Resource`
and `is not Resource` silently, like any unknown name. The second reads
like a promise that nothing keeps. *Recommend:* a new code, E0687 (E0688
if P1 takes that one), for both, in step 2a. Rows: `type X(n: Int) is
Resource`, the same with `is not Resource`, and `opaque type … is {
Closable, Resource }`.

**P3. Type parameters of a type declaration.** Two parts.
- §23.1 item 2: "As a type argument only `Ext[T]`, function types and
  other resource types take one", but an unmarked `T` "stands for value
  types only". For `opaque type Holder[T](x: T) is Closable`, `Holder[Res]`
  is allowed by the first and refused by the second. *Recommend:* the
  second holds [E0676]; a resource type asks for its resource, as
  `Pool[T: Closable]` does.
- `type Phantom[T](n: Int) where T is Resource` has no field of type `T`,
  so it need not name a form, and as a value type takes no resource
  argument: nothing can be given for `T`. Ruling 27 answers N4 only where
  a field holds the `T`. *Recommend:* no error at the declaration, since
  no sentence refuses it; each use is E0683 or E0507.

Rows: `Holder[Res]`; `Phantom[Res]` and `Phantom[Int]`.

**P4. `typeInfo[Res]`** (was N6). §18.4: "`typeInfo[T]` is a `Solid`
descriptor of `T`: its name, […] markers, conditions". By §23.1 item 2 its
`T` stands for value types only, so the marker `Resource` could never show
in a descriptor. *Recommend:* allow it, as it receives no value of `T`,
and say so in §18.4. `typeInfo` is not implemented, so this blocks
nothing.

**P5. When step 10 is built.** It needs two requests that the language
server lacks altogether. *Recommend:* the hover line with this plan, after
step 2a; hint and tokens together with the general inlay hints and
semantic tokens of §20.8.6, in whichever milestone holds them, so that the
token types are chosen once.

**P6. An alias of a union with a resource member in the editor.** By
§3.11 such a union carries `Resource`; §20.8.6 speaks of "A type that is a
resource" and "the name of a resource type". *Recommend:* `type Opened =
File | OpenError` gets the hint, the modifier and the hover line too,
since a reader has to treat its values as resources. Rows: that alias in
the tests of step 10.
