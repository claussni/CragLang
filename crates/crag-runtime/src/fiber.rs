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

//! Fiber records, the context switch and the single-worker run loop (Plan §11.3.1).
//!
//! A fiber is a stack plus a saved stack pointer. Everything else a suspended
//! fiber needs, its registers and where to continue, lies on its own stack,
//! pushed there by the routine that suspended it. Switching is therefore
//! "push my registers, store my stack pointer, load the other stack pointer,
//! pop its registers, return".

use std::collections::VecDeque;
use std::io;
use std::mem::offset_of;
use std::sync::atomic::{AtomicI64, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crag_abi::{
    FUEL_OFFSET, HEAP_OFFSET, REF_VERSION_OFFSET, SIDE_END_OFFSET, SIDE_PTR_OFFSET,
    STACK_LIMIT_OFFSET, STACK_MARGIN, TX_CONFLICT_OFFSET, WAITS_OFFSET,
};

use crate::cancel::Wait;
use crate::dispose::Disposing;
use crate::heap::Heap;
use crate::meter::{Meter, Metering};
use crate::rc::Types;
use crate::sched::{Local, PARK_NONE, WaitReason, settle};
use crate::scope::Member;
use crate::sentinel::finish_check;
use crate::side_stack::SideStack;
use crate::stack::StackMemory;
use crate::stm::TxLog;
use crate::unwind::{CodeMap, Trap};

/// The per-task record generated code receives as its implicit first
/// argument (Compiler Architecture §10). Generated code reads
/// `stack_limit`, the side-stack fields and `heap`; the assembly routines
/// of this crate use the other fields by offset.
///
/// The fields are atomics because another thread may request a stop, and
/// because the record is shared between the fiber and its stop handles.
#[repr(C)]
pub struct TaskContext {
    /// Compared with the stack pointer by every stack check.
    pub(crate) stack_limit: AtomicUsize,
    /// The side stack's bump pointer: the next free byte of its current
    /// chunk. Generated code reads and writes it.
    pub(crate) side_ptr: AtomicUsize,
    /// The end of the side stack's current chunk.
    pub(crate) side_end: AtomicUsize,
    /// The heap of the worker running the fiber, which generated code
    /// allocates from.
    pub(crate) heap: AtomicPtr<Heap>,
    /// The steps metered code may take before it calls `rt_refuel`.
    pub(crate) fuel: AtomicI64,
    /// Nonzero once a ref function found that the transaction's attempt
    /// must rerun (`crag_abi::TX_CONFLICT_OFFSET`).
    pub(crate) tx_conflict: AtomicU64,
    /// The version of the ref cells that generated code makes
    /// (`crag_abi::REF_VERSION_OFFSET`).
    pub(crate) ref_version: AtomicU64,
    /// Nonzero while something waits for the end of a block that may hold a
    /// value (`crag_abi::WAITS_OFFSET`).
    pub(crate) waits: AtomicU64,
    /// The worker running the fiber. The assembly routines find the system
    /// stack through it.
    pub(crate) worker: AtomicPtr<Worker>,
    /// The fiber's stack pointer while it is not running.
    pub(crate) saved_sp: AtomicUsize,
    /// Set to `STATUS_FINISHED` when the fiber's function has returned, or
    /// to `STATUS_TRAPPED` when it trapped.
    pub(crate) status: AtomicUsize,
    /// Stop reasons that wait for the next stack check.
    pub(crate) pending: AtomicUsize,
    /// The fiber this context belongs to, while a worker runs it.
    pub(crate) fiber: AtomicPtr<Fiber>,
    /// Where the fiber is in suspending and waking (`sched::PARK_*`).
    pub(crate) park: AtomicUsize,
    /// The words a suspending runtime function returns when the fiber is
    /// woken, which the waker leaves here.
    pub(crate) wake_words: [AtomicU64; 2],
    /// Not zero once the task is cancelled (Plan §11.7.4).
    pub(crate) cancel: AtomicUsize,
    /// How many dispose handlers the task is in, for whose end a
    /// cancellation waits.
    pub(crate) disposes: AtomicUsize,
    /// How many regions where cancellation waits the fiber is in. Only the
    /// fiber itself changes it.
    pub(crate) no_cancel: AtomicUsize,
    /// One more than the kind of the trap a suspending runtime function
    /// raises instead of returning, zero for none, and the trap's source
    /// position.
    pub(crate) raise: AtomicU64,
    pub(crate) raise_position: AtomicU64,
    /// The trap a handler took last: its kind, its position word, and
    /// the return address of the call it was raised by, in its frame
    /// (Specification §8.3.1), zero for `Fiber::caught_origin`.
    /// `rt_trap_catch` writes them directly.
    pub(crate) caught_kind: AtomicU64,
    pub(crate) caught_position: AtomicU64,
    pub(crate) caught_ret: AtomicUsize,
    /// Where the frame lies that called the `framed_fn!` running: the stack
    /// pointer at the function's entry, and the frame's frame pointer.
    pub(crate) call_sp: AtomicUsize,
    pub(crate) call_fp: AtomicUsize,
    /// What the suspended fiber waits for, as far as a cancellation can
    /// call it off or must pass it on.
    pub(crate) waiting: Mutex<Option<Wait>>,
    /// One more than the epoch the task is pinned to while it borrows a
    /// ref's value, zero when it is not pinned (Plan §11.7.6). Only the
    /// task's worker changes it.
    pub(crate) pinned: AtomicU64,
    /// The lazy values the task computes, innermost last (Plan §11.7.11).
    pub(crate) lazy: Mutex<Vec<crate::lazy::Computing>>,
    /// The bytes of an inline value a write waits to write (Plan
    /// §11.7.14).
    pub(crate) io_hold: Mutex<Vec<u8>>,
}

const _: () = assert!(offset_of!(TaskContext, stack_limit) == STACK_LIMIT_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, side_ptr) == SIDE_PTR_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, side_end) == SIDE_END_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, heap) == HEAP_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, fuel) == FUEL_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, tx_conflict) == TX_CONFLICT_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, ref_version) == REF_VERSION_OFFSET as usize);
const _: () = assert!(offset_of!(TaskContext, waits) == WAITS_OFFSET as usize);

