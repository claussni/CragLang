# Plan: slot table and stored type descriptors (runtime side)

Status: ready for test-author (maintainer answers of 2026-11-18,
`docs/agents/decisions.md`). Plan order for Plan §11.11.7:
1. `slot-table.md` (this), 2. `resource-forms.md`, 3. `std-store.md`,
4. `dur-access.md`. This part touches no compiler code and can start
now.

## Open questions

None. Answered by the maintainer on 2026-11-18:

1. Opening a slot whose key holds nothing writes nothing; the default
   and the descriptor reach the store with the first commit (as
   `DurStore::slot_words` does, `crates/crag-runtime/src/dur.rs:91-93`).
   A live in-process cell of the key is the shared state, so a second
   binding binds to it and a `Lazy[T]` default is not computed.
2. `KeyTypeClash` holds only while a binding of the first value type is
   alive (the Plan's `Weak<DurCell>`); after it ended, the next `slot`
   goes by what the store holds (binds when nothing is stored, else
   `NoMigration`).

Also decided (same entry): one slot table per `DurStore`; a runtime
one-store violation is returned by the commit; `SchemaMismatch` and
`NoMigration` strings are type names as the REPL shows them.

Background:

- §21.6 says a runtime one-store violation "makes the commit return
  `MixedStores`"; Plan §11.11.7 says "an access against a second store
  fails the atomic block". The spec wins (maintainer, 2026-11-18): the access is recorded, the
  body runs on, and the commit returns `MixedStores` (a block that
  leaves earlier with its own error returns that error). Today
  `write_dur` returns `MixedStores` at the write
  (`crates/crag-runtime/src/stm.rs:477`) and `read_dur` does not check
  at all; both change here.
- The Plan says the `SlotTable` is "per process". Keys are per store
  (two stores may both hold `"hits"`), so the table here is per
  `DurStore`, which is the per-process table keyed by store.

## Task

The runtime half of slots, tested in Rust against `MemStore` and
`FaultStore`, with no compiler and no `std` change: the stored type
descriptor and its byte format, a descriptor table per store that keeps
each descriptor once, a slot table per store that gives equal keys one
cell and refuses another value type, `HeadKey` construction,
`open_slot` with its outcomes (bind, empty, re-check, `KeyTypeClash`,
`NoMigration`), `revalidate` after a re-check, and the runtime half of
the one-store check. Generated code drives the lazy default and the
condition re-check, since the runtime never calls Crag code
(`crates/crag-runtime/src/refs.rs:31`), so `open_slot` returns what
generated code must do next instead of taking closures. Milestone M8,
Plan §11.11.7 ("Data structures", "Functions", last two "Wiring"
bullets).

## Spec refs

- §21.4: "Two bindings of an equal key with the same value type in one
  process are the same durable state. With different value types, the
  second `slot` returns `KeyTypeClash`."
- §21.4: "The default is used only when the key holds nothing. As for
  `orElse` (§3.6.1), the `Lazy[T]` overload computes it only then."
- §21.4: "A slot that already holds another type is migrated (§21.8) or
  fails with `NoMigration`."
- §21.5: "The stored key is the key type's identity together with the
  encoded value. Keys of different types never collide".
- §21.8: "A store records the complete type (§3.6.2) of every stored
  value."
- §21.8: "Identity is name and fields (§3.3), so a tightened `where`
  alone is no type change. The store records a fingerprint of the value
  conditions with each type; a changed fingerprint makes `slot`
  re-check the stored values, and a value that fails returns
  `SchemaMismatch`."
- §21.8: "No chain reaching the declared type makes `slot` return
  `NoMigration`." (No chains exist before Plan §11.11.8.)
- §21.6: "One `atomic` block may touch `ref` and `dur` bindings
  together, with the `dur` bindings from at most one store … one that
  appears only at runtime makes the commit return `MixedStores`."
- §21.6: "An error value aborts it without rerun".
- §21.7: `pub type SchemaMismatch(..StoreError, stored: Str, declared:
  Str)`, `pub type NoMigration(..StoreError, stored: Str)`,
  `pub type KeyTypeClash(..StoreError)`.
- Plan §11.11.7: "`SlotTable` — per process, `HeadKey → (DescriptorId,
  Weak<DurCell>)`, so equal keys share one cell"; "`open_slot`
  dispatches on the descriptor comparison: an equal descriptor binds;
  an equal type with a changed condition fingerprint runs `revalidate`
  … a different type identity goes to migration (11.11.8) and is
  `NoMigration` until that section is built."

## Files to touch

| Path | Crate | Change |
| --- | --- | --- |
| `crates/crag-abi/src/schema.rs` (new), `crates/crag-abi/src/lib.rs` | crag-abi (layer 0) | `SlotSchema` and its byte format; `pub mod schema`. No new dependency. |
| `crates/crag-dur/src/lib.rs` | crag-dur (layer 1) | `NodeStore::descriptors()`, listing every stored descriptor. |
| `crates/crag-dur/src/lmdb.rs`, `mem.rs`, `fault.rs` | crag-dur | Implement `descriptors()` (LMDB: iterate the `types` table; fault: pass through, injectable). `heed` stays in this crate. |
| `crates/crag-runtime/src/store.rs` (new), `crates/crag-runtime/src/lib.rs` | crag-runtime (layer 6) | `head_key`, `DescriptorTable`, `SlotTable`, `open_slot`, `revalidate`, `atomic_words`; `pub mod store`. |
| `crates/crag-runtime/src/dur.rs` | crag-runtime | `DurStore` owns its `SlotTable` and `DescriptorTable`; `DurCell` gets a `Drop` that leaves the table (or the table prunes dead `Weak`s on lookup); `slot_words` becomes a wrapper over `open_slot` with a fixed raw-words schema, keeping its signature so `crates/crag-runtime/tests/dur.rs` passes unchanged. |
| `crates/crag-runtime/src/stm.rs` | crag-runtime | `read_dur` records the store too; a second store sets a `mixed` flag instead of failing at once; `commit` and `store_durable` return `MixedStores` when the flag is set, writing nothing; `store_durable` puts each pending descriptor of a moved head into `batch.descriptors` and marks it stored after a committed batch. |

Layers: crag-runtime already depends on crag-abi and crag-dur; crag-dur
gains no dependency. No new crate, no new edge.

## Existing code to reuse

- `crag_dur::{DescriptorId, HeadKey, Head, HeadMove, CommitBatch}`:
  `crates/crag-dur/src/lib.rs:61`, `:67`, `:72`, `:81`, `:92` (the
  `descriptors` field at `:95` already carries new descriptors).
- `NodeStore::descriptor`, `allocate_descriptor`, `head`:
  `crates/crag-dur/src/lib.rs:202`, `:208`, `:224`; LMDB's `types`
  table `crates/crag-dur/src/lmdb.rs:174`, `:367`; `MemStore`
  `crates/crag-dur/src/mem.rs:137`, `:196`.
- `StoreError::{KeyTypeClash, NoMigration, SchemaMismatch, MixedStores}`:
  `crates/crag-dur/src/lib.rs:124`.
- `DurStore`, `slot_words`, `DurCell`, `KIND_WORDS`:
  `crates/crag-runtime/src/dur.rs:57`, `:95`, `:179`, `:54`.
- `TxLog::read_dur`, `write_dur`, `store_durable`, `headless`:
  `crates/crag-runtime/src/stm.rs:436`, `:469`, `:510`, `:426`;
  `DurCell::update` (`dur.rs:235`) as the model for `atomic_words`.
- `crag_abi::wire::{Reader, Malformed}` for the schema's byte format
  (`crates/crag-abi/src/wire.rs`).

## New public APIs

```rust
// crates/crag-abi/src/schema.rs
/// What a store records of a slot's value type (Plan §11.11.7, the
/// stored "TypeDescriptor"; Spec §21.8): the hash of its complete type,
/// the fingerprint of the value conditions reachable from it, and its
/// name as the REPL shows it, for errors and `slots`. Written by the
/// backend, read by the runtime; stored once per store under a
/// `DescriptorId`.
pub struct SlotSchema { pub ty: [u8; 16], pub conditions: [u8; 32], pub name: String }
impl SlotSchema {
    /// A format byte, then `ty`, `conditions`, the name's length (u32 LE) and bytes.
    pub fn encode(&self) -> Vec<u8>;
    pub fn decode(bytes: &[u8]) -> Result<SlotSchema, Malformed>;
}

