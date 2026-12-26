# Plan: declarations

Status: open for approval. Q1 to Q6 are answered (`decisions.md`, rulings 40
to 45): requirements only before the body; braces around requirements;
only type parameters in them; `Done()` and `type Done {}` are errors; the
rewriter lives in `xtask`; the tests listed for Q6 are removed. The other
questions name the step they hold up.

Written from reading and `grep`. Nothing was built or run for this plan, and
the `crag` server was not used, since it runs an old build. The bundled
`spec.md` is on the old declarations (`decisions.md`, 2026-12-26), so quotes
are from the live Specification, revision 1205. "Plan" with a section means
the Implementation Plan.

## Task

Bring the compiler, `std`, the examples and all tests to the redesigned
declarations: record types in braces, sets (`in`) in place of parents, forms
with fields (`has`, `This`), protocols in place of resource forms, no open
records. This is milestone **M10** (Plan Chapter 14, components
§11.13.1 to §11.13.9), which "runs before the rest of M8". This plan follows
its order of work, cuts it into reviewable steps, and says where the code or
the text needs a decision first.

## Steps

`cargo xtask check` is green after each step. Every lettered step is tested,
implemented and reviewed on its own.

| Step | What | Plan | Waits for |
|---|---|---|---|
| 0 | `resource-declaration` steps 1, 2 and 2a merge, in the old syntax | – | – |
| 1a | Parser and formatter read the new syntax beside the old | §11.13.1 | 0, Q1–Q4 |
| 1b | HIR lowers both to the same declarations | §11.13.1 | 1a |
| 2a | The rewriter | §11.13.2 | 1b, Q5 |
| 2b | Convert `std`, `examples/`, `tests/spec/` | §11.13.2 | 2a |
| 2c | Convert diagnostics' examples, `README` and other docs | §11.13.2 | 2a |
| 2d | Convert Rust tests, one commit per crate; the resource table on its own | §11.13.2 | 2a, Q6 |
| 2e | The old declaration syntax is an error; `spec.md`, primer and prompts change | §11.13.2, .8 | 2b–2d |
| 3a | Sets: membership, required fields, sets on tags, the set in the hash | §11.13.3, .6 | 2e, Q7 |
| 3b | Promises of a set: markers, `Secret`, bans, conditions, handlers | §11.13.3 | 3a, Q8–Q10 |
| 3c | Order of fields in boxes, in `Show` and in `compare` | §11.13.3 | 3a |
| 4a | `has` on types and forms; `Traced` and `StreamEnd` in `std` | §11.13.4 | 3c, Q11–Q14 |
| 4b | Fields of a form behind a bound; `Iterable[T]` as a parameter type | §11.13.4 | 4a |
| 4c | Forms that disagree | §11.13.5 | 4b, Q15 |
| 4d | Open records go | §11.13.4 | 4b, Q6 |
| 5 | Type identity by resolved fields | §11.13.6 | 4a, Q16 |
| 6 | Protocol rules | §11.13.7 | 4a, Q17 |
| 7 | `api.crag`, language server, debugger | §11.13.8 | 4c, 5, 6, Q18 |
| 8 | Delete the rewriter; check the exit criterion of M10 | Ch. 14 | all |

After that, `resource-declaration` goes on with its steps 3 to 10 (below),
then `std-store`.

### Why both syntaxes for a while, and a tool

**Recommendation: a parser that reads both, one mechanical conversion, then
the old syntax goes at once.** This is also the order of the Plan.

- *Flipping everything in one commit* would put parser, HIR and about 250
  files into one change. Nobody can review that, and no part of it can be
  green alone.
- *Reading both for good, or for all of M10,* would leave two spellings to
  test at each later step. So the window closes in 2e, before any meaning
  changes.
- *Converting by hand* is about 1,000 declarations.

Telling old from new is easy: `(` after the name and type parameters is old.
A form without `This`, `has` or a field whose first parameter is the described
type is old.

**Between 2b and 4a** nothing takes fields from a form yet, so the 16 types
of `std` with data parents write the fields out: `pub type Overflow in Trap {
message: Str, origin: Origin }`. That works with today's meaning, because an
own field already replaces the parent's of the same name
(`relate.rs:319-325`) and keeps its place in the box (`flat.rs:673`). Step 4a
replaces it by `has Traced in Trap`, as §8.3 writes it.

