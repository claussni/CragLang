# Plan: unknown-markers

Status: approved by the maintainer on 2027-01-01, with the inferred errors. Q1
is answered: a type can't ban a protocol (ruling 59).

Written from reading, at `4abd0b1`; nothing was built or run. The Claude Docs
connector and the `crag` MCP server were not available. Quotes are from
exports of the live documents made on 2027-01-01 (Specification revision
1265, Implementation Plan revision 368), not from the bundled `spec.md`.

## Task

A name in an `is` clause that has no meaning there is a compile error, not
ignored. This holds for type declarations and for the two clauses of a `cLib`
import. A fix to name resolution and lowering (Plan §11.4.6, diagnostics
Plan §11.12.2), done before M10. "Protocol" is today's resource form: a form
with a `consume` function.

## Spec refs

No sentence says "an unknown marker is an error". It follows from closed lists
of what may stand in each place. The last column says which is which.

| Section | Sentence | Settles | How |
|---|---|---|---|
| §3.10 item 4 | "`is` markers and protocols (§3.11, §23.2)" | what `is` takes on a type | stated |
| §3.11, B.3 | "The markers that describe types — `Safe`, `Pure`, `Secret`, `Storable`, `Immediate`, `Deferred` and `Resource`" | `is Banana`, `is Int`, `is T`, `is Never` refused | inferred: not on the list |
| A11.4 | "the marker `is Flat` asserts that a type is stored inline" | `is Flat` stays valid | stated |
| §3.11 | "The others describe foreign libraries and functions." | `is Errno` on a type refused | inferred |
| §23.2 | "`is` takes no form except to ban it (`is not F`)" | `is Show` refused | stated |
| §3.11 | "A negated marker, `is not F`, forbids a form." | `is not Show` valid; `is not Int`, `is not Errno`, `is not Banana` refused | valid: stated; refused: inferred, they name no form |
| §3.11; Plan §11.10.12; ruling 32 | "`is not Storable` keeps a type out of every store"; "`is not Safe` opts a type out"; `is not Resource` | negated markers for types stay valid | stated for these three |
| §19.3, §14.2 | "No other module is implicit."; "A module imports them where it declares or uses them." | a form or protocol that is not imported is an unknown name, negated or not | inferred; the second sentence is about `Closable`, `Encode` and their kind |
| §3.11 | "A marker is a type constraint with no definition beyond its name." | `is Solid[Int]`, `is (A \| B)` refused | inferred |
| §16.4 | "Each foreign library carries a thread-safety marker"; the table has three | anything else after `}` refused | inferred |
| §16.3, §3.14 | "`errno` capture is opt-in with the marker `is Errno` after a function's signature"; `io` is caused by "every C call" | anything else after a C signature refused, also `is Pure` | inferred |
| §3.11, B.2 | "`Solid`: Replaced by the marker `Safe`" | see below | stated |
| Ruling 25 | "one mistake gives one error" | no second error | ruling |

**`Safe`.** By the specification `is Safe` is right and `is Solid` is wrong.
The compiler has it the other way round until M10 step 3, so until then
`is Safe` becomes an error instead of being ignored, which is better: today
the promise is not checked. No test may pin this. Nothing breaks: no `.crag`
file, Rust test or diagnostics entry writes `is Safe`. The bundled `spec.md`
still says `Solid`, and no test compiles its code blocks.

**`Flat`** is missing from §3.11, B.3 and `Marker::from_name`, but
`check_flat` (`crag-backend/src/flat.rs:979`) reads it, and E0805 and
`layout.rs` tests use it. A check against `Marker::from_name` alone would
break it. For the maintainer: §3.11 and B.3 could list it.

## Behaviour

Names resolve as in `where T is M` (`named_type`): type parameter, then scope,
then marker.

| In a type's `is` clause | plain | negated |
|---|---|---|
| marker for types, `Flat` | ok | ok, as today |
| ordinary form | E0517 | ok |
| resource form (protocol) | ok | E0517 (ruling 59) |
| type, type parameter, value, foreign marker, unknown or not imported | E0517 | E0517 |
| not a plain name, or a marker with arguments | E0517 | E0517; a form with arguments stays ok |

| In a `cLib` import | ok | everything else, and any `not` |
|---|---|---|
| after `}` | `ThreadSafe`, `ThreadUnsafe`, `ThreadBound` | E0517 |
| after a C signature | `Errno` | E0517 |

