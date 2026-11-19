# Plan: resource forms, `Closable` and `ext`-owned resources (Chapter 23, the part `Store` needs)

Status: no open questions; it starts after `else-binding.md` is built.
Build order: 1. `slot-table.md`, 2. `else-binding.md`,
3. `resource-forms.md` (this), 4. `std-store.md`, 5. `dur-access.md`.
Maintainer decisions 2026-11-18 (`docs/agents/decisions.md`): "Store
must be a real resource type (Chapter 23). A forgotten close is a
compile error."; `pub type CloseError(..Error, message: Str)`; one
`else` form only, built by `else-binding.md`.

## Open questions

None. Answered by the maintainer on 2026-11-18:

1. `CloseError` is `pub type CloseError(..Error, message: Str)` in
   `std.resource` (the spec lists it there, §19 table, without fields).
2. The `else` part has one form, `else name { … }` (§7.1.1); the closure
   form is an error. `else-binding.md` builds that for every binding;
   this plan only lifts E0806 for `ext` on top of it.

Noted, not asked: §23.4 `using`, §23.5 containers and holders and the
I/O types of §15.7 are not needed by `Store` and are out of scope (see
there).

## Task

Build the parts of Chapter 23 that `Store` needs, with the checks that
make a resource "a binding, never a value" and its release explicit:

1. Syntax: `consume` before a function in a form body (contextual
   keyword, Appendix B.1, D.2); an `else` part on an `ext` initializer,
   lifting E0806's "not supported yet" for `ext`. The `else` part's
   syntax and lowering (`else name { … }`, §7.1.1) come from
   `else-binding.md`; `ext` uses that path unchanged.
2. `std/resource.crag` (new): `pub form Closable[T] { consume close(r:
   T) -> () | CloseError }`, `pub type CloseError(..Error, message:
   Str)` and
   `ReleaseFailed(..Signal, resource: Str, error: Error)` (§23.8 item
   6).
3. Resource forms and types (§23.2): a form with a consume function is a
   resource form; a type fits one only by declaring it in `is`; it must
   define every function of the form in its own module, be `opaque` or
   `distinct`; the form has exactly one type parameter; a consume
   function's result contains no resource type; a resource type is not
   `Solid` or `Storable` and has no automatic `Eq`-like forms.
4. Bindings (§23.1, §23.3.1): only `ext` binds a resource; `let`, `var`
   and `ref` of a resource type are errors; an acquirer call or resource
   constructor only as an `ext` initializer or an acquirer's result; the
   initializer follows `let … else`, with the resource member as the
   implicit pattern.
5. Using and borrowing (§23.3.2, §23.3.3): the binding offers only `use`
   with a closure; a borrowing function called on the binding itself is
   an error; a parameter of resource type, or `Ext[T]`, is a borrow that
   cannot be stored, returned, captured by an escaping closure or
   released.
6. Release (§23.3.4): on every path out of the owner's scope exactly one
   consume function has run (normal end, `return`, an `else` part, an
   error value leaving); no use after it; equal states where paths join;
   no consume call in a loop over an outer binding, a closure, a
   combinator branch, a group task, an `atomic` block or an update
   closure. A consume call takes the lock, runs the function and ends
   the binding.
7. Runtime meaning (§23.2 rule 5, §23.6): a consume call marks the value
   released before it runs, so its `Dispose` handler never runs for it,
   also when the consume function traps; a trap or cancellation that
   drops a live resource runs its `Immediate` `Dispose` handler at once.
8. Effects (§23.6): borrowing calls and releases are `ext` accesses and
   `io`; a resource is not usable in an `is Pure` function, an `atomic`
   block or an update closure.
9. The diagnostics of §23.7 for the rules above, each with a code in
   `crag-diag`.
10. REPL (§23.8 item 7): a resource binding at the prompt has the
    session as its scope, so the release check does not apply to
    top-level input; bindings still live at the end go to `Dispose`.

Milestone M8 prerequisite of Plan §11.11.7 (Store). No Plan component
exists for Chapter 23; this plan is the maintainer's request of
2026-11-18.

## What the front end has today (checked)