pub(crate) const STATUS_FINISHED: usize = 1;
pub(crate) const STATUS_TRAPPED: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FiberState {
    /// Ready to be resumed.
    Runnable,
    /// On a worker right now.
    Running,
    /// Stopped by a pause request; resuming continues it.
    Paused,
    /// Its function returned; the results are available.
    Finished,
    /// Its function trapped; the trap says why and where.
    Trapped,
    /// Suspended in a runtime function until something wakes it.
    Waiting(WaitReason),
}

/// How a fiber's stack starts and grows.
#[derive(Clone, Copy, Debug)]
pub struct FiberConfig {
    /// Usable bytes of the first stack, rounded up to whole pages.
    pub initial_stack: usize,
    /// Growth beyond this many bytes traps with `StackOverflow`.
    pub max_stack: usize,
    /// Stress mode (Plan §11.3.9): the stack limit is kept so tight that
    /// every call fails its check, and every failure moves the stack to a
    /// fresh mapping and verifies the frame-pointer chain.
    pub torture: bool,
    /// Bytes per side-stack chunk. A larger push gets a chunk of its own.
    pub side_chunk: usize,
}

impl FiberConfig {
    pub const fn normal() -> FiberConfig {
        FiberConfig {
            initial_stack: 4096,
            max_stack: 1 << 30,
            torture: false,
            side_chunk: 4096,
        }
    }

    pub const fn tortured() -> FiberConfig {
        FiberConfig {
            torture: true,
            // Small chunks, so pushes cross chunk boundaries often.
            side_chunk: 128,
            ..FiberConfig::normal()
        }
    }
}

impl Default for FiberConfig {
    /// The normal configuration, or the tortured one when the environment
    /// variable `CRAG_TORTURE` is set, so a whole test run can be stressed.
    fn default() -> FiberConfig {
        if std::env::var_os("CRAG_TORTURE").is_some() {
            FiberConfig::tortured()
        } else {
            FiberConfig::normal()
        }
    }
}

