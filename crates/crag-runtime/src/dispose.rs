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
use crate::dropped::in_turn;
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::leave::{Act, Leaving, Step, done, drops};
use crate::rc::{Disposal, Types, drop_box, next_disposal};
use crate::sentinel::{StopReason, request};
use crate::signals::{Place, Signals};
use crate::stm::TxLog;
use crate::system::worker_of;

/// A dispose handler that runs, or the delivery of a signal.
pub(crate) struct Disposing {
    /// How far below the top of the fiber's stack the call lies that asked
    /// for it, which stays when the stack moves; zero when the worker
    /// started it.
    pub(crate) depth: usize,
    /// Whether it delivers a signal, whose trap is one of the code that asked.
    pub(crate) signal: bool,
    /// Whether a cancellation waits for it.
    holds: bool,
    saved: Saved,
}

/// What a task has for the code that runs, which must be there again when a
/// handler that ran in the middle of it is through. The handler starts with
/// none of it. This is all of the fiber, its context and its log that a
/// handler may change and the code around it has a use for:
///
/// - The rest of what the fiber keeps is not in use there. No handler runs in
///   a block, so the task has no transaction open, runs nothing alone, borrows
///   no value and has taken down no step of a block (`Saved::idle`). What it
///   waits for and a trap to raise belong to a runtime call that suspends.
/// - The locks and the lazy values that the code around holds stay the task's,
///   which finds the handler's own by `regions` and by their depth
///   (`cancel::leave_regions`, `lazy::left`).
/// - A cancellation, a pause and the budget are the whole task's.
struct Saved {
    /// The signal handlers, with the notes about them.
    signals: Signals,
    /// What is left to do, and the values handed over.
    leaving: Leaving,
    /// The transaction, whose outermost block may be between two attempts: the
    /// reruns so far, and the regions around it.
    tx: Option<Box<TxLog>>,
    /// The side stack's pointer and end.
    side: (usize, usize),
    /// The trap a handler took last.
    caught: (u64, u64, usize, Vec<Frame>),
    /// The regions where cancellation waits (`cancel::regions`).
    regions: u64,
}

impl Saved {
    /// Takes it from the fiber, for code that starts with the signal handlers
    /// at the place.
    fn take(fiber: &mut Fiber, place: Place) -> Saved {
        Saved::idle(fiber);
        let ctx = &fiber.ctx;
        Saved {
            regions: regions(fiber),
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
            signals: std::mem::replace(&mut fiber.signals, Signals::at(place)),
            leaving: std::mem::take(&mut fiber.leaving),
            tx: fiber.tx.take(),
        }
    }

    /// Gives it back to the fiber: what the handler left to do, and the place
    /// it ran at.
    fn restore(self, fiber: &mut Fiber) -> (VecDeque<Step>, Place) {
        Saved::idle(fiber);
        debug_assert_eq!(self.regions, regions(fiber), "a region was not left");
        debug_assert!(fiber.leaving.holds_nothing(), "a value was not given up");
        let ctx = &fiber.ctx;
        ctx.side_ptr.store(self.side.0, Ordering::Relaxed);
        ctx.side_end.store(self.side.1, Ordering::Relaxed);
        let (kind, position, ret, stack) = self.caught;
        ctx.caught_kind.store(kind, Ordering::Relaxed);
        ctx.caught_position.store(position, Ordering::Relaxed);
        ctx.caught_ret.store(ret, Ordering::Relaxed);
        fiber.caught_stack = stack;
        fiber.tx = self.tx;
        let ran = std::mem::replace(&mut fiber.signals, self.signals);
        debug_assert!(ran.only_started(), "a signal handler was not ended");
        let inner = std::mem::replace(&mut fiber.leaving, self.leaving);
        (inner.steps, ran.into_place())
    }

    /// Checks that the task runs no block.
    fn idle(fiber: &Fiber) {
        debug_assert!(!fiber.dropped.in_block(), "a handler in a block");
        debug_assert!(fiber.dropped.steps.is_empty() && fiber.taken.is_empty());
        debug_assert!(fiber.tx.as_ref().is_none_or(|log| log.idle()));
        debug_assert_eq!(fiber.ctx.tx_conflict.load(Ordering::Relaxed), 0);
        debug_assert_eq!(fiber.ctx.ref_version.load(Ordering::Relaxed), 0);
        debug_assert_eq!(fiber.ctx.waits.load(Ordering::Relaxed), 0);
        debug_assert_eq!(fiber.ctx.pinned.load(Ordering::Relaxed), 0);
    }
}

/// Records that a handler runs for the call at `depth`, with the signal
/// handlers of the place: that of a box, or of a `signal`.
fn begin(fiber: &mut Fiber, place: Place, depth: usize, signal: bool) {
    let ctx = &fiber.ctx;
    let holds = !signal || ctx.cancel.load(Ordering::SeqCst) != 0;
    ctx.disposes.fetch_add(usize::from(holds), Ordering::SeqCst);
    let saved = Saved::take(fiber, place);
    fiber.disposing.push(Disposing {
        depth,
        signal,
        holds,
        saved,
    });
}

/// The innermost handler runs no more: it returned, or was left and
/// `ended`. Puts what it left to do before what is left of the code that asked
/// for it. Whether a cancellation waited for it.
pub(crate) fn rejoin(fiber: &mut Fiber, heap: &mut Heap) -> bool {
    let Some(done) = fiber.disposing.pop() else {
        return false;
    };
    drops(fiber, heap);
    let ctx = &fiber.ctx;
    ctx.disposes
        .fetch_sub(usize::from(done.holds), Ordering::SeqCst);
    let (mut inner, place) = done.saved.restore(fiber);
    inner.extend(crate::leave::done(place));
    for mut step in inner.into_iter().rev() {
        if let Act::Signal(_, signal) = &mut step.act {
            signal.disposes |= !done.signal;
        }
        fiber.leaving.steps.push_front(step);
    }
    done.holds
}

