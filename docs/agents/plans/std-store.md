# Plan: `std.store`, the `rt_store_*` entry points and binding a `dur`

Status: no open questions; it starts after `resource-forms.md` is
built. Build order for Plan §11.11.7: 1. `slot-table.md`,
2. `else-binding.md`, 3. `resource-forms.md`, 4. `std-store.md` (this),
5. `dur-access.md`. Maintainer answers of 2026-11-18 are folded in
(`docs/agents/decisions.md`).

## Open questions

None. Answered by the maintainer on 2026-11-18: when `abandonStore`'s
best-effort sync fails it emits `ReleaseFailed(resource: "Store", error:
<the CloseError>)` (§23.8 item 6), with `CloseError(..Error, message:
Str)` carrying the sync failure's text.

Decided by the maintainer (2026-11-18), followed here:

- `Store` is a real resource type (Chapter 23), declared as §21.3 does;
  a forgotten `close` is a compile error (`resource-forms.md`).
- `close(s: Store) -> () | CloseError`, `Closable`'s consume function
  (§23.2); a failed final sync is a `CloseError`.
- `abandonStore`, the `Dispose` backstop, runs only on a trap or
  cancellation (§23.6): best-effort final sync, then release; a failed
  sync emits `ReleaseFailed(resource: "Store", error: <the CloseError>)`.
- The condition fingerprint covers condition names and normalized texts
  only; `SchemaMismatch`/`NoMigration` strings are type names as the
  REPL shows them; `memory()` is not `io`; `StoreError` stays in
  `std/core.crag`.
- `DUR_CELL_INDEX` header discrimination; slot value types limited to
  `ref_storage` types, E0901 otherwise.
- §21.1's "close(s) -> () | StoreError" and §21.3's "the store closes in
  its `Immediate` `Dispose` handler" disagreed with these answers. Settled
  2026-11-25: the spec now has `close(s) -> () | CloseError` (§21.1) and
  closing as the consume function, with `abandonStore` as the trap and
  cancellation backstop (§21.3).

Noted, not asked:

- §21.3's bullet "`Lazy` leaves syncing to the operating system"
  disagreed with its declaration `Full | Flush | Buffered`; Plan ch. 12's
  status chose `Buffered`, as `crag_dur::Durability` has it. Settled
  2026-11-25: the bullet now says `Buffered`.
- Plan §11.11.7 cites "§23.8" for opaque resource types; the rules are
  §23.2–§23.3.
- `encode_key` writes a boxed record key's own type index
  (`crates/crag-runtime/src/key.rs:35-37`, `:122-125`), which differs
  between programs. `dur-access.md` has the failing test; `head_key`
  takes the bytes as they come, so nothing here depends on it.

## How programs open slots