/// A task with its own stack.
pub struct Fiber {
    pub(crate) ctx: Arc<TaskContext>,
    pub(crate) stack: StackMemory,
    /// The limit generated code checks against, kept here because
    /// `ctx.stack_limit` may hold the sentinel instead.
    pub(crate) limit: usize,
    pub(crate) state: FiberState,
    pub(crate) config: FiberConfig,
    pub(crate) growths: u64,
    pub(crate) side: SideStack,
    /// The function's arguments and results. They live on the heap, not on
    /// the fiber stack, so the entry stub's pointers to them survive growth.
    args: Box<[u64]>,
    results: Box<[u64; 2]>,
    /// Why it trapped, once it has.
    pub(crate) trap: Option<Trap>,
    /// The frames the trap a handler took last had unwound, so that one
    /// raised again reports where it began (Specification §8.3.1).
    pub(crate) caught_stack: Vec<crag_abi::Frame>,
    /// What tells where the trap began that `caught_ret` is zero for: one of
    /// another task, or kept no more, that code raised again by its value.
    pub(crate) caught_origin: Option<Box<crate::unwind::Origin>>,
    /// The traps whose handlers run, or ran last, the outermost first.
    pub(crate) kept_traps: Vec<crate::unwind::KeptTrap>,
    /// What metered code it runs may still use, if it is metered.
    pub(crate) metering: Option<Metering>,
    /// What it waits for while it is suspended.
    pub(crate) wait: WaitReason,
    /// The scope it is a task of, if a scope started it.
    pub(crate) task: Option<Member>,
    /// The caller it runs received code for (Plan §11.10.9).
    pub(crate) received: Option<Box<crate::transport::Waiter>>,
    /// Its transaction log, once it has run an `atomic` block (Plan
    /// §11.7.7).
    pub(crate) tx: Option<Box<TxLog>>,
    /// What its reads of refs took references of, innermost last (`refs`).
    pub(crate) taken: Vec<crate::refs::Taken>,
    /// The `atomic` blocks and update closures it runs, with their signals
    /// and what they dropped.
    pub(crate) dropped: crate::dropped::Dropped,
    /// The `ext` locks it holds, the innermost last, and the one it waits
    /// for (Plan §11.7.9).
    pub(crate) ext: Vec<crate::ext::Held>,
    /// The signal handlers it has (Plan §11.7.10).
    pub(crate) signals: crate::signals::Signals,
    /// The boxes it dropped whose dispose handlers have yet to run, while it
    /// is on no worker; the worker's heap has them while it runs.
    disposals: VecDeque<*mut u8>,
    /// What code that a trap or a rerun left held and has not given up yet.
    pub(crate) leaving: crate::leave::Leaving,
    /// The dispose handlers that run, innermost last.
    pub(crate) disposing: Vec<Disposing>,
    /// How its code ended, while it runs the dispose handlers of what it
    /// still held.
    pub(crate) ended: Option<(FiberState, Option<Trap>)>,
    /// Whether no one waits for it, as for a deferred dispose handler
    /// (Plan §11.7.12): the scheduler drops it when it stops.
    pub(crate) detached: bool,
}