**Code.** E0517 (`NotAMarker`), widened from `where` requirements to every
`is` clause that names no marker of its place. No new code. E0202 would say
"`Banana` is not a type", which misleads, and is wrong for `Show` and `Int`.
E0214 stays for functions and function types. When commit E of
`declarations` adds E0688 (a form and a protocol mixed), `is Show` moves there.

**Texts**, at the range of the marker:

- unknown: "`Banana` is no marker for types and no resource form in scope; the
  markers are `Solid`, …" (built from `Marker::ALL`, so the rename follows);
- form: "`Show` is a form, which a type fits by its structure; `is` names a
  form only to forbid it, as in `is not Show`";
- known but of another kind: "`Int` is no marker for types and no resource form";
- negated: "`Banana` is no form in scope and no marker for types, so `is not`
  forbids nothing";
- negated protocol: "`Closable` is a resource form, which a type has only by naming it, so
  `is not` forbids nothing";
- C: "only `Errno` marks a C function"; "only `ThreadSafe`, `ThreadUnsafe` or
  `ThreadBound` marks a C library".

**One mistake, one error.** A misspelt protocol would also give E0683 (holds a
resource, names no form) or E0687 (false `is Resource`), and a misspelt thread
marker E0752 (imports differ). These are left out where the clause has an
unknown name. Later uses of such a type as a resource may still be reported.

## Files to touch

No new crate and no new edge (`crag-hir` already has diag, db and syntax).

| Path | Change |
|---|---|
| `crates/crag-hir/src/lower.rs` | `IsClause` arm of `type_decl` (:573) calls a new `type_marker`, placed beside `pure_marker` (:694). Refused markers are not put into `decl.markers`. New `LowerError::NotAMarker` |
| `crates/crag-hir/src/body.rs` | `CSig` arm (:120): check the signature's clause; for the import's first function also the library's |
| `crates/crag-hir/src/hir.rs` | `Marker::ALL`; `TypeDecl::unknown_marker` |
| `crates/crag-hir/src/items.rs` | `Import::C` gets `unknown_marker` (:324) |
| `crates/crag-hir/src/messages.rs` | message and code of the new error |
| `crates/crag-types/src/resource.rs` | `resource_errors` (:941, :945): no E0683 or E0687 beside an unknown name |
| `crates/crag-types/src/c.rs` | `c_errors` (:154), `other_threading` (:229): skip such imports |
| `crates/crag-diag/diagnostics/E0517.md` | title, rule and `spec: 3.11`; keep the example |

Formatter, LSP, `api.crag` and transport need no change: the first reads
syntax only, the others get the error with all lowering errors.
`crag-receive/src/check.rs:221` maps it to `IllTyped` by its `_` arm.

**The move.** `declarations` commit D rewrites `lower.rs` :312-618 as
`lower/decl.rs`. `type_marker` lies outside that range and takes one `Marker`
node, so only its call moves, and its test for a `consume` slot becomes a test
for the protocol item kind.

## Existing code to reuse

- `pure_marker` (`lower.rs:694`): reading a marker node, plain name, `not`.
- `named_type` (`lower.rs:2079`): the order of resolution.
- `hir_body(Owner::Item(form)).form.slots[].consume`, as `slots_of_bounds`
  (`lower.rs:464`) and `resource_form` (`resource.rs:82`) read it. No cycle:
  lowering a form reads no other body.
- `Marker::from_name`, `Marker::name` (`hir.rs:800`); `marker_names`
  (`items.rs:254`).
- `common::diagnose_places` (`crag-driver/tests/common/mod.rs:104`).

## New public APIs

- `LowerError::NotAMarker { message: String, range: Range<u32> }`: "A name in
  an `is` clause that is no marker of its place (§3.11, §16.3, §16.4)."
- `Marker::ALL: [Marker; 7]`: "Every marker that describes types, in the order
  of §3.11."
- `TypeDecl::unknown_marker: bool`: "Whether its `is` clause has a name that
  is not in scope, which is reported and may have been meant as a protocol."
- `Import::C { unknown_marker: bool, … }`: "Whether the library's clause names
  no thread-safety marker, which is reported."

## Tests to add

