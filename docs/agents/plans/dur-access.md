# Plan: durable writes from generated code

Status: no open questions of its own; it starts after `std-store.md`
is built. Build order for Plan §11.11.7: 1. `slot-table.md`,
2. `else-binding.md`, 3. `resource-forms.md`, 4. `std-store.md`,
5. `dur-access.md` (this). Programs use `else e { … }` (§7.1.1).

## Open questions

None. The maintainer's answers of 2026-11-18 (`docs/agents/decisions.md`)
settle what its tests expect: nothing is written until the first commit;
`KeyTypeClash` only while the first binding lives; `MixedStores` is
returned by the commit; `SchemaMismatch`/`NoMigration` strings are type
names as the REPL shows them; the fingerprint covers condition names
and texts only; `Store` is a resource closed with `close() -> () |
CloseError`, with `abandonStore` as the trap/cancellation backstop.

Noted, not asked: §21.6 "The task suspends at the commit, outside the
body." The writer handoff of Plan §11.11.4 blocks the worker thread
while it waits (`crates/crag-runtime/src/dur.rs:130-145`); the
maintainer left suspending the fiber as a follow-up.

One `DurStore` per backend (architect-reviewer note on
`slot-table.md`): two `DurStore`s over one backend would each own a
`DescriptorTable` and a `SlotTable` (`crates/crag-runtime/src/dur.rs:59-69`),
so both would store a record for one schema, and an equal key would get
two cells, against §21.4 "Two bindings of an equal key with the same
value type in one process are the same durable state." The spec settles
which fix: §21.3 "a process opens a given file at most once", so the
plan holds one `DurStore` per backend and does not deduplicate
descriptors on store. Generated code reaches `DurStore::new` only
through `rt_store_open` (`LmdbStore::open` refuses a held file with
`AlreadyOpen`, `crates/crag-dur/src/lmdb.rs:147-151`) and
`rt_store_memory` (a fresh `MemStore` each call), and `rt_store_close`
releases the backend before a later open of the file can succeed
(`std-store.md`). `DurStore::new`'s doc comment states the rule for
tools and tests (one live `DurStore` per backend; rewrapping after the
first is dropped, as the restart tests do, is fine). Reading a store
whose file already holds one schema under two ids stays harmless:
`DescriptorTable::learn` (`crates/crag-runtime/src/store.rs:124`)
takes the lower id.

## Task

Let generated code write `dur` bindings: `update`, `swap` and `empty` of
a `Dur[T]`, alone or inside `atomic`, commit through the store (Plan
§11.11.4's `store_durable`) and return the `StoreError` their prelude
signatures carry; an `atomic` block that touched a `dur` commits its
durable writes in one storage transaction and returns a `StoreError` on
failure, `MixedStores` included. This removes the last trap at
`crates/crag-mir/src/build/cell.rs:188`. End-to-end tests cover what
the first two parts could not observe without writes: shared state,
the lazy default, restarts, `NoMigration` and `SchemaMismatch` across
program versions. Milestone M8, Plan §11.11.7 "Wiring", bullets 3–4.

## Spec refs

- §21.2: "The access functions of §9.3 (`update`, `use`, `swap`,
  `empty`) and their short forms apply unchanged. Accessing a `dur` has
  the `ref` effect (§3.14), so it is allowed in `atomic` blocks and
  update closures. The commit's I/O belongs to the runtime and runs
  after the block body (§21.6)."
- §21.6: "At commit, the runtime checks that every version read is
  unchanged, writes the changes in one storage transaction, then
  publishes the in-memory refs changed in the same block."; "A changed
  version reruns the block … An error value aborts it without rerun".
- §21.6: "One `atomic` block may touch `ref` and `dur` bindings
  together, with the `dur` bindings from at most one store … one that
  appears only at runtime makes the commit return `MixedStores`."
- §21.6: "An update closure that returns its input unchanged writes
  nothing (§9.3), so it never touches the file."
- §21.7: "Persistence reports through errors only. The result type of
  `update`, `swap`, `empty` and `atomic` on a `dur` includes
  `StoreError`"; §21.1: "Every failure of the persistence layer reaches
  the program as an error value, never as a trap."