/// The handlers that calls at `depth` or deeper asked for run no more: they
/// returned, or a trap ended them that the worker stopped.
pub(crate) fn over(fiber: &mut Fiber, heap: &mut Heap, depth: usize) {
    let mut held = false;
    while fiber.disposing.last().is_some_and(|d| d.depth >= depth) {
        held |= rejoin(fiber, heap);
    }
    if held {
        left(fiber);
    }
}

/// The next handler to run for the call at `depth`, with what it takes: that
/// of a box that is due, or the code that delivers a signal. This is the one
/// place that works off what code that was left and blocks that are over left
/// to do. In a block, none is due: what is freed there joins the block's.
///
/// A trap in a signal's handler is one of the code that asked, so only a call
/// that has the trap handlers of its place asks for `signals`. For another the
/// next signal, and what comes after it, stay for the one that does. The
/// signals of a dispose handler that was left are like that one: a trap there
/// ends nothing else.
///
/// # Safety
///
/// The heap is that of the worker that has the fiber, and nothing else uses
/// them. Each box queued is live, with the reference the queue holds, and the
/// heap's queue is empty.
pub(crate) unsafe fn next(
    fiber: &mut Fiber,
    heap: &mut Heap,
    types: &Types,
    depth: usize,
    signals: bool,
) -> Disposal {
    while let Some(Step { place, act }) = fiber.leaving.steps.pop_front() {
        match act {
            // SAFETY: the step owns the reference.
            Act::Release(ptr) if unsafe { in_turn(fiber, types, ptr) } => {
                fiber.dropped.steps.push_back(Step { place, act });
            }
            Act::Release(ptr) => {
                // SAFETY: the step owns the reference.
                unsafe { drop_box(heap, types, ptr) };
                if heap.disposals() != 0 {
                    let step = Step::queued(heap, place);
                    fiber.leaving.steps.push_front(step);
                } else if let Some(step) = done(place) {
                    fiber.leaving.steps.push_front(step);
                }
            }
            Act::Queued(_) if fiber.dropped.in_block() => {
                fiber.dropped.steps.push_back(Step { place, act });
            }
            Act::Queued(queue) => {
                heap.set_disposals(queue);
                // SAFETY: as the caller promises.
                let next = unsafe { next_disposal(heap, types) };
                if heap.disposals() != 0 {
                    let step = Step::queued(heap, place.clone());
                    fiber.leaving.steps.push_front(step);
                }
                begin(fiber, place, depth, false);
                return next;
            }
            Act::Signal(_, signal) if signals || signal.disposes => {
                begin(fiber, place, depth, !signal.disposes);
                return Disposal::signal(signal);
            }
            Act::Signal(..) => {
                fiber.leaving.steps.push_front(Step { place, act });
                break;
            }
        }
    }
    Disposal::NONE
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
        let Some(regions) = (*fiber).disposing.last().map(|done| done.saved.regions) else {
            crate::die("a handler ended that did not run");
        };
        let ctx = std::sync::Arc::as_ptr(&(*fiber).ctx);
        leave_regions(ctx, regions);
    }
}

framed_fn!(
    /// `rt_disposal(ctx) -> (ptr, code)`: see `crag_abi::RuntimeFn::Disposal`.
    fn rt_disposal(ctx: *const TaskContext) -> Disposal {
        // SAFETY: a worker runs the fiber of `ctx`.
        unsafe { asked(&*ctx, false) }
    }
);

framed_fn!(
    /// `rt_drain(ctx) -> (ptr, code)`: see `crag_abi::RuntimeFn::Drain`.
    fn rt_drain(ctx: *const TaskContext) -> Disposal {
        // SAFETY: a worker runs the fiber of `ctx`.
        unsafe { asked(&*ctx, true) }
    }
);

/// Gives the code that calls the runtime what is next to do. What it freed
/// comes after what waits from a block that is over.
///
/// # Safety
///
/// Called by the body of a `framed_fn!` for the fiber of `ctx`.
unsafe fn asked(ctx: &TaskContext, signals: bool) -> Disposal {
    // SAFETY: as the caller promises. A queued box is live, with the
    // reference the queue holds, and its type has a dispose word.
    unsafe {
        let fiber = &mut *ctx.fiber.load(Ordering::Relaxed);
        let (heap, types) = worker_of(ctx);
        if fiber.dropped.in_block() {
            return Disposal::NONE;
        }
        let depth = fiber.stack.top() - ctx.call_sp.load(Ordering::Relaxed);
        over(fiber, heap, depth);
        drops(fiber, heap);
        let next = next(fiber, heap, types, depth, signals);
        if next.is_none() && fiber.leaving.steps.is_empty() {
            // A cancellation that waited for a handler or a block.
            stop_if_due(ctx);
        }
        next
    }
}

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
        drops(fiber, heap);
        let stub = Worker::code(worker).task_entries().map(|stubs| stubs[0]);
        loop {
            if let Some(stub) = stub {
                let Disposal { ptr, code } = next(fiber, heap, types, 0, true);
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
                if let Some(step) = step.give_up(heap, types) {
                    fiber.leaving.steps.push_front(step);
                }
            }
            let Some(step) = done(std::mem::take(&mut fiber.signals).into_place()) else {
                break;
            };
            fiber.leaving.steps.push_back(step);
        }
        if let Some((state, trap)) = fiber.ended.take() {
            fiber.state = state;
            fiber.trap = trap;
        }
        false
    }
}
