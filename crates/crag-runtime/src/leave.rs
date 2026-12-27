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

//! What a trap, a cancellation or a transaction's rerun leaves behind
//! (Specification §8.3.1, §11.3, §13.3; Plan §11.4.14).
//!
//! The code that is left can release nothing itself, and what it held must
//! go in an order: a signal handler stays active until every value created
//! under it is gone, and its environment as long. So the unwinder takes the
//! frames' references into a [`Leaving`] list of the fiber, frame by frame
//! from the innermost, and nothing is given up before its turn. Each step of
//! the list has the signal handlers of its place ([`Place`]): what is given up
//! there sees those, and a handler ends, which gives up its environment, with
//! the last step that has it. The unwinder itself ends the handlers of the
//! frames it leaves at once, so what the fiber's code has registered is right
//! at every moment, and no step depends on those before it.
//!
//! `dispose::next` works the list off, giving out the dispose handlers as they
//! come due. It is asked by generated code where a trap or a rerun lands
//! (`rt_unwound`), by the same code where a block ends that has values waiting
//! for a handler's end, and by the worker once the fiber has stopped
//! (`dispose::after_stop`).
//!
//! In one frame, the values go first, the one created last before the
//! others, then handler by handler from the innermost: the handler ends,
//! then what goes with it does. That is what was created before the handler
//! and generated code named with `rt_outlive` until the handler was
//! registered. The order of creation is that of the slots the frame keeps
//! the values in (`crag_abi::StackMap`), so it depends neither on the order
//! in which the code hands values over nor on which of them it hands over
//! and which the unwinder finds.
//!
//! What code registered is found by how deep on the stack it lay. That says
//! whose it is only among code that is on the stack at the same time, and a
//! dispose handler runs where frames lay that were left. So it starts with
//! signal handlers and a list of its own (`dispose::Saved`).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crate::cancel::stop_if_due;
use crate::dispose::{ended, next, over, rejoin};
use crate::dropped::{Signal, handlers_end};
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::{Disposal, Types, drop_box, holds_box, is_static};
use crate::signals::Place;
use crate::system::worker_of;

/// A step of giving up what code that is left held.
pub(crate) struct Step {
    /// The signal handlers active there.
    pub(crate) place: Place,
    pub(crate) act: Act,
}

pub(crate) enum Act {
    /// Gives up a reference to a box.
    Release(*mut u8),
    /// Boxes whose dispose handlers were due when code was left.
    Queued(VecDeque<*mut u8>),
    /// Delivers a signal, whose qualifier waits for the end of its block, or
    /// none once that is decided (`dropped`).
    Signal(Option<u64>, Signal),
}

impl Step {
    /// The boxes that wait in the heap's queue, freed at the place.
    pub(crate) fn queued(heap: &mut Heap, place: Place) -> Step {
        let act = Act::Queued(heap.take_disposals());
        Step { place, act }
    }

    /// Gives it up without running a handler, whose boxes go to the heap's
    /// queue; what ends with it is a step of its own.
    pub(crate) fn give_up(self, heap: &mut Heap, types: &Types) -> Option<Step> {
        match self.act {
            // SAFETY: the step owns the reference.
            Act::Release(ptr) => unsafe { drop_box(heap, types, ptr) },
            Act::Queued(queue) => queue.into_iter().for_each(|ptr| heap.queue_disposal(ptr)),
            Act::Signal(_, signal) => signal.give_up(heap, types),
        }
        done(self.place)
    }
}

/// A step is through that had the place: the next gives up the environment
/// of the innermost handler that ends with it.
pub(crate) fn done(place: Place) -> Option<Step> {
    let (env, place) = place.give_up()?;
    let act = Act::Release(env);
    Some(Step { place, act })
}

/// What a fiber's code was left with and has not given up yet.
#[derive(Default)]
pub(crate) struct Leaving {
    /// References that code about to be left handed over (`rt_leave`).
    held: Vec<Held>,
    /// The steps still to take, the next one first.
    pub(crate) steps: VecDeque<Step>,
}

/// A reference that code about to be left handed over.
struct Held {
    /// How far below the top of the stack the call lay that handed it over.
    depth: usize,
    value: Kept,
}

/// A reference a frame holds, with how far below the top of the stack the
/// frame's slot for it lies: the farther, the earlier it was created.
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    slot: usize,
    ptr: *mut u8,
}

