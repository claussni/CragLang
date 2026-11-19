// This file is part of Crag.
//
// Copyright (C) 2026 Ralf Claussnitzer
//
// Crag is free software: you can redistribute it and/or modify it under the
// terms of the GNU General Public License as published by the Free Software
// Foundation, either version 3 of the License, or (at your option) any later
// version.
//
// Crag is distributed in the hope that it will be useful, but WITHOUT ANY
// WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
// A PARTICULAR PURPOSE. See the GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License along with
// Crag. If not, see <https://www.gnu.org/licenses/>.

//! The slot table and the stored type descriptors, runtime side (Plan
//! §11.11.7; Specification §21.4, §21.5, §21.6, §21.8; plan
//! `docs/agents/plans/slot-table.md`, whose test numbers the tests
//! name): `open_slot` and its outcomes, `revalidate`, `head_key`,
//! descriptors stored once per store, and the one-store rule of a
//! headless block, against `MemStore` and `FaultStore`.
//!
//! Each test quotes the sentence it checks. Where the specification
//! leaves a result open, the expected result is the maintainer's answer
//! of 2026-11-18 in `docs/agents/decisions.md` ("Slots and the Store
//! resource").

mod common;

use std::sync::Arc;

use crag_abi::schema::SlotSchema;
use crag_dur::fault::{Fault, FaultStore};
use crag_dur::mem::MemStore;
use crag_dur::{
    CommitBatch, CommitOutcome, DescriptorId, Head, HeadKey, HeadMove, NodeHeader, NodeStore,
    StoreError, encode_node,
};
use crag_runtime::dur::{DurCell, DurStore};
use crag_runtime::store::{
    MigrateMode, Opened, SlotDefault, atomic_words, head_key, open_slot, revalidate,
};

use common::watchdog;

/// The identity of the key type the tests key their slots with.
const KEY_TYPE: [u8; 16] = [0xA1; 16];

/// A schema whose type hash is sixteen `ty` bytes and whose condition
/// fingerprint is thirty-two `conditions` bytes.
fn schema(ty: u8, conditions: u8, name: &str) -> SlotSchema {
    SlotSchema {
        ty: [ty; 16],
        conditions: [conditions; 32],
        name: name.to_owned(),
    }
}

/// The schema most slots here are opened with.
fn counter() -> SlotSchema {
    schema(1, 1, "Int")
}

/// A value type with another identity than `counter`.
fn other() -> SlotSchema {
    schema(2, 1, "Str")
}

fn key(name: &[u8]) -> HeadKey {
    head_key(&KEY_TYPE, name)
}

/// What an open gave, for a failed expectation: `Opened` holds a cell
/// and promises no `Debug`.
fn outcome(opened: &Result<Opened, StoreError>) -> String {
    match opened {
        Ok(Opened::Bound(cell)) => format!("Bound(a cell holding {:?})", cell.get()),
        Ok(Opened::Empty) => "Empty".to_owned(),
        Ok(Opened::Check {
            words,
            head,
            stored,
        }) => format!("Check {{ words: {words:?}, head: {head}, stored: {stored:?} }}"),
        Err(e) => format!("Err({e:?})"),
    }
}

/// The cell of an open that must bind.
fn bound(opened: Result<Opened, StoreError>) -> Arc<DurCell> {
    match opened {
        Ok(Opened::Bound(cell)) => cell,
        other => panic!("the open gave {}, not Bound", outcome(&other)),
    }
}

/// Opens `name` with `declared` and the default `words`, reading
/// lazily, as `slot` without `migrate:`.
fn open(
    store: &Arc<DurStore>,
    name: &[u8],
    declared: &SlotSchema,
    words: [u64; 2],
) -> Result<Opened, StoreError> {
    open_slot(
        store,
        key(name),
        declared,
        SlotDefault::Words(words),
        MigrateMode::OnRead,
    )
}