- §21.4: "Two bindings of an equal key with the same value type in one
  process are the same durable state."; "the `Lazy[T]` overload
  computes it only then."
- §21.4, §21.8: `NoMigration`, `SchemaMismatch` (quoted in
  `slot-table.md`).
- Plan §11.11.7: "access needs no entry points of its own, since a
  `DurCell` rides the ref access paths under the STM store transaction
  of 11.11.4."

## Files to touch

| Path | Crate | Change |
| --- | --- | --- |
| `crates/crag-mir/src/build/cell.rs:185-190` | crag-mir | Remove the trap. `Update`, `Swap`, `Empty` of a `Dur` lower as a ref's do, never as `RefApply` (an apply under the lock cannot wait for the store), and a store-error status becomes the `StoreError` member of the result. |
| `crates/crag-mir/src/build/*` (the `atomic` lowering) | crag-mir | After `TxCommit`, a store-error status leaves the block with the `StoreError`, as an error value leaves it (§9.5.1), with no rerun. |
| `crates/crag-abi/src/lib.rs`, `runtime_fn.rs:333-412` | crag-abi | A status `REF_STORE_ERROR` of `rt_ref_commit`/`rt_ref_swap` and `TX_STORE_ERROR` of `rt_tx_commit`, the error left for generated code as `rt_store_slot` leaves it (`std-store.md`). Docs of those entries updated. |
| `crates/crag-backend/src/lower/intrinsic.rs:68-80`, `:1088-1097` | crag-backend | The `Dur` cell address (from `std-store.md`) for commit and swap; the new statuses. |
| `crates/crag-runtime/src/refs.rs` | crag-runtime | `rt_ref_commit`, `rt_ref_swap` on a durable cell (`DUR_CELL_INDEX`) commit as `DurCell::update` does (`dur.rs:235`): a headless log, `store_durable`, rerun on conflict. |
| `crates/crag-runtime/src/dur.rs:78` | crag-runtime | `DurStore::new`'s doc: one live `DurStore` per backend (§21.3), see above. No registry. |
| `crates/crag-runtime/src/stm.rs:335-368`, `:406` | crag-runtime | `rt_tx_write` on a durable cell goes to `write_dur`; `commit` takes `store_durable` when the log has durable writes, and returns the `MixedStores` flag of `slot-table.md` for any block. |

Layers: no new edge.

## Existing code to reuse

- `TxLog::read_dur`, `write_dur`, `store_durable`
  (`crates/crag-runtime/src/stm.rs:436`, `:469`, `:510`); `commit`
  (`:348`); `DurCell::update` (`dur.rs:235`).
- The ref access lowering (`crates/crag-mir/src/build/cell.rs:170-260`)
  and its backend (`crates/crag-backend/src/lower/intrinsic.rs:55-80`,
  `:1088-1097`).
- The type checker already types the results (`std/core.crag:593-597`,
  `crates/crag-types/src/infer.rs:922-931`).

## New public APIs

Only the two status constants in `crag-abi`, documented beside
`TX_OK`/`TX_CONFLICT`.

## Tests to add (test-author)

Conformance, `tests/spec/ch21/transactions.crag`. Programs bind the
store with `ext db = memory()`, open slots on the borrowed store inside
`db.use { s -> … }` (or a function taking `s: Store`), and end with
`db.close()`, as `std-store.md` shows; `db.slot(…)` below stands for
`s.slot(…)` there.

- "21.2 update, swap and empty apply unchanged": on `memory()`, a `dur
  n: Int` from 0, `n.update(_ + 1)` twice → `n.use() == 2`;
  `n.swap(5) == 2`, then `n.use() == 5`; a `dur o: Option[Int]` holding
  `3`: `o.empty() == 3`, then `o.use() == Empty` (if `Option[Int]` fits
  a cell without references; else drop this case).
- "21.4 two bindings of an equal key are the same durable state": `dur
  a: Int = db.slot("k", 0)`, `dur b: Int = db.slot("k", 0)`,
  `a.update(_ + 1)` → `b.use() == 1`.
- "21.4 the Lazy[T] overload computes it only then": after a write to
  `"k"` and the end of the binding that wrote it (so the value comes
  from the store, not a live cell), `dur c: Int = db.slot("k", lazy
  (1 / zero()))` binds without a trap and reads the written value; on an
  empty key the lazy default is used.
