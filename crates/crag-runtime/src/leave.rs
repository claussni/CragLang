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
//! dispose handler runs where frames lay that were left and still have
//! signal handlers. So a dispose handler starts a [`Floor`]: what was there
//! before it is none of its own code's, however deep that lies.
//!
//! The unwinder takes a reference of its own to all that the environments
//! of a frame's handlers hold, before it gives up anything of the frame. An
//! environment on the side stack borrows what the frame's locals hold, and
//! stays in place: what a frame pushed on the side stack is popped where its
//! trap or rerun lands, after the list is worked off, and a dispose handler
//! that was left gives back only what it pushed itself (`Step::Side`). So no
//! order of the frame's values can free what a handler still needs.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crag_abi::{CountedField, TypeDescriptor, member_box_field};

use crate::cancel::stop_if_due;
use crate::dispose::{Disposing, begin, over};
use crate::dropped::{boxes, cut, note};
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::{
    Disposal, Types, boxes_in, drop_box, header, holds_box, is_static, next_disposal, retain,
};
use crate::signals::{Aside, Handler, Ready};
use crate::system::worker_of;

/// A step of giving up what code that is left held.
pub(crate) enum Step {
    /// Gives up a reference to a box.
    Release(*mut u8),
    /// Ends the signal handlers registered past the first `count`, and the
    /// hiding of handlers past the first `hidden`.
    Handlers {
        count: usize,
        hidden: usize,
    },
    /// Boxes whose dispose handlers were due when code was left.
    Queued(VecDeque<*mut u8>),
    /// Registers a signal handler of a block that is over again, for the
    /// values dropped while it was active, or delivers a signal, which
    /// `rt_signal_next` gives when its turn comes (`dropped`).
    Handler(Handler),
    Signal(Ready),
    /// Brings back the handlers set aside for those.
    Aside(Aside),
    /// Pops the side stack to where it was before a dispose handler that a
    /// trap or a rerun left.
    Side {
        ptr: usize,
        end: usize,
    },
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

/// How much of what the fiber keeps by depth was there when a dispose
/// handler started: signal handlers, ranges of them hidden, and references
/// handed over. It belongs to code that was left, or that the dispose
/// handler runs on top of.
#[derive(Clone, Copy, Default)]
pub(crate) struct Floor {
    handlers: usize,
    hidden: usize,
    held: usize,
}

impl Floor {
    /// The floor of a dispose handler that starts now.
    pub(crate) fn now(fiber: &Fiber) -> Floor {
        let (handlers, hidden) = fiber.signals.state();
        Floor {
            handlers,
            hidden,
            held: fiber.leaving.held.len(),
        }
    }

    /// That of the code the fiber runs: of the innermost dispose handler
    /// that has not ended.
    fn of(fiber: &Fiber) -> Floor {
        fiber
            .disposing
            .last()
            .map_or_else(Floor::default, |d| d.floor)
    }
}

/// How many signal handlers there are up to those that code no deeper than
/// `depth` registered, of the code that runs now.
fn registered(fiber: &Fiber, depth: usize) -> usize {
    let floor = Floor::of(fiber).handlers;
    fiber.signals.registered_by(floor, depth)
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
        Step::Handlers { count, hidden } => cut(fiber, heap, count, hidden),
        Step::Handler(handler) => fiber.signals.register(handler),
        Step::Signal(signal) => fiber.signals.deliver(signal),
        Step::Aside(aside) => fiber.signals.bring_back(aside),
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
        let count = registered(self.fiber, at.entry);
        let floor = Floor::of(self.fiber).hidden;
        let hidden = self.fiber.signals.hidden_by(floor, at.base);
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

    /// Gives up a reference in its turn: the blocks and regions that are left
    /// too end first, where the trap or the rerun lands.
    fn release(&mut self, ptr: *mut u8) {
        self.fiber.leaving.steps.push_back(Step::Release(ptr));
    }

    /// The values the frame handed over whose call lay in it, the last one
    /// first.
    fn take_held(&mut self, at: Extent) -> Vec<Kept> {
        let floor = Floor::of(self.fiber).held;
        let held = &mut self.fiber.leaving.held;
        let own = held[floor..].partition_point(|h| h.depth <= at.base);
        held.drain(floor + own..).rev().map(|h| h.value).collect()
    }

    /// Takes what a frame that is left held: the values in its slots, its
    /// stack pointer at the call it is suspended at, and its frame pointer.
    ///
    /// # Safety
    ///
    /// The frame owns a reference to each of the boxes, and does not run
    /// again.
    pub(crate) unsafe fn frame(&mut self, slots: Vec<Kept>, sp: usize, fp: usize) {
        let at = Extent::of(self.fiber, sp, fp);
        self.enter(at);
        // The dispose handlers it ran one after the other are left with it.
        while let Some(done) = self.fiber.disposing.pop_if(|d| d.depth > at.base) {
            self.leave_disposing(done);
        }
        self.settle(at, 0, slots);
    }

    fn leave_disposing(&mut self, done: Disposing) {
        done.ends(&self.fiber.ctx);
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
    ///
    /// The bindings of a scope let go of their values in the reverse order
    /// of their creation (Specification §13.1).
    fn settle(&mut self, at: Extent, mark: usize, slots: Vec<Kept>) {
        let mut values = self.take_held(at);
        values.extend(slots);
        values.sort_by_key(|value| value.slot);
        let first = registered(self.fiber, at.base);
        let mark = mark.max(first).min(self.count);
        // The values that go once the handler at an index has ended.
        let mut after: Vec<(usize, Kept)> = Vec::new();
        if first < self.count {
            values.retain(|&value| {
                let k = self.fiber.signals.outlived(first, value.ptr);
                let k = k.filter(|&k| k < self.count);
                after.extend(k.map(|k| (k, value)));
                k.is_none()
            });
        }
        // The references taken here go before those of the values that wait
        // for the same handler, whose order counts.
        let mut environments: Vec<(usize, *mut u8)> = Vec::new();
        for k in mark..self.count {
            let env = self.fiber.signals.env(k);
            // SAFETY: a handler registered has its environment.
            unsafe { hold(self.types, env, &mut |ptr| environments.push((k, ptr))) };
        }
        for value in values {
            self.release(value.ptr);
        }
        for k in (mark..self.count).rev() {
            self.state(k, self.hidden);
            while let Some((_, ptr)) = environments.pop_if(|(with, _)| *with == k) {
                self.release(ptr);
            }
            after.retain(|&(with, value)| {
                if with == k {
                    self.release(value.ptr);
                }
                with != k
            });
        }
        let depth = at.entry;
        let held = after.into_iter().rev();
        let held = held.map(|(_, value)| Held { depth, value });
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
        let first = registered(fiber, at.base);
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
                // In a block none runs (`dropped`).
                if fiber.signals.in_block() {
                    boxes(fiber, heap);
                }
                let next = next_disposal(heap, types);
                if !next.is_none() {
                    begin(fiber, heap, at.entry, true);
                    return next;
                }
                if step(fiber, heap, types) {
                    continue;
                }
                Gather::new(worker, fiber).settle(at, mark as usize, Vec::new());
                if heap.disposals() == 0 && fiber.leaving.steps.is_empty() {
                    if fiber.signals.in_block() {
                        note(fiber, heap);
                    }
                    stop_if_due(&*ctx);
                    return next;
                }
            }
        }
    }
);