### Step 1. Reading both

- Parser: `type_decl` splits into `type_head`, body and `type_tail`. `has`,
  `protocol` and `This` are contextual, as `consume` is today (`at_word`).
  `in` is a keyword already. A clause out of order gets an error that states
  the order of §3.10, not a generic one.
- HIR: `in Parent` lowers to what `..Parent` lowers to, still with inherited
  fields. `This` is type parameter 0 of a form. A `protocol` lowers to a form
  with `consume` slots. `T has F` and `T is P` lower to the bound that
  `where F[T]` gives today.
- A field in a form, and `has` on a type or a form, are read and then
  refused as E0901 until 4a. Nothing in the repository uses them before.
- Formatter: the braces of a type stay on one line where they fit, else one
  field a line; commas go when it breaks (`braced_items` does this already).

*Tests.* Parser: each clause alone, all in order, two out of order; both
places of `where`; every separator of `sep`; a tag before a new line; `has`,
`protocol`, `unit`, `This` as ordinary names. HIR: the pretty-printed
declaration is equal for each pair of old and new. Formatter: idempotent on
both. One program with old and new modules side by side, run.

### Step 2. Converting

`fn rewrite(text: &str) -> Result<Rewritten, Vec<Manual>>` (Plan §11.13.2).
It reads with the resilient parser, edits the text at the tree's ranges, and
leaves everything else alone; only `.crag` files are then formatted.

- **Mechanical:** parentheses to braces; a parent without fields to `in`;
  clauses into the order of §3.10; a form's first parameter to `This`;
  `where F[T]` to `T has F`; a resource form to `protocol`, and its
  requirement to `T is F`.
- **With the parent's declaration in the same program:** a data parent
  becomes `in Parent` and its fields are repeated. The tool does it and
  lists the place, because the Plan wants each decided: "a set where the
  test is about subtyping, a form where it is about shared fields".
- **Listed, by hand:** open records, anonymous parents, requirements on a
  concrete type, tests of the old syntax's own errors.
- **Rust strings, the main risk.** In a `format!` string braces must be
  doubled (`type P {{ x: Int }}`); a missed one fails to compile, or worse,
  inserts a variable. The tool tells the macro from the token before the
  string and lists what it can't tell. Column numbers and quoted source in
  expected messages move; those tests are listed as failures, not adapted by
  the tool.

2e turns `type X(…)`, `..Parent` and a form without `This` into errors that
show the new spelling. E0211 is retired there. An open record in a type,
`(x: Int, ..)`, is still read until 4d.

**`spec.md` in 2e, whole.** All of the revision is imported, units included.
Cutting the units text would leave references that point nowhere, which a
test refuses (`diagnostic_codes.rs:51`), and new codes need §3.3.1 and §3.3.2
to exist. A note at the top of `spec.md` says what the compiler does not do
yet: `has` with fields (until 4a) and the units text (until their own task
is done). The primer repeats it in one line, so that agents don't try units.

*Tests.* The rewriter's own: its output parses, is a fixed point, and lowers
to the same HIR as its input. Otherwise the existing suite is the test: no
expected result may change in 2b to 2d except positions and quoted source.

### Step 3. Sets

- **3a.** `type_set` replaces `type_parent`, `check_member` is new. A tag can
  have a set. `fields_of` gives only the declared fields. The set enters
  `type_hash`, and hashes change, so `TREE_VERSION`, the transport and
  receive versions and the store's format rise here. Old data is refused
  (Plan §11.13.6; precedent: `decisions.md`, 2026-11-19).
- **3b.** Markers are checked once, at the member. The walks over all
  subtypes in `solid` and `storable` go.
- **3c.** The set's fields stay at the front of the box. `Show` and `compare`
  need the written order, so the two orders become separate queries.
- `update` on a value held as its set must check the *member's* `where`
  conditions at run time. Today `update` is built from the static type; the
  tests decide whether this is a fault.

*Tests* (`tests/spec/ch03`, `ch08`, `ch11`; refused programs in
`crates/crag-driver/tests/`):

