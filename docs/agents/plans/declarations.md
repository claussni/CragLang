# Plan: declarations

Status: revised for ruling 49 (no fallbacks, whole modules anew where that
is shorter), for approval. Q1 to Q6 are answered (rulings 40 to 45). Step 1
waits for no answer. Q11, Q12 and Q15 hold up the last part of step 2; Q8,
Q9, Q10 and Q16 hold up step 3.

Written from reading; nothing was built or run. Quotes are from the live
Specification, revision 1205; for what changed since, the rulings are cited.
Line numbers are those of the branch before `resource-declaration` round 5.

## Task

Bring the compiler, `std`, the examples, the docs and all tests to the
redesigned declarations: record types in braces, sets (`in`) in place of
parents, forms with fields (`has`, `This`), protocols in place of resource
forms, no open records. Milestone **M10**, Plan Chapter 14, components
§11.13.1 to §11.13.9. The order departs from Plan §11.13 (ruling 49).

## Steps

| Step | What | Plan | Waits for |
|---|---|---|---|
| 0 | `resource-declaration` steps 1, 2 and 2a merge | – | – |
| 1 | Open records and anonymous parents go, still in the old syntax | §11.13.4 | 0 |
| 2 | **The move**: rewriter, conversion, new syntax, sets, forms with fields, protocols | §11.13.1–.5, .7, .8 | 1; Q11, Q12, Q15 for commit E |
| 3 | What a set promises, and type identity | §11.13.3, .6 | 2; Q8, Q9, Q10, Q16 |
| 4 | `api.crag`, language server, debugger; exit criterion of M10 | §11.13.8 | 3 |

`cargo xtask check` is green at the end of each step. Inside step 2 it is
not; "Checks inside step 2" says what is green when.

**Why the move is one step.** `Overflow has Traced in Trap` (§8.3) needs the
syntax, the set and the form's fields together. Each split would need
something that a later step takes back: a second syntax, fields written out
in `std`, or `in` that inherits for a while.

### Step 1. Open records go

Pure deletion, final as it stands, and it makes step 2 smaller.

- `open_record_fits` (`relate.rs:187`) and its two callers,
  `TyKind::Record.open`, `Why::Open` (`marker.rs:90`), the open case of
  `forced` (`flat.rs:363`), `OpenRow` (`grammar/ty.rs:112`), the `open` of
  `RecordType` (`std/transport.crag:456`) and of the hash
  (`canonical.rs:106`). `TREE_VERSION` rises.
- A parent that is an anonymous record is refused.
- Spreads in record *types*, `(..Base, x: Int)`, go too: D.6 has only
  `recEntry = name ":" type`. They are not on the list of Q6. If a test has
  them as its subject, the implementer reports it and does not remove it.
- *Tests.* Removed, as agreed: the 11 open-record programs (`run.rs:1587`;
  `infer.rs:264`, `:2009`; `parser.rs:36`; `resources.rs:1023`, `:1030`,
  `:1037`; the four rows `widen_*`) and `refused/parent_anonymous_record`.
  New: `(x: Int, ..)` is a syntax error; §3.8.1 "A record never accepts
  extra fields in place of another record".

### Step 2. The move

One branch, merged with a merge commit so that its commits survive:

| Commit | Content | Who |
|---|---|---|
| A | The rewriter and its tests | implementer, test-author |
| B | **Mechanical:** the rewriter's output, then `cargo fmt --all`; nothing by hand | maintainer, or the session on their word |
| C | By hand in tests: the places the rewriter listed; the new tests | test-author |
| – | The rewriter is deleted | maintainer |
| D | Parser, formatter, HIR | implementer |
| E | Type checker, MIR, backend, `std`'s 16 data parents, diagnostics, `spec.md` | implementer |

**Reviewing B.** Nobody reads its 250 files. The reviewer checks out A, runs
the command named in the commit message and `cargo fmt --all`, and compares
with B: the difference is empty. Then they read the tool, its list and a
sample. C, D and E are read as usual, one review each.