impl Fiber {
    /// Creates a fiber that will call the Crag function at `func` with
    /// `args`, through the entry stub at `stub`.
    ///
    /// # Safety
    ///
    /// `stub` must be the entry of a stub from `compile_entry_stub` and
    /// `func` the entry of a function compiled by the facade, both loaded and
    /// kept loaded while the fiber exists. The stub's parameter count must be
    /// `args.len()`, and both must agree on the number of results.
    pub unsafe fn new(
        stub: usize,
        func: usize,
        args: &[u64],
        config: FiberConfig,
    ) -> io::Result<Box<Fiber>> {
        let stack = StackMemory::new(config.initial_stack)?;
        let args: Box<[u64]> = args.into();
        let results = Box::new([0u64; 2]);
        let ctx = Arc::new(TaskContext {
            stack_limit: AtomicUsize::new(0),
            // No chunk yet: the first push finds no room and asks for one,
            // so a fiber that never pushes allocates nothing.
            side_ptr: AtomicUsize::new(0),
            side_end: AtomicUsize::new(0),
            heap: AtomicPtr::new(std::ptr::null_mut()),
            // Unmetered: metered code it calls never runs out.
            fuel: AtomicI64::new(i64::MAX),
            tx_conflict: AtomicU64::new(0),
            ref_version: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            worker: AtomicPtr::new(std::ptr::null_mut()),
            saved_sp: AtomicUsize::new(0),
            status: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            fiber: AtomicPtr::new(std::ptr::null_mut()),
            park: AtomicUsize::new(0),
            wake_words: [AtomicU64::new(0), AtomicU64::new(0)],
            cancel: AtomicUsize::new(0),
            disposes: AtomicUsize::new(0),
            no_cancel: AtomicUsize::new(0),
            raise: AtomicU64::new(0),
            raise_position: AtomicU64::new(0),
            caught_kind: AtomicU64::new(0),
            caught_position: AtomicU64::new(0),
            caught_ret: AtomicUsize::new(0),
            call_sp: AtomicUsize::new(0),
            call_fp: AtomicUsize::new(0),
            waiting: Mutex::new(None),
            pinned: AtomicU64::new(0),
            lazy: Mutex::new(Vec::new()),
            io_hold: Mutex::new(Vec::new()),
        });

        let mut fiber = Box::new(Fiber {
            ctx,
            stack,
            limit: 0,
            state: FiberState::Runnable,
            config,
            growths: 0,
            side: SideStack::new(config.side_chunk),
            args,
            results,
            trap: None,
            caught_stack: Vec::new(),
            caught_origin: None,
            kept_traps: Vec::new(),
            metering: None,
            wait: WaitReason::Yield,
            task: None,
            received: None,
            tx: None,
            taken: Vec::new(),
            dropped: Default::default(),
            ext: Vec::new(),
            signals: Default::default(),
            disposals: VecDeque::new(),
            leaving: Default::default(),
            disposing: Vec::new(),
            ended: None,
            detached: false,
        });
        fiber.lay_start(stub, func);
        Ok(fiber)
    }

    /// Lays out the fiber's stack so that the next switch into it calls the
    /// function at `func` through the stub at `stub`, with the arguments in
    /// `args`. Nothing on the stack is in use.
    fn lay_start(&mut self, stub: usize, func: usize) {
        // The first switch into the fiber pops six registers and returns, so
        // lay out what it will pop: the values `fiber_start` expects in
        // callee-saved registers, then `fiber_start` as the return address.
        // Sixteen bytes stay free above, so the stack is aligned as the C
        // calling convention requires when `fiber_start` makes its call.
        let frame: [usize; 7] = [
            self.args.as_ptr() as usize,        // r15: third stub argument
            func,                               // r14: second stub argument
            Arc::as_ptr(&self.ctx) as usize,    // r13: the task context
            stub,                               // r12: the function to call
            self.results.as_mut_ptr() as usize, // rbx: fourth stub argument
            0,                                  // rbp: ends the frame-pointer chain
            fiber_start as *const () as usize,  // return address
        ];
        let sp = self.stack.top() - 16 - size_of_val(&frame);
        // SAFETY: the stack is at least a page, mapped and writable, and the
        // frame lies just below its top.
        unsafe { (sp as *mut [usize; 7]).write(frame) };
        self.ctx.saved_sp.store(sp, Ordering::Relaxed);

        // In stress mode start with a limit no frame passes, so the very
        // first check already moves the stack.
        self.limit = if self.config.torture {
            sp
        } else {
            self.stack.low() + STACK_MARGIN as usize
        };
        finish_check(&self.ctx, self.limit);
    }

    /// Readies the fiber, which has stopped, to call the function at `func`
    /// with `arg`, on its stack from the top. The side stack stays as the
    /// fiber left it: environments there may still be needed (see `leave`).
    ///
    /// # Safety
    ///
    /// As for `new`, with one parameter; and what the fiber left on its
    /// machine stack is dead.
    pub(crate) unsafe fn restart(&mut self, stub: usize, func: usize, arg: u64) {
        let ctx = &self.ctx;
        ctx.status.store(0, Ordering::Relaxed);
        ctx.raise.store(0, Ordering::Relaxed);
        crate::cancel::waited(ctx);
        self.args = Box::new([arg]);
        self.lay_start(stub, func);
    }