/// Opens `name` without a default at hand, as the `Lazy[T]` overload
/// does first.
fn probe(store: &Arc<DurStore>, name: &[u8], declared: &SlotSchema) -> Result<Opened, StoreError> {
    open_slot(
        store,
        key(name),
        declared,
        SlotDefault::Probe,
        MigrateMode::OnRead,
    )
}

/// The head of `name` in the backend, none when the key holds nothing.
fn head(backend: &dyn NodeStore, name: &[u8]) -> Option<Head> {
    backend.head(&key(name)).unwrap()
}

/// The schema the backend stores under a head's descriptor.
fn stored_schema(backend: &dyn NodeStore, head: Head) -> SlotSchema {
    assert_ne!(
        head.descriptor,
        DescriptorId(0),
        "a committed slot's head names a stored descriptor"
    );
    let bytes = backend
        .descriptor(head.descriptor)
        .expect("the head's descriptor is stored");
    SlotSchema::decode(&bytes).expect("a stored descriptor decodes")
}

fn assert_same_schema(got: &SlotSchema, want: &SlotSchema) {
    assert_eq!(got.ty, want.ty, "the type hash");
    assert_eq!(got.conditions, want.conditions, "the condition fingerprint");
    assert_eq!(got.name, want.name, "the type's name");
}

/// Adds one to the first word of a cell.
fn bump(cell: &Arc<DurCell>) {
    cell.update(|[n, _]| [n + 1, 0]).unwrap();
}

/// Test 1. §21.4: "The default is used only when the key holds
/// nothing." Maintainer answer 1 (decisions.md, 2026-11-18): "Opening a
/// slot whose key holds nothing writes nothing; the default and the
/// descriptor reach the store with the first commit".
#[test]
fn the_default_binds_an_empty_key_and_reaches_the_store_with_the_first_commit() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());

    let hits = bound(open(&store, b"hits", &counter(), [7, 0]));
    assert_eq!(hits.get(), [7, 0], "the key held nothing: the default");
    assert!(
        head(&*backend, b"hits").is_none(),
        "the open wrote a head before any commit"
    );
    assert!(
        backend.descriptors().unwrap().is_empty(),
        "the open stored a descriptor before any commit"
    );

    bump(&hits);
    assert_eq!(hits.get(), [8, 0]);
    let moved = head(&*backend, b"hits").expect("a head after the first commit");
    assert_same_schema(&stored_schema(&*backend, moved), &counter());
    drop((hits, store));

    // The key holds a value now, so another default is not used.
    let store = DurStore::new(backend.clone());
    let hits = bound(open(&store, b"hits", &counter(), [100, 0]));
    assert_eq!(
        hits.get(),
        [8, 0],
        "the default replaced a stored value (§21.4)"
    );
}

/// Test 2. §21.4: "As for `orElse` (§3.6.1), the `Lazy[T]` overload
/// computes it only then." A probe of a key that holds nothing answers
/// `Empty`, so generated code computes the default; plan: "nothing was
/// entered in the table", so a later open with words still makes the
/// cell, of its own default.
#[test]
fn a_probe_of_an_empty_key_is_empty_and_enters_nothing() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());

    let first = probe(&store, b"hits", &counter());
    assert!(
        matches!(first, Ok(Opened::Empty)),
        "the probe gave {}, not Empty",
        outcome(&first)
    );
    assert!(head(&*backend, b"hits").is_none(), "the probe wrote a head");
    assert!(
        backend.descriptors().unwrap().is_empty(),
        "the probe stored a descriptor"
    );
    // Still empty: the probe bound nothing.
    let again = probe(&store, b"hits", &counter());
    assert!(
        matches!(again, Ok(Opened::Empty)),
        "the second probe gave {}, not Empty",
        outcome(&again)
    );

    let hits = bound(open(&store, b"hits", &counter(), [3, 0]));
    assert_eq!(hits.get(), [3, 0]);
    // The probe left no entry of another type either: this is no clash.
    drop(hits);
    let text = bound(open(&store, b"hits", &other(), [4, 0]));
    assert_eq!(text.get(), [4, 0]);
}