`Store` is a resource: it lives in an `ext` binding that must be closed
on every path, and `slot` borrows it (§21.1 "Functions such as slot
borrow it"), so it is called through `use` or on a borrowed parameter,
never on the binding (§23.3.2, §23.8 item 1). The `dur` bindings live
inside that borrow, which is how "every dur binding of a store ends
before its owner releases it" (§21.1) holds:

```crag
fn count(db: Store) -> Int | StoreError {
  dur hits: Int = db.slot("hits", 0) else e { return e }
  hits.use()
}

fn main() -> () | StoreError | CloseError {
  ext db = memory()
  let n = db.use { s -> count(s) }
  db.close()
  ...
}
```

## Task

Make a `dur` binding open and bind a real slot of a real `Store`. Add
`std/store.crag` with `Store` (`is { Closable, Immediate } on Dispose
abandonStore`), `open`, `memory`, `close`, `abandonStore`, both `slot`
overloads, `Durability`, `Now`, `OnRead` and `Migrate[T]`; a
`RuntimeStore` built-in handle type; the entry points `rt_store_open`,
`rt_store_memory`, `rt_store_slot`, `rt_store_revalidate`,
`rt_store_close` and `rt_store_abandon` over `slot-table.md`'s
`open_slot`/`revalidate`; the compile-time slot schema (type hash,
condition fingerprint, name) and key prefix; a deep condition check for
the re-check; MIR for a `dur` bind (replacing the trap at
`crates/crag-mir/src/build/stmt.rs:112`) and for the reads `use` and
`use { … }` of a `dur` (replacing the trap at
`crates/crag-mir/src/build/cell.rs:188` for those two). Writes stay
trapping until `dur-access.md`. Milestone M8, Plan §11.11.7 "Wiring",
bullets 1–3.

## Spec refs

- §21.1: "Store.open and memory are acquirers, the scope that binds the
  store with ext owns it … Functions such as slot borrow it, and every
  dur binding of a store ends before its owner releases it."
- §21.3: "A `Store` is an opaque type of std.store, backed by the
  runtime (§19.2), holding one storage file. Its configuration is fixed
  when it is opened; a process opens a given file at most once.";
  declaration `pub opaque type Store(handle: RuntimeStore) is {
  Closable, Immediate } on Dispose abandonStore`, `fn open(path: Str,
  mapSize: Int, durability: Durability = Full) -> Store | StoreError`,
  `fn memory() -> Store`, `type Durability = Full | Flush | Buffered`.
- §21.3: "`Store.open` is an `io` function in `std.store` … Opening a
  file the process already holds returns `AlreadyOpen`."; "`Store.memory()`
  has the same semantics without a file, for tests."
- §23.2: `form Closable[T] { consume close(r: T) -> () | CloseError }`
  (maintainer: `Store`'s `close` is this).
- §23.6: a trap "runs the `Dispose` handler of every live resource it
  drops … at once for an Immediate type"; "A trap inside a consume
  function: The resource counts as released, and `Dispose` does not run
  for it".
- §21.4: `fn slot[K, T](s: Store, key: K, default: T, migrate: Now |
  OnRead = OnRead) -> Slot[T] | StoreError where Ordered[K], K is
  Storable, T is Storable` and the same with `default: Lazy[T]`; "The
  default is used only when the key holds nothing. As for `orElse`
  (§3.6.1), the `Lazy[T]` overload computes it only then."; "`slot` is
  an `io` function".
- §21.2: "The right-hand side must produce `Slot[T] | StoreError`
  (§21.4). The `else` part follows §7.1.1"; "The access functions of
  §9.3 … apply unchanged."; §21.7: "`use` and its snapshot form read
  without committing and return no `StoreError`."
- §21.5: "A key is any `Storable` value whose type also fits `Ordered`
  (§4.7)."; "The stored key is the key type's identity together with
  the encoded value."; "Runtime handles such as `Store` … are opaque
  types without a codec, so the same rule excludes them."
- §21.8: fingerprint, `SchemaMismatch`, `NoMigration`; `pub distinct
  type Migrate[T](..LifecycleHandler) where HandlerForm[(_) -> T, is
  Pure]`.
- §3.6.2: "its runtime tag is its complete type, type arguments
  included" (what `SlotSchema.ty` hashes).
- Plan §11.11.7 Wiring: "`rt_store_slot` runs `open_slot` and returns
  the `Slot[T]` word — the `Arc<DurCell>` behind a box — or the
  `StoreError` … A `dur` bind consumes the slot word into the binding's
  cell"; "`slot` is the callee the one-store check of 11.11.5 already
  resolves store provenance through".

## Files to touch

| Path | Crate | Change |
| --- | --- | --- |
| `std/store.crag` (new) | std | `import std.resource`; `type RuntimeStore`; `pub opaque type Store(handle: RuntimeStore) is { Closable, Immediate } on Dispose abandonStore`; tags `Full`, `Flush`, `Buffered`, `Now`, `OnRead`; `pub type Durability`; `Migrate[T]` as §21.8 declares it; acquirers `open`, `memory`; consume `close(s: Store) -> () \| CloseError`; `abandonStore` (best-effort sync, release, `emit ReleaseFailed(resource: "Store", error: CloseError(message: …))` on failure); both `slot`s, written in Crag over private body-less intrinsics `storeOpen`, `storeMemory`, `storeSlot[K, T]`, `storeSlotWord[T]`, `storeStored[T]`, `storeValid[T]`, `storeRevalidate[K, T]`, `storeClose`, `storeAbandon`, `storeText`. The `Lazy[T]` overload probes first and forces the default only on `Empty`. After a passed `storeValid`, both `slot` bodies handle every outcome of `storeRevalidate`, not just words: `revalidate` (`crates/crag-runtime/src/store.rs:261`) opens as a probe, so it returns `Opened::Empty` when the slot's head vanished since the `Check`, and `Check` again when the head moved. On the empty status the body computes the default (the `Lazy[T]` overload forces it there) and re-opens with `storeSlot` and the default's words (`SlotDefault::Words`); on `Check` it re-runs the check, as after the first open. |
| `crates/crag-types/src/ty.rs`, `def.rs:74`, `marker.rs:228` | crag-types | `Builtin::RuntimeStore` (module `std.store`), not `Solid`, not `Storable`, as `RuntimeSocket`. |
| `crates/crag-types/src/effect.rs:243` | crag-types | `std.store`'s intrinsics are `io`, except `storeMemory` (maintainer: `memory()` is not `io`). |
| `crates/crag-types/src/canonical.rs` | crag-types | `condition_fingerprint(db, program, ty) -> [u8; 32]` (tracked): blake3 over the names and `Condition::text` of the conditions of every declared type reachable from `ty` through fields, parents, union members and type arguments, in `type_hash` order. |
| `crates/crag-mir/src/ir.rs`, `build/call.rs:95` | crag-mir | `Intrinsic::{StoreOpen, StoreMemory, StoreSlot { key, value }, StoreSlotWord, StoreStored { value }, StoreValid { value }, StoreRevalidate { key, value }, StoreClose, StoreAbandon}`; `storeText` maps to `IoReadBytes` as `std.transport` does (`call.rs:112`). |
| `crates/crag-mir/src/build/entry.rs` | crag-mir | `Entry::Valid`: whether a value satisfies every condition reachable from its type (the type and its parents, as `check_conditions` walks them at `:319`, then fields and union members), calling each type's `Entry::Check` (`:284`); returns `Bool`, never traps. |
| `crates/crag-mir/src/build/stmt.rs:112` | crag-mir | A `dur` bind: evaluate the value, test the `Slot[T]` member as `let … else` does, run the `else` part on the rest, else move the slot word into the binding's local (the `Dur[T]`). |
| `crates/crag-mir/src/build/cell.rs:188` | crag-mir | `Access::Get` and `Access::Use` of a `Dur` go the ref read path; `Update`, `Swap`, `Empty` keep the trap for `dur-access.md`. |
| `crates/crag-mir/src/build.rs:201` | crag-mir | `RuntimeStore` beside `RuntimeSocket`. |
| `crates/crag-abi/src/lib.rs:323`, `protocol.rs:787`, `:1006` | crag-abi | `CountedField::Store(u32)` and `CountedField::Dur(u32)` with their wire tags; `DUR_CELL_INDEX`. |
| `crates/crag-abi/src/runtime_fn.rs` | crag-abi | `StoreOpen = 118`, `StoreMemory = 119`, `StoreSlot = 120`, `StoreClose = 121`, `StoreRevalidate = 122`, `StoreAbandon = 123`, with their status constants (bound, empty, check, error). |
| `crates/crag-backend/src/layout.rs:80-87`, `:345`, `flat.rs:345-352`, `tree.rs:1240` | crag-backend | `RuntimeStore` boxed with `CountedField::Store`; `Slot[T]` and `Dur[T]` boxes of one word with `CountedField::Dur`. |
| `crates/crag-backend/src/lower/intrinsic.rs` | crag-backend | Lower the store intrinsics: the schema bytes (`SlotSchema::encode` of `type_hash`, `condition_fingerprint`, the name) and the key type's `type_hash` as static data (`static_data`, `lower/rvalue.rs:386`), the key's shapes handle (`value_shapes`, `:559`), the default's cell words; arguments past the fourth in the scratch words as `TransportDecode` does (`intrinsic.rs:720`). A `T` without `ref_storage` or with pointers is `Unsupported("slots of this type")` (E0901). A `Dur`'s cell address is the `DurCell`'s cell, loaded from the box (`cell_addr`, `rvalue.rs:595`, gains the `Dur` case). |
| `crates/crag-runtime/src/store.rs`, `dur.rs` | crag-runtime | `rt_store_open` (`LmdbStore::open`), `rt_store_memory` (`MemStore`), `rt_store_slot` (`encode_key` with the key's shapes, `head_key`, `open_slot`), `rt_store_revalidate`, `rt_store_close` (final sync, writer stopped, backend released so the file can be opened again; a failed sync is the `CloseError`'s cause), `rt_store_abandon` (the same, best effort, reporting failure for the signal); release of `CountedField::Store`/`Dur` in `rc.rs`; `DurCell` `#[repr(C)]` with a header-shaped prefix holding `DUR_CELL_INDEX` before its `Cell`. |
| `crates/crag-runtime/src/refs.rs`, `stm.rs` | crag-runtime | `rt_ref_read` and `rt_tx_read` look at the type index in the header word before the cell: `DUR_CELL_INDEX` means a `DurCell` (snapshot read; `read_dur` in a block). |
| `crates/crag-runtime/src/lib.rs:179` | crag-runtime | Addresses of the new entry points. |

Layers: every edge exists (`crag-types` has blake3; backend → abi,
types; runtime → abi, dur). No new crate.

## Existing code to reuse

- What `resource-forms.md` builds: `Closable`, `CloseError`,
  `ReleaseFailed`, `ext … else`, consume calls, the release check.
- Body-less std intrinsics and their MIR table: `std/io.crag:134-156`,
  `crates/crag-mir/src/build/call.rs:95-200`; type-argument intrinsics
  `Intrinsic::StreamNew { value }` (`call.rs:126`,
  `crates/crag-backend/src/lower/intrinsic.rs:227`).
- `RuntimeSocket` end to end as the model of a runtime handle:
  `crag-types/src/ty.rs:101,144,180`, `def.rs:74`, `marker.rs:228`,
  `crag-backend/src/layout.rs:87,345`, `flat.rs:352`, `tree.rs:1240`,
  `crag-mir/src/build.rs:201`, `crag-runtime/src/net.rs:259`.
- `type_hash` (`crates/crag-types/src/canonical.rs:45`), `fields_of`,
  `parent` (`crag-types/src/relate.rs`), `Condition`
  (`crates/crag-hir/src/hir.rs:151`).
- `check_entry` / `check_conditions`
  (`crates/crag-mir/src/build/entry.rs:284`, `:319`).
- `let … else` lowering (`stmt.rs:57-78`).
- `ref_access` read path (`cell.rs:170-222`), `RefRead`/`RefDone`
  lowering (`intrinsic.rs:55-67`).
- `value_shapes`, `static_data`, `cell_addr`
  (`crates/crag-backend/src/lower/rvalue.rs:559`, `:386`, `:595`).
- `encode_key` (`crates/crag-runtime/src/key.rs:66`); `LmdbStore::open`
  with `AlreadyOpen` (`crates/crag-dur/src/lmdb.rs:141`); `MemStore`;
  `NodeStore::sync` (`crates/crag-dur/src/lib.rs:228`);
  `slot-table.md`'s `open_slot`, `revalidate`, `head_key`, `SlotSchema`.
- The type checker's `dur` bind (`crates/crag-types/src/infer/stmt.rs:226`)
  and the compile-time one-store check (`effect.rs:934`), unchanged.

## New public APIs

- `std.store` (Crag), as listed under Files; signatures exactly as
  §21.3, §21.4 and §23.2 declare them.
- `pub fn condition_fingerprint<'db>(db: &'db dyn Db, program: Program,
  ty: Ty<'db>) -> [u8; 32]` — the fingerprint §21.8 records with each
  type.
- `Entry::Valid` (MIR) — "a value of this type satisfies every value
  condition reachable from it" (§21.8 re-check).
- `CountedField::{Store, Dur}`, `RuntimeFn::{StoreOpen, StoreMemory,
  StoreSlot, StoreRevalidate, StoreClose, StoreAbandon}`,
  `DUR_CELL_INDEX` in `crag-abi`, each documented with its entry
  point's signature as the existing ones are.

## Tests to add (test-author)

Conformance, `tests/spec/ch21/` (new project, `package conformance.ch21
0.1`, `runtime 0.0`), programs shaped as under "How programs open
slots" (`ext db = memory()`, `db.use { s -> … }`, `db.close()`):

- `slots.crag`:
  - "21.4 the default is used when the key holds nothing": `dur n: Int =
    s.slot("n", 7) else e { … }`, then `n.use() == 7` and
    `n.use { v -> v + 1 } == 8`.
  - "21.4 a second slot of the key with another value type returns
    KeyTypeClash": with `dur a: Int = s.slot("k", 0)` live, `dur b: Str
    = s.slot("k", "x") else e { … }` reaches its `else` with a
    `KeyTypeClash`.
  - "21.4 two bindings of an equal key … are the same durable state",
    read side: with `dur a: Int = s.slot("k", 1)` live, `dur b: Int =
    s.slot("k", lazy (1 / zero()))` binds without a trap and reads 1
    (maintainer answer: the live cell is the shared state).
  - "21.5 keys of different types never collide": `s.slot(1, 10)`,
    `s.slot("1", 20)` and `s.slot(TenantKey(1), 30)` (a `distinct type
    TenantKey(id: Int)`), all `Int` slots, read 10, 20 and 30.
- `stores.crag`: "21.3 memory gives a store": `ext db = Store.memory()`
  and `ext db = memory()` both bind a slot, and `db.close()` returns
  `()`.

Rust, `crates/crag-driver/tests/store.rs` (new):

- §21.3 "Opening a file the process already holds returns
  `AlreadyOpen`": a program opens one temp file twice → the second
  `ext` reaches its `else` with `AlreadyOpen`; after `close`, opening
  again succeeds.
- §21.3 "`Store.open` is an `io` function": `open` inside an `is Pure`
  function is the effect error; `memory()` inside one is accepted
  (maintainer: `memory()` is not `io`).
- §21.1/§23.3.4 "a forgotten close is a compile error": `ext db =
  memory()` without `db.close()` → the release diagnostic of
  `resource-forms.md`; `let db = memory()` → the "use `ext`" diagnostic;
  `db.slot("k", 0)` on the binding → the "call through `use`"
  diagnostic.
- §23.6 backstop: a program that traps after `ext db = open(…)` and a
  committed write (needs `dur-access.md`, so this test lands there).
- §21.4 `where Ordered[K]`: `s.slot(["a": 1], 0)` (a map key) is refused
  with the existing unsatisfied-bound code; §21.5 a slot whose value
  type is `Store` is refused with `PARAM_NOT_STORABLE`.
- Plan §11.11.7 "the compile-time check lights up unchanged": an
  `atomic` block updating `dur`s from `slot` calls on two borrowed
  stores is E0808.
- A slot of a type with references (`Str`) is E0901, not a trap.
- §21.8 fingerprint: `condition_fingerprint` differs between two
  programs whose only difference is a tightened `where` on the value
  type, is equal when only whitespace in the condition differs, and is
  equal when only the body of a function the condition calls differs
  (maintainer answer); `type_hash` is equal in all.
- §21.4 "The default is used only when the key holds nothing", on the
  re-check path: the slot's head is removed between the `Check` and
  `revalidate` (on the backend directly, since `remove` is out of
  scope) → `rt_store_revalidate` gives the empty status, and the `slot`
  body binds a cell of the default (the `Lazy[T]` overload forcing it
  only then) instead of trapping or reading stale words. A
  `crates/crag-runtime/tests/slots.rs` case pins `revalidate` →
  `Opened::Empty` for a removed head; the `slot` body's branch is covered
  through a driver test hook, if one exists, else by that runtime test
  plus a review of `std/store.crag`.
- `Entry::Valid`: a value of `type Percent = Int where this >= 0 and
  this <= 100` passes for 50 and fails for 150; a record with a
  `Percent` field fails when the field does.

## Out of scope

- Durable writes, their `StoreError` results, runtime `MixedStores` end
  to end, restart and program-version tests, the trap backstop test:
  `dur-access.md`.
- `remove`, `sync`, `slots`, `stats` (Plan §11.11.9, §11.11.10);
  migration (§11.11.8); `StaleSnapshot`, `StoreSyncFailed` (§21.7).
- `using` over a store (`resource-forms.md` leaves `using` out).
- Slot values with references, maps and stored references.
