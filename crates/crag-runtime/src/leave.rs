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
//! from the innermost, with the points between them where signal handlers
//! end, and nothing is given up before its turn. Three places work the list
//! off, running the dispose handlers as they come due: generated code where
//! a trap or a rerun lands (`rt_unwound`), the same code where a block ends
//! that has values waiting for a handler's end, and the worker once the
//! fiber has stopped (`dispose::after_stop`).
//!
//! In one frame, the values go first, then handler by handler from the
//! innermost: the handler ends, then what goes with it does. That is what
//! was created before the handler and generated code named with
//! `rt_outlive` until the handler was registered.
//!
//! The unwinder takes a reference of its own to all that the environments
//! of a frame's handlers hold, before it gives up anything of the frame. An
//! environment on the side stack borrows what the frame's locals hold, and
//! stays in place, because nothing pops the side stack before the list is
//! worked off. So no order of the frame's values can free what a handler
//! still needs.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crag_abi::{CountedField, TypeDescriptor, member_box_field};

use crate::dispose::{Disposing, begin, over};
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::{
    Disposal, Types, boxes_in, drop_box, header, holds_box, is_static, next_disposal, retain,
};
use crate::system::worker_of;

/// A step of giving up what code that is left held.
pub(crate) enum Step {
    /// Gives up a reference to a box.
    Release(*mut u8),
    /// Ends the signal handlers registered past the first `count`, and the
    /// hiding of handlers past the first `hidden`.
    Handlers { count: usize, hidden: usize },
    /// Boxes whose dispose handlers were due when code was left.
    Queued(VecDeque<*mut u8>),
    /// Pops the side stack to where it was before a dispose handler that
    /// was left.
    Side { ptr: usize, end: usize },
}

/// What a fiber's code was left with and has not given up yet.
#[derive(Default)]
pub(crate) struct Leaving {
    /// References that code about to be left handed over (`rt_leave`), with
    /// how far below the top of the stack its call lay.
    held: Vec<(usize, *mut u8)>,
    /// The steps still to take, the next one first.
    pub(crate) steps: VecDeque<Step>,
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

/// Puts what an inner piece of code left in front of what `rest` holds, and
/// makes that what the fiber has to give up. The cost is that of the inner
/// part alone.
pub(crate) fn join(
    fiber: &mut Fiber,
    heap: &mut Heap,
    mut queue: VecDeque<*mut u8>,
    mut steps: VecDeque<Step>,
    side: (usize, usize),
) {
    let ctx = &fiber.ctx;
    let mut inner = std::mem::take(&mut fiber.leaving.steps);
    if inner.is_empty() {
        ctx.side_ptr.store(side.0, Ordering::Relaxed);
        ctx.side_end.store(side.1, Ordering::Relaxed);
        for ptr in heap.take_disposals().into_iter().rev() {
            queue.push_front(ptr);
        }
        heap.set_disposals(queue);
    } else {
        if !queue.is_empty() {
            steps.push_front(Step::Queued(queue));
        }
        inner.push_back(Step::Side {
            ptr: side.0,
            end: side.1,
        });
        for step in inner.into_iter().rev() {
            steps.push_front(step);
        }
    }
    fiber.leaving.steps = steps;
}

/// Takes the next step; whether there was one. What it frees that has a
/// dispose handler goes to the queue.
///
/// # Safety
///
/// The heap is that of the worker that has the fiber, and nothing else
/// uses them. The queue of disposals is empty.
pub(crate) unsafe fn step(fiber: &mut Fiber, heap: &mut Heap, types: &Types) -> bool {
    let Some(step) = fiber.leaving.steps.pop_front() else {
        return false;
    };
    match step {
        // SAFETY: the step owns the reference.
        Step::Release(ptr) => unsafe { drop_box(heap, types, ptr) },
        Step::Handlers { count, hidden } => fiber.signals.cut(count, hidden),
        Step::Queued(mut queue) => {
            let mut now = heap.take_disposals();
            now.append(&mut queue);
            heap.set_disposals(now);
        }
        Step::Side { ptr, end } => {
            fiber.ctx.side_ptr.store(ptr, Ordering::Relaxed);
            fiber.ctx.side_end.store(end, Ordering::Relaxed);
        }
    }
    true
}

/// Takes what the frames of a fiber held, from the innermost on.
pub(crate) struct Gather<'a> {
    pub(crate) fiber: &'a mut Fiber,
    heap: &'a mut Heap,
    types: &'a Types,
    /// The signal handlers registered, and the ranges of them hidden, once
    /// the steps so far are taken.
    count: usize,
    hidden: usize,
}