/// Test 2a. Maintainer answer 1 (decisions.md, 2026-11-18; plan, open
/// question 1): "A live in-process cell of the key is the shared state,
/// so a second binding binds to it and a `Lazy[T]` default is not
/// computed." The key holds nothing in the store yet, and the probe
/// still binds.
#[test]
fn a_probe_binds_to_the_live_cell_of_an_uncommitted_slot() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());

    let first = bound(open(&store, b"hits", &counter(), [7, 0]));
    assert!(head(&*backend, b"hits").is_none());
    let second = probe(&store, b"hits", &counter());
    let second = match second {
        Ok(Opened::Bound(cell)) => cell,
        other => panic!(
            "the probe gave {}, not the live cell of the key",
            outcome(&other)
        ),
    };
    assert!(Arc::ptr_eq(&first, &second), "two cells for one key");
    assert_eq!(second.get(), [7, 0]);
}

/// Test 3. §21.4: "Two bindings of an equal key with the same value
/// type in one process are the same durable state."
#[test]
fn two_bindings_of_a_key_and_type_share_one_cell() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());

    let first = bound(open(&store, b"hits", &counter(), [7, 0]));
    // The second binding's default is not used: the state exists.
    let second = bound(open(&store, b"hits", &counter(), [9, 0]));
    assert!(Arc::ptr_eq(&first, &second), "two cells for one key");
    assert_eq!(second.get(), [7, 0]);

    bump(&first);
    assert_eq!(second.get(), [8, 0], "an update through one binding");
    bump(&second);
    assert_eq!(first.get(), [9, 0], "an update through the other");

    // The same holds for a slot the store already holds.
    drop((first, second, store));
    let store = DurStore::new(backend.clone());
    let first = bound(open(&store, b"hits", &counter(), [0, 0]));
    let second = bound(open(&store, b"hits", &counter(), [0, 0]));
    assert!(Arc::ptr_eq(&first, &second), "two cells for a stored key");
    assert_eq!(first.get(), [9, 0]);
}

/// Test 4. §21.4: "With different value types, the second `slot`
/// returns `KeyTypeClash`."
#[test]
fn a_second_binding_of_another_value_type_is_a_key_type_clash() {
    let _watchdog = watchdog("a slot test");
    let store = DurStore::new(Arc::new(MemStore::new()));

    let first = bound(open(&store, b"hits", &counter(), [7, 0]));
    let second = open(&store, b"hits", &other(), [1, 0]);
    assert!(
        matches!(second, Err(StoreError::KeyTypeClash)),
        "the second slot gave {}, not KeyTypeClash",
        outcome(&second)
    );
    // A probe of the other type clashes as well: it is a `slot` too.
    let probed = probe(&store, b"hits", &other());
    assert!(
        matches!(probed, Err(StoreError::KeyTypeClash)),
        "the probe gave {}, not KeyTypeClash",
        outcome(&probed)
    );
    // The first binding is as it was.
    assert_eq!(first.get(), [7, 0]);
    let again = bound(open(&store, b"hits", &counter(), [0, 0]));
    assert!(Arc::ptr_eq(&first, &again));
}

/// Test 5, first half. Maintainer answer 2 (decisions.md, 2026-11-18;
/// plan, open question 2): "`KeyTypeClash` holds only while a binding
/// of the first value type is alive ... after it ended, the next `slot`
/// goes by what the store holds (binds when nothing is stored ...)".
#[test]
fn after_the_first_binding_ended_another_type_binds_an_empty_key() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());

    let first = bound(open(&store, b"hits", &counter(), [7, 0]));
    drop(first);
    assert!(head(&*backend, b"hits").is_none(), "nothing was committed");

    let second = bound(open(&store, b"hits", &other(), [1, 0]));
    assert_eq!(second.get(), [1, 0], "the key held nothing: the default");
    bump(&second);
    let moved = head(&*backend, b"hits").expect("a head after the commit");
    assert_same_schema(&stored_schema(&*backend, moved), &other());
}

