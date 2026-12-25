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

//! Dispose handlers (Implementation Plan §11.6.11, Specification §13.3).
//!
//! Freeing a box of a type with a dispose handler queues it instead (see
//! `rc`), and the generated code that dropped it asks for the queued boxes
//! in turn and runs the handler of each before it goes on. The queue
//! belongs to the fiber: a handler may suspend, and the fiber may go on on
//! another worker. While it runs, its worker's heap has the queue.
//!
//! While a handler runs, the boxes queued behind its own are set aside, so
//! that code in it that asks gets only what it dropped itself. They come
//! back when the same code asks again, or when a trap has left it: a trap
//! ends the one handler and what called it, and the handler that takes the
//! trap finds the other boxes in the queue. A cancellation waits while a
//! dispose handler runs (§10.4).
//!
//! What a task still held when its code stopped, because it was cancelled
//! or trapped, or in the signal handlers it inherited, has no generated
//! code left to ask for it. The worker then starts the handlers on the same
//! fiber, one after the other, and the fiber counts as stopped once they are
//! through. So they start on the thread that dropped the boxes, and end
//! before the task's scope does (§10.2.1).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use crag_abi::Frame;

use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::{Disposal, next_disposal, take_dispose_code};
use crate::sentinel::{StopReason, request};
use crate::system::worker_of;

/// A dispose handler that runs.
pub(crate) struct Disposing {
    /// How far below the top of the fiber's stack the code lies that asked
    /// for it, which stays when the stack moves; zero when the worker
    /// started it.
    depth: usize,
    /// The boxes queued behind its own.
    rest: VecDeque<*mut u8>,
    /// The trap a handler of the code around took last, which one that the
    /// dispose handler takes must not replace.
    caught: (u64, u64, usize, Vec<Frame>),
}

/// Records that the handler of a box just taken from the queue runs, for
/// the code at `depth`.
fn begin(fiber: &mut Fiber, heap: &mut Heap, depth: usize) {
    let ctx = &fiber.ctx;
    ctx.disposes.fetch_add(1, Ordering::SeqCst);
    fiber.disposing.push(Disposing {
        depth,
        rest: heap.take_disposals(),
        caught: (
            ctx.caught_kind.load(Ordering::Relaxed),
            ctx.caught_position.load(Ordering::Relaxed),
            ctx.caught_ret.load(Ordering::Relaxed),
            std::mem::take(&mut fiber.caught_stack),
        ),
    });
}

/// Records that the handlers that code at `depth` or deeper asked for run
/// no more, and puts the boxes behind them back in the queue. They
/// `returned`, or a trap or a transaction's rerun left them.
pub(crate) fn over(fiber: &mut Fiber, heap: &mut Heap, depth: usize, returned: bool) {
    let mut any = false;
    while let Some(done) = fiber.disposing.pop_if(|d| d.depth >= depth) {
        any = true;
        for ptr in done.rest {
            heap.queue_disposal(ptr);
        }
        if returned {
            let ctx = &fiber.ctx;
            let (kind, position, ret, stack) = done.caught;
            ctx.caught_kind.store(kind, Ordering::Relaxed);
            ctx.caught_position.store(position, Ordering::Relaxed);
            ctx.caught_ret.store(ret, Ordering::Relaxed);
            fiber.caught_stack = stack;
        }
        fiber.ctx.disposes.fetch_sub(1, Ordering::SeqCst);
    }
    // The stack checks in the handlers did not see a cancellation, so one
    // that came meanwhile is due at the next.
    if any && fiber.disposing.is_empty() && fiber.ctx.cancel.load(Ordering::SeqCst) != 0 {
        request(&fiber.ctx, StopReason::Cancel);
    }
}

/// `rt_disposal(ctx) -> (ptr, code)`: see `crag_abi::RuntimeFn::Disposal`.
///
/// Passes the caller's stack pointer to `disposal`, on the system stack.
///
/// # Safety
///
/// Only generated code may call this, on a fiber stack, with the fiber's
/// task context.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rt_disposal(ctx: *const TaskContext) -> Disposal {
    std::arch::naked_asm!(
        "mov rsi, rsp",
        "push rbx",
        "mov rbx, rsp",
        "mov rax, [rdi + {worker}]",
        "mov rsp, [rax]",
        "and rsp, -16",
        "call {entry}",
        "mov rsp, rbx",
        "pop rbx",
        "ret",
        worker = const std::mem::offset_of!(TaskContext, worker),
        entry = sym disposal,
    )
}

/// The Rust half of `rt_disposal`; `sp` is the stack pointer at its entry.
///
/// # Safety
///
/// Called only by `rt_disposal`.
unsafe extern "C" fn disposal(ctx: *const TaskContext, sp: usize) -> Disposal {
    // SAFETY: a worker runs the fiber of `ctx`. A queued box is live, with
    // the reference the queue holds, and its type has a dispose word.
    unsafe {
        let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
        let (heap, types) = worker_of(ctx);
        let depth = fiber.stack.top() - sp;
        over(fiber, heap, depth, true);
        let next = next_disposal(heap, types);
        if !next.is_none() {
            begin(fiber, heap, depth);
        }
        next
    }
}

/// Readies a fiber that stopped on the worker, whose code ended or a dispose
/// handler it ran after that, to run the next dispose handler: that of a
/// box it dropped, or of one that a signal handler it inherited held, which
/// it gives up from the innermost on. When none is left, the fiber is again
/// as its code left it, and this gives false. A trap ends only the handler
/// it is raised in (§13.3).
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
        over(fiber, heap, 0, false);
        if fiber.ended.is_some()
            && let Some(trap) = fiber.trap.take()
        {
            crate::teardown::trapped(&trap, "a dispose handler");
        }
        // An image without stubs runs no tasks; its boxes wait for the next
        // fiber's code.
        let stub = Worker::code(worker).task_entries().map(|stubs| stubs[0]);
        loop {
            if let Some(stub) = stub
                && let Some(ptr) = heap.next_disposal()
            {
                if fiber.ended.is_none() {
                    fiber.ended = Some((fiber.state, fiber.trap.take()));
                }
                begin(fiber, heap, 0);
                let code = take_dispose_code(types, ptr);
                fiber.restart(stub, code as usize, ptr as u64);
                return true;
            }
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

impl Disposal {
    /// Whether no box waits.
    fn is_none(&self) -> bool {
        self.ptr.is_null()
    }
}