| Piece | State | Where |
| --- | --- | --- |
| `ext` bindings, `Ext[T]`, `use`/`update`/`swap`/`empty` on them (§9.6) | built | `crates/crag-hir/src/lower.rs:788`, `crates/crag-types/src/infer/stmt.rs:121`, `std/core.crag:582-586`, `crates/crag-mir/src/build/cell.rs:196`, `ExtNew`/`ExtLock`/`ExtUnlock`/`ExtFree` |
| bindings-only escape check for `ext` | built | `crates/crag-types/src/escape.rs:500`, `:579` |
| `is { … }` with markers and form names | parses, accepted | `crag` `check` |
| `Immediate`/`Deferred` markers | built | `crates/crag-hir/src/hir.rs:782`, `crates/crag-types/src/marker.rs:689` |
| `on Dispose` handlers, the dispose word cleared once run, deferred teardown | built (Plan §11.6.11) | `crag_abi::TypeDescriptor::Record { dispose }` (`crates/crag-abi/src/lib.rs:294`), `crates/crag-runtime/src/rc.rs` `take_dispose_code`, `teardown.rs` |
| `let … else` with block or closure | built | `crates/crag-mir/src/build/stmt.rs:57-78` |
| `else` on `ext` | refused, E0806 "not supported yet" | `crates/crag-hir/src/messages.rs:142` |
| `consume` | not parsed (E0001) | `crates/crag-syntax/src/grammar/mod.rs:355` (`form_fn`) |
| `else rest { … }` | not parsed (E0001) today; built by `else-binding.md` before this plan | — |
| resource forms, `Closable`, `std.resource`, release check, acquirer positions, borrow rules | none | — |

## Spec refs

- §23.1: "A resource is a binding, never a value. Only an `ext` binding
  (§9.6) names a resource. A `let`, `var` or `ref` binding of a
  resource type is a compile error"; "Ownership is lexical. The scope of
  the `ext` binding owns the resource and must release it."; "The
  compiler checks that one of them has run on every path out of the
  owner's scope, and that nothing uses the resource afterwards.";
  "`Dispose` stays as the backstop for exits the compiler cannot see:
  traps and cancellation".