**The rewriter goes before D.** It is built on today's parser. While `xtask`
depends on `crag-syntax`, a parser that does not compile stops every gate.
If a file turns up later, or another branch has to move, the tool is run
from a worktree at A.

**What the rewriter does** (`cargo xtask declarations [path]`). It reads
`.crag` files, Crag in Rust strings, and code blocks in Markdown. It edits at
the ranges of the tree and leaves everything else alone.

- *Converts:* parentheses to braces; `..Parent` to `in Parent`; the order of
  §3.10; a form's first parameter to `This`; `where F[T]` to `T has F`; a
  resource form to `protocol` and its bound in `where` to `T is F`; `Done()`
  to `Done` for a type without fields.
- *Data parents outside `std`* (about 52): it repeats the fields in the
  body, which is the final spelling of a set's member, and lists the place.
  Test-author turns those that are about shared fields into forms (Plan
  §11.13.2).
- *Lists only:* the 16 data parents of `std`, requirements on a specific type
  (removed, ruling 45), tests of the old syntax's own errors, strings that it
  can't classify.
- *Rust strings.* In `format!` and its kin braces are doubled. The tool tells
  the macro by the token before the string, and lists what it can't tell.
- *Counts* (`grep`, lower bounds): 1,148 heads in 252 files, 119 of them in
  `spec.md`, which is imported and not converted; about 199 parents, 131 of
  them without fields; about 120 forms; about 35 `where F[T]`.

**D. Syntax and HIR.**

- The parser reads only the new syntax. `(` after a type's name is a syntax
  error whose text shows the braces. `has`, `protocol` and `This` are
  contextual, by `at_word` as `consume` is today.
- Rulings 40 to 44 as they stand: before the body only requirements; braces
  around them; only type parameters as their subject; `type Done {}` and
  `Done()` are errors with a fix; `has` of a form on a new line, line breaks
  in `is { }`.
- `This` is type parameter 0 of a form or a protocol, so `FormBound` and
  `Slot` keep their shape.
- A protocol is an item kind of its own. The grammar then gives most of
  §23.2: no fields, no `has`, no type parameters, `consume` nowhere else.
- Value conditions see the fields taken from forms, so the lowerer asks the
  forms for their field names, as `slots_of_bounds` (`lower.rs:453`) asks for
  their functions.
- `crag-types` gets only the renames it needs to compile.

**E. Meaning.**

- *Sets.* `fields_of` gives the fields of the forms, then those of the body,
  and never the set's. `check_member` reports a missing or different field, a
  set that is an alias, union, primitive or anonymous record, a cycle, and a
  member of an opaque type with fields in another module (§3.8). "Same type"
  is equality after substitution.
- *Forms.* `form_fields` collects them through `has`; `check_has` asks for the
  functions where the type is declared (§3.3.1). A bound gives its fields to
  field access, `update` and patterns. `Iterable[T]` works as a parameter
  type. Forms that disagree are reported where they are combined (§3.3.2).
  Outside its module an `opaque` type does not fit a form with fields (§4).
- *Protocols.* `has` takes none, `is` takes no form except to ban it, no
  union of forms contains one, one without `consume` is an error. A function
  that one protocol consumes with and another borrows with is E0680 already
  (`resource.rs:962`).
- *Layout.* The set's fields stay at the front of the box (`flat.rs:630`);
  `Show` and `compare` follow the written order of `fields_of`. A type without
  fields that names a set **stays a box**, as such a subtype is today:
  `TypeDefKind::Record` without fields. So `case`, unions, signals and traps
  need no new representation. A11 gives tags no words; that remains open for
  members of a set, as today. A set without fields (`Error`) has no words in
  `layout.rs:93` but a box in `flat.rs:386`. The first test of E holds a
  field-less member as `Error`, in a variable and in a list, and matches it;
  if it fails, `layout.rs` asks `record_subtypes` as `flat.rs` does.