/// Test 5, second half. Maintainer answer 2: "... after it ended, the
/// next `slot` goes by what the store holds (binds when nothing is
/// stored, else `NoMigration`)". §21.7: `NoMigration(..StoreError,
/// stored: Str)`; the string is the stored type's name (decisions.md).
#[test]
fn after_the_first_binding_ended_another_type_meets_what_the_store_holds() {
    let _watchdog = watchdog("a slot test");
    let store = DurStore::new(Arc::new(MemStore::new()));

    let first = bound(open(&store, b"hits", &counter(), [7, 0]));
    bump(&first);
    drop(first);

    let second = open(&store, b"hits", &other(), [1, 0]);
    match second {
        Err(StoreError::NoMigration { stored }) => assert_eq!(stored, counter().name),
        other => panic!(
            "the slot gave {}, not NoMigration {{ stored: \"Int\" }}",
            outcome(&other)
        ),
    }
}

/// Test 6. §21.5: "The stored key is the key type's identity together
/// with the encoded value. Keys of different types never collide".
/// Plan: `head_key` is "the key type's 16-byte identity, then the key's
/// `encode_key` bytes".
#[test]
fn keys_of_different_types_never_collide() {
    let _watchdog = watchdog("a slot test");
    let names = [0x11u8; 16];
    let ports = [0x22u8; 16];
    let encoded = b"\x00\x00\x00\x00\x00\x00\x1f\x90";

    let by_name = head_key(&names, encoded);
    let by_port = head_key(&ports, encoded);
    assert_ne!(by_name, by_port, "two key types gave one stored key");
    assert_eq!(by_name.0, [&names[..], &encoded[..]].concat());
    assert_eq!(by_port.0, [&ports[..], &encoded[..]].concat());

    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let slot = |key: &HeadKey, words| {
        open_slot(
            &store,
            key.clone(),
            &counter(),
            SlotDefault::Words(words),
            MigrateMode::OnRead,
        )
    };
    let a = bound(slot(&by_name, [1, 0]));
    let b = bound(slot(&by_port, [2, 0]));
    assert!(!Arc::ptr_eq(&a, &b), "one cell for keys of two types");
    assert_eq!(a.get(), [1, 0]);
    assert_eq!(b.get(), [2, 0]);

    // Each has its own head, and a value type of its own is no clash.
    bump(&a);
    assert!(backend.head(&by_name).unwrap().is_some());
    assert!(backend.head(&by_port).unwrap().is_none());
    assert_eq!(b.get(), [2, 0]);
    drop(b);
    let text = open_slot(
        &store,
        by_port,
        &other(),
        SlotDefault::Words([5, 0]),
        MigrateMode::OnRead,
    );
    assert_eq!(bound(text).get(), [5, 0]);
}

/// Test 7. §21.4: "A slot that already holds another type is migrated
/// (§21.8) or fails with `NoMigration`." §21.8: "No chain reaching the
/// declared type makes `slot` return `NoMigration`." No chain exists
/// before Plan §11.11.8, so both `migrate:` modes fail, naming the
/// stored type (decisions.md: `NoMigration.stored` is the type's name).
#[test]
fn a_slot_holding_another_type_fails_with_no_migration() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let hits = bound(open(&store, b"hits", &counter(), [7, 0]));
    bump(&hits);
    drop((hits, store));
    let before = head(&*backend, b"hits").expect("the committed head");

    // The same backend, as a process that opens the file again.
    let store = DurStore::new(backend.clone());
    for (mode, default) in [
        (MigrateMode::OnRead, SlotDefault::Words([1, 0])),
        (MigrateMode::Now, SlotDefault::Words([1, 0])),
        (MigrateMode::OnRead, SlotDefault::Probe),
        (MigrateMode::Now, SlotDefault::Probe),
    ] {
        let opened = open_slot(&store, key(b"hits"), &other(), default, mode);
        match opened {
            Err(StoreError::NoMigration { stored }) => assert_eq!(stored, counter().name),
            other => panic!(
                "the slot gave {}, not NoMigration {{ stored: \"Int\" }}",
                outcome(&other)
            ),
        }
    }
    assert_eq!(
        head(&*backend, b"hits"),
        Some(before),
        "a refused slot changed the stored value"
    );
    // The declared type of the stored value still opens it.
    assert_eq!(
        bound(open(&store, b"hits", &counter(), [0, 0])).get(),
        [8, 0]
    );
}

