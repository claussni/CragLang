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

//! What waits for the end of an `atomic` block or update closure: the signals
//! it emits and the dispose handlers of what it drops (Specification §9.5,
//! §11.2, §13.3).
//!
//! Such a handler may do I/O, wait and start tasks, so none runs in a block,
//! whose attempt may still be discarded. What happens in the block is taken
//! down instead, in its order, as steps like those of code that was left
//! (`leave`). Once the outermost block is over, however it ended, the steps
//! are the next that the task takes: in `dispose::next`, the one place that
//! works them off, before the next attempt starts, a trap handler goes on or
//! a cancellation that waited for the block takes effect (§10.4).
//!
//! The end of each block decides which of its signals are delivered; those
//! keep their places, and the others are given up. An inner block that
//! commits leaves its signals to the block around, as it does the `retry`
//! signals when it fails.
//!
//! A signal handler stays active until every value created under it is gone
//! (§11.3), so one that ended in the block comes back for what was dropped
//! and emitted while it was active. The steps say where: a handler is
//! registered again, with a reference to its environment, before the first
//! step that needs it, and ends where it ended in the block.

use std::collections::VecDeque;

use crag_abi::{SIGNAL_FAIL, SIGNAL_OK, SIGNAL_PLAIN, SIGNAL_RETRY};

use crate::dispose::left;
use crate::epoch::unpin;
use crate::fiber::Fiber;
use crate::heap::Heap;
use crate::leave::Step;
use crate::rc::{Types, release_value};

/// The `atomic` blocks and update closures that the task runs, and what
/// happened in them.
#[derive(Default)]
pub(crate) struct Dropped {
    steps: VecDeque<Step>,
    /// Where the steps of each open block begin, the outermost first.
    blocks: Vec<usize>,
    /// How many signal handlers there were when the outermost block began,
    /// and how many of those registered since the steps have registered and
    /// not ended.
    base: usize,
    known: usize,
}

/// A signal emitted in a block.
pub(crate) struct Signal {
    /// The value, with its references, and its list type.
    pub(crate) list: u64,
    pub(crate) words: [u64; 2],
    /// The code that delivers it, which takes the first word.
    pub(crate) code: u64,
}

impl Signal {
    /// Gives up the value.
    pub(crate) fn give_up(mut self, heap: &mut Heap, types: &Types) {
        let words = self.words.as_mut_ptr().cast();
        // SAFETY: the signal owns the value's references.
        unsafe { release_value(heap, types, words, types.cell_of(self.list)) };
    }
}

/// How a block ends: it commits, fails, or its attempt is discarded.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Outcome {
    Commit,
    Fail,
    Discard,
}

impl Dropped {
    /// How many blocks are open around the code that runs.
    pub(crate) fn blocks(&self) -> usize {
        self.blocks.len()
    }

    /// Whether the code that runs is in an `atomic` block or an update
    /// closure, where cancellation waits (Specification §10.4).
    pub(crate) fn in_block(&self) -> bool {
        !self.blocks.is_empty()
    }
}

/// A block opens. What is left to do from an earlier one, which the code has
/// not asked for, comes before what happens in this one.
pub(crate) fn open(fiber: &mut Fiber) {
    if !fiber.dropped.in_block() {
        fiber.dropped.base = fiber.signals.state().0;
        std::mem::swap(&mut fiber.dropped.steps, &mut fiber.leaving.steps);
    }
    let start = fiber.dropped.steps.len();
    fiber.dropped.blocks.push(start);
}

/// Takes down an emission in a block.
pub(crate) fn emitted(fiber: &mut Fiber, heap: &mut Heap, qualifier: u64, signal: Signal) {
    boxes(fiber, heap);
    handlers(fiber);
    let steps = &mut fiber.dropped.steps;
    steps.push_back(Step::Signal(Some(qualifier), signal));
}

/// Takes down what was dropped in a block since the last time. To be called
/// before the signal handlers change.
pub(crate) fn boxes(fiber: &mut Fiber, heap: &mut Heap) {
    if heap.disposals() != 0 {
        handlers(fiber);
        let boxes = Step::Queued(heap.take_disposals());
        fiber.dropped.steps.push_back(boxes);
    }
}

/// Makes the steps register the handlers of the block that are active now.
fn handlers(fiber: &mut Fiber) {
    let Dropped {
        steps, base, known, ..
    } = &mut fiber.dropped;
    for k in *base + *known..fiber.signals.state().0 {
        steps.push_back(Step::Handler(fiber.signals.keep(k)));
        *known += 1;
    }
}

/// Ends the signal handlers past the first `count`, and the hiding past the
/// first `hidden` ranges.
pub(crate) fn cut(fiber: &mut Fiber, heap: &mut Heap, count: usize, hidden: usize) {
    if fiber.dropped.in_block() {
        boxes(fiber, heap);
        end(fiber, count);
    }
    fiber.signals.cut(count, hidden);
}

/// Makes the steps end the handlers past the first `count`.
fn end(fiber: &mut Fiber, count: usize) {
    let hidden = fiber.signals.state().1;
    let Dropped {
        steps, base, known, ..
    } = &mut fiber.dropped;
    while *known > 0 && *base + *known > count {
        *known -= 1;
        let count = *base + *known;
        steps.push_back(Step::Handlers { count, hidden });
        let env = fiber.signals.env(count);
        if !env.is_null() {
            steps.push_back(Step::Release(env));
        }
    }
}

/// Ends the blocks past the first `count`, all in the same way, and gives up
/// what the task read there. With the outermost, the task borrows no value any
/// more, and what waited for it is next to do. The code of the block may have
/// been left with its handlers registered: they are set aside meanwhile.
pub(crate) fn close(
    fiber: &mut Fiber,
    heap: &mut Heap,
    types: &Types,
    count: usize,
    outcome: Outcome,
) {
    let Some(&start) = fiber.dropped.blocks.get(count) else {
        return;
    };
    fiber.dropped.blocks.truncate(count);
    let inner = count != 0;
    if fiber.dropped.steps.len() > start && !(inner && outcome == Outcome::Commit) {
        let steps = &mut fiber.dropped.steps;
        for step in steps.split_off(start) {
            match step {
                Step::Signal(Some(qualifier), signal) => match (outcome, qualifier) {
                    (Outcome::Commit, SIGNAL_PLAIN | SIGNAL_OK)
                    | (Outcome::Fail, SIGNAL_FAIL)
                    | (Outcome::Discard, SIGNAL_RETRY) => {
                        steps.push_back(Step::Signal(None, signal));
                    }
                    (Outcome::Fail, SIGNAL_RETRY) if inner => {
                        steps.push_back(Step::Signal(Some(qualifier), signal));
                    }
                    _ => signal.give_up(heap, types),
                },
                step => steps.push_back(step),
            }
        }
    }
    while let Some((mut words, list, _)) = fiber.taken.pop_if(|t| t.2 > count) {
        let layout = types.ref_cell_of(list);
        // SAFETY: the read took the references.
        unsafe { release_value(heap, types, words.as_mut_ptr().cast(), layout) };
    }
    if inner {
        return;
    }
    unpin(&fiber.ctx, heap);
    if heap.disposals() != 0 || !fiber.dropped.steps.is_empty() {
        boxes(fiber, heap);
        let base = fiber.dropped.base;
        end(fiber, base);
        let mut steps = std::mem::take(&mut fiber.dropped.steps);
        steps.extend(fiber.signals.set_aside(base).map(Step::Aside));
        steps.append(&mut fiber.leaving.steps);
        fiber.leaving.steps = steps;
    }
    // The stack checks in the block did not see a cancellation either.
    left(fiber);
}