- "21.4 the default is used only when the key holds nothing" (maintainer
  answer: nothing is written before the first commit): a binding of `"d"`
  with default 5 that never writes ends; a new binding of `"d"` with
  default 9 reads 9. After a write of 6 and the binding's end, a new
  binding with default 9 reads 6.
- "21.4 With different value types, the second slot returns
  KeyTypeClash", lifetime (maintainer answer): after the `Int` binding of
  `"k"` ends without a write, a `Str` binding of `"k"` binds; after a
  write and the end, it reaches `else` with `NoMigration`.
- "21.6 an atomic block commits its dur writes together": two `dur`s of
  one store updated in one `atomic` → both read the new values.
- "21.6 one that appears only at runtime makes the commit return
  MixedStores": `fn both(x: Dur[Int], y: Dur[Int]) -> () | StoreError
  { atomic { x.update(_ + 1); y.update(_ + 1) } }` called with `dur`s
  of two `memory()` stores → `MixedStores`, and both still read their
  old values; called with two `dur`s of one store → `()`.
- "21.6 an error value aborts it without rerun": an `atomic` that
  updates a `dur` then returns an error value leaves the `dur`
  unchanged.

Rust, `crates/crag-driver/tests/store.rs`:

- §21.6/§21.7 persistence: a program on a temp file increments a
  counter slot and prints it; run twice → prints 1, then 2.
- §21.4/§21.8 "fails with `NoMigration`": run 1 stores an `Int` at
  `"k"`; run 2, a program declaring `dur k: Str = db.slot("k", "")`,
  reaches `else` with `NoMigration` whose `stored` is `"Int"` (type
  names as the REPL shows them).
- §21.8 "a value that fails returns `SchemaMismatch`": run 1 with
  `type Percent = Int where this >= 0` stores 150; run 2 with
  `where this >= 0 and this <= 100` reaches `else` with
  `SchemaMismatch` whose `stored` and `declared` both name `Percent` as
  the REPL shows it; a run 2 where the stored value is 50 binds and
  reads 50, and a run 3 binds without a re-check (fingerprint now
  recorded; observable only through a runtime counter or a log, so
  optional).
- §21.5 "The stored key is the key type's identity together with the
  encoded value": run 1 stores under a boxed record key; run 2, the same
  program with one more type declared before the key type, finds the
  value. Expected to fail today (`crates/crag-runtime/src/key.rs:122-125`
  writes a program-specific type index); the test stays as the bug's
  failing test.
- §21.3/§23.6 close and backstop (maintainer answers): on a temp file,
  run 1 commits a write and calls `db.close()` → `()`; run 2 reads the
  value. A run that traps after a committed write with `durability:
  Buffered`, before `close`, still leaves the value readable by the next
  run (`abandonStore` syncs on the way out), and `abandonStore` does not
  run after a `close` that returned (§23.2 rule 5).
- §23.2 "a failed release is reported through the result": with a
  `FaultStore` whose `sync` fails (through a driver test hook, if one
  exists; else a `crag-runtime` test of `rt_store_close`), `close`
  returns a `CloseError`; in `abandonStore` the failure emits the signal
  `ReleaseFailed(resource: "Store", error: CloseError(…))` (maintainer,
  2026-11-18).
- §21.3 "a process opens a given file at most once", with writes: a
  program opens a temp file, writes a slot of a fresh schema, and while
  it holds the store a second `open` of the file reaches `else` with
  `AlreadyOpen`; after `close` the second open succeeds, reads the
  value, writes again, and the file holds that schema's descriptor
  once (checked on the backend's `descriptors()` after the run).
- §21.1 "never as a trap": with a `FaultStore`-backed store (through a
  driver test hook, if one exists; else a `crag-runtime` test of the
  entry point) a failing commit makes `update` return `StoreFault`.

## Out of scope

- Suspending the fiber at the commit (see above).
- `Buffered` sync failures, `StoreSyncFailed`, `ReadOnly` (§21.7) and
  `sync` (Plan §11.11.10).
- Migration (Plan §11.11.8), reclamation (§11.11.9), maps and stored
  references.
