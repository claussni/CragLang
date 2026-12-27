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

//! What an `atomic` block or update closure drops (Specification §9.5,
//! §13.3).
//!
//! A dispose handler may do I/O, wait and start tasks, so none runs in a
//! transaction, whose attempt may still be discarded. While a task is in a
//! block, generated code asks for no handler, and the boxes whose handlers
//! are due wait. Once the outermost block is over, committed, aborted or
//! discarded, they are steps like those of code that was left (`leave`), and
//! the code after the block works them off in the order of the drops, before
//! the next attempt starts.
//!
//! A signal handler stays active until every value created under it is gone
//! (§11.3), so one that ended in the block comes back for the values dropped
//! while it was active. The steps say where: a handler is registered again,
//! with a reference to its environment, before the first box that needs it,
//! and ends where it ended in the block. The `fail` signals of an inner block
//! are steps too, for the handlers that covered it.

use std::collections::VecDeque;

use crate::epoch::unpin;
use crate::fiber::Fiber;
use crate::heap::Heap;
use crate::leave::Step;
use crate::rc::{Types, release_value};

/// What the block that the task runs has dropped so far.
#[derive(Default)]
pub(crate) struct Dropped {
    steps: VecDeque<Step>,
    /// How many signal handlers there were when the block began, and how many
    /// of those registered since the steps have registered and not ended.
    base: usize,
    known: usize,
}

/// A block opens. What is left to do from an earlier one, whose signals the
/// code has not asked for, comes before what this one drops.
pub(crate) fn open(fiber: &mut Fiber) {
    if !fiber.signals.in_block() {
        fiber.dropped.base = fiber.signals.state().0;
        std::mem::swap(&mut fiber.dropped.steps, &mut fiber.leaving.steps);
    }
    fiber.signals.open();
}

/// Takes down what was dropped since the last time, and the signals of inner
/// blocks that failed, for the signal handlers that are active now. To be
/// called in a block before one is registered.
pub(crate) fn note(fiber: &mut Fiber, heap: &mut Heap) {
    boxes(fiber, heap);
    for signal in fiber.signals.take_ready() {
        handlers(fiber);
        fiber.dropped.steps.push_back(Step::Signal(signal));
    }
}

/// Takes down what was dropped since the last time. Code that a trap left may
/// still have its signal handlers active, which the signals are not for.
pub(crate) fn boxes(fiber: &mut Fiber, heap: &mut Heap) {
    if heap.disposals() != 0 {
        handlers(fiber);
        fiber
            .dropped
            .steps
            .push_back(Step::Queued(heap.take_disposals()));
    }
}

/// Makes the steps register the handlers of the block that are active now.
fn handlers(fiber: &mut Fiber) {
    let Dropped { steps, base, known } = &mut fiber.dropped;
    for k in *base + *known..fiber.signals.state().0 {
        steps.push_back(Step::Handler(fiber.signals.keep(k)));
        *known += 1;
    }
}

/// Ends the signal handlers past the first `count`, and the hiding past the
/// first `hidden` ranges.
pub(crate) fn cut(fiber: &mut Fiber, heap: &mut Heap, count: usize, hidden: usize) {
    if fiber.signals.in_block() {
        boxes(fiber, heap);
        end(fiber, count);
    }
    fiber.signals.cut(count, hidden);
}

/// Makes the steps end the handlers past the first `count`.
fn end(fiber: &mut Fiber, count: usize) {
    let hidden = fiber.signals.state().1;
    let Dropped { steps, base, known } = &mut fiber.dropped;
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

/// An inner block failed: its `fail` signals go to the handlers that are
/// active now.
pub(crate) fn failed(fiber: &mut Fiber, heap: &mut Heap) {
    if fiber.signals.in_block() {
        note(fiber, heap);
    }
}

/// A block closed, and the task gives up what it read there. If it was the
/// outermost, the task borrows no value any more, and what was dropped is next
/// to give up. The code of the block may have been left with its handlers
/// registered: they are set aside meanwhile.
pub(crate) fn closed(fiber: &mut Fiber, heap: &mut Heap, types: &Types) {
    let blocks = fiber.signals.blocks();
    while let Some((mut words, list, _)) = fiber.taken.pop_if(|t| t.2 > blocks) {
        let layout = types.ref_cell_of(list);
        // SAFETY: the read took the references.
        unsafe { release_value(heap, types, words.as_mut_ptr().cast(), layout) };
    }
    if blocks != 0 {
        return;
    }
    unpin(&fiber.ctx, heap);
    if !fiber.dropped.steps.is_empty() || fiber.signals.delivers() {
        boxes(fiber, heap);
        let base = fiber.dropped.base;
        end(fiber, base);
        let mut steps = std::mem::take(&mut fiber.dropped.steps);
        // Those of the block itself come after what it dropped.
        steps.extend(fiber.signals.take_ready().into_iter().map(Step::Signal));
        steps.extend(fiber.signals.set_aside(base).map(Step::Aside));
        steps.append(&mut fiber.leaving.steps);
        fiber.leaving.steps = steps;
    }
}