| Sentence | Expected |
|---|---|
| §3.8 "A missing field is a compile error that names it." | refused, names the field |
| §3.8 "with the same name and type" | refused, names both types |
| §3.8 "A chain of sets may not lead back to its start." | refused; also `in` an alias, a union, `Int`, an anonymous record |
| §3.8 "a `case` over a set needs `_` or an arm for the set itself" | refused without, runs with each |
| §3.8 "every error type must be `Solid`" | refused with a closure field |
| §3.8 "A `Secret` type can only be a member of a `Secret` set" | refused |
| §3.8 "its bans (`is not F`) apply" | the member does not fit `F` |
| §3.8 "uses the one of its nearest set" | `on Dispose` of the nearest of two sets runs, once |
| §3.8 "has members only in its own module" | refused from another module |
| §8.3, §11.3 "the nearest set wins" | that handler prints |
| §3.3 "never merges with one inside a set" | two types, two arms of a `case` |

Also from Plan §11.13.9: the property test for random hierarchies (a field
read through the set and through the member, boxed and flat), and the test
that a new member in one module never changes the markers of a type in
another.

### Step 4. Forms with fields

- **4a.** `form_fields` and `check_has`. The form's fields come first, then
  the body's; the body may repeat one to give a default. `std` takes `Traced`
  and `StreamEnd`; `Hash` and `Ordered` get `has Eq` (§4.7); `form Convert[A,
  B]` is `Convert[B]` since step 2.
- **4b.** `param_bound` answers with fields, not only a named type; field
  access, `update` and patterns ask it. A form with arguments is allowed as a
  parameter type; `implicit_params` (`def.rs:473`) refuses it today.
- **4c.** `Disagreement` at the `has` clause or the bound.
- **4d.** `TyKind::Record.open` goes, with `open_record_fits`,
  `BoxReason::OpenParent`, the `open` of the code tree (`RecordType` in
  `std/transport.crag`) and its version.

A form asks for no field of an `opaque` type outside its module (§4). That
one check is part of 4b. Opacity in general stays the separate task that
`resource-declaration` describes.

*Tests.* One for each bullet of §3.3.1, §3.3.2 and §4.1, with the examples
`Audit`, `Shelf`, `Placed` and `norm` as they stand. §5.6.1: an overload for
`Hash` beats one for `Eq`. §3.8.1: `update` through a form keeps the exact
type. §4.3: two parameters `Iterable[T]` take two different types.

### Step 5. Identity

`type_shape` (`scope.rs:680`) compares source trees today. It moves to
resolved fields and the set; a named type inside a field counts by its name,
so recursive types make no cycle (Plan §11.13.6). *Tests.* `type A has
Located` and `type A { pos: Point }` in two modules are one type; same
fields with and without `in` are two; recursive types; the answer to Q16.

### Step 6. Protocols

The declaration converts in step 2, so only rules are left: no fields, `has`
or type parameters; no protocol after `has` or in a union of forms; no form
after `is` unless banned; one consume function of *any* protocol ends the
value; a function that one protocol consumes with and another borrows with
is an error; the set of a resource type is a resource type; `has` with fields
on a resource type.

*Tests.* One refused row for each rule of §23.2 in
`crates/crag-driver/tests/resources/refused/`; accepted and run: a type with
`Closable` and `Transaction` ended by each of its three functions; a resource
type that `has` a form with fields.

### Step 7. Tools

`api.crag` writes `has` and `in`, and §20.5's new breaking changes are
classified. Rename follows forms and sets (§20.8.4). The type hierarchy shows
members. The debugger's exception filters follow sets. *Tests* in
`crates/crag-package/src/api.rs`, `crates/crag-driver/tests/lsp.rs`.

## Open questions

In the order in which they block. None is decided here.

### Before step 1: grammar

**Q1. A condition before the body.** `req` in D.2 may be an `expr` in both
places:

```crag
type Kind[T] where HandlerForm[(T) -> ()] { f: (Int) -> Int }
```

Read as an expression, the body is a trailing closure with the parameter `f:
(Int)`. (a) Before the body only requirements, never expressions; (b) try
both. *Recommend (a):* it is what §3.10 says in words, "A `where` that comes
before […] the body states requirements".

