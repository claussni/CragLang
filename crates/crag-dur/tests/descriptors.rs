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

//! `NodeStore::descriptors` (Plan §11.11.7; plan
//! `docs/agents/plans/slot-table.md`, "New public APIs": "Every stored
//! descriptor, for the runtime's table of a store."): the same listing
//! from the LMDB file, the memory store and through the fault wrapper,
//! and from a file opened again. Specification §21.8: "The store
//! records a fingerprint of the value conditions with each type", so
//! what a commit stored of a type is there for the next run.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use crag_dur::fault::FaultStore;
use crag_dur::lmdb::LmdbStore;
use crag_dur::mem::MemStore;
use crag_dur::{CommitBatch, CommitOutcome, DescriptorId, Durability, NodeStore};

/// A fresh directory under the system's temporary directory, removed on
/// drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "crag-dur-descriptors-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MAP: usize = 10 << 20;

fn open(dir: &TempDir) -> std::sync::Arc<LmdbStore> {
    LmdbStore::open(&dir.0.join("store.crag"), MAP, Durability::Full).unwrap()
}

/// The stored descriptors in the order of their ids: the listing's
/// order is not part of the facade.
fn listed(store: &dyn NodeStore) -> Vec<(DescriptorId, Vec<u8>)> {
    let mut all = store.descriptors().unwrap();
    all.sort();
    all
}

/// Commits `descriptors` alone, as the first commit of their slots
/// carries them (`CommitBatch::descriptors`).
fn store_descriptors(store: &dyn NodeStore, descriptors: &[(DescriptorId, Vec<u8>)]) {
    let outcome = store
        .commit(CommitBatch {
            descriptors: descriptors.to_vec(),
            ..CommitBatch::default()
        })
        .unwrap();
    assert!(
        matches!(outcome, CommitOutcome::Committed { .. }),
        "a commit without heads conflicted: {outcome:?}"
    );
}

/// "Every stored descriptor": none before a commit stored one, then
/// each one a commit stored, under its id, once.
fn lists_what_commits_stored(store: &dyn NodeStore) -> Vec<(DescriptorId, Vec<u8>)> {
    assert!(
        listed(store).is_empty(),
        "a fresh store lists descriptors: {:?}",
        listed(store)
    );
    // An allocated id is no stored descriptor.
    let first = store.allocate_descriptor();
    let second = store.allocate_descriptor();
    assert!(listed(store).is_empty(), "an allocated id was listed");

    store_descriptors(store, &[(first, b"an Int".to_vec())]);
    assert_eq!(listed(store), [(first, b"an Int".to_vec())]);

    let third = store.allocate_descriptor();
    store_descriptors(store, &[(second, b"a Str".to_vec()), (third, Vec::new())]);
    let mut want = vec![
        (first, b"an Int".to_vec()),
        (second, b"a Str".to_vec()),
        (third, Vec::new()),
    ];
    want.sort();
    assert_eq!(listed(store), want);
    // The listing agrees with the lookup by id.
    for (id, bytes) in &want {
        assert_eq!(&store.descriptor(*id).unwrap(), bytes);
    }
    want
}

#[test]
fn the_memory_store_lists_its_descriptors() {
    lists_what_commits_stored(&MemStore::new());
}

#[test]
fn the_lmdb_store_lists_its_descriptors() {
    let dir = TempDir::new();
    lists_what_commits_stored(&*open(&dir));
}

/// The table of a store is built when the program opens the file again
/// (plan, test 10: "a fresh `DurStore` on the same backend reuses its
/// id"), so the listing must survive the reopen.
#[test]
fn the_listing_survives_a_reopen() {
    let dir = TempDir::new();
    let store = open(&dir);
    let want = lists_what_commits_stored(&*store);
    drop(store);

    let store = open(&dir);
    assert_eq!(listed(&*store), want);
}

/// Plan, "Files to touch": "fault: pass through".
#[test]
fn the_fault_store_passes_the_listing_through() {
    lists_what_commits_stored(&FaultStore::new(MemStore::new()));
}