impl Kept {
    /// The reference in the slot of a suspended frame, if it holds one.
    ///
    /// # Safety
    ///
    /// The slot is one a stack map lists for the frame.
    pub(crate) unsafe fn read(fiber: &Fiber, slot: usize) -> Option<Kept> {
        // SAFETY: as the caller promises. A function value's environment
        // may be null, and the first word of an inline string no pointer.
        let ptr = unsafe { (slot as *const *mut u8).read() };
        holds_box(ptr).then(|| Kept {
            slot: fiber.stack.top() - slot,
            ptr,
        })
    }
}

/// Where a frame lies: how far below the top of the fiber's stack a runtime
/// call of its code enters, and its frame pointer. What it registered was
/// at `entry` or above, up to `base`; what its callers did is above that.
#[derive(Clone, Copy)]
struct Extent {
    entry: usize,
    base: usize,
}

impl Extent {
    /// The frame whose stack pointer at a call is `sp` and whose frame
    /// pointer is `fp`, zero below the first frame.
    fn of(fiber: &Fiber, sp: usize, fp: usize) -> Extent {
        let top = fiber.stack.top();
        Extent {
            entry: top - sp + 8,
            base: if fp == 0 { 0 } else { top - fp },
        }
    }

    /// The frame of the code that called the runtime function `ctx` was
    /// last given a frame by (`framed_fn!`).
    fn calling(fiber: &Fiber, ctx: &TaskContext) -> Extent {
        let sp = ctx.call_sp.load(Ordering::Relaxed) + 8;
        Extent::of(fiber, sp, ctx.call_fp.load(Ordering::Relaxed))
    }
}

impl Leaving {
    /// Whether nothing was handed over that waits for its frame's turn.
    pub(crate) fn holds_nothing(&self) -> bool {
        self.held.is_empty()
    }
}

/// Gives up a reference in its turn, under the handlers active now. A static
/// box needs no turn, and may be gone by then: it may lie on the side stack.
fn release(fiber: &mut Fiber, ptr: *mut u8) {
    // SAFETY: the caller hands over a reference to the box.
    if !unsafe { is_static(ptr) } {
        let place = fiber.signals.place();
        let act = Act::Release(ptr);
        fiber.leaving.steps.push_back(Step { place, act });
    }
}

/// Gives up the environment of a handler that `Signals::end` ended.
fn release_env(fiber: &mut Fiber, env: *mut u8) {
    if !env.is_null() {
        release(fiber, env);
    }
}

/// Puts the boxes that the code just left had yet to ask for among what waits.
pub(crate) fn drops(fiber: &mut Fiber, heap: &mut Heap) {
    crate::dropped::note_drops(fiber, heap);
    if heap.disposals() != 0 {
        let step = Step::queued(heap, fiber.signals.place());
        fiber.leaving.steps.push_back(step);
    }
}

/// Gets to a frame whose callees are left: its stack pointer at the call it
/// is suspended at, and its frame pointer. Leaves the dispose handler that it
/// asked for, and ends what its callees registered. The frame's own call of a
/// signal handler was left too, so what that hid shows again.
///
/// # Safety
///
/// Called on the system stack while the worker runs the fiber.
pub(crate) unsafe fn arrive(worker: *mut Worker, fiber: *mut Fiber, sp: usize, fp: usize) {
    // SAFETY: as the caller promises. No reference to the fiber lives on
    // where `ended` uses it.
    unsafe {
        let at = Extent::of(&*fiber, sp, fp);
        while (*fiber).disposing.last().is_some_and(|d| d.depth > at.base) {
            ended(fiber);
            rejoin(&mut *fiber, Worker::heap_and_types(worker).0);
        }
        let fiber = &mut *fiber;
        while let Some(env) = fiber.signals.leave(at.entry, at.base) {
            release_env(fiber, env);
        }
    }
}

/// Takes what a frame that is left held, once `arrive` got there: the values
/// in its slots, its stack pointer at the call, and its frame pointer.
///
/// # Safety
///
/// The frame owns a reference to each of the boxes, and does not run again.
pub(crate) unsafe fn frame(fiber: &mut Fiber, slots: Vec<Kept>, sp: usize, fp: usize) {
    let at = Extent::of(fiber, sp, fp);
    settle(fiber, at, 0, slots);
}

/// The values the frame handed over whose call lay in it, the last one
/// first.
fn take_held(fiber: &mut Fiber, at: Extent) -> Vec<Kept> {
    let held = &mut fiber.leaving.held;
    let own = held.partition_point(|h| h.depth <= at.base);
    held.drain(own..).rev().map(|h| h.value).collect()
}