/// Test 8. §21.8: "Identity is name and fields (§3.3), so a tightened
/// `where` alone is no type change. The store records a fingerprint of
/// the value conditions with each type; a changed fingerprint makes
/// `slot` re-check the stored values". Plan: the open answers `Check`
/// with the stored words, the head version they are of and the stored
/// type's name; `revalidate` "binds after a passed re-check: the cell
/// holds the words of head version `head` under the declared
/// descriptor, which the next commit of the slot records."
#[test]
fn a_changed_fingerprint_asks_for_a_recheck_and_revalidate_binds() {
    let _watchdog = watchdog("a slot test");
    let loose = schema(3, 1, "Port");
    let tight = schema(3, 2, "Port");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let port = bound(open(&store, b"port", &loose, [5, 0]));
    bump(&port);
    drop((port, store));
    let committed = head(&*backend, b"port").expect("the committed head");
    assert_same_schema(&stored_schema(&*backend, committed), &loose);

    let store = DurStore::new(backend.clone());
    let opened = open(&store, b"port", &tight, [0, 0]);
    let version = match opened {
        Ok(Opened::Check {
            words,
            head,
            stored,
        }) => {
            assert_eq!(words, [6, 0], "the stored words, to check");
            assert_eq!(head, committed.version, "the head version read");
            assert_eq!(stored, "Port", "the stored type's name");
            head
        }
        other => panic!("the slot gave {}, not Check", outcome(&other)),
    };

    let port = bound(revalidate(&store, key(b"port"), &tight, version));
    assert_eq!(port.get(), [6, 0], "the checked words, not a default");
    assert_eq!(
        head(&*backend, b"port"),
        Some(committed),
        "revalidate wrote: the next commit of the slot records the descriptor"
    );
    // Bound now: another binding of the key is the same state.
    let again = bound(open(&store, b"port", &tight, [0, 0]));
    assert!(Arc::ptr_eq(&port, &again));

    bump(&port);
    let moved = head(&*backend, b"port").expect("the head after the commit");
    assert_ne!(moved.descriptor, committed.descriptor);
    assert_same_schema(&stored_schema(&*backend, moved), &tight);
    drop((port, again, store));

    // The stored fingerprint is the declared one: no re-check.
    let store = DurStore::new(backend.clone());
    let reopened = open(&store, b"port", &tight, [0, 0]);
    match reopened {
        Ok(Opened::Bound(cell)) => assert_eq!(cell.get(), [7, 0]),
        other => panic!(
            "the slot gave {}, not Bound, after its fingerprint was recorded",
            outcome(&other)
        ),
    }
}