- *Data.* The set enters `type_hash`. `TREE_VERSION`, the
  bundle's version (`crag-receive/src/bundle.rs:34`) and that of stored data
  rise; old data is refused (Plan §11.13.6).
- *Texts.* `spec.md` is imported whole, units included, with a note at the top
  on what the compiler does not do yet; the primer says so in one line.

**Checks inside step 2.** No gate, hook or test is switched off. Commits pass
the pre-commit gates (`--fast`: static gates, fmt, clippy), which compile
everything but run no test.

| After | Green |
|---|---|
| A | everything |
| B, C | the fast gates; the suite is red, since no parser reads the text |
| D | also `cargo test -p` for `crag-syntax`, `crag-fmt` (it formats all of `std`) and `crag-hir` |
| E, while it grows | also `crag-types`, then `crag-mir`, `crag-backend`, `crag-eval`, then the rest |
| E | everything, and again with `CRAG_TORTURE=1` |

An existing test may change only in position and quoted source, or because it
is on the list for C. Any other changed expectation is a finding.

### Step 3. Promises and identity

- *Promises* (§3.8). At the member: each marker of the set, and a `Secret`
  type only in a `Secret` set. The walks over all subtypes in `solid`,
  `holds_secret` and `storable` (`marker.rs:279`, `:352`, `:547`) go, and so
  does `SolidStep::Subtype`. Conditions, bans and `Dispose` already follow the
  chain (`construct.rs:239`, `derive.rs:212`, `handler.rs:334`).
- `update` on a value held as its set must check the conditions of the
  *member* (§6.7.1). It is built from the static type today; a test decides
  whether that is a fault.
- *Identity* (§3.3). `type_shape` (`scope.rs:680`) compares source, so `type A
  has Located` and `type A { pos: Point }` differ. It is written anew over
  resolved fields and the set; a named type inside a field counts by its name,
  so recursive types end.

### Step 4. Tools

`api.crag` lists a declaration "as written without its body" (§20.5) and,
as an inferred line, the fields, so that those of a private form show and
losing one is seen as breaking. Rename follows forms and sets (§20.8.4). The
type hierarchy shows members. The debugger's exception filters follow sets.
Then the exit criterion of M10 (Plan Chapter 14).

## Modules: anew, changed, deleted

Lines are today's. "Anew" means the named part, not the file.

| Where | Lines | Decision | Reason |
|---|---|---|---|
| `crag-syntax/grammar/mod.rs` :203-371 | 170 of 571 | **anew**, as `grammar/decl.rs` | every clause has a new place or form |
| `crag-syntax/grammar/ty.rs` `record` | 20 of 147 | change | two of three entries go |
| `crag-fmt/print.rs` `type_decl`, forms | 50 of 1085 | **anew**; the rest stays | `braced_items` and `lines` do the work |
| `crag-hir/lower.rs` :312-618 | 300 of 2208 | **anew**, as `lower/decl.rs` | clauses, requirements and forms all change |
| `crag-hir` `hir.rs`, `items.rs`, `body.rs`, `pretty.rs` | 2,038 | change | new fields and one item kind |
| `crag-hir/scope.rs` :646-696 | 50 of 895 | **anew** in step 3, as `identity.rs` | source text is the wrong thing to compare |
| `crag-types/relate.rs` | 535 | step 1 deletes about 50; :284-406 (120) **anew** | the walk up the chain stays, inherited fields go |
| `crag-types/generic.rs` :410-765 | 355 of 1729 | **anew**, as `require.rs` | a requirement now always has a subject and says its kind |
| `crag-types/generic.rs`, the rest | 1,370 | change | fitting also asks for fields |
| `crag-types/def.rs` | 789 | change, about 180 | `type_set`, `type_def`, `implicit_params` |
| `crag-types/member.rs` | new | `check_member`, `check_has`, `form_fields` | no home today |
| `crag-types/marker.rs` | 896 | change in step 3, mostly deletion | the walks themselves are right |
| `crag-types/resource.rs` :83-1097 | 1,015 of 2047 | change | same rules, about protocols and sets |
| `crag-types/resource.rs` :1100-2030 | 930 | **not touched** | `resource-declaration` steps 4 to 8 rebuild it |
| `crag-types/serving.rs` | 246 | **deleted** in step 0 | ruling 47 |
| `handler`, `derive`, `canonical`, `overload`, `escape`, `infer/construct`, `infer/pattern`, `case` | 4,668 | change, small | they ask `parent` and `fields_of` |
| `crag-mir/build/` `record`, `derive`, `entry`, `call` | 3,404 | change, small | defaults, order of fields |
| `crag-backend` `flat`, `layout`, `indices`, `tree` | 3,052 | change, small | the box keeps its shape |
| `crag-package/api.rs`, `crag-driver` `api.rs`, `lsp/analysis.rs` | 1,202 | change, step 4 | |
| `std` | 9 forms, 16 data parents | by hand where the tool lists | |
| `crag-diag` | about 78 entries | converted; new codes | |

