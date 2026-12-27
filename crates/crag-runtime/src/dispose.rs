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

//! Dispose handlers, and those of the signals that waited for the end of a
//! block (`dropped`; Implementation Plan §11.6.11, Specification §11.2,
//! §13.3).
//!
//! Freeing a box of a type with a dispose handler queues it instead (see
//! `rc`), and the generated code that dropped it asks for the queued boxes
//! in turn and runs the handler of each before it goes on. The queue
//! belongs to the fiber: a handler may suspend, and the fiber may go on on
//! another worker. While it runs, its worker's heap has the queue.
//!
//! While a handler runs, the boxes queued behind its own are set aside, with
//! the rest of what a trap left (see `leave`), so that code in it that asks
//! gets only what it dropped itself. They come back when the same code asks
//! again, whether the handler returned or a trap ended it. A trap that goes
//! on past the code that asked takes them along. A cancellation waits while
//! a dispose handler runs, and takes effect when the code that asked is
//! through with them (§10.4). In an `atomic` block or update closure no
//! handler runs: its boxes wait until the block is over (`dropped`).
//!
//! The signals of such a block are delivered among them, by code that is given
//! out as that of a box is, and what is left to do after one is set aside for
//! it in the same way. Only a cancellation that came before waits for it. A
//! trap in it is one of the code that asked: it goes to the trap handlers
//! there, instead of the trap that this code may be left by.
//!
//! What a task still held when its code stopped, because it was cancelled
//! or trapped, or in the signal handlers it inherited, has no generated
//! code left to ask for it, nor has a block that it stopped in. The worker
//! then starts the handlers on the same fiber, one after the other, and the
//! fiber counts as stopped once they are through. So they start on the thread
//! that dropped the boxes, and end before the task's scope does (§10.2.1).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crag_abi::{Frame, TrapKind};

use crate::cancel::{leave_regions, regions, stop_if_due};
use crate::dropped::boxes;
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::leave::{Floor, Step, join, take};
use crate::rc::{Disposal, Types, next_disposal};
use crate::sentinel::{StopReason, request};
use crate::system::worker_of;

/// A dispose handler that runs, or the delivery of a signal.
pub(crate) struct Disposing {
    /// How far below the top of the fiber's stack the call lies that asked
    /// for it, which stays when the stack moves; zero when the worker
    /// started it.
    pub(crate) depth: usize,
    /// The boxes queued behind its own, and what is left to do after those.
    pub(crate) queue: VecDeque<*mut u8>,
    pub(crate) steps: VecDeque<Step>,
    /// What was there before it (see `leave`).
    pub(crate) floor: Floor,
    /// The side stack's pointer and end when it started.
    pub(crate) side: (usize, usize),
    /// The trap a handler of the code around took last, which one that the
    /// dispose handler takes, or that ends it, must not replace.
    caught: (u64, u64, usize, Vec<Frame>),
    /// The regions where cancellation waits that the fiber was in
    /// (`cancel::regions`).
    regions: u64,
    /// The reruns of the block between whose attempts it may run.
    attempts: u32,
    /// Whether it delivers a signal.
    pub(crate) signal: bool,
    /// Whether a cancellation waits for it.
    holds: bool,
}

/// Records that a handler runs for the call at `depth`: that of a box just
/// taken from the queue, or of a `signal`.
fn begin(fiber: &mut Fiber, heap: &mut Heap, depth: usize, signal: bool) {
    let floor = Floor::now(fiber);
    let regions = regions(fiber);
    let ctx = &fiber.ctx;
    let holds = !signal || ctx.cancel.load(Ordering::SeqCst) != 0;
    ctx.disposes.fetch_add(usize::from(holds), Ordering::SeqCst);
    fiber.disposing.push(Disposing {
        depth,
        queue: heap.take_disposals(),
        steps: std::mem::take(&mut fiber.leaving.steps),
        floor,
        side: (
            ctx.side_ptr.load(Ordering::Relaxed),
            ctx.side_end.load(Ordering::Relaxed),
        ),
        caught: (
            ctx.caught_kind.load(Ordering::Relaxed),
            ctx.caught_position.load(Ordering::Relaxed),
            ctx.caught_ret.load(Ordering::Relaxed),
            std::mem::take(&mut fiber.caught_stack),
        ),
        regions,
        attempts: fiber.tx.as_ref().map_or(0, |log| log.attempts),
        signal,
        holds,
    });
}

/// Records that the handlers that calls at `depth` or deeper asked for run no
/// more, and brings back what was set aside for them. They returned, or a trap
/// ended them that the code which asked or the worker stopped.
pub(crate) fn over(fiber: &mut Fiber, heap: &mut Heap, depth: usize) {
    let mut held = false;
    while let Some(done) = fiber.disposing.pop_if(|d| d.depth >= depth) {
        held |= done.holds;
        done.ends(&fiber.ctx);
        join(fiber, heap, done.queue, done.steps, done.side);
        let ctx = &fiber.ctx;
        let (kind, position, ret, stack) = done.caught;
        ctx.caught_kind.store(kind, Ordering::Relaxed);
        ctx.caught_position.store(position, Ordering::Relaxed);
        ctx.caught_ret.store(ret, Ordering::Relaxed);
        fiber.caught_stack = stack;
        if let Some(log) = &mut fiber.tx {
            log.attempts = done.attempts;
        }
    }
    if held {
        left(fiber);
    }
}