// crates/crag-dur/src/lib.rs, on NodeStore
/// Every stored descriptor, for the runtime's table of a store.
fn descriptors(&self) -> Result<Vec<(DescriptorId, Vec<u8>)>, StoreError>;

// crates/crag-runtime/src/store.rs
/// A slot's head key: the key type's 16-byte identity, then the key's
/// `encode_key` bytes (Plan §11.11.7, Spec §21.5).
pub fn head_key(key_type: &[u8; 16], key: &[u8]) -> HeadKey;

/// The default of an open: its words, or none yet, for the `Lazy[T]`
/// overload, which generated code computes only on `Opened::Empty`.
pub enum SlotDefault { Words([u64; 2]), Probe }

/// `migrate: Now | OnRead`. Both give `NoMigration` until Plan §11.11.8.
pub enum MigrateMode { OnRead, Now }

pub enum Opened {
    /// The slot's cell: shared with every live binding of the key.
    Bound(Arc<DurCell>),
    /// The key holds nothing and the open was a probe; nothing was
    /// entered in the table.
    Empty,
    /// The stored type is the declared one with another condition
    /// fingerprint: generated code checks `words` against the declared
    /// conditions, then calls `revalidate` with `head`, or returns
    /// `SchemaMismatch { stored, declared }` itself.
    Check { words: [u64; 2], head: u64, stored: String },
}