`leaves` and `widened_resource` (`relate.rs:46-90`) stop a resource from
fitting a parent that is none. After step 1 only a declaration that is
already refused (E0678) has such a set. E deletes them with `widenings`
(`resource.rs:2032`) if no row changes its codes, and keeps them otherwise.

**No new crate; no new edge** except the two of the rewriter, until D.

**Diagnostics.** After E0517: E0518 a set's field missing or of another type;
E0519 a marker that the set requires; E0520 a `Secret` type in a set that is
not; E0521 no valid set, or a cycle; E0522 a member of an opaque type
elsewhere; E0523 forms that disagree; E0524 a function that `has` misses.
After E0687: E0688 a form and a protocol mixed; E0689 a protocol without a
consume function. E0211 and E0671 retire. E0684 to E0686 stay reserved for
`resource-declaration`.

## `resource-declaration`: finish first, or fold in?

**Recommendation: finish steps 1, 2 and 2a first, in the old syntax, and
merge them as step 0.** Little is written twice:

| Part | In the move |
|---|---|
| Step 1, tasks and traps, ruling 46 | untouched; runtime and MIR |
| Marker `Resource`, `param_kind`, the two `use` | untouched |
| Ruling 47: `serving.rs` goes | done once, there |
| Ruling 48: narrower results | done once, there; ordinary forms need it too |
| `resource_form`, `resource_forms`, the parent check in `resource_errors` | respelled, about 60 lines |
| Texts of E0668, E0671, E0678, E0679, E0680, E0683 | respelled |
| Test rows | converted by the rewriter |

Folding it in would add unreviewed runtime work to the largest step. To keep
it short: no new rows about parents, open records or the type parameters of a
resource form, and no polishing of messages that say "resource form".

Its steps 3 to 10 come after step 2 here, in the new syntax; the planner
revises that plan then. Ruling 35 (drop placement in `crag-mir`) is a task of
its own, not beside commit E. `break` and `continue` touch parser and HIR, so
they land before A or after step 2. The same holds for the units task.

## Open questions

Each is needed: the text leaves it open. None is decided here.

### Before commit E of step 2

**Q12. A repeated field in positional patterns.** §3.3.1: "Positional
patterns cover only the fields in the body. Fields from forms bind by name."
A field that the body repeats is both.

```crag
type Audit has Traced { id: Int, message: Str = "" }
case a { Audit(i, m) -> … }           // or Audit(i)?
```

*Recommend: it does not count.* Adding a default should not break patterns.

**Q11. A union of forms after `has`.**

```crag
form Keyable = Hash | Ordered
type Key has Keyable { id: Int }      // allowed?
```

*Recommend: refuse it.* `has` "gives a type every field that the form `F`
requires" (§3.3.1), and a union has no one list. As a bound it stays.

**Q15. Disagreement that depends on a type parameter.** §4.4 makes it an
error when "no type can fit both". Here one can, if `L` is `Int`:

```crag
fn f[L, T: Labelled[L]](x: T) -> () where T has Labelled[Int]
```