**Q2. Requirements in braces.** §3.10 groups them, but `itemList` holds only
`expr`, so this has no derivation:

```crag
fn store[K, V](k: K, v: V) -> () where { K has Hash, V is Solid } { … }
```

(a) Allow it; (b) only commas. *Recommend (a).*

**Q3. Requirements on a type that is no parameter.** `req` starts with a
`name`, and Plan §11.13.4 speaks of "the subject parameter":

```crag
fn f() -> Int where Sized[Res]        // today, about 8 tests
fn f() -> Int where Res has Sized     // allowed?
```

(a) Only type parameters, and those tests go; (b) any type. *Recommend (a):*
the answer is known where the function is written, so the requirement says
nothing. The tests check that a resource never fits an ordinary form; most
have a twin that asks through a type parameter.

**Q4. Small gaps.** Each with the recommendation:
- `type T {}` has no derivation. *An error that suggests `type T`.*
- `Done()` for a tag. §3.2: "written by its name". The compiler takes both
  today, and about 20 places write the parentheses. *An error with a fix,
  and the rewriter removes them; that part is needed only in step 2.*
- A form's `has` may not start a new line, though a type's may. *Allow it.*
- No newline after `{` or before `}` in `is { … }`. *Allow it, as in `has`.*

### Before step 2

**Q5. Where the rewriter lives and who runs it.** Plan §11.13.2 makes it an
`xtask` command. Hooks refuse every agent's edits to `xtask/`, and `xtask`
has no dependencies in `layers.toml`; it would need `crag-syntax` and
`crag-fmt`. Also, the implementer may not write tests, and the test-author
nothing else, so no agent can run it over everything.
- (a) As the Plan says: the maintainer adds the two edges and allows the
  file, for M10 only.
- (b) `crates/crag-fmt/examples/rewrite.rs`: no new crate, edge or exception,
  deleted in step 8 just the same. The Plan's sentence changes.

*Recommend (b).* For running it: the maintainer runs it, or the implementer
over `std`, examples and docs and the test-author over tests.

**Q6. Tests that lose their meaning.** Consent is needed to remove or
rewrite them; see "Tests that need consent".

### Before step 3

**Q7. "The same type" or "not narrower".** §3.8 says both. May a member's
field be wider than its set's?

```crag
distinct type Shape { size: Int }
type Odd in Shape { size: Int | Str }
```

*Recommend: exactly equal.* Reading a wider field through the set would give
a value the set does not promise.

**Q8. Which markers bind members.** "each of its markers, written or
inferred", but only `Solid` is explained. `Error` has no fields, so it is
also inferred `Storable`; an error with a field that a store can't keep would
then be refused:

```crag
type BadToken in Error { token: Token }   // Token: opaque, without a codec
```

(a) `Solid` and written markers only; (b) all. *Recommend (a),* with
`Storable` decided for the value when it is stored. The same question for
`Immediate` and `Deferred`: *they are not inherited unless written.*

**Q9. `Secret` parts.** §3.8 keeps a `Secret` *type* out of other sets. What
of a type that only holds one?

```crag
type LoginFailed in Error { user: Str, tried: Password }
```

§3.11: "A type holds a secret when any part of it is `Secret`; the bans apply
to every type that holds one, while printing hides only the `Secret` part."
Held as `Error`, the value no longer shows that it holds a secret, so a check
by static type misses it. (a) Refuse it; (b) allow it. *Recommend (a),* the
same reason as in §3.8: "so that holding it as the set never exposes it".

**Q10. Which handlers come from the set.** "A member without its own
lifecycle handler uses the one of its nearest set."

```crag
distinct type Token { raw: Str } on Encode enc on Decode dec
distinct type AdminToken in Token { raw: Str, level: Int }
```

`dec` returns a `Token`, not an `AdminToken`, and `enc` would lose `level`.
`Migrate` and `Embed` have the same fault. *Recommend: `Dispose` only,* and a
member that needs one of the others declares it. Today it is so in the code:
only `dispose_handler` looks at parents (`handler.rs:308`), though Plan
§11.13.3 says handlers in general do.

### Before step 4

**Q11. A union of forms after `has`.** `form Keyable = Hash | Ordered; type
Key has Keyable { … }`. *Recommend: refuse it;* there is no single list of
fields to take. As a bound it stays.