Tests come first. Rejected programs can't be conformance programs yet, so all
go into a new `crates/crag-driver/tests/markers.rs`, with `diagnose_places`:
each asserts the exact list of codes and the line. E0517 is not among the
codes that the table in `tests/resources/` takes.

| Program | Expected | Quote |
|---|---|---|
| `type P(x: Int) is Banana` | E0517, names `Banana` | §3.10 item 4 |
| `is { Solid, Banana }`; two unknown names in braces, on two lines | E0517 once per name, at its line | §3.10 |
| `is not Banana`; `is { Secret, not Banana }` | E0517 | §3.11 "forbids a form" |
| `is Show`, and a form of the program | E0517, text shows `is not Show` | §23.2 |
| `is Int`, `is not Int`; `type P[T](x: T) is T` | E0517 | §3.11 |
| `is Errno`, `is ThreadSafe`, `is not Errno`, `is Never` | E0517 | §3.11 "The others describe …"; §3.6.3 |
| `is Solid[Int]`, `is (Int)` | E0517 | §3.11 "no definition beyond its name" |
| `is not Closable` with `std.resource` imported, and `is not` a resource form of the program | E0517, once | ruling 59; §3.11, §23.2 |
| `is Closable`, and `is not` an ordinary form of another module, without the import | E0517; with the import accepted | §19.3, §14.2 |
| with `std.resource` imported: an `opaque type` with a resource field `is Closabel`; `is { Resource, Closabel }` | E0517 alone | ruling 25 |
| library clause: `is ThreadSfae`, `is Errno`, `is Solid`, `is not ThreadSafe` | E0517 | §16.4 |
| `is ThreadSfae` in one module, `is ThreadSafe` in another | E0517 alone, no E0752 | ruling 25 |
| C signature: `is Erno`, `is ThreadSafe`, `is Pure` | E0517 | §16.3 |
| each of the seven markers and `Flat` where true; `is not Show`, `is not Solid`, `is not Storable`, `is not Resource`; the three thread markers; `Errno` | accepted | §3.11, A11.4, §16.3, §16.4 |

No row for `is Safe` (above).

**An existing test to prepare first.** `lower` in
`crates/crag-hir/tests/hir.rs:62` matches `LowerError` exhaustively, so the new
variant would stop it compiling, and the implementer may not edit it.
Test-author replaces its `Embed` arm by a `_` arm that uses
`crag_hir::lower_message`, which gives the same text. It then compiles before
and after.

## Names in use today

Searched for every `is` name in `std`, `examples`, `tests/spec`, all Rust
tests, the diagnostics entries, the generators and the knowledge bundle.
**None of those that are compiled will be refused:**

- `std`: only `is Secret` (`transport.crag:214`, :217). `examples`: none.
- `tests/spec`: `Secret`, `Closable`, `Immediate`.
- Rust tests: markers for types, `Flat` (`layout.rs`), `not Show`
  (`opaque.rs`), `not Hash` (`expressions.rs:313`), `not Solid` (`infer.rs`,
  whose small prelude needs no form for it), `not Resource`, `Closable`, and
  forms declared in the same program or its library (`Looks`, `Peeky`, …).
  The programs in `tests/resources/` are read after `RES`, which brings
  `std.resource`.
- Diagnostics entries: the same names, each imported or declared.
- C imports: only the four foreign markers, each in its place.
- `spec.md:468`, and the live §3.11, write `is not Num`, and `std` has no form
  `Num`. The block is not compiled. A reader who copies it gets E0517 until
  they declare `Num`.

The full suite has to confirm this.

## Out of scope

- `where T is Banana` gives E0202 and E0517 for one mistake. A fix of its own:
  `TypeTarget::Unresolved` in the exception at `generic.rs:704`.
- What `is not Secret`, `not Pure`, `not Immediate`, `not Deferred` and
  `not Flat` mean. They name markers, so this task leaves them; today they have
  no effect, and the text doesn't say what they should do.
- Two thread markers in braces: the first counts, as today.
- `bans` compares names as text (`derive.rs:160`), so `is not` a form renamed
  with `as` bans nothing. A bug to test on its own.
- Renaming `Solid` (M10 step 3) and the new declaration syntax.

## Open questions

None. Q1, whether a type may ban a protocol (`type Plain(n: Int) is not
Closable`), is answered: no, E0517 (ruling 59).