(a) An error at the declaration; (b) at a call where `L` is not `Int`.
*Recommend (a):* in the body `x.label` would have two types.

### Before step 3

**Q16. What else must agree for two declarations to merge.** §3.3 names
name, fields and set.

```crag
// module a
type Amount { value: Int, unit: Str } where value >= 0
// module b
type Amount { unit: Str, value: Int = 1 }
```

By the text these are one type, and `b` could build an `Amount` that breaks
the condition of `a`. Default, order, bans and written markers have two
answers as well. (a) They merge only when all of these agree; (b) such a pair
is an error; (c) the text holds and says which declaration counts. *Recommend
(a),* added to §3.3. Until then only equal source merges, as today.

**Q10. Which handlers come from the set.** §3.8: "A member without its own
lifecycle handler uses the one of its nearest set." For a handler that
*makes* a value this contradicts §11.4, whose `Decode[T]` returns a `T`:

```crag
distinct type Token { raw: Str } on Encode enc on Decode dec
distinct type AdminToken in Token { raw: Str, level: Int }
```

`dec` gives a `Token`, and `enc` loses `level`. `Embed` and `Migrate` are
alike. *Recommend: only `Dispose`,* which is what the code does.

**Q9. A part that is `Secret`, in a set that can't be stored.** For errors
and signals the text decides (below). It is silent here:

```crag
distinct type Job { run: () -> Int }                  // not Storable
type Login in Job { run: () -> Int, tried: Password } // Password is Secret
```

§3.8 bars "a `Secret` type"; `Login` only holds one. *Recommend: refuse it,*
for the reason given there: "so that holding it as the set never exposes it".

**Q8. `Immediate` in an unmarked set.** A member carries each marker of its
set. "Unmarked means `Deferred`" (§3.11): is that a marker it must carry?

```crag
distinct type Handle
opaque type Lock in Handle is Immediate { id: Int } on Dispose unlock
```

*Recommend: allowed.* Only a written `Immediate` or `Deferred` binds members.

### No longer open

| | Decided by |
|---|---|
| Q7, a wider field | §3.8 "with the same name and type": equal, neither wider nor narrower |
| Q8 for `Storable` | §3.8 "each of its markers, written or inferred". `Error` is inferred `Storable`, so an error that holds an opaque value without a codec is refused. The last version of this plan recommended otherwise; the text is clear |
| Q9 for errors and signals | the same, with §21.5: what holds a secret is not `Storable`; for signals also §11.1 |
| Q13, `has F` beside `is not F` | §3.3.1 with §3.11: a type cannot fit `F` and never fit it; an error at the type |
| Q14, a private form on a `pub` type | §10.5 writes it; the fields are the type's (§3.3), and only `opaque` hides fields (§3.9) |
| Q17, two clashing protocols on a type parameter | needs no answer: §23.2 refuses every type that has both, so nothing fits; no extra error |
| Q18, `pub protocol` | §14.1 "`pub` exports a declaration", §15.7, D.2 |

*For the text, no decision needed:* §5.5 lists "types, forms and functions"
without protocols; §23.8 item 8 still allows `consume` in forms; Plan
§11.13.7 calls `resource-forms` not started, and it is built. `IoError` and
`UnknownHost` in `std` differ from §15.7; not part of this task.

## The maintainer's part

1. The answers above: Q12, Q11, Q15 before commit E, the rest before step 3.
2. **For the rewriter, from A until just before D:**
   - `xtask/layers.toml`: `xtask = { layer = 12, deps = ["crag-fmt",
     "crag-syntax"] }`;
   - `xtask/Cargo.toml`: the two dependencies; `xtask/src/main.rs`: the
     command `declarations`;
   - `.claude/hooks/guard.py`: `xtask/src/declarations.rs` open to the
     implementer, `xtask/tests/declarations.rs` to test-author.
3. Commit B. The implementer may not commit tests, and test-author writes
   nothing else, so neither can commit it whole.