    pub fn state(&self) -> FiberState {
        self.state
    }

    /// The function's results, once the fiber has finished. A function with
    /// fewer than two results leaves the rest zero.
    pub fn results(&self) -> Option<[u64; 2]> {
        (self.state == FiberState::Finished).then_some(*self.results)
    }

    /// Meters the fiber: the metered code it runs traps when it has taken
    /// `meter.steps` steps or made the heap take more than `meter.memory`
    /// bytes. Called before the fiber first runs.
    pub fn set_meter(&mut self, meter: Meter) {
        let metering = Metering::new(meter);
        self.ctx.fuel.store(0, Ordering::Relaxed);
        self.metering = Some(metering);
    }

    /// Gives a metered fiber a poll, asked at each refill of its fuel: when
    /// it answers true, the fiber traps with `Cancelled`. Called after
    /// `set_meter`.
    ///
    /// # Safety
    ///
    /// What the poll borrows outlives the fiber's runs; the poll does not
    /// unwind.
    pub unsafe fn set_poll<'a>(&mut self, poll: Box<dyn FnMut() -> bool + 'a>) {
        let metering = self.metering.as_mut().expect("the fiber is metered");
        // SAFETY: the caller promises that the borrows outlive every use.
        metering.poll = Some(unsafe {
            std::mem::transmute::<Box<dyn FnMut() -> bool + 'a>, crate::meter::Poll>(poll)
        });
    }

    /// The steps the fiber may still take, if it is metered.
    pub fn steps_left(&self) -> Option<u64> {
        let metering = self.metering.as_ref()?;
        let fuel = self.ctx.fuel.load(Ordering::Relaxed).max(0) as u64;
        Some(metering.steps + fuel)
    }

    /// The trap that ended the fiber, if one did.
    pub fn trap(&self) -> Option<&Trap> {
        self.trap.as_ref()
    }

    /// How often the stack has moved to a new mapping.
    pub fn growths(&self) -> u64 {
        self.growths
    }

    /// Chunks the side stack holds, in use or kept for reuse.
    pub fn side_stack_chunks(&self) -> usize {
        self.side.chunks()
    }

    /// Whether everything pushed on the side stack has been popped.
    pub fn side_stack_is_empty(&self) -> bool {
        self.side
            .is_empty_at(self.ctx.side_ptr.load(Ordering::Relaxed))
    }

    /// Usable bytes of the current stack.
    pub fn stack_size(&self) -> usize {
        self.stack.size()
    }
}

/// A thread that runs fibers. The thread's own stack is the system stack:
/// the worker's loop runs on it, and so does all runtime code a fiber calls.
#[repr(C)]
pub struct Worker {
    /// The system stack pointer while a fiber runs. The assembly routines
    /// load it to switch back, so it must stay the first field.
    sp: usize,
    queue: VecDeque<Box<Fiber>>,
    /// What the fibers this worker runs allocate from.
    heap: Heap,
    /// The descriptors of the image's types, for freeing boxes.
    types: Arc<Types>,
    /// The stack maps of the image's code, for unwinding.
    code: Arc<CodeMap>,
    /// Its part of the scheduler, if a scheduler runs it.
    pub(crate) sched: Option<Local>,
}

const _: () = assert!(offset_of!(Worker, sp) == 0);

impl Default for Worker {
    fn default() -> Worker {
        Worker::new()
    }
}

impl Worker {
    pub fn new() -> Worker {
        Worker {
            sp: 0,
            queue: VecDeque::new(),
            heap: Heap::new(),
            types: Arc::default(),
            code: Arc::default(),
            sched: None,
        }
    }

    /// Gives the worker the descriptors of the types of the image whose
    /// code it runs. A worker without them cannot free a box.
    pub fn set_types(&mut self, types: Arc<Types>) {
        self.types = types;
    }