/// The next handler to run for the call at `depth`, with what it takes: that
/// of a box that is due, or the code that delivers a signal. This is the one
/// place that works off what code that was left and blocks that are over left
/// to do. In a block, none is due.
///
/// # Safety
///
/// The heap is that of the worker that has the fiber, and nothing else uses
/// them. Each box queued is live, with the reference the queue holds.
pub(crate) unsafe fn next(
    fiber: &mut Fiber,
    heap: &mut Heap,
    types: &Types,
    depth: usize,
) -> Disposal {
    loop {
        if fiber.dropped.in_block() {
            boxes(fiber, heap);
        }
        // SAFETY: as the caller promises.
        let next = unsafe { next_disposal(heap, types) };
        if !next.is_none() {
            begin(fiber, heap, depth, false);
            return next;
        }
        match fiber.leaving.steps.pop_front() {
            Some(Step::Signal(_, signal)) => {
                begin(fiber, heap, depth, true);
                return Disposal::signal(signal);
            }
            // SAFETY: as the caller promises, and no box is queued.
            Some(step) => unsafe { take(fiber, heap, types, step) },
            None => return next,
        }
    }
}

impl Disposing {
    /// It runs no more.
    pub(crate) fn ends(&self, ctx: &TaskContext) {
        ctx.disposes
            .fetch_sub(usize::from(self.holds), Ordering::SeqCst);
    }
}

/// Code ended for which a cancellation waits. The stack checks in it did not
/// see one that came meanwhile, so that is due at the next.
pub(crate) fn left(fiber: &Fiber) {
    let ctx = &fiber.ctx;
    if ctx.disposes.load(Ordering::SeqCst) == 0 && ctx.cancel.load(Ordering::SeqCst) != 0 {
        request(ctx, StopReason::Cancel);
    }
}

/// A trap ended the handler that runs, and the code that asked for it goes
/// on: leaves the blocks and regions the handler was in.
///
/// # Safety
///
/// Called on the system stack while a worker runs the fiber.
pub(crate) unsafe fn ended(fiber: *mut Fiber) {
    // SAFETY: as the caller promises. The reference ends before the
    // transaction's code uses the fiber.
    unsafe {
        let Some(regions) = (*fiber).disposing.last().map(|done| done.regions) else {
            crate::die("a handler ended that did not run");
        };
        let ctx = std::sync::Arc::as_ptr(&(*fiber).ctx);
        leave_regions(ctx, regions);
    }
}

framed_fn!(
    /// `rt_disposal(ctx) -> (ptr, code)`: see `crag_abi::RuntimeFn::Disposal`.
    fn rt_disposal(ctx: *const TaskContext) -> Disposal {
        // SAFETY: a worker runs the fiber of `ctx`. A queued box is live, with
        // the reference the queue holds, and its type has a dispose word.
        unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            let (heap, types) = worker_of(ctx);
            if fiber.dropped.in_block() {
                return Disposal::NONE;
            }
            let depth = fiber.stack.top() - (*ctx).call_sp.load(Ordering::Relaxed);
            over(fiber, heap, depth);
            let next = next(fiber, heap, types, depth);
            if next.is_none() {
                // A cancellation that waited for a handler or a block.
                stop_if_due(&*ctx);
            }
            next
        }
    }
);

/// Readies a fiber that stopped on the worker, whose code ended or a dispose
/// handler it ran after that, to run the next dispose handler: that of a
/// box it dropped, of one its frames held, or of one that a signal handler
/// it inherited held, which it gives up from the innermost on, or that of a
/// signal of the block it stopped in. When none is left, the fiber is again
/// as its code left it, and this gives false. A trap ends only the handler it
/// is raised in (§13.3), but one in a signal's replaces that of the code.
///
/// # Safety
///
/// Both are live, and nothing else uses them.
pub(crate) unsafe fn after_stop(worker: *mut Worker, fiber: *mut Fiber) -> bool {
    // SAFETY: as the caller promises; for the boxes, as above. Dispose code
    // has one parameter and no results, as the stub.
    unsafe {
        let fiber = &mut *fiber;
        let (heap, types) = Worker::heap_and_types(worker);
        let signal = fiber.disposing.last().is_some_and(|d| d.signal);
        over(fiber, heap, 0);
        if let Some((_, ended)) = &mut fiber.ended
            && let Some(trap) = fiber.trap.take()
        {
            match ended {
                Some(ended) if signal && ended.kind != TrapKind::Cancelled => *ended = trap,
                _ if signal => crate::teardown::trapped(&trap, "a signal handler"),
                _ => crate::teardown::trapped(&trap, "a dispose handler"),
            }
        }
        let stub = Worker::code(worker).task_entries().map(|stubs| stubs[0]);
        loop {
            if let Some(stub) = stub {
                let Disposal { ptr, code } = next(fiber, heap, types, 0);
                if code != 0 {
                    if fiber.ended.is_none() {
                        fiber.ended = Some((fiber.state, fiber.trap.take()));
                    }
                    fiber.restart(stub, code as usize, ptr as u64);
                    return true;
                }
            }
            // An image without stubs runs no tasks; its boxes wait for the
            // next fiber's code.
            while let Some(step) = fiber.leaving.steps.pop_front() {
                take(fiber, heap, types, step);
            }
            fiber.signals.only_inherited();
            if !fiber.signals.give_up_inherited(heap, types) {
                break;
            }
        }
        if let Some((state, trap)) = fiber.ended.take() {
            fiber.state = state;
            fiber.trap = trap;
        }
        false
    }
}
