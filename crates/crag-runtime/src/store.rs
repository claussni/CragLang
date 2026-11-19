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

//! Slots of a store (Plan §11.11.7, Specification §21.4, §21.5, §21.8):
//! the table that gives equal keys one cell, the table of a store's type
//! descriptors, and `open_slot` with its outcomes.
//!
//! Each [`DurStore`] owns one [`SlotTable`] and one [`DescriptorTable`];
//! keys are per store, so this is the Plan's per-process table keyed by
//! store. The runtime never calls Crag code, so an open that needs
//! generated code to act (compute a lazy default, re-check a stored
//! value against tightened conditions) answers what to do next instead
//! of taking a closure: [`Opened::Empty`] and [`Opened::Check`].
//!
//! Opening writes nothing. A descriptor the store does not hold yet gets
//! an id and stays pending in the table; the first commit of a slot that
//! names it carries it (`TxLog::store_durable`).

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Weak};

use crag_abi::schema::SlotSchema;
use crag_dur::{DescriptorId, HeadKey, NodeStore, StoreError};

use crate::dur::{DurCell, DurStore};
use crate::refs::{Cell, back_off};
use crate::stm::TxLog;

/// A slot's head key: the key type's 16-byte identity, then the key's
/// `encode_key` bytes (Plan §11.11.7, Specification §21.5), so keys of
/// different types never collide.
pub fn head_key(key_type: &[u8; 16], key: &[u8]) -> HeadKey {
    let mut bytes = Vec::with_capacity(key_type.len() + key.len());
    bytes.extend_from_slice(key_type);
    bytes.extend_from_slice(key);
    HeadKey(bytes)
}

/// The default of an open: its words, or none yet, for the `Lazy[T]`
/// overload, which generated code computes only on [`Opened::Empty`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotDefault {
    Words([u64; 2]),
    Probe,
}

/// `migrate: Now | OnRead`. Both give `NoMigration` until Plan §11.11.8.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MigrateMode {
    OnRead,
    Now,
}

/// What an open of a slot gave.
pub enum Opened {
    /// The slot's cell: shared with every live binding of the key.
    Bound(Arc<DurCell>),
    /// The key holds nothing and the open was a probe; nothing was
    /// entered in the table.
    Empty,
    /// The stored type is the declared one with another condition
    /// fingerprint: generated code checks `words` against the declared
    /// conditions, then calls [`revalidate`] with `head`, or returns
    /// `SchemaMismatch { stored, declared }` itself.
    Check {
        words: [u64; 2],
        head: u64,
        stored: String,
    },
}

/// The type descriptors of one store, each once: the stored ones, read
/// from the backend when the first slot opens, and the pending ones,
/// which have an id and reach the store with the first commit of a slot
/// that names them.
#[derive(Default)]
pub(crate) struct DescriptorTable {
    /// Whether the backend's descriptors were read.
    loaded: bool,
    schemas: HashMap<DescriptorId, Known>,
    /// The id of each schema, by its stored bytes.
    ids: HashMap<Vec<u8>, DescriptorId>,
}

struct Known {
    schema: SlotSchema,
    /// Whether a commit stored it; a pending one rides the next.
    stored: bool,
}

impl DescriptorTable {
    /// Reads the backend's descriptors, once.
    fn load(&mut self, nodes: &dyn NodeStore) -> Result<(), StoreError> {
        if self.loaded {
            return Ok(());
        }
        for (id, bytes) in nodes.descriptors()? {
            // Bytes that are no schema fail the slot whose head names
            // them, not every slot of the store.
            if let Ok(schema) = SlotSchema::decode(&bytes) {
                self.learn(id, schema, bytes);
            }
        }
        self.loaded = true;
        Ok(())
    }

    /// Enters a descriptor the store holds. Of two ids with one schema,
    /// the lower is the one new cells take.
    fn learn(&mut self, id: DescriptorId, schema: SlotSchema, bytes: Vec<u8>) {
        self.schemas.insert(
            id,
            Known {
                schema,
                stored: true,
            },
        );
        let known = self.ids.entry(bytes).or_insert(id);
        *known = id.min(*known);
    }