/// Orders what a frame gives up around the ends of its own signal
/// handlers from the one with the number `mark` on. What goes with a handler
/// below the mark stays handed over.
///
/// The bindings of a scope let go of their values in the reverse order
/// of their creation (Specification §13.1).
fn settle(fiber: &mut Fiber, at: Extent, mark: usize, slots: Vec<Kept>) {
    let mut values = take_held(fiber, at);
    values.extend(slots);
    values.sort_by_key(|value| value.slot);
    let first = fiber.signals.registered_by(at.base);
    let mark = mark.max(first);
    // The values that go once the handler with the number has ended.
    let mut after: Vec<(usize, Kept)> = Vec::new();
    if first < fiber.signals.count() {
        values.retain(|&value| {
            let k = fiber.signals.outlived(first, value.ptr);
            after.extend(k.map(|k| (k, value)));
            k.is_none()
        });
    }
    for value in values {
        release(fiber, value.ptr);
    }
    while fiber.signals.count() > mark {
        let env = fiber.signals.end();
        release_env(fiber, env);
        let ended = fiber.signals.count();
        after.retain(|&(with, value)| {
            if with == ended {
                release(fiber, value.ptr);
            }
            with != ended
        });
    }
    let depth = at.entry;
    let held = after.into_iter().rev();
    let held = held.map(|(_, value)| Held { depth, value });
    fiber.leaving.held.extend(held);
}

framed_fn!(
    /// `rt_leave(ctx)`: see `crag_abi::RuntimeFn::Leave`.
    ///
    /// # Safety
    ///
    /// The caller owns the reference in the slot that the stack map of the call
    /// lists, and traps or gets to where a trap or a rerun lands before it does
    /// anything else.
    fn rt_leave(ctx: *const TaskContext) {
        // SAFETY: a worker runs the fiber of `ctx`, whose return address lies
        // at its stack pointer; for the slot, as the caller promises.
        unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            let sp = (*ctx).call_sp.load(Ordering::Relaxed);
            let code = Worker::code((*ctx).worker.load(Ordering::Relaxed));
            let depth = Extent::calling(fiber, &*ctx).entry;
            for value in code.kept(fiber, (sp as *const usize).read(), sp + 8) {
                if !is_static(value.ptr) {
                    fiber.leaving.held.push(Held { depth, value });
                }
            }
        }
    }
);

framed_fn!(
    /// `rt_outlive(ctx, ptr)`: see `crag_abi::RuntimeFn::Outlive`.
    fn rt_outlive(ctx: *const TaskContext, ptr: *mut u8) {
        // SAFETY: a worker runs the fiber of `ctx`.
        let fiber = unsafe { &mut *(*ctx).fiber.load(Ordering::Relaxed) };
        fiber.signals.outlive(ptr);
    }
);

framed_fn!(
    /// `rt_outlived(ctx, ptr)`: see `crag_abi::RuntimeFn::Outlived`.
    fn rt_outlived(ctx: *const TaskContext, ptr: *mut u8) {
        // SAFETY: a worker runs the fiber of `ctx`.
        let (fiber, ctx) = unsafe { (&mut *(*ctx).fiber.load(Ordering::Relaxed), &*ctx) };
        let at = Extent::calling(fiber, ctx);
        let first = fiber.signals.registered_by(at.base);
        fiber.signals.forget(first, ptr);
    }
);

framed_fn!(
    /// `rt_unwound(ctx, mark, signals) -> (ptr, code)`: see
    /// `crag_abi::RuntimeFn::Unwound`.
    ///
    /// # Safety
    ///
    /// `mark` is a signal mark of the calling frame.
    fn rt_unwound(ctx: *const TaskContext, mark: u64, signals: u64) -> Disposal {
        // SAFETY: a worker runs the fiber of `ctx`. A queued box is live,
        // with the reference the queue holds, and its type has a dispose
        // word.
        unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            let (heap, types) = worker_of(ctx);
            let at = Extent::calling(fiber, &*ctx);
            over(fiber, heap, at.entry);
            drops(fiber, heap);
            handlers_end(fiber, heap);
            settle(fiber, at, mark as usize, Vec::new());
            let next = next(fiber, heap, types, at.entry, signals != 0);
            if next.is_none() {
                debug_assert!(fiber.leaving.steps.is_empty(), "no signal is due here");
                stop_if_due(&*ctx);
            }
            next
        }
    }
);
