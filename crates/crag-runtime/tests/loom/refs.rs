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

//! Loom model (Plan §11.7.13) of a read that takes a reference of its own
//! (`Cell::try_take`) against an update that gives up the value it replaces at once.
//!
//! Specification §13.3: "When the last reference to a value goes away, the runtime
//! runs the type's `on Dispose` handler". So a value whose handler has run must be one
//! that no task reads any more: the count of a value never reaches zero while a reader
//! holds it, and it reaches zero once.
//!
//! It is a module of `refs`, since it needs the cell's own functions.
//! `Cell::try_take_with` is `try_take` with the counting left to the caller, as loom
//! follows only its own atomics, and `back_off` has to call `loom::thread::yield_now`,
//! or a model never ends:
//!
//! ```text
//! #[cfg(all(test, loom))]
//! #[path = "../tests/loom/refs.rs"]
//! mod loom_taken;
//! ```

use super::*;
use crate::sync::{Arc, AtomicUsize};

/// Two values, by their index in the cell, with their counts. The cell has the
/// reference of the first, and the update that of the second.
struct Values {
    counts: [AtomicUsize; 2],
    /// How often the last reference went.
    ended: [AtomicUsize; 2],
}

impl Values {
    fn new() -> Values {
        Values {
            counts: [1, 1].map(AtomicUsize::new),
            ended: [0, 0].map(AtomicUsize::new),
        }
    }

    fn retain(&self, value: u64) {
        let before = self.counts[value as usize].fetch_add(1, Ordering::Relaxed);
        assert_ne!(before, 0, "a reference of a value that is gone");
    }

    fn release(&self, value: u64) {
        let value = value as usize;
        if self.counts[value].fetch_sub(1, Ordering::AcqRel) == 1 {
            self.ended[value].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Takes a reference of what the cell has, looks at it and gives it up, unless the
    /// update is writing.
    fn read(&self, cell: &Cell) {
        let Some((_, words)) = cell.try_take_with(|words| self.retain(words[0])) else {
            return;
        };
        let ended = self.ended[words[0] as usize].load(Ordering::Relaxed);
        assert_eq!(ended, 0, "the handler ran while a reader has the value");
        self.release(words[0]);
    }

    /// Writes the second value and gives up the first, unless a reader holds the cell:
    /// whether it did. It does not try again: loom never ends where two threads spin
    /// for the same third one.
    fn update(&self, cell: &Cell) -> bool {
        if !cell.lock(0) {
            return false;
        }
        let old = cell.replace(0, [1, 0]).unwrap();
        self.release(old[0]);
        true
    }
}

#[test]
fn loom_model_ref_taken() {
    crate::sync::model(|| {
        let shared = Arc::new((Cell::new([0, 0]), Values::new()));
        let update = {
            let shared = shared.clone();
            loom::thread::spawn(move || shared.1.update(&shared.0))
        };
        let reader = {
            let shared = shared.clone();
            loom::thread::spawn(move || shared.1.read(&shared.0))
        };
        let (cell, values) = &*shared;
        values.read(cell);
        reader.join().unwrap();
        let load = |of: &[AtomicUsize; 2]| [0, 1].map(|k: usize| of[k].load(Ordering::Relaxed));
        if update.join().unwrap() {
            assert_eq!(cell.read(), (2, [1, 0]));
            assert_eq!(
                (load(&values.counts), load(&values.ended)),
                ([0, 1], [1, 0])
            );
        } else {
            assert_eq!(cell.read(), (0, [0, 0]));
            assert_eq!(
                (load(&values.counts), load(&values.ended)),
                ([1, 1], [0, 0])
            );
        }
    });
}