4. Deleting the rewriter and everything under 2 before D.
5. Merging step 2 with a merge commit, not squashed. Other branches are
   merged before A, or moved with the tool from a worktree at A.

No gate changes otherwise.

## Spec refs

- §3.2: "A declaration without fields, of its own or from a form, and
  without `=` introduces a tag type with exactly one value, written by its
  name." Ruling 43.
- §3.3: "Type identity is name, fields and set (§3.8). The fields include
  those taken from forms."
- §3.3.1: "every function that `F` requires must exist there for the type";
  "those of the forms first, then the body’s. This is the order `Show`
  prints and `compare` uses."
- §3.3.2: "A field that they require with different types is a compile
  error, reported where the forms are combined".
- §3.8: "A type names at most one set"; "`in` does not add them: they come
  from the body or from `has`"; "the member must carry each of its markers,
  written or inferred".
- §3.10: "Clauses before the body describe the type as a whole. Clauses after
  it refer to its fields." Rulings 40, 41, 44.
- §4.1: "`This` names the type the form describes."; "It holds no function
  bodies and no default values". Ruling 48.
- §4.3: "Each use is a parameter of its own."
- §4.4: "`T has F` requires a form, `T in S` membership in a set, and `T is
  M` a marker or a protocol." Ruling 42.
- §5.6.1: "A form includes the requirements of the forms it is built on, so
  it beats them."
- §6.7.1: "`update` keeps the value's actual type, also for a member held as
  its set".
- §8.3: "The trap types are in the set Trap and take its fields from the form
  Traced". Ruling 46.
- §23.2: "A protocol has no fields, no `has` clause and no type
  parameters."; "Forms and protocols do not mix."; "Its set, if any (§3.8),
  is a resource type." Ruling 47.
- Appendix D.2, D.6 (grammar), B.2 (what is retired). A11: "Zero words. Unit
  `()` and tag types".

## Existing code to reuse

- `at_word`, as in `form_fn` (`crag-syntax/src/grammar/mod.rs:355`);
  `items` (:296).
- `braced_items`, `lines` (`crag-fmt/src/print.rs:540`, :624).
- `slots_of_bounds` (`crag-hir/src/lower.rs:453`).
- `FormBound`, `Bounds`, `Slot`, `expand`, `fit_slots`, `bind`
  (`crag-types/src/generic.rs:54`, :85, :155, :603, :1274, :1600).
- `subtype` (`relate.rs:92`), `record_form` (`flat.rs:630`).
- `resource_forms`, `form_functions` (`resource.rs:96`, :490).
- `lex` (`xtask/src/lex.rs:55`) for Rust strings; its tokens need a range.

## New public APIs

Names are proposals; logged in `decisions.md` once approved.

- `crag_hir`: `TypeDecl { forms: Vec<TypeRefId>, set: Option<TypeRefId>, … }`;
  `FormDecl { forms, fields, … }`; `ItemKind::Protocol`, "A protocol: its
  functions, each with whether it ends the resource (§23.2)."
- `crag_types::type_set(db, program, item) -> Option<Ty>`: "The set a type
  names with `in` (§3.8)."
- `crag_types::check_member(db, program, item) -> Vec<TypeError>`: "What a
  type lacks to be a member of its set (§3.8)."
- `crag_types::form_fields(db, program, form, args) -> Result<Vec<FieldDef>,
  Disagreement>`: "The fields a form requires, those of the forms it is built
  on first (§4.1)."
- `crag_types::check_has(db, program, item) -> Vec<TypeError>`: "The functions
  of its forms that a type lacks where it is declared (§3.3.1)."
- `crag_hir::type_shape(db, program, item) -> Option<TypeShape>` (step 3):
  "What makes two declarations one type (§3.3); none for `distinct` and
  `opaque`."

## Tests to add

Conformance programs in `tests/spec/ch03`, `ch04`, `ch08`, `ch11`, `ch23`;
refused programs in `crates/crag-driver/tests/`. Rows of an open question wait
for its answer. No test is removed beyond the list of Q6: that of step 1, the
example of E0211, and the requirements on a specific type
(`accepted/resource_form_asked_of_resource_type`; the rows
`ordinary_form_asked_of_{resource_type,cell_of_resource,list_of_resource}`,
`ordinary_form_of_two_types_asked_of_resource_type`,
`ordinary_form_slot_named_close`; `resources.rs:1312`, `:1339`).

**Commit A,** through the built `xtask` on a temporary directory: each kind of
conversion; a second run changes nothing; a plain string and a `format!`
string; an entry on the list for each kind that it leaves.

**Commit C, syntax:** each clause alone, all in order, two out of order; both
places of `where`; every separator; a tag before a new line; `has`,
`protocol`, `This` and `consume` as ordinary names; one refused program for
each of rulings 40, 42 and 43; the old spellings are errors; the formatter is
idempotent.

**Commit C, meaning:**

| Sentence | Expected |
|---|---|
| §3.8 "A missing field is a compile error that names it." | refused, names it |
| §3.8 "with the same name and type" | refused for a wider and for a narrower type |
| §3.8 "A chain of sets may not lead back to its start." | refused; also `in` an alias, a union, `Int`, an anonymous record |
| §3.8 "a `case` over a set needs `_` or an arm for the set itself" | refused without, runs with each |
| §3.8 "has members only in its own module" | refused from another module |
| §3.8 "uses the one of its nearest set" | `on Dispose` of the nearer of two sets runs, once |
| §8.3, §11.3 "the nearest set wins" | that handler prints |
| §3.3.1, §3.3.2, §4.1 | one for each bullet, with `Audit`, `Shelf`, `Placed` |
| §3.8.1, §6.7.1 | `norm` and `nudge` run; `update` keeps the exact type |
| §4 "there it does not fit a form that requires them" | refused outside the module |
| §4.3 "Each use is a parameter of its own." | two `Iterable[T]` take two types |
| §5.6.1 "so it beats them" | the overload for `Hash` beats the one for `Eq` |
| §23.2 | one refused row for each rule; a type with two protocols, ended by each of its three functions; a resource type that `has` a form with fields |

Also a property test for random hierarchies: a field read through the set and
through the member, boxed and flat (Plan §11.13.9).

**Step 3:** "every error type must be `Solid`" and `Storable`, refused with a
closure and with an opaque value without a codec; "A `Secret` type can only be
a member of a `Secret` set"; a new member in one module changes no marker of a
type in another; `update` on a member held as its set, whose condition fails,
traps; `type A has Located` and `type A { pos: Point }` in two modules are one
type, with and without `in` two; recursive types. These keep their point with
another program, since their old one is refused:
`fill_borrowing_slot_with_error_over_values`, `infer.rs:2013`, `:2321`,
E0658, E0659.

**Step 4:** `crates/crag-package/src/api.rs`, `crates/crag-driver/tests/lsp.rs`.

## Risks

- **Step 2 is large, and the suite is red from B to E.** Crate suites from
  below are the only check meanwhile. Faults in MIR and backend show last.
- **Braces in `format!` strings.** A missed one can still compile and insert
  a variable. The list of doubtful strings and the unchanged expectations
  guard against it.
- **A field-less value held as its set.** `layout.rs` and `flat.rs` disagree
  about `Error` today, as read. Its test comes first in E.
- **Written order and box order part.** Code that takes the index in
  `fields_of` for the place in the box breaks; torture runs and the property
  test look for it.
- **Other work.** Any branch open during step 2 has to move with the tool.

## Out of scope

- Units of measure (§3.15, §19.14): a task of their own.
- `resource-declaration` steps 3 to 10, ruling 35, `break` and `continue`.
- Opacity in general (§3.9), beyond forms with fields and members of a set.
- `typeInfo` (§18.4), `Fields[F]` (§4.5), lifecycle kinds that `std` lacks.
- Tags without words for members of a set (A11).
- Converting stored or sent data; code outside the repository.