impl<'a> Gather<'a> {
    /// # Safety
    ///
    /// The worker runs the fiber, and nothing else uses its heap
    /// meanwhile.
    pub(crate) unsafe fn new(worker: *mut Worker, fiber: *mut Fiber) -> Gather<'a> {
        // SAFETY: as the caller promises.
        let (fiber, (heap, types)) = unsafe { (&mut *fiber, Worker::heap_and_types(worker)) };
        let (count, hidden) = fiber.signals.state();
        Gather {
            fiber,
            heap,
            types,
            count,
            hidden,
        }
    }

    /// Ends what callees of the frame registered. The frame's own call of a
    /// signal handler has returned or was left, so what that hid shows
    /// again.
    fn enter(&mut self, at: Extent) {
        let count = self.fiber.signals.registered_by(at.entry);
        let hidden = self.fiber.signals.hidden_by(at.base);
        self.state(count, hidden);
    }

    fn state(&mut self, count: usize, hidden: usize) {
        let (count, hidden) = (count.min(self.count), hidden.min(self.hidden));
        if (count, hidden) != (self.count, self.hidden) {
            (self.count, self.hidden) = (count, hidden);
            self.fiber
                .leaving
                .steps
                .push_back(Step::Handlers { count, hidden });
        }
    }

    /// Gives up a reference: at once when no step comes before.
    fn release(&mut self, ptr: *mut u8) {
        if self.fiber.leaving.steps.is_empty() {
            // SAFETY: the frame that was left owned the reference.
            unsafe { drop_box(self.heap, self.types, ptr) };
        } else {
            self.fiber.leaving.steps.push_back(Step::Release(ptr));
        }
    }

    /// The values the frame handed over whose call lay in it, the last one
    /// first: the bindings of a scope let go of their values in the reverse
    /// order of their creation (Specification §13.1), and the code names them
    /// in that of creation.
    fn take_held(&mut self, at: Extent) -> Vec<*mut u8> {
        let held = &mut self.fiber.leaving.held;
        let from = held.partition_point(|&(depth, _)| depth <= at.base);
        held.drain(from..).rev().map(|(_, ptr)| ptr).collect()
    }

    /// Takes what a frame that is left held: the boxes `slots`, its stack
    /// pointer at the call it is suspended at, and its frame pointer.
    ///
    /// # Safety
    ///
    /// The frame owns a reference to each of the boxes, and does not run
    /// again.
    pub(crate) unsafe fn frame(&mut self, slots: Vec<*mut u8>, sp: usize, fp: usize) {
        let at = Extent::of(self.fiber, sp, fp);
        self.enter(at);
        // The dispose handlers it ran one after the other are left with it.
        while let Some(done) = self.fiber.disposing.pop_if(|d| d.depth > at.base) {
            self.leave_disposing(done);
        }
        self.settle(at, 0, slots);
    }

    fn leave_disposing(&mut self, done: Disposing) {
        self.fiber.ctx.disposes.fetch_sub(1, Ordering::SeqCst);
        let ended = done.steps.iter().rev().find_map(|s| match s {
            Step::Handlers { count, hidden } => Some((*count, *hidden)),
            _ => None,
        });
        join(self.fiber, self.heap, done.queue, done.steps, done.side);
        if let Some((count, hidden)) = ended {
            (self.count, self.hidden) = (count.min(self.count), hidden.min(self.hidden));
        }
    }

    /// Orders what a frame gives up around the ends of its own signal
    /// handlers from the one at `mark` on. What goes with a handler below
    /// the mark stays handed over.
    fn settle(&mut self, at: Extent, mark: usize, slots: Vec<*mut u8>) {
        let mut values = self.take_held(at);
        values.extend(slots);
        let first = self.fiber.signals.registered_by(at.base);
        let mark = mark.max(first).min(self.count);
        // The values that go once the handler at an index has ended.
        let mut after: Vec<(usize, *mut u8)> = Vec::new();
        if first < self.count {
            values.retain(|&ptr| {
                let k = self.fiber.signals.outlived(first, ptr);
                let k = k.filter(|&k| k < self.count);
                after.extend(k.map(|k| (k, ptr)));
                k.is_none()
            });
        }
        for k in mark..self.count {
            let env = self.fiber.signals.env(k);
            // SAFETY: a handler registered has its environment.
            unsafe { hold(self.types, env, &mut |ptr| after.push((k, ptr))) };
        }
        for ptr in values {
            self.release(ptr);
        }
        for k in (mark..self.count).rev() {
            self.state(k, self.hidden);
            after.retain(|&(with, ptr)| {
                if with == k {
                    self.release(ptr);
                }
                with != k
            });
        }
        let held = after.into_iter().rev().map(|(_, ptr)| (at.entry, ptr));
        self.fiber.leaving.held.extend(held);
    }

    /// Ends the steps where the frame goes on that has the stack pointer
    /// `sp` at the call that was left, and the frame pointer `fp`.
    pub(crate) fn land(&mut self, sp: usize, fp: usize) {
        self.enter(Extent::of(self.fiber, sp, fp));
        crate::dispose::left(self.fiber);
    }
}