/// Opens the slot at `key` for a value of the `declared` schema.
pub fn open_slot(store: &Arc<DurStore>, key: HeadKey, declared: &SlotSchema,
                 default: SlotDefault, migrate: MigrateMode) -> Result<Opened, StoreError>;

/// Binds after a passed re-check: the cell holds the words of head
/// version `head` under the declared descriptor, which the next commit
/// of the slot records. If the head moved since, the open starts over
/// and may ask for another check.
pub fn revalidate(store: &Arc<DurStore>, key: HeadKey, declared: &SlotSchema,
                  head: u64) -> Result<Opened, StoreError>;

/// A headless block over several durable cells, as `DurCell::update`
/// is over one: reruns on conflict; `MixedStores` when the cells are
/// in two stores (Spec §21.6). For tools and tests.
pub fn atomic_words(cells: &[Arc<DurCell>],
                    f: impl FnMut(&mut [[u64; 2]])) -> Result<(), StoreError>;
```

`open_slot`, in order, under the store's slot-table lock:

1. A live entry for `key`: same type hash → `Bound(that cell)`;
   another → `KeyTypeClash`.
2. Read the head. None → `Probe` gives `Empty`; `Words(d)` makes a cell
   holding `d` under the declared descriptor (allocated and pending if
   new), enters it, `Bound`. Nothing is written (answer 1).
3. A head: look its descriptor up (`DescriptorId(0)` or an unknown id →
   `StoreFault`). Equal type hash and fingerprint → cell of the stored
   words, `Bound`. Equal type hash, other fingerprint → `Check`.
   Other type hash → `NoMigration { stored: <stored name> }`, whatever
   `migrate` says.

`SchemaMismatch` is built by generated code from `Check.stored` and the
declared name (plan `std-store.md`), so the runtime never needs the
result of a condition.

## Tests to add (test-author)

Rust, `crates/crag-runtime/tests/slots.rs` (new), against `MemStore`,
through the public API above. Each test cites its sentence.

1. §21.4 "used only when the key holds nothing": `open_slot` with
   `Words([7, 0])` on an empty store → `Bound`, `cell.get() == [7, 0]`;
   `nodes().head(key)` stays `None` (maintainer answer 1); after the
   first commit through the cell the head exists and its descriptor is
   stored.
2a. A second open of the key, with `Probe`, while the first cell lives →
   `Bound(that cell)`, not `Empty` (answer 1: the live cell is the
   shared state; the lazy default is not computed).
2. `Probe` on an empty key → `Empty`, and a later `Words` open still
   makes a fresh cell (nothing entered by the probe).
3. §21.4 "the same durable state": two opens of one key and schema →
   `Arc::ptr_eq`; an update through one is read through the other.
4. §21.4 "the second `slot` returns `KeyTypeClash`": open with schema
   A, then with schema B (other `ty`) while the first cell lives →
   `Err(KeyTypeClash)`.
5. Maintainer answer 2: after the first cell is dropped, the open with B →
   `Bound` when nothing was stored; after a commit of A,
   `NoMigration { stored: A.name }`.
6. §21.5 "Keys of different types never collide": `head_key` of the
   same `encode_key` bytes with two key-type prefixes → two cells, each
   with its own default.
7. §21.4 "migrated (§21.8) or fails with `NoMigration`": commit a value
   under A, open a new `DurStore` on the same `MemStore` with B →
   `Err(NoMigration { stored })`, `stored == A.name`, for both
   `MigrateMode`s.
8. §21.8 "a changed fingerprint makes `slot` re-check the stored
   values": commit under A, reopen with A' (same `ty`, other
   `conditions`) → `Check { words, head, stored }` with the committed
   words; `revalidate(.., head)` → `Bound`; the next update's commit
   moves the head to A''s descriptor; a fresh `DurStore` then opens with
   A' → `Bound` without `Check`.
9. `revalidate` with a stale `head` (the head moved by a direct
   `NodeStore::commit` meanwhile) → `Check` again with the new words.
10. Descriptors stored once: two slots with one schema, both committed →
    `descriptors()` lists one entry; a fresh `DurStore` on the same
    backend reuses its id (no second entry after more commits).
11. A pending descriptor rides the first commit: with `FaultStore`
    failing that commit, the descriptor is not stored and the next
    commit of the slot stores it.
12. §21.6 "makes the commit return `MixedStores`": `atomic_words` over
    cells of two `DurStore`s → `Err(MixedStores)`, neither head moved;
    over two cells of one store → `Ok`, both heads moved in one commit
    (same version).
13. §21.6 for reads: `atomic_words` that only reads cells of two stores
    (returns the words unchanged) → `Err(MixedStores)`.
14. `SlotSchema::decode(encode(s)) == s`; truncated or bad-format bytes
    → `Malformed`.
15. `crates/crag-runtime/tests/dur.rs` passes unchanged (the
    `slot_words` wrapper).

## Out of scope

- `Store` as a resource type (Chapter 23): plan `resource-forms.md`.
- `std.store`, the `rt_store_*` entry points, schema and fingerprint
  computation, the MIR traps: plan `std-store.md`.
- Durable writes from generated code, `StoreError` results of
  `update`/`swap`/`empty`/`atomic`: plan `dur-access.md`.
- Migration (Plan §11.11.8): a different type identity is
  `NoMigration`.
- Values with references in slots (cells hold two raw words, `list` 0,
  `dur.rs:186-188`); maps and stored references.
- Suspending the task, rather than its worker thread, while the writer
  commits (`DurStore::commit`, `dur.rs:130`).