/// Test 9. Plan, `revalidate`: "If the head moved since, the open
/// starts over and may ask for another check." The head moves by a
/// commit past the runtime, as another process's would; its value was
/// never checked against the declared conditions (§21.8: "a changed
/// fingerprint makes `slot` re-check the stored values").
#[test]
fn revalidate_of_a_moved_head_asks_for_the_check_again() {
    let _watchdog = watchdog("a slot test");
    let loose = schema(3, 1, "Port");
    let tight = schema(3, 2, "Port");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let port = bound(open(&store, b"port", &loose, [5, 0]));
    bump(&port);
    drop((port, store));
    let committed = head(&*backend, b"port").expect("the committed head");

    let store = DurStore::new(backend.clone());
    let opened = open(&store, b"port", &tight, [0, 0]);
    let stale = match opened {
        Ok(Opened::Check { head, .. }) => head,
        other => panic!("the slot gave {}, not Check", outcome(&other)),
    };

    // A value of two raw words under the stored descriptor, as the
    // runtime stores one (kind 0, the words little-endian).
    let root = backend.allocate(1);
    let header = NodeHeader {
        descriptor: committed.descriptor,
        kind: 0,
        children: Vec::new(),
    };
    let mut payload = [0u8; 16];
    payload[..8].copy_from_slice(&70_000u64.to_le_bytes());
    let outcome_of_commit = backend
        .commit(CommitBatch {
            nodes: vec![(root, encode_node(&header, &payload))],
            heads: vec![HeadMove {
                key: key(b"port"),
                root,
                descriptor: committed.descriptor,
                read: committed.version,
            }],
            ..CommitBatch::default()
        })
        .unwrap();
    let CommitOutcome::Committed { version: moved } = outcome_of_commit else {
        panic!("the direct commit conflicted: {outcome_of_commit:?}");
    };
    assert_ne!(moved, stale);

    let again = revalidate(&store, key(b"port"), &tight, stale);
    let fresh = match again {
        Ok(Opened::Check {
            words,
            head,
            stored,
        }) => {
            assert_eq!(words, [70_000, 0], "the words of the moved head");
            assert_eq!(head, moved, "the moved head's version");
            assert_eq!(stored, "Port");
            head
        }
        other => panic!(
            "revalidate of a stale head gave {}, not Check",
            outcome(&other)
        ),
    };
    // With the head it was told, it binds.
    let port = bound(revalidate(&store, key(b"port"), &tight, fresh));
    assert_eq!(port.get(), [70_000, 0]);
}

/// Test 10. Plan §11.11.7 (plan, task): "a descriptor table per store
/// that keeps each descriptor once"; `SlotSchema` is "stored once per
/// store under a `DescriptorId`".
#[test]
fn a_descriptor_is_stored_once_per_store() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let hits = bound(open(&store, b"hits", &counter(), [0, 0]));
    let misses = bound(open(&store, b"misses", &counter(), [0, 0]));
    bump(&hits);
    bump(&misses);

    let stored = backend.descriptors().unwrap();
    assert_eq!(stored.len(), 1, "two slots of one schema: {stored:?}");
    let (id, bytes) = &stored[0];
    assert_same_schema(&SlotSchema::decode(bytes).unwrap(), &counter());
    assert_eq!(head(&*backend, b"hits").unwrap().descriptor, *id);
    assert_eq!(head(&*backend, b"misses").unwrap().descriptor, *id);
    let id = *id;
    drop((hits, misses, store));

    // A later run of the program finds the descriptor and reuses it.
    let store = DurStore::new(backend.clone());
    let hits = bound(open(&store, b"hits", &counter(), [0, 0]));
    let late = bound(open(&store, b"late", &counter(), [0, 0]));
    bump(&hits);
    bump(&late);
    let stored = backend.descriptors().unwrap();
    assert_eq!(stored.len(), 1, "the reopened store added one: {stored:?}");
    assert_eq!(head(&*backend, b"hits").unwrap().descriptor, id);
    assert_eq!(head(&*backend, b"late").unwrap().descriptor, id);

    // Another schema is another descriptor.
    let text = bound(open(&store, b"text", &other(), [0, 0]));
    bump(&text);
    assert_eq!(backend.descriptors().unwrap().len(), 2);
    assert_ne!(head(&*backend, b"text").unwrap().descriptor, id);
}