- §23.2 rules 1–8, quoted in the Task (consume keyword; nominal;
  own-module, `opaque` or `distinct`, `on Dispose` called only by the
  runtime; one type parameter; "A consume function ends the resource
  whatever it returns … its `Dispose` handler does not run for it …
  A trap inside a consume function releases the value the same way";
  no resource in a consume result; "Every other function of a resource
  form borrows … So does any other function with a parameter of the
  resource type"; "never `Solid` … or `Storable`").
- §23.2: `form Closable[T] { consume close(r: T) -> () | CloseError }`.
- §23.3.1: "An acquirer call or the constructor of a resource type is
  allowed in exactly two positions …: as the initializer of an `ext`
  binding; as the result expression of an acquirer"; "The initializer
  follows `let … else` (§7.1.1) … An ext initializer needs no annotation
  for this: its implicit pattern is the resource member".
- §23.3.2: "Calling it on the binding itself, as `f.read(16)`, is a
  compile error"; "a resource binding offers only `use` with a closure
  … `update`, `swap` and `empty` … do not exist for it".
- §23.3.3 rules 1–4 (borrows).
- §23.3.4: "The call takes the lock, runs the function and ends the
  binding." and rules 1–5.
- §23.6 table (normal exits checked; a trap "runs the `Dispose` handler
  of every live resource it drops … at once for an Immediate type";
  cancellation "Handled as a trap is"; "A trap inside a consume
  function: The resource counts as released"); "Effects. Borrowing calls
  and releases are `ext` accesses and therefore `io`".
- §23.7: the diagnostics list.
- §23.8 items 1, 6, 7, 8 ("No call sugar"; `ReleaseFailed`; the REPL;
  "`consume` is a contextual keyword (Appendix B.1), and Appendix D.2
  allows it in form bodies and an `else` part on `ext` initializers").
- §7.1.1: "To receive the unmatched value, name it between `else` and
  the block: `else rest { … }` binds `rest`".
- §11.5/§13.3: "A type with a dispose handler and neither marker is
  `Deferred`. Standard library resource types *should* be `Immediate`."

## Files to touch

| Path | Crate | Change |
| --- | --- | --- |
| `crates/crag-syntax/src/grammar/mod.rs:355`, `token.rs` | crag-syntax | `consume` contextual before a form function (a `Consume` modifier on `FormFn`). The `else` part is `else-binding.md`'s, unchanged. |
| `crates/crag-hir/src/lower.rs:800-813`, `hir.rs`, `messages.rs:142` | crag-hir | Form functions carry `consume: bool`; `ext … else` takes the `otherwise` path `dur` takes (`Stmt::Bind` with the else part), so E0806 stays only for `var` and `ref`; E0806's entry drops "not supported yet". |
| `std/resource.crag` (new) | std | `Closable`, `pub type CloseError(..Error, message: Str)`, `ReleaseFailed`. |
| `crates/crag-types/src/resource.rs` (new), `lib.rs` | crag-types | `resource_form(db, program, form)`, `resource_type(db, program, ty)` (tracked); the declaration rules of §23.2; the per-body checker: binding kinds, acquirer positions, use-only access, borrows, and the release walk over the HIR's structured control flow (paths of `if`, `case`, `else` parts, `return`, loops, closures), run beside the effect and escape walks. |
| `crates/crag-types/src/marker.rs`, `derive.rs` | crag-types | A resource type is not `Solid`, not `Storable`, gets no derived compare/copy forms. |
| `crates/crag-types/src/effect.rs` | crag-types | Borrowing calls and consume calls on a resource are `io` and `ext` accesses; the existing atomic/update-closure restrictions then refuse them. |
| `crates/crag-types/src/result.rs` | crag-types | Error kinds for §23.7, each mapped to a code. |
| `crates/crag-diag/diagnostics/E06NN.md` (new, a free run after E0659) | crag-diag | One entry per new error kind, with failing and fixed examples. |
| `crates/crag-mir/src/build/call.rs`, `cell.rs` | crag-mir | A consume call on an `ext` binding: lock, clear the value's dispose word, call, end the binding (unlock, free the cell). No change to borrowing calls, which go through `use`. |
| `crates/crag-runtime` (only if missing) | crag-runtime | Verify by test that unwinding and cancellation run `Immediate` dispose handlers of dropped `ext` cells at once; fix if not. |
| `crates/crag-driver/src/repl.rs` | crag-driver | Top-level input is exempt from the release check (session scope). `:resources`/`:close` out of scope. |

Layers: all within existing edges (syntax → diag; hir → syntax; types →
hir; mir → types). No new crate.

## Existing code to reuse

- The `dur … else` path end to end, for `ext … else`:
  `crates/crag-types/src/infer/stmt.rs:226` (`dur_bind`),
  `Stmt::Bind`'s else part, `crates/crag-mir/src/build/stmt.rs:57-78`.
- Form definitions: `form_def` (`crates/crag-types/src/generic.rs:437`),
  `FormDef` (`:134`); form parsing `form_decl`/`form_fn`
  (`crates/crag-syntax/src/grammar/mod.rs:333`, `:355`).
- The HIR walks as models for the release walk: `EscapeWalker`
  (`crates/crag-types/src/escape.rs:144`) and the effect walker's
  atomic walk (`effect.rs`, around `:880-960`).
- The dispose word and `take_dispose_code` (`crates/crag-abi/src/lib.rs:294`,
  `crates/crag-runtime/src/rc.rs`), for "released, no `Dispose`".
- `ext` lowering (`ExtNew`, `ExtLock`, `ExtUnlock`, `ExtFree`,
  `crates/crag-backend/src/lower/intrinsic.rs:81-110`).
- The marker checks (`crates/crag-types/src/marker.rs:225-230`).

## New public APIs

- `std.resource`: `pub form Closable[T] { consume close(r: T) -> () |
  CloseError }`; `pub type CloseError(..Error, message: Str)`; `pub type
  ReleaseFailed(..Signal, resource: Str, error: Error)`.
- `crag_types::resource::{resource_form, resource_type}` — whether a
  form has a consume function, and whether a type declares a resource
  form (so is a resource), for MIR and the other checks.
- `FormFn::consume` in HIR.

## Tests to add (test-author)

The rules are mostly rejections, so most tests are Rust tests in
`crates/crag-driver/tests/resources.rs` (new), each a small program with
the expected diagnostic code; a test resource type in the program:
`opaque type Res(n: Int) is { Closable, Immediate } on Dispose
abandonRes` with an acquirer `fn make(n: Int) -> Res | Error`, a
borrowing `fn read(r: Res) -> Int`, `fn close(r: Res) -> () |
CloseError` and `abandonRes` that prints.

Rejected (one test each, citing §23.7's bullet):
- `let r = make(1)` / `var` / `ref` of `Res` → "suggests `ext`" (§23.1).
- `make(1)` as an argument, or in a `let` → acquirer position (§23.3.1).
- `ext r = make(1)` without `else` when `make` has error members
  (§23.3.1).
- `r.read()` on the binding (§23.3.2, §23.8 item 1); `r.use()` without a
  closure; `r.update(…)`, `r.swap(…)`, `r.empty()` (§23.3.2).
- A function that never closes `r` → names the end of the scope and
  lists `close` (§23.3.4 rule 1, §23.7); one that closes on one `if` arm
  only → names the other arm (rule 3); a `return` path without a close.
- `r.close()` twice; `r.use { … }` after `r.close()` (rule 2).
- `r.close()` inside a `for` over an outer `r`, inside a closure, an
  `atomic` block, a group task (rules 2, 4).
- A borrowed parameter `p: Res` returned, stored in a list, captured by
  an escaping closure, or closed (§23.3.3).
- A type declaring `Closable` that is neither `opaque` nor `distinct`;
  one that does not define `close` in its module (§23.2 rule 3); a
  resource form with two type parameters (rule 4); a consume function
  whose result contains a resource type (rule 6).
- A form that only defines `close` without declaring `is Closable` is
  no resource: `let` of it is accepted (§23.2 rule 2).
- A direct call of `abandonRes` (§23.2 rule 3).
- `r.use { … }` in an `is Pure` function or inside `atomic` (§23.6).

Accepted and run (conformance, `tests/spec/ch23/`, `package
conformance.ch23 0.1`; programs in spec syntax `else e { … }`):
- "23.3.1 an ext initializer's else part receives the error members": an
  acquirer that fails → the `else` part gets the error.
- "23.3.2 a borrowing call goes through use": `r.use { h -> h.read() }`
  returns the value.
- "23.3.4 a consume call ends the binding": `r.close()` returns `()`;
  `abandonRes` does not run (its output is absent).
- "23.6 a trap inside a consume function: the resource counts as
  released": a `close` that traps → `abandonRes` does not run (driver
  test, as traps end `crag test` cases).
- "23.6 a trap … runs the Dispose handler of every live resource it
  drops … at once for an Immediate type": a trap after `ext r` and
  before `close` → `abandonRes` runs (driver test, by its output).
- E0806 no longer fires on `ext … else e { … }`; it still does on `var`
  and `ref` (driver test).
- REPL: `ext r = make(1)` at the prompt is accepted without a close
  (§23.8 item 7) (driver REPL test).

## Out of scope

- `using` (§23.4), `Pool`/`Registry`/`NoMember` (§23.5.3), types holding
  resources, derived `close` and moves (§23.5.4, §23.3.1 "moves"),
  `Transaction`-style multi-consume forms beyond what the release check
  needs generically, `:resources`/`:close` at the REPL.
- The I/O types of §15.7 (`File`, `Connection`, `Listener`, `Datagram`,
  `Process`) and `serve` (§23.5.2). Converting `std.io`'s
  `Connection`/`Listener` changes signatures that `examples/web` and the
  driver tests use, and `Listener` needs `serve` with dynamic groups;
  proposed as a follow-up plan (`io-resources`), `Connection` first.
- The `else` part's syntax, lowering and the closure-form error:
  `else-binding.md`.