    /// The schema a head's descriptor names. Id zero is the head of a
    /// store written before slots recorded their types, which does not
    /// open (`docs/agents/decisions.md`, 2026-11-19).
    fn stored(
        &mut self,
        nodes: &dyn NodeStore,
        id: DescriptorId,
    ) -> Result<SlotSchema, StoreError> {
        if id == DescriptorId(0) {
            return Err(StoreError::StoreFault(
                "the slot's head names no stored type".into(),
            ));
        }
        if let Some(known) = self.schemas.get(&id).filter(|k| k.stored) {
            return Ok(known.schema.clone());
        }
        // Stored since the table was read, by a commit past it.
        let bytes = nodes.descriptor(id)?;
        let schema = SlotSchema::decode(&bytes).map_err(|e| {
            StoreError::StoreFault(format!("descriptor {} is no slot schema: {e}", id.0))
        })?;
        self.learn(id, schema.clone(), bytes);
        Ok(schema)
    }

    /// The id of the declared schema: the one the store or the table
    /// knows it under, or a fresh one, pending.
    fn id_of(&mut self, nodes: &dyn NodeStore, declared: &SlotSchema) -> DescriptorId {
        let bytes = declared.encode();
        if let Some(&id) = self.ids.get(&bytes) {
            return id;
        }
        let id = nodes.allocate_descriptor();
        self.schemas.insert(
            id,
            Known {
                schema: declared.clone(),
                stored: false,
            },
        );
        self.ids.insert(bytes, id);
        id
    }

    /// The type hash of a descriptor of the table.
    fn type_of(&self, id: DescriptorId) -> Option<[u8; 16]> {
        self.schemas.get(&id).map(|k| k.schema.ty)
    }

    /// The bytes of a descriptor no commit stored yet, for the batch of
    /// the commit that moves a head to it.
    pub(crate) fn pending(&self, id: DescriptorId) -> Option<Vec<u8>> {
        let known = self.schemas.get(&id).filter(|k| !k.stored)?;
        Some(known.schema.encode())
    }

    /// Marks a descriptor a committed batch carried.
    pub(crate) fn mark_stored(&mut self, id: DescriptorId) {
        if let Some(known) = self.schemas.get_mut(&id) {
            known.stored = true;
        }
    }
}

/// The live cells of one store by key (Plan §11.11.7: "`HeadKey →
/// (DescriptorId, Weak<DurCell>)`, so equal keys share one cell"). An
/// entry whose cell is gone counts as none: the next open of its key
/// goes by what the store holds.
#[derive(Default)]
pub(crate) struct SlotTable {
    cells: HashMap<HeadKey, (DescriptorId, Weak<DurCell>)>,
    /// The size at which the entries of dropped cells are swept.
    sweep_at: usize,
}

impl SlotTable {
    /// The live cell of `key` with its descriptor.
    fn live(&mut self, key: &HeadKey) -> Option<(DescriptorId, Arc<DurCell>)> {
        let (descriptor, cell) = self.cells.get(key)?;
        match cell.upgrade() {
            Some(cell) => Some((*descriptor, cell)),
            None => {
                self.cells.remove(key);
                None
            }
        }
    }

    /// Enters the cell of `key`, which has no live one.
    fn enter(&mut self, key: HeadKey, descriptor: DescriptorId, cell: &Arc<DurCell>) {
        // Keys opened once and never again leave entries behind; a sweep
        // each time the table doubled keeps it within twice the live.
        if self.cells.len() >= self.sweep_at {
            self.cells.retain(|_, (_, cell)| cell.strong_count() > 0);
            self.sweep_at = (2 * self.cells.len()).max(16);
        }
        self.cells.insert(key, (descriptor, Arc::downgrade(cell)));
    }
}

