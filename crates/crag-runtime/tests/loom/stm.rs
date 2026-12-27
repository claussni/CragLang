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

//! Loom model (Plan §11.7.13) of a transaction that reads two refs and takes
//! references of its own of their values, against a commit that writes both and then
//! gives up the values it replaced.
//!
//! Specification §13.3, as in `refs.rs` beside this file: no value is gone while the
//! reader has it. And §9.5: the two are written together, so the reader never has the
//! old value of one and the new one of the other.
//!
//! It is a module of `stm`, since it needs the fields of the log:
//!
//! ```text
//! #[cfg(all(test, loom))]
//! #[path = "../tests/loom/stm.rs"]
//! mod loom_taken;
//! ```

use super::*;
use crate::sync::{Arc, AtomicUsize};

/// The cells `a` and `b` have the values 0 and 1, and the commit writes 2 and 3.
struct Shared {
    a: Cell,
    b: Cell,
    counts: [AtomicUsize; 4],
    ended: [AtomicUsize; 4],
}

impl Shared {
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

    /// Reads a cell in the attempt of `log`. `taken` gets each value of which the read
    /// took a reference, also where the attempt then conflicts.
    fn take(&self, log: &mut TxLog, cell: &Cell, taken: &mut Vec<u64>) -> Option<u64> {
        // SAFETY: the cells outlive the attempt.
        let words = unsafe {
            log.read_by(cell, |c| {
                c.try_take_with(|words| {
                    self.retain(words[0]);
                    taken.push(words[0]);
                })
            })
        };
        words.map(|words| words[0])
    }

    /// Gives up what an attempt took.
    fn give_up(&self, taken: Vec<u64>) {
        for value in taken {
            let ended = self.ended[value as usize].load(Ordering::Relaxed);
            assert_eq!(ended, 0, "the handler ran while a reader has the value");
            self.release(value);
        }
    }
}

fn attempt() -> TxLog {
    TxLog {
        depth: 1,
        read_version: clock(),
        ..TxLog::default()
    }
}

/// One attempt to write both cells: whether it committed.
fn write_both(shared: &Shared) -> bool {
    let (mut log, mut taken) = (attempt(), Vec::new());
    let a = shared.take(&mut log, &shared.a, &mut taken);
    let b = shared.take(&mut log, &shared.b, &mut taken);
    let committed = a.is_some() && b.is_some() && {
        // SAFETY: the cells outlive the attempt.
        let old = unsafe {
            log.write(&shared.a, [2, 0], 0);
            log.write(&shared.b, [3, 0], 0);
            log.store()
        };
        // The cells' references, which the commit gives up.
        old.iter()
            .flatten()
            .for_each(|(words, _)| shared.release(words[0]));
        old.is_some()
    };
    shared.give_up(taken);
    committed
}

#[test]
fn loom_model_tx_taken() {
    crate::sync::model(|| {
        let shared = Arc::new(Shared {
            a: Cell::new([0, 0]),
            b: Cell::new([1, 0]),
            counts: [1, 1, 1, 1].map(AtomicUsize::new),
            ended: [0, 0, 0, 0].map(AtomicUsize::new),
        });
        let writer = {
            let shared = shared.clone();
            loom::thread::spawn(move || write_both(&shared))
        };
        let (mut log, mut taken) = (attempt(), Vec::new());
        let a = shared.take(&mut log, &shared.a, &mut taken);
        loom::thread::yield_now();
        let b = shared.take(&mut log, &shared.b, &mut taken);
        if let (Some(a), Some(b)) = (a, b) {
            assert_eq!(a + 1, b, "one value of before the commit and one of after");
        }
        shared.give_up(taken);
        let committed = writer.join().unwrap();
        let load =
            |of: &[AtomicUsize; 4]| [0, 1, 2, 3].map(|k: usize| of[k].load(Ordering::Relaxed));
        let (counts, ended) = match committed {
            true => ([0, 0, 1, 1], [1, 1, 0, 0]),
            false => ([1, 1, 1, 1], [0, 0, 0, 0]),
        };
        assert_eq!((load(&shared.counts), load(&shared.ended)), (counts, ended));
    });
}