/// Test 11. Maintainer answer 1 (decisions.md, 2026-11-18): "the
/// default and the descriptor reach the store with the first commit".
/// Plan, `stm.rs`: "`store_durable` puts each pending descriptor of a
/// moved head into `batch.descriptors` and marks it stored after a
/// committed batch", so a failed first commit leaves it pending and the
/// next commit of the slot stores it.
#[test]
fn a_pending_descriptor_survives_a_failed_first_commit() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(FaultStore::new(MemStore::new()));
    let store = DurStore::new(backend.clone());
    let hits = bound(open(&store, b"hits", &counter(), [7, 0]));

    backend.plan(Fault::Commit(StoreError::StoreFault("planned".into())));
    assert_eq!(
        hits.update(|[n, _]| [n + 1, 0]),
        Err(StoreError::StoreFault("planned".into()))
    );
    assert!(head(&*backend, b"hits").is_none(), "a failed commit moved");
    assert!(
        backend.descriptors().unwrap().is_empty(),
        "a failed commit stored the descriptor"
    );
    assert_eq!(hits.get(), [7, 0], "a failed commit changed the cell");

    bump(&hits);
    let moved = head(&*backend, b"hits").expect("a head after the commit");
    assert_same_schema(&stored_schema(&*backend, moved), &counter());
    assert_eq!(backend.descriptors().unwrap().len(), 1);
    drop((hits, store));

    // What a later run reads is a slot of the declared schema.
    let store = DurStore::new(backend.clone());
    assert_eq!(
        bound(open(&store, b"hits", &counter(), [0, 0])).get(),
        [8, 0]
    );
}

/// Test 12, first half. §21.6: "One `atomic` block may touch `ref` and
/// `dur` bindings together, with the `dur` bindings from at most one
/// store; a storage transaction never spans two stores. ... one that
/// appears only at runtime makes the commit return `MixedStores`."
/// Plan: "`commit` and `store_durable` return `MixedStores` when the
/// flag is set, writing nothing".
#[test]
fn a_block_writing_two_stores_returns_mixed_stores_and_writes_nothing() {
    let _watchdog = watchdog("a slot test");
    let left_backend = Arc::new(MemStore::new());
    let right_backend = Arc::new(MemStore::new());
    let left_store = DurStore::new(left_backend.clone());
    let right_store = DurStore::new(right_backend.clone());
    let left = bound(open(&left_store, b"hits", &counter(), [1, 0]));
    let right = bound(open(&right_store, b"hits", &counter(), [2, 0]));

    let mut runs = 0;
    let result = atomic_words(&[left.clone(), right.clone()], |words| {
        runs += 1;
        assert_eq!(words.len(), 2, "one value per cell");
        words[0][0] += 10;
        words[1][0] += 10;
    });
    assert_eq!(result, Err(StoreError::MixedStores));
    // "An error value aborts it without rerun" (§21.6); the violation
    // is the commit's, so the body ran, once.
    assert_eq!(runs, 1, "the block's body runs to its commit, once");
    assert!(head(&*left_backend, b"hits").is_none(), "a head moved");
    assert!(head(&*right_backend, b"hits").is_none(), "a head moved");
    assert_eq!(left.get(), [1, 0], "the refused block changed a cell");
    assert_eq!(right.get(), [2, 0], "the refused block changed a cell");

    // Each store alone commits as before.
    bump(&left);
    bump(&right);
    assert_eq!(left.get(), [2, 0]);
    assert_eq!(right.get(), [3, 0]);
}

/// Test 12, second half. §21.6: "with the `dur` bindings from at most
/// one store; a storage transaction never spans two stores" — and two
/// bindings of one store are one storage transaction: both heads move
/// in one commit, so they carry one version.
#[test]
fn a_block_writing_two_slots_of_one_store_commits_them_together() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    let store = DurStore::new(backend.clone());
    let from = bound(open(&store, b"from", &counter(), [10, 0]));
    let to = bound(open(&store, b"to", &counter(), [0, 0]));

    let result = atomic_words(&[from.clone(), to.clone()], |words| {
        assert_eq!(words.len(), 2, "one value per cell");
        words[0][0] -= 3;
        words[1][0] += 3;
    });
    assert_eq!(result, Ok(()));
    assert_eq!(from.get(), [7, 0]);
    assert_eq!(to.get(), [3, 0]);
    let from_head = head(&*backend, b"from").expect("the head of `from`");
    let to_head = head(&*backend, b"to").expect("the head of `to`");
    assert_eq!(
        from_head.version, to_head.version,
        "the two heads moved in two commits"
    );
    drop((from, to, store));

    let store = DurStore::new(backend.clone());
    assert_eq!(
        bound(open(&store, b"from", &counter(), [0, 0])).get(),
        [7, 0]
    );
    assert_eq!(bound(open(&store, b"to", &counter(), [0, 0])).get(), [3, 0]);
}