**Q12. A repeated field in positional patterns.** §3.3.1: "Positional
patterns cover only the fields in the body." Does a form's field count when
the body repeats it for a default?

```crag
type Audit has Traced { id: Int, message: Str = "" }
case a { Audit(i, m) -> … }           // or Audit(i)?
```

*Recommend: it does not count.* It is still the form's field, and adding a
default should not break patterns.

**Q13. A ban against `has`.** `type X has Show is not Show`, and a member
that `has` a form its set bans. *Recommend: a compile error at the type.*

**Q14. A private form on a `pub` type.** §10.5 writes `pub opaque type
FiniteSink[T] has StreamEnd in Sink[T]` with a private `StreamEnd`. For a
type that is not opaque, may other modules see the fields but not the form?
*Recommend: yes. `api.crag`, hover and `typeInfo` show the fields and leave
the form's name out.*

**Q15. Disagreement that depends on a type parameter.**

```crag
fn f[L, T: Labelled[L]](x: T) where T has Labelled[Int]
```

`label` is `L` and `Int`: an error only when `L` is not `Int`. (a) An error at
the declaration; (b) at the call. *Recommend (a):* generic code is checked
where it is written.

### Before step 5

**Q16. What else must agree for two declarations to merge.** §3.3: "agree in
all three denote the same type", name, fields and set.

```crag
// module a
type Amount { value: Int, unit: Str } where value >= 0
// module b
type Amount { unit: Str, value: Int = 1 }
```

By the text these are one type. Then its condition, default, order in `Show`
and `compare`, positional patterns, bans and written markers have two
answers, and `b` could build an `Amount` that breaks the condition of `a`.
(a) They merge only when these agree too; (b) it is an error; (c) the text
holds and says which declaration counts. *Recommend (a),* added to §3.3.
Today only equal source merges, so this keeps what programs see.

### Before steps 6 and 7

**Q17. Two protocols on a type parameter.** §23.2 refuses, at a type, a
function that one protocol consumes with and another borrows with. For `fn
f[T: A](c: Ext[T]) where T is B` with such a pair no type fits. *Recommend: an
error at the bound,* as §4.4 does for forms.

**Q18. Protocols and `pub`.** §5.5 says "`pub` exports only types, forms and
functions", while D.2 has `"pub"? "protocol"`. *Recommend: exportable;* the
sentence misses the word.

### Text to correct, no decision needed

- §23.8 item 8 still says that Appendix D.2 allows `consume` in form bodies.
- Plan Chapter 14 and §11.13.7 say that `resource-forms` is not started. It
  is implemented (to `2659e4d`), and `resource-declaration` carries it on. So
  step 6 changes built code instead of building it.
- Plan §11.13.3 on handlers: see Q10.
- `std` against the text, not part of this move: `IoError` has `code: Int`,
  §15.7 gives it no fields; `UnknownHost` has `name`, the text `host`;
  `Iterable`, `Discrete`, `Fields`, `Encode`, `Decode` and `Migrate` are not
  in `std`.

## What converts, and what does not

Counted with `grep` on single lines, so these are lower bounds. The Plan
speaks of about 650 type declarations, 48 of them with a parent in `std`.

| What | Count | How |
|---|---|---|
| Heads `type X(`, `form X[…] {` in 252 files | 1148, of them 119 in `spec.md` | tool; `spec.md` is imported |
| Declarations with a parent, without `spec.md` | about 199 | below |
| – parent without fields, `type NotFound(..Error)` | about 131, 34 in `std` | tool: `in Error` |
| – data parent in `std`: 13 traps, 3 streams | 16 | fields repeated in 2b, `has` in 4a |
| – data parent elsewhere, `type Circle(..Shape, r: Int)` | about 52 | tool repeats the fields and lists each |
| – of these, resource types | about 24, 14 in the resource table | as above |
| – anonymous parent, `type P(..(n: Int))` | 1 | by hand |
| Open records, `(x: Int, ..)` | 11 programs, none in `std` | by hand, 4d |
| Bounds on a parent, `[S: Shape]` | about 13 | unchanged: the parent is now a set |
| Forms | 9 in `std`, about 110 in tests and diagnostics | tool; the ones with two parameters are looked at |
| `where Form[T]` | about 35 | tool, except about 8 of Q3 |