    /// The descriptors the worker's boxes are released by.
    pub fn types(&self) -> Arc<Types> {
        self.types.clone()
    }

    /// Gives the worker the map of the image's code. A worker without it
    /// releases nothing a frame holds when a fiber traps.
    pub fn set_code_map(&mut self, code: Arc<CodeMap>) {
        self.code = code;
    }

    /// The code map.
    ///
    /// # Safety
    ///
    /// `worker` is live, and its code map is not replaced meanwhile.
    pub(crate) unsafe fn code<'a>(worker: *mut Worker) -> &'a CodeMap {
        // SAFETY: as the caller promises.
        unsafe { &(*worker).code }
    }

    /// The heap the fibers this worker runs allocate from.
    pub fn heap(&mut self) -> &mut Heap {
        &mut self.heap
    }

    /// The heap and the type descriptors.
    ///
    /// # Safety
    ///
    /// `worker` is live, and nothing else uses its heap meanwhile.
    pub(crate) unsafe fn heap_and_types<'a>(worker: *mut Worker) -> (&'a mut Heap, &'a Types) {
        // SAFETY: as the caller promises; the fields are disjoint.
        unsafe { (&mut (*worker).heap, &*(*worker).types) }
    }

    /// The heap and the type descriptors, shared.
    ///
    /// # Safety
    ///
    /// As for `heap_and_types`.
    pub(crate) unsafe fn heap_and_shared_types<'a>(
        worker: *mut Worker,
    ) -> (&'a mut Heap, &'a Arc<Types>) {
        // SAFETY: as the caller promises; the fields are disjoint.
        unsafe { (&mut (*worker).heap, &(*worker).types) }
    }

    /// Runs the fiber until it finishes or stops, and returns its new state:
    /// `Finished`, `Trapped`, `Paused`, `Runnable` after a preemption or
    /// when it was woken while it suspended, or `Waiting` when it suspended
    /// and waits for a wake.
    ///
    /// A fiber whose code stopped first runs the dispose handlers of what it
    /// still held, starting here, on the thread that dropped it, and counts
    /// as stopped once they are through (Specification §10.2.1, §13.3).
    pub fn resume(&mut self, fiber: &mut Fiber) -> FiberState {
        assert!(
            matches!(fiber.state, FiberState::Runnable | FiberState::Paused),
            "resumed a fiber that is {:?}",
            fiber.state
        );
        // While the fiber runs, the runtime reaches both records through
        // these pointers, so derive them once and use nothing else until the
        // switch returns.
        let worker: *mut Worker = self;
        let fiber: *mut Fiber = fiber;
        // SAFETY: both pointers come from live exclusive references, and a
        // fiber that stopped is still this worker's.
        unsafe {
            loop {
                let state = Worker::enter(worker, fiber);
                if !matches!(state, FiberState::Finished | FiberState::Trapped) {
                    return state;
                }
                if !crate::dispose::after_stop(worker, fiber) {
                    return (*fiber).state;
                }
            }
        }
    }

    /// Switches to the fiber, and gives its state once it switched back.
    ///
    /// # Safety
    ///
    /// Both are live and used by nothing else, and the fiber is ready to
    /// run.
    unsafe fn enter(worker: *mut Worker, fiber: *mut Fiber) -> FiberState {
        // SAFETY: as the caller promises. The switch saves this context on
        // the system stack and continues the fiber at its saved stack
        // pointer, which `lay_start` or the routine that suspended the fiber
        // left pointing at a switch frame. It returns when the fiber
        // switches back.
        unsafe {
            let ctx = Arc::as_ptr(&(*fiber).ctx);
            (*ctx).fiber.store(fiber, Ordering::Relaxed);
            (*ctx).worker.store(worker, Ordering::Relaxed);
            (*ctx)
                .heap
                .store(&raw mut (*worker).heap, Ordering::Relaxed);
            (*fiber).state = FiberState::Running;
            (*worker).heap.enter_disposals(&mut (*fiber).disposals);
            if let Some(metering) = &(*fiber).metering {
                (*worker).heap.meter(metering.memory, &(*ctx).fuel);
            }

            switch(
                &raw mut (*worker).sp,
                (*ctx).saved_sp.load(Ordering::Relaxed),
            );

            if let Some(metering) = &mut (*fiber).metering {
                metering.memory = (*worker).heap.unmeter();
            }
            (*ctx).worker.store(std::ptr::null_mut(), Ordering::Relaxed);
            (*ctx).heap.store(std::ptr::null_mut(), Ordering::Relaxed);
            (*ctx).fiber.store(std::ptr::null_mut(), Ordering::Relaxed);
            let status = (*ctx).status.load(Ordering::Relaxed);
            if status != 0 {
                // A task that stops borrows no value any more, its block,
                // if it stopped in one, failed (Specification §9.5.1), it
                // holds no lock, and others compute the lazy values it computed.
                crate::stm::stopped(&mut *fiber, &*ctx, &mut (*worker).heap, &(*worker).types);
                crate::cancel::leave_counted(&mut *fiber, 0);
                crate::lazy::stopped(&*ctx, (*fiber).trap.as_ref().map(|t| t.kind));
                let (heap, types) = Worker::heap_and_types(worker);
                let failed = crate::dropped::Outcome::Fail;
                crate::dropped::close(&mut *fiber, heap, types, 0, failed);
            } else {
                // It may go on on another worker.
                (*fiber).disposals = (*worker).heap.take_disposals();
            }
            match status {
                STATUS_FINISHED => (*fiber).state = FiberState::Finished,
                STATUS_TRAPPED => (*fiber).state = FiberState::Trapped,
                // Once parked, the fiber is its waker's: no more use here.
                _ if (*ctx).park.load(Ordering::Acquire) != PARK_NONE => {
                    return settle(&*ctx, fiber);
                }
                _ => {}
            }
            (*fiber).state
        }
    }

    /// Adds a fiber to the run queue.
    pub fn spawn(&mut self, fiber: Box<Fiber>) {
        self.queue.push_back(fiber);
    }

    /// The run loop: resumes queued fibers in turn until none is runnable. A
    /// preempted fiber, or one that suspended and was woken at once, goes to
    /// the back of the queue. Returns the fibers that finished, trapped,
    /// paused or wait, in the order they stopped.
    pub fn run(&mut self) -> Vec<Box<Fiber>> {
        let mut stopped = Vec::new();
        while let Some(mut fiber) = self.queue.pop_front() {
            match self.resume(&mut fiber) {
                FiberState::Runnable => self.queue.push_back(fiber),
                _ => stopped.push(fiber),
            }
        }
        stopped
    }
}