/// Test 13. §21.6: "One `atomic` block may touch `ref` and `dur`
/// bindings together, with the `dur` bindings from at most one store
/// ... one that appears only at runtime makes the commit return
/// `MixedStores`." A read touches a binding as a write does (plan:
/// "`read_dur` records the store too").
#[test]
fn a_block_reading_two_stores_returns_mixed_stores() {
    let _watchdog = watchdog("a slot test");
    let left_backend = Arc::new(MemStore::new());
    let right_backend = Arc::new(MemStore::new());
    let left_store = DurStore::new(left_backend.clone());
    let right_store = DurStore::new(right_backend.clone());
    let left = bound(open(&left_store, b"hits", &counter(), [1, 0]));
    let right = bound(open(&right_store, b"hits", &counter(), [2, 0]));
    // Stored values, so the reads are of two stores' heads.
    bump(&left);
    bump(&right);
    let left_head = head(&*left_backend, b"hits");
    let right_head = head(&*right_backend, b"hits");

    let mut seen = Vec::new();
    let result = atomic_words(&[left.clone(), right.clone()], |words| {
        seen = words.to_vec();
    });
    assert_eq!(result, Err(StoreError::MixedStores));
    assert_eq!(seen, [[2, 0], [3, 0]], "the body read both cells");
    assert_eq!(head(&*left_backend, b"hits"), left_head);
    assert_eq!(head(&*right_backend, b"hits"), right_head);

    // A read of one store and a write of the other mix as well.
    let result = atomic_words(&[left.clone(), right.clone()], |words| {
        words[1][0] += 1;
    });
    assert_eq!(result, Err(StoreError::MixedStores));
    assert_eq!(right.get(), [3, 0]);
    assert_eq!(head(&*right_backend, b"hits"), right_head);
}

/// Plan, `open_slot` step 3: "A head: look its descriptor up
/// (`DescriptorId(0)` or an unknown id → `StoreFault`)." Maintainer,
/// 2026-11-19 (decisions.md): a store written before the slot table,
/// whose heads carry `DescriptorId(0)`, does not open; there is no
/// compatibility code.
#[test]
fn a_head_without_a_stored_descriptor_is_a_store_fault() {
    let _watchdog = watchdog("a slot test");
    let backend = Arc::new(MemStore::new());
    // An id no commit stored a descriptor under.
    let unknown = DescriptorId(backend.allocate_descriptor().0 + 1000);
    for (name, descriptor) in [(&b"old"[..], DescriptorId(0)), (&b"lost"[..], unknown)] {
        let root = backend.allocate(1);
        let header = NodeHeader {
            descriptor,
            kind: 0,
            children: Vec::new(),
        };
        let committed = backend
            .commit(CommitBatch {
                nodes: vec![(root, encode_node(&header, &[0u8; 16]))],
                heads: vec![HeadMove {
                    key: key(name),
                    root,
                    descriptor,
                    read: 0,
                }],
                ..CommitBatch::default()
            })
            .unwrap();
        assert!(matches!(committed, CommitOutcome::Committed { .. }));
    }

    let store = DurStore::new(backend.clone());
    for name in [&b"old"[..], &b"lost"[..]] {
        for opened in [
            open(&store, name, &counter(), [1, 0]),
            probe(&store, name, &counter()),
        ] {
            assert!(
                matches!(opened, Err(StoreError::StoreFault(_))),
                "the slot gave {}, not StoreFault",
                outcome(&opened)
            );
        }
    }
}