Data parents outside `std`: `run.rs` 11, `infer.rs` 7, `resources.rs` 5, the
resource table 14 (3 accepted, 11 refused), diagnostics 5, `expressions.rs`,
`layout.rs` and `tests/spec/ch23` 2 each, and one each in `control.rs`,
`eval.rs`, `mir.rs` and `parser.rs`.

### Tests that need consent (Q6)

*Removed, or rewritten to say that the old spelling is refused:*
- the 11 open-record programs: `run.rs:1587`; `infer.rs:264`, `:2009`;
  `parser.rs:36`; `resources.rs:1023`, `:1030`, `:1037`; the rows
  `widen_acquirer_result`, `widen_open_record_argument`,
  `widen_open_record_binding`, `widen_opened_named_type`;
- `refused/parent_anonymous_record`, and the example of E0211;
- with Q3 (a): `accepted/resource_form_asked_of_resource_type`; the rows
  `ordinary_form_asked_of_{resource_type,cell_of_resource,list_of_resource}`,
  `ordinary_form_of_two_types_asked_of_resource_type`,
  `ordinary_form_slot_named_close`; `resources.rs:1312`, `:1339`.

*Kept with another program*, since the new rules refuse the old one:
- `refused/fill_borrowing_slot_with_error_over_values` and `infer.rs:2013`,
  whose member of a `Solid` set holds a closure;
- E0658, E0659 and `infer.rs:2321`, signals with a closure or a password;
- tests that narrow a parent's field, to be checked at `expressions.rs:550`
  and `control.rs:169`.

## Scope: the changes of the text

| Text | Belongs to |
|---|---|
| §2.5, §3.2, §3.3, §3.8 to §3.11, Chapter 4, §5.6.1, §6.7, §6.9, §8.1, §8.3, §10.5, §11.1 to §11.4, B.2, D.2 | this move, steps 1 to 5 |
| §18.2, §18.4, §20.2 to §20.5, §20.8.4, §20.9, §21.8 | this move, steps 5 and 7; `typeInfo` is not built, so nothing to do |
| §23.2 and the words "protocol" and "set" in Chapter 23 | this move, step 6 |
| the other rules of Chapter 23 that are not built | `resource-declaration`, steps 3 to 10 |
| §3.15, §19.14 and sentences about units elsewhere | the units task |
| §15.7, missing `std` declarations | neither; listed under "Text to correct" |

## `resource-declaration` afterwards

Steps 1, 2 and 2a finish in the old syntax and are converted in step 2.

| Ruling | After the move |
|---|---|
| 22, an owned resource keeps its exact type | the same, about the set (§23.2 says so) |
| 27, no `resource` keyword | unchanged; `protocol` marks the declaration, not the type |
| 29, `Ext` is invariant | unchanged |
| 31, only the forms a type names itself | the same, about protocols |
| 33, no derived `close` for a resource parent | the same, about the set |
| 37, a consume function names its type | unchanged, in §23.2 |

- **Codes.** E0668, E0676, E0678, E0679 and E0683 keep their rules; text and
  examples speak of sets and protocols. E0671, "A resource form without
  exactly one type parameter", retires: a protocol has none, which is another
  rule. The grammar has no place for them, so that is a syntax error (E0001).
- **Steps 3 to 10** keep their order. Step 3 loses the open-record cases,
  step 5 writes its subtypes with `in`. The rows they add are written in the
  new syntax. The planner revises that plan after step 6 here.
- **Ruling 35** (values live to the end of their scope) is work on drop
  placement in `crag-mir` and does not depend on declarations.
  *Recommendation: in parallel,* as a task of its own, but not during 3c,
  which changes the same crates.
- **`break` and `continue`** touch parser and HIR as step 1 does, so one
  lands after the other (Plan Chapter 14).

## Spec refs

- §3.2: "A declaration without fields, of its own or from a form, and
  without `=` introduces a tag type with exactly one value, written by its
  name."
- §3.3: "Type identity is name, fields and set (§3.8). The fields include
  those taken from forms."