/// Takes a reference for `keep` to each box that `env` keeps alive: the box
/// itself, or, when it is on the side stack, what it borrows, through
/// other environments there too.
///
/// # Safety
///
/// `env` is an environment, or null, and what it holds is live.
unsafe fn hold(types: &Types, env: *mut u8, keep: &mut dyn FnMut(*mut u8)) {
    // SAFETY: as the caller promises.
    unsafe {
        if !holds_box(env) {
            return;
        }
        if !is_static(env) {
            retain(env);
            keep(env);
            // The member box of a function value in a union.
            if let Some(at) = member_box_field(header(env)) {
                boxes_in(env, &[CountedField::Box(at)], |ptr| {
                    if is_static(ptr) {
                        hold(types, ptr, keep);
                    }
                });
            }
            return;
        }
        // Static data that is no record holds only static data.
        if let Some(TypeDescriptor::Record { counted, .. }) = types.get(header(env) as u32) {
            boxes_in(env, counted, |ptr| hold(types, ptr, keep));
        }
    }
}

framed_fn!(
    /// `rt_leave(ctx, ptr)`: see `crag_abi::RuntimeFn::Leave`.
    ///
    /// # Safety
    ///
    /// The caller owns a reference to the box, and traps or gets to where a
    /// trap or a rerun lands before it does anything else.
    fn rt_leave(ctx: *const TaskContext, ptr: *mut u8) {
        // SAFETY: a worker runs the fiber of `ctx`; for the box, as the
        // caller promises.
        unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            if !is_static(ptr) {
                let at = Extent::calling(fiber, &*ctx);
                fiber.leaving.held.push((at.entry, ptr));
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
    /// `rt_unwound(ctx, mark) -> (ptr, code)`: see
    /// `crag_abi::RuntimeFn::Unwound`.
    ///
    /// # Safety
    ///
    /// `mark` is a signal mark of the calling frame, whose handlers past it
    /// still have their environments.
    fn rt_unwound(ctx: *const TaskContext, mark: u64) -> Disposal {
        // SAFETY: a worker runs the fiber of `ctx`. A queued box is live,
        // with the reference the queue holds, and its type has a dispose
        // word.
        unsafe {
            let worker = (*ctx).worker.load(Ordering::Relaxed);
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            let (heap, types) = worker_of(ctx);
            let at = Extent::calling(fiber, &*ctx);
            over(fiber, heap, at.entry);
            loop {
                let next = next_disposal(heap, types);
                if !next.is_none() {
                    begin(fiber, heap, at.entry);
                    return next;
                }
                if step(fiber, heap, types) {
                    continue;
                }
                Gather::new(worker, fiber).settle(at, mark as usize, Vec::new());
                if heap.disposals() == 0 && fiber.leaving.steps.is_empty() {
                    return next;
                }
            }
        }
    }
);
