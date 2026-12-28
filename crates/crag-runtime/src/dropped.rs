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
//! (§11.3), so each step has the handlers that were active at its place
//! (`leave::Step`), whether or not the block has ended them since.
//!
//! So a step may hold a value for longer than the code does: a signal its own,
//! a handler what it captured. While there is such a step, what the code
//! gives up of a value that something else may hold, in whole or in part, is a
//! step too (`rt_release_waiting`). The value then goes with the last binding that had
//! it, as it does outside a block (§13.1), not with the step.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crag_abi::{SIGNAL_FAIL, SIGNAL_OK, SIGNAL_PLAIN, SIGNAL_RETRY};

use crate::dispose::left;
use crate::epoch::unpin;
use crate::fiber::{Fiber, TaskContext};
use crate::heap::Heap;
use crate::leave::{Act, Step};
use crate::rc::{Types, disposes, drop_box, is_static, is_unique, release_value};
use crate::system::worker_of;

/// The `atomic` blocks and update closures that the task runs, and what
/// happened in them.
#[derive(Default)]
pub(crate) struct Dropped {
    pub(crate) steps: VecDeque<Step>,
    /// Where the steps of each open block begin, the outermost first.
    blocks: Vec<usize>,
}

/// A signal emitted in a block.
pub(crate) struct Signal {
    /// The value, with its references, and its list type.
    pub(crate) list: u64,
    pub(crate) words: [u64; 2],
    /// The code that delivers it, which takes the first word.
    pub(crate) code: u64,
    /// Whether a dispose handler emitted it that a trap ended since: a trap
    /// in its own handler ends no more than that either (§13.3).
    pub(crate) disposes: bool,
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
        std::mem::swap(&mut fiber.dropped.steps, &mut fiber.leaving.steps);
        if !fiber.dropped.steps.is_empty() {
            waits(fiber);
        }
    }
    let start = fiber.dropped.steps.len();
    fiber.dropped.blocks.push(start);
}

/// Takes down an emission in a block.
pub(crate) fn emitted(fiber: &mut Fiber, heap: &mut Heap, qualifier: u64, signal: Signal) {
    note_drops(fiber, heap);
    let step = Step {
        place: fiber.signals.place(),
        act: Act::Signal(Some(qualifier), signal),
    };
    fiber.dropped.steps.push_back(step);
    waits(fiber);
}

/// Notes that a step of the block may hold a value that its code has too.
fn waits(fiber: &Fiber) {
    fiber.ctx.waits.store(1, Ordering::Relaxed);
}

/// Whether giving up a reference to the box, which its caller owns, has to
/// wait for its turn in the block.
///
/// # Safety
///
/// The box is live.
pub(crate) unsafe fn in_turn(fiber: &Fiber, types: &Types, ptr: *mut u8) -> bool {
    // A value whose own handler is due waits in the heap's queue anyway, and
    // keeps its parts.
    // SAFETY: as the caller promises.
    let queued = || unsafe { is_unique(ptr) && disposes(types, ptr) };
    // SAFETY: as the caller promises.
    fiber.ctx.waits.load(Ordering::Relaxed) != 0 && unsafe { !is_static(ptr) } && !queued()
}

system_stack_fn!(
    /// `rt_release_waiting(ctx, ptr)`: see
    /// `crag_abi::RuntimeFn::ReleaseWaiting`.
    ///
    /// # Safety
    ///
    /// The caller owns a reference to the box, which this takes.
    fn rt_release_waiting(ctx: *const TaskContext, ptr: *mut u8) {
        // SAFETY: as the caller promises; a worker runs the fiber of `ctx`.
        unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            let (heap, types) = worker_of(ctx);
            if !in_turn(fiber, types, ptr) {
                return drop_box(heap, types, ptr);
            }
            note_drops(fiber, heap);
            let place = fiber.signals.place();
            let act = Act::Release(ptr);
            fiber.dropped.steps.push_back(Step { place, act });
        }
    }
);

/// Takes down what was dropped in a block since the last time. To be called
/// before the signal handlers change.
pub(crate) fn note_drops(fiber: &mut Fiber, heap: &mut Heap) {
    if heap.disposals() != 0 && fiber.dropped.in_block() {
        let step = Step::queued(heap, fiber.signals.place());
        fiber.dropped.steps.push_back(step);
    }
}

/// To be called before signal handlers end: a step of the block may keep one,
/// with what it captured.
pub(crate) fn handlers_end(fiber: &mut Fiber, heap: &mut Heap) {
    note_drops(fiber, heap);
    if fiber.dropped.in_block() && !fiber.dropped.steps.is_empty() {
        waits(fiber);
    }
}

/// Ends the blocks past the first `count`, all in the same way, and gives up
/// what the task read there. With the outermost, the task borrows no value any
/// more, and what waited for it is next to do.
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
        for mut step in steps.split_off(start) {
            if let Act::Signal(decided @ Some(_), _) = &mut step.act {
                match (outcome, decided.unwrap_or_default()) {
                    (Outcome::Commit, SIGNAL_PLAIN | SIGNAL_OK)
                    | (Outcome::Fail, SIGNAL_FAIL)
                    | (Outcome::Discard, SIGNAL_RETRY) => *decided = None,
                    (Outcome::Fail, SIGNAL_RETRY) if inner => {}
                    _ => {
                        steps.extend(step.give_up(heap, types));
                        continue;
                    }
                }
            }
            steps.push_back(step);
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
    fiber.ctx.waits.store(0, Ordering::Relaxed);
    // Its own frees are the last thing in it.
    if heap.disposals() != 0 {
        let step = Step::queued(heap, fiber.signals.place());
        fiber.dropped.steps.push_back(step);
    }
    if !fiber.dropped.steps.is_empty() {
        let mut steps = std::mem::take(&mut fiber.dropped.steps);
        steps.append(&mut fiber.leaving.steps);
        fiber.leaving.steps = steps;
    }
    // The stack checks in the block did not see a cancellation either.
    left(fiber);
}