- §3.3.1: "every function that `F` requires must exist there for the type";
  "The body may declare a form's field again with the same type, to give it
  a default value"; "those of the forms first, then the body's. This is the
  order `Show` prints and `compare` uses."
- §3.3.2: "A field that they require with different types is a compile
  error, reported where the forms are combined".
- §3.8: "A type names at most one set"; "`in` does not add them: they come
  from the body or from `has`"; "the member must carry each of its markers,
  written or inferred".
- §3.8.1: "A record never accepts extra fields in place of another record."
- §3.10: "Clauses before the body describe the type as a whole. Clauses
  after it refer to its fields."
- §4.1: "`This` names the type the form describes."; "Brackets hold only the
  other types a form relates"; "It holds no function bodies and no default
  values".
- §4.3: "Each use is a parameter of its own."
- §4.4: "`T has F` requires a form, `T in S` membership in a set, and `T is
  M` a marker or a protocol."
- §5.6.1: "A form includes the requirements of the forms it is built on, so
  it beats them."
- §8.3: "The trap types are in the set Trap and take its fields from the
  form Traced".
- §23.2: "A protocol has no fields, no `has` clause and no type parameters.";
  "Forms and protocols do not mix."; "exactly one consume function of any of
  them ends the value"; "Its set, if any (§3.8), is a resource type."
- Appendix D.2 for the grammar, B.2 for what is retired.
- Plan Chapter 14, §11.13. The architecture tab (A1–A12) names neither
  parents nor open records, by a search of revision 94.

## Files to touch

**No new crate and no new edge**, except the two of Q5 (a), which only the
maintainer can add.

| Crate | Where | What |
|---|---|---|
| `crag-syntax` | `grammar/mod.rs` `type_decl` :203, `clauses` :240, `where_clause` :280, `form_decl` :333; `grammar/ty.rs` `record` :108; `kind.rs` :48, :139 | head, body, tail, `protocol`; kinds for the new clauses; `OpenRow` and `SpreadType` go |
| `crag-fmt` | `print.rs` :104, :346-368, :540, :590 | braces of types, clause order; the rewriter with Q5 (b) |
| `crag-hir` | `hir.rs` :104, :130, :837; `lower.rs` :113, :341-590, :1976-2004; `items.rs` :342; `scope.rs` :651-680; `pretty.rs` :450 | `forms`, `set`, `ProtocolDecl`; `This`; identity |
| `crag-types` | `def.rs` :115, :169, :192, :473, :724; `relate.rs` :92, :187, :284-400, :489; `generic.rs` :54, :139, :465-681; `marker.rs` :168, :439, :625-797; `handler.rs` :260, :308; `canonical.rs`; `overload.rs`; `resource.rs` :81-111, :776, :816; `infer/construct.rs`; `derive.rs`; `escape.rs` :909-956; `c.rs` | sets, forms with fields, protocols, hash |
| `crag-mir` | `build/record.rs` :23-170, `build/entry.rs` :317, :752, `build/derive.rs` :300, `build/call.rs` :354 | defaults, conditions, handlers, `Show` and `compare` order |
| `crag-backend` | `flat.rs` :296-371, :605-673; `layout.rs` :93-187; `indices.rs` :81; `tree.rs` :50, :1295 | set fields first; set tags; tree version |
| `crag-receive` | `check.rs` :164, `bundle.rs` :34 | versions |
| `crag-diag` | about 78 entries | examples; new codes |
| `crag-knowledge` | `spec.md`, `primer.md` :35, prompts | step 2e |
| `crag-package` | `api.rs` `diff_api` :177, `classify` :228 | step 7 |
| `crag-driver` | `api.rs`, `lsp/analysis.rs` :286, :497, :574, `repl.rs` :1152 | step 7 |
| `std` | `core.crag` :22-124, :583-634; `stream.crag` :23-35; `resource.crag` :23; `transport.crag` :199-210, :345-463 | steps 2b, 4a, 4d |

A field-less type in a set is a record today and becomes a tag, with no box
(`Layout::Zero`). So `case`, unions, `signal_types` (`layout.rs:164`) and
`subtypes_of` (`relate.rs:513`, which lists records only) must all take tags
as members. This is the riskiest part of 3a.

**Diagnostics.** The registry ends at E0687, with E0681 and E0682 unused and
E0684 to E0686 reserved. Proposed, after E0517: E0518 a set field missing or
of another type; E0519 a marker the set requires; E0520 `Secret` in a set
that is not; E0521 no valid set, or a cycle (E0901 today); E0522 a member of
an opaque type elsewhere; E0523 forms that disagree; E0524 a function that
`has` misses. For protocols, after E0687: E0688 a form and a protocol mixed;
E0689 a protocol without a consume function, or `consume` in a form; E0690 a
function both consumed and borrowed with. E0211 and E0671 retire; E0501 and
E0508 keep their meaning.

**Beside the units task.** It adds a declaration in the same dispatcher and
reads `[…]` after number types and literals. This move touches neither
brackets nor literals, leaves `unit` an ordinary name, and only respells
`Duration` as `pub opaque type Duration { ns: Int }`. Whichever lands second
rebases on `declaration` (`grammar/mod.rs:57`).

**For the maintainer.** Q5, and who runs the rewriter over tests. The gates
themselves need no change.

## Existing code to reuse

- `at_word` for contextual words, as `consume` in `form_fn`
  (`crag-syntax/src/grammar/mod.rs:355`).
- `braced_items` (`crag-fmt/src/print.rs:540`) for fields in braces.
- `FormBound`, `Bounds`, `Slot` and `expand` (`crag-types/src/generic.rs:54`,
  :85, :155, :601): with `This` as parameter 0 they keep their shape.
- `param_bound`, which `relate::fields` already asks (`relate.rs:300`).
- `subtype` (`relate.rs:92`): the walk up the chain stays.
- `record_form` (`flat.rs:630`): the parent's fields first, as now.
- `resource_forms`, `forms_of` and `form_functions`
  (`crag-types/src/resource.rs:94`, :151, :467) for protocols.
- `retired` in the registry (`crag-diag/build.rs:157`).

## New public APIs

From Plan §11.13; names are proposals.

- `crag_hir`: `TypeDecl { forms: Vec<TypeRefId>, set: Option<TypeRefId>, … }`;
  `FormDecl { forms, fields, … }`; `ProtocolDecl`, "A protocol's name and its
  functions, each with whether it ends the resource (§23.2)."
- `crag_types::type_set(db, program, item) -> Option<Ty>`: "The set a type
  names with `in` (§3.8)."
- `crag_types::check_member(db, program, item) -> Vec<TypeError>`: "What a
  type lacks to be a member of its set (§3.8)."
- `crag_types::form_fields(db, program, form, args) ->
  Result<Vec<FieldDef>, Disagreement>`: "The fields a form requires, those of
  the forms it is built on first (§4.1)."
- `crag_types::check_has(db, program, item) -> Vec<TypeError>`: "The
  functions of its forms that a type lacks where it is declared (§3.3.1)."
- `crag_hir::type_shape(db, program, item) -> Option<TypeShape>`: "What makes
  two declarations one type (§3.3); none for `distinct` and `opaque`."

## Tests to add

Listed with each step. Conformance programs go to `tests/spec/ch03`, `ch04`,
`ch08`, `ch11` and `ch23`, each with its quoted sentence; refused programs to
`crates/crag-driver/tests/`. Where a question is open, its rows wait. Steps
3 and 4a also run with `CRAG_TORTURE=1`, since boxes and counts change.

## Risks

- **Braces in `format!` strings** (step 2): a wrong one can still compile.
- **Field-less members become tags** (3a): layout, `case`, signals and traps
  change together. Traps carry fields and stay boxes.
- **The box order and the written order drift apart** (3c): a prefix of the
  member's box must stay the set's box.
- **Many files at once** (2b to 2e): other branches should be merged before,
  or converted with the tool while it exists.

## Out of scope

- **Units of measure** (§3.15, §19.14): planned separately.
- `resource-declaration` steps 3 to 10 and ruling 35, beyond the table above.
- Opacity in general (§3.9); `typeInfo` (§18.4); `Fields[F]` (§4.5), which
  only the parser's tests name today.
- Lifecycle kinds that `std` lacks, and the other gaps of `std` listed above.
- Converting stored or sent data. Old versions are refused.
- Code outside the repository: nothing is released (Plan §11.13.2).