/// The context switch. Saves the callee-saved registers on the current
/// stack, stores the stack pointer to `*save_sp`, continues on the stack at
/// `to_sp` by popping the same registers and returning.
///
/// The caller-saved registers need no saving: this is an ordinary call for
/// the compiler, which already assumes they are lost.
///
/// # Safety
///
/// `to_sp` must point at a frame of six register values and a return
/// address, on a stack nothing else is running on.
#[unsafe(naked)]
unsafe extern "C" fn switch(save_sp: *mut usize, to_sp: usize) {
    std::arch::naked_asm!(
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [rdi], rsp",
        "mov rsp, rsi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
    )
}

/// Where a new fiber starts: the first switch "returns" here. Calls the
/// entry stub with the values `Fiber::new` placed in callee-saved registers.
/// When the stub returns, marks the fiber finished and switches to the
/// worker for the last time.
#[unsafe(naked)]
unsafe extern "C" fn fiber_start() {
    std::arch::naked_asm!(
        "mov rdi, r13",
        "mov rsi, r14",
        "mov rdx, r15",
        "mov rcx, rbx",
        "call r12",
        "mov qword ptr [r13 + {status}], {finished}",
        // Load the worker's stack pointer and pop what its `switch` pushed.
        "mov rax, [r13 + {worker}]",
        "mov rsp, [rax]",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
        status = const offset_of!(TaskContext, status),
        worker = const offset_of!(TaskContext, worker),
        finished = const STATUS_FINISHED,
    )
}