/// Opens the slot at `key` for a value of the `declared` schema
/// (Specification §21.4, §21.8):
///
/// 1. A live binding of the key: its cell when the value type is the
///    same, else `KeyTypeClash`.
/// 2. A key that holds nothing: a cell of the default, or `Empty` for a
///    probe. Nothing is written until the cell's first commit.
/// 3. A stored value: its cell when type and condition fingerprint are
///    the declared ones; `Check` when only the fingerprint differs;
///    `NoMigration` for another type, whatever `migrate` says, until
///    migrations exist (Plan §11.11.8).
pub fn open_slot(
    store: &Arc<DurStore>,
    key: HeadKey,
    declared: &SlotSchema,
    default: SlotDefault,
    _migrate: MigrateMode,
) -> Result<Opened, StoreError> {
    open(store, key, declared, default, None)
}

/// Binds after a passed re-check: the cell holds the words of head
/// version `head` under the declared descriptor, which the next commit
/// of the slot records. If the head moved since, the open starts over
/// and may ask for another check.
pub fn revalidate(
    store: &Arc<DurStore>,
    key: HeadKey,
    declared: &SlotSchema,
    head: u64,
) -> Result<Opened, StoreError> {
    open(store, key, declared, SlotDefault::Probe, Some(head))
}

/// The open, with the head version whose words passed the re-check of
/// the declared conditions, if one did.
fn open(
    store: &Arc<DurStore>,
    key: HeadKey,
    declared: &SlotSchema,
    default: SlotDefault,
    checked: Option<u64>,
) -> Result<Opened, StoreError> {
    let nodes = &**store.nodes();
    // The slot table's lock spans the open, so two opens of a key cannot
    // both make its cell.
    let mut slots = store.slots.lock().expect("a poisoned slot table");
    let mut descriptors = store
        .descriptors
        .lock()
        .expect("a poisoned descriptor table");
    descriptors.load(nodes)?;
    if let Some((descriptor, cell)) = slots.live(&key) {
        return match descriptors.type_of(descriptor) == Some(declared.ty) {
            true => Ok(Opened::Bound(cell)),
            false => Err(StoreError::KeyTypeClash),
        };
    }
    let (words, version) = match nodes.head(&key)? {
        None => match default {
            SlotDefault::Words(words) => (words, 0),
            SlotDefault::Probe => return Ok(Opened::Empty),
        },
        Some(head) => {
            let stored = descriptors.stored(nodes, head.descriptor)?;
            if stored.ty != declared.ty {
                return Err(StoreError::NoMigration {
                    stored: stored.name,
                });
            }
            let words = store.words_at(head.root)?;
            if stored.conditions != declared.conditions && checked != Some(head.version) {
                return Ok(Opened::Check {
                    words,
                    head: head.version,
                    stored: stored.name,
                });
            }
            (words, head.version)
        }
    };
    let descriptor = descriptors.id_of(nodes, declared);
    let cell = Arc::new(DurCell {
        cell: Cell::new(words),
        store: store.clone(),
        key: key.clone(),
        descriptor,
        head: AtomicU64::new(version),
        list: 0,
    });
    slots.enter(key, descriptor, &cell);
    Ok(Opened::Bound(cell))
}

/// A headless block over several durable cells, as `DurCell::update` is
/// over one: `f` gets the cells' values in the order of `cells` and
/// leaves the values to write; the block reruns on conflict. When the
/// cells are in two stores the body still runs, once, and the commit
/// returns `MixedStores`, writing nothing (Specification §21.6). For
/// tools and tests.
pub fn atomic_words(
    cells: &[Arc<DurCell>],
    mut f: impl FnMut(&mut [[u64; 2]]),
) -> Result<(), StoreError> {
    let mut spins = 0;
    'attempt: loop {
        let mut log = TxLog::headless();
        let mut read = Vec::with_capacity(cells.len());
        for cell in cells {
            match log.read_dur(cell) {
                Some(words) => read.push(words),
                None => {
                    back_off(&mut spins);
                    continue 'attempt;
                }
            }
        }
        let mut words = read.clone();
        f(&mut words);
        for ((cell, new), old) in cells.iter().zip(words).zip(read) {
            if new != old {
                log.write_dur(cell, new);
            }
        }
        // SAFETY: the cells are live for the call, and their words hold
        // no references (`list` 0), so the lapsed log releases nothing.
        match unsafe { log.store_durable() }? {
            Some(_) => return Ok(()),
            None => back_off(&mut spins),
        }
    }
}
