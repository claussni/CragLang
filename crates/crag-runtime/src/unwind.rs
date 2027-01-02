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

//! Traps and the unwinder (Plan §11.4.14).
//!
//! A check that fails releases what its frame holds and calls `rt_trap`,
//! which never returns. The frames below it are suspended at calls, and the
//! stack map of each call lists the slots of the boxes the frame holds
//! across it, each with a reference of its own. `rt_trap` walks the
//! frame-pointer chain to the fiber's first frame, takes those boxes,
//! records the trap and ends the fiber. In which order they are given up,
//! and where their dispose handlers run, is for `leave`.
//!
//! A trap stops at the first frame whose call has a trap handler
//! (Specification §8.3.1): the frames above it are left, the
//! trap is recorded in the task context, and that frame continues at the
//! handler. Without one, the trap ends its task. A trap a handler of its
//! own frame takes goes there without the unwinder, through
//! `rt_trap_catch`. Cancellation unwinds the same way, with a `Cancelled`
//! trap that no handler takes (§10.4, Plan §11.7.4).
//!
//! `rt_tx_throw` walks the chain the same way, but stops at the first frame
//! whose call has a handler: the call of an `atomic` block's code, whose
//! attempt the frames above it left (§11.7.14). That frame continues at the
//! handler with its frame pointer and the stack pointer it had at the call,
//! as Cranelift's `try_call` expects, and keeps what it holds.

use std::sync::atomic::Ordering;

use std::sync::Arc;

use crag_abi::{
    CodeObject, Frame, FuncId, HandlerKind, InlinedCode, NO_POSITION, TrapKind, TrapOrigin,
};

use crate::die;
use crate::ext::fiber_of;
use crate::fiber::{Fiber, STATUS_TRAPPED, TaskContext, Worker};
use crate::leave::{Kept, arrive, drops, frame};
use crate::system::Words;
use crate::text::{bytes_of, make_text};

/// What the runtime knows of the loaded code: the stack maps of its calls,
/// by return address, and where each function lies.
#[derive(Debug, Default)]
pub struct CodeMap {
    /// Return addresses, sorted, with the offsets of the slots that hold
    /// boxes from the stack pointer at the call.
    safepoints: Vec<(usize, Box<[u32]>)>,
    /// The start and end of each function's code, sorted, with where its
    /// traps lie in its module. A function may have code of several
    /// tiers or versions loaded, each with its own.
    functions: Vec<(usize, usize, FuncId, Arc<Origins>)>,
    /// Return addresses of calls with a handler, sorted, with the
    /// handler's address, the frame offset of the call and what it takes.
    handlers: Vec<(usize, usize, u32, HandlerKind)>,
    /// Where the code of inlined calls lies, sorted, with the functions
    /// whose code it is, innermost first (Implementation Plan §11.10.1).
    inlined: Vec<(usize, usize, Arc<[FuncId]>)>,
    /// The entry stubs a task of a scope starts in, which call a function
    /// value's code with its environment: by the code's number of results.
    task_entries: Option<[usize; 3]>,
}

impl CodeMap {
    pub fn new() -> CodeMap {
        CodeMap::default()
    }

    /// Adds a code object loaded with its entry point at `entry`.
    pub fn add(&mut self, func: FuncId, entry: usize, object: &CodeObject) {
        let base = entry - object.entry as usize;
        let origins = Arc::new(Origins {
            module: object.module.clone(),
            origins: object.origins.clone(),
            details: object.details.clone(),
            inlined: object.inlined.clone(),
        });
        self.functions
            .push((base, base + object.code.len(), func, origins));
        self.functions.sort_unstable_by_key(|f| f.0);
        for map in &object.stack_maps {
            let ret = base + map.return_offset as usize;
            self.safepoints.push((ret, map.slots.clone().into()));
        }
        self.safepoints.sort_unstable_by_key(|s| s.0);
        for h in &object.handlers {
            let ret = base + h.return_offset as usize;
            self.handlers.push((
                ret,
                base + h.handler_offset as usize,
                h.frame_offset,
                h.kind,
            ));
        }
        self.handlers.sort_unstable_by_key(|h| h.0);
        let frames: Vec<Arc<[FuncId]>> = object
            .inlined
            .iter()
            .map(|call| call.frames.clone().into())
            .collect();
        for range in &object.inlined_at {
            if let Some(frames) = (range.inlined as usize)
                .checked_sub(1)
                .and_then(|k| frames.get(k))
            {
                let (start, end) = (base + range.start as usize, base + range.end as usize);
                self.inlined.push((start, end, frames.clone()));
            }
        }
        self.inlined.sort_unstable_by_key(|r| r.0);
    }

    /// The frames of the function whose code holds the return address
    /// `ret`, innermost first: the inlined calls whose code holds it, and
    /// the function.
    pub fn frames_at(&self, ret: usize, out: &mut Vec<Frame>) {
        let Some(func) = self.function_at(ret) else {
            return;
        };
        // The call ends where it returns to.
        let at = ret - 1;
        let map = self.pick(at);
        let i = map.inlined.partition_point(|r| r.0 <= at);
        if let Some((_, end, frames)) = i.checked_sub(1).map(|i| &map.inlined[i])
            && at < *end
        {
            out.extend(frames.iter().map(|&func| Frame {
                func,
                inlined: true,
            }));
        }
        out.push(Frame::of(func));
    }

    /// The handler of the kind of the call returning to `ret` and the
    /// call's frame offset, if it has one.
    fn handler(&self, ret: usize, kind: HandlerKind) -> Option<(usize, u32)> {
        let map = self.pick(ret - 1);
        let start = map.handlers.partition_point(|h| h.0 < ret);
        map.handlers[start..]
            .iter()
            .take_while(|h| h.0 == ret)
            .find(|h| h.3 == kind)
            .map(|h| (h.1, h.2))
    }

    /// The module, line and column of a position in the code that holds
    /// `pc`, and what the position word's upper half names.
    pub fn origin(&self, pc: usize, position: u64) -> Option<(String, u32, u32, String)> {
        let code = self.code_at(pc)?;
        let origins = code.3.as_ref();
        let at = origins.at(position)?;
        let detail = (position >> 32) as usize;
        let detail = detail
            .checked_sub(1)
            .and_then(|d| origins.details.get(d).cloned())
            .unwrap_or_default();
        let module = match (at.inlined as usize).checked_sub(1) {
            Some(k) => origins.inlined.get(k)?.module.clone(),
            None => origins.module.clone(),
        };
        Some((module, at.line, at.column, detail))
    }

    /// The byte offset in its module's source of a position in the code
    /// that holds `pc`, which differs from the position in inlined code.
    pub fn offset(&self, pc: usize, position: u64) -> Option<u32> {
        Some(self.code_at(pc)?.3.at(position)?.offset)
    }

    /// Gives the entry stubs of tasks: from `compile_entry_stub` with one
    /// parameter and zero, one and two results.
    ///
    /// # Safety
    ///
    /// The stubs stay loaded while fibers run with this map.
    pub unsafe fn set_task_entries(&mut self, stubs: [usize; 3]) {
        self.task_entries = Some(stubs);
    }

    pub(crate) fn task_entries(&self) -> Option<[usize; 3]> {
        self.task_entries
    }

    /// The map that describes the code at `pc`: the map a receiver
    /// published for an address in its arena, held while it is read, else
    /// this one (Plan §11.10.9).
    fn pick(&self, pc: usize) -> Picked<'_> {
        match crate::transport::code_at(pc) {
            Some(map) => Picked::Received(map),
            None => Picked::Own(self),
        }
    }

    /// The function whose code holds `pc`.
    pub fn function_at(&self, pc: usize) -> Option<FuncId> {
        Some(self.code_at(pc)?.2)
    }

    fn code_at(&self, pc: usize) -> Option<(usize, usize, FuncId, Arc<Origins>)> {
        let map = self.pick(pc);
        let i = map.functions.partition_point(|f| f.0 <= pc);
        let code = map.functions.get(i.checked_sub(1)?)?;
        (code.0..code.1).contains(&pc).then(|| code.clone())
    }

    /// The references in the slots that the stack map of the call returning to
    /// `ret` lists, made with the stack pointer `sp`; none for code not in the
    /// map.
    ///
    /// # Safety
    ///
    /// The frame that made the call is on the fiber's stack and waits for the
    /// call to return.
    pub(crate) unsafe fn kept(&self, fiber: &Fiber, ret: usize, sp: usize) -> Vec<Kept> {
        let map = self.pick(ret - 1);
        let slots = match map.safepoints.binary_search_by_key(&ret, |s| s.0) {
            Ok(i) => &map.safepoints[i].1[..],
            Err(_) => &[],
        };
        // SAFETY: as the caller promises.
        let kept = |&offset: &u32| unsafe { Kept::read(fiber, sp + offset as usize) };
        slots.iter().filter_map(kept).collect()
    }
}

/// A code map that `CodeMap::pick` found: the map itself, or one a
/// receiver published, which stays while this holds it.
enum Picked<'a> {
    Own(&'a CodeMap),
    Received(Arc<CodeMap>),
}

impl std::ops::Deref for Picked<'_> {
    type Target = CodeMap;

    fn deref(&self) -> &CodeMap {
        match self {
            Picked::Own(map) => map,
            Picked::Received(map) => map,
        }
    }
}

/// Where the traps of one function's code lie.
#[derive(Debug)]
struct Origins {
    module: String,
    origins: Vec<TrapOrigin>,
    details: Vec<String>,
    inlined: Vec<InlinedCode>,
}

impl Origins {
    /// The origin of a position word.
    fn at(&self, position: u64) -> Option<&TrapOrigin> {
        let offset = position as u32;
        let i = self.origins.partition_point(|o| o.position <= offset);
        self.origins.get(i.checked_sub(1)?)
    }
}

/// Why and where a fiber stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trap {
    pub kind: TrapKind,
    /// The byte offset of the expression that trapped in the source of
    /// the module of the stack's first function, if code generation knew
    /// it.
    pub position: Option<u32>,
    /// The function that trapped, then the functions of the frames below it
    /// in turn, as far as the code map holds them. Inlined code tells the
    /// function it came from as a frame of its own.
    pub stack: Vec<Frame>,
    /// What the trap names beyond its kind, such as the condition that
    /// failed or the error `!!` met.
    pub detail: Option<String>,
}

/// `rt_trap(ctx, kind, position)`: see `crag_abi::RuntimeFn::Trap`.
///
/// Passes where the trapping frame's return address lies and its frame
/// pointer to `trap_entry`, on the system stack.
///
/// # Safety
///
/// Only generated code may call this, on a fiber stack, with the fiber's
/// task context.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rt_trap(ctx: *const TaskContext, kind: u64, position: u64) -> ! {
    std::arch::naked_asm!(
        "mov rcx, rsp",
        "mov r8, rbp",
        "mov rax, [rdi + {worker}]",
        "mov rsp, [rax]",
        "and rsp, -16",
        "call {entry}",
        "ud2",
        worker = const std::mem::offset_of!(TaskContext, worker),
        entry = sym trap_entry,
    )
}

/// The Rust half of `rt_trap`: unwinds the fiber's stack to the first
/// frame whose call has a trap handler and continues it there, with the
/// trap recorded for the handler; without one, records the trap and
/// switches to the worker as if the fiber had finished.
///
/// # Safety
///
/// Called only by `rt_trap`. `ret` is where the return address into the
/// trapping frame lies, and `fp` is that frame's frame pointer.
unsafe extern "C" fn trap_entry(
    ctx: *const TaskContext,
    kind: u64,
    position: u64,
    ret: *const usize,
    fp: usize,
) -> ! {
    // SAFETY: `Worker::resume` stored the worker and the fiber in the
    // context, and the fiber's frames are suspended at calls.
    unsafe {
        let worker: *mut Worker = (*ctx).worker.load(Ordering::Relaxed);
        let fiber = (*ctx).fiber.load(Ordering::Relaxed);
        // What a runtime function was told to raise is raised now. Where the
        // trap lands, the code calls such functions again.
        (*ctx).raise.store(0, Ordering::Relaxed);
        // A trap raised again began where the handler took it.
        let again = kind & RETHROWN != 0;
        let kind = kind & !RETHROWN;
        let trap_kind = TrapKind::from_index(kind).unwrap_or_else(|| die("a trap of no kind"));
        let first = ret.read();
        let earlier = if again {
            std::mem::take(&mut (*fiber).caught_stack)
        } else {
            Vec::new()
        };
        let mut stack = earlier;
        let code = Worker::code(worker);
        // The position lies in the code that trapped first: this code, or
        // where the handler took a trap raised again.
        let at = match again {
            true => (*ctx).caught_ret.load(Ordering::Relaxed),
            false => first,
        };
        let origin = match again {
            true => caught_origin(&*ctx),
            false => code.origin(at, position),
        };
        let trap = |stack: Vec<Frame>| Trap {
            kind: trap_kind,
            position: (position != NO_POSITION)
                .then(|| code.offset(at, position).unwrap_or(position as u32)),
            stack,
            detail: origin
                .map(|(_, _, _, detail)| detail)
                .filter(|d| !d.is_empty()),
        };
        let kinds: &[HandlerKind] = match trap_kind.catchable() {
            true => &[HandlerKind::Dispose, HandlerKind::Trap],
            false => &[],
        };
        if let Some((by, landing)) = unwind(worker, fiber, ret, fp, kinds, Some(&mut stack)) {
            let depth = called_at(fiber, landing.sp);
            // A dispose handler that a trap ends does not stop the code
            // that dropped the box (Specification §13.3), nor what that
            // computes.
            if by == HandlerKind::Dispose {
                crate::lazy::left(&*ctx, depth + 1, Some(trap_kind));
                crate::teardown::trapped(&trap(stack), "a dispose handler");
            } else {
                crate::lazy::left(&*ctx, depth, Some(trap_kind));
                // The handler's frame and those below it stay.
                (*fiber).caught_stack = stack;
                (*ctx).caught_ret.store(at, Ordering::Relaxed);
                (*ctx).caught_kind.store(kind, Ordering::Relaxed);
                (*ctx).caught_position.store(position, Ordering::Relaxed);
            }
            land(landing.sp, landing.fp, landing.pc)
        }
        // The fiber takes the trap, so nothing on this stack owns anything
        // when `leave` abandons it.
        (*fiber).trap = Some(trap(stack));
        (*ctx).status.store(STATUS_TRAPPED, Ordering::Relaxed);
        leave(worker)
    }
}

/// Where a frame goes on after code it called was left: its stack and frame
/// pointers, and the handler.
struct Landing {
    sp: usize,
    fp: usize,
    pc: usize,
}

/// Takes the boxes every frame below the one that leaves its code holds
/// (see `leave`), from the return address at `ret` and the frame pointer
/// `fp` down the chain to the first frame whose call has a handler of one of
/// the `kinds`, or past the fiber's first frame, whose saved frame pointer
/// is zero. The functions of the frames the code map knows go to `stack`, if
/// one is given, the innermost first.
///
/// # Safety
///
/// As for `trap_entry`.
unsafe fn unwind(
    worker: *mut Worker,
    fiber: *mut Fiber,
    mut ret: *const usize,
    mut fp: usize,
    kinds: &[HandlerKind],
    mut stack: Option<&mut Vec<Frame>>,
) -> Option<(HandlerKind, Landing)> {
    // SAFETY: as the caller promises. Each frame's stack pointer at its call
    // lies just above the return address; the frame pointer of the frame
    // below holds the next link of the chain, and the return address
    // into that frame lies just above it.
    unsafe {
        let code = Worker::code(worker);
        drops(&mut *fiber, Worker::heap_and_types(worker).0);
        loop {
            let at = ret.read();
            let sp = ret as usize + 8;
            // A trap in the handler of a signal that this frame asked for is
            // the frame's own, unlike one in a dispose handler.
            let signal = (*fiber).disposing.last().is_some_and(|d| d.signal);
            for &kind in kinds {
                if signal && kind == HandlerKind::Dispose {
                    continue;
                }
                if let Some((pc, offset)) = code.handler(at, kind) {
                    arrive(worker, fiber, sp, fp);
                    crate::dispose::left(&*fiber);
                    let sp = fp - offset as usize;
                    return Some((kind, Landing { sp, fp, pc }));
                }
            }
            if let Some(stack) = &mut stack {
                code.frames_at(at, stack);
            }
            arrive(worker, fiber, sp, fp);
            frame(&mut *fiber, code.kept(&*fiber, at, sp), sp, fp);
            if fp == 0 {
                return None;
            }
            ret = (fp + 8) as *const usize;
            fp = (fp as *const usize).read();
        }
    }
}

/// The bit of a trap's kind that `rt_trap_rethrow` sets: the trap is one
/// a handler took, raised again.
const RETHROWN: u64 = 1 << 32;

/// The functions of the frames that called the frame whose frame pointer is
/// `fp`, innermost first, as far as the code map knows them.
///
/// # Safety
///
/// `fp` is the frame pointer of a frame of a fiber's stack whose frames
/// are suspended at calls.
pub(crate) unsafe fn callers(code: &CodeMap, mut fp: usize) -> Vec<Frame> {
    let mut out = Vec::new();
    // SAFETY: as the caller promises, the chain of frame pointers ends at
    // the fiber's first frame, whose saved frame pointer is zero.
    unsafe {
        while fp != 0 {
            let ret = ((fp + 8) as *const usize).read();
            if code.function_at(ret).is_none() {
                break;
            }
            code.frames_at(ret, &mut out);
            fp = (fp as *const usize).read();
        }
    }
    out
}

/// `rt_tx_throw(ctx)`: see `crag_abi::RuntimeFn::TxThrow`.
///
/// Passes where the throwing frame's return address lies and its frame
/// pointer to `throw_entry`, on the system stack, as `rt_trap` does.
///
/// # Safety
///
/// Only generated code may call this, on a fiber stack, with the fiber's
/// task context, from code a call with a handler is below.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rt_tx_throw(ctx: *const TaskContext) -> ! {
    std::arch::naked_asm!(
        "mov rsi, rsp",
        "mov rdx, rbp",
        "mov rax, [rdi + {worker}]",
        "mov rsp, [rax]",
        "and rsp, -16",
        "call {entry}",
        "ud2",
        worker = const std::mem::offset_of!(TaskContext, worker),
        entry = sym throw_entry,
    )
}

/// How far below the top of the fiber's stack a runtime call lies that the
/// frame with the stack pointer `sp` makes.
///
/// # Safety
///
/// The fiber is live.
unsafe fn called_at(fiber: *const Fiber, sp: usize) -> usize {
    // SAFETY: as the caller promises.
    unsafe { (*fiber).stack.top() - sp + 8 }
}

/// The Rust half of `rt_tx_throw`: takes what the frames hold up to the
/// first whose call has a handler, and continues that frame there.
///
/// # Safety
///
/// Called only by `rt_tx_throw`. `ret` is where the return address into the
/// throwing frame lies, and `fp` is that frame's frame pointer.
unsafe extern "C" fn throw_entry(ctx: *const TaskContext, ret: *const usize, fp: usize) -> ! {
    // SAFETY: as for `trap_entry`; a runtime call never has a handler, so
    // the throwing frame is left like the others.
    unsafe {
        let worker: *mut Worker = (*ctx).worker.load(Ordering::Relaxed);
        let fiber = (*ctx).fiber.load(Ordering::Relaxed);
        let kinds = [HandlerKind::Transaction];
        match unwind(worker, fiber, ret, fp, &kinds, None) {
            Some((_, landing)) => {
                crate::lazy::left(&*ctx, called_at(fiber, landing.sp), None);
                land(landing.sp, landing.fp, landing.pc)
            }
            None => die("a transaction's conflict reached no atomic block"),
        }
    }
}

/// `rt_trap_catch(ctx, kind, position)`: see
/// `crag_abi::RuntimeFn::TrapCatch`. Writes the trap into the context, the
/// return address of this call with it, and returns.
///
/// # Safety
///
/// Only generated code may call this, with the fiber's task context.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rt_trap_catch(ctx: *const TaskContext, kind: u64, position: u64) {
    std::arch::naked_asm!(
        "mov [rdi + {kind}], rsi",
        "mov [rdi + {position}], rdx",
        "mov rax, [rsp]",
        "mov [rdi + {ret}], rax",
        "ret",
        kind = const std::mem::offset_of!(TaskContext, caught_kind),
        position = const std::mem::offset_of!(TaskContext, caught_position),
        ret = const std::mem::offset_of!(TaskContext, caught_ret),
    )
}

/// `rt_trap_rethrow(ctx)`: see `crag_abi::RuntimeFn::TrapRethrow`. Raises
/// the trap the context holds, as `rt_trap` from the caller.
///
/// # Safety
///
/// As for `rt_trap`.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rt_trap_rethrow(ctx: *const TaskContext) -> ! {
    std::arch::naked_asm!(
        "mov rsi, [rdi + {kind}]",
        "bts rsi, 32",
        "mov rdx, [rdi + {position}]",
        "jmp {trap}",
        kind = const std::mem::offset_of!(TaskContext, caught_kind),
        position = const std::mem::offset_of!(TaskContext, caught_position),
        trap = sym rt_trap,
    )
}

system_stack_fn!(
    /// `rt_trap_caught(ctx, which) -> u64`: see
    /// `crag_abi::RuntimeFn::TrapCaught`.
    fn rt_trap_caught(ctx: *const TaskContext, which: u64) -> u64 {
        // SAFETY: as the caller promises.
        let ctx = unsafe { &*ctx };
        match which {
            0 => ctx.caught_kind.load(Ordering::Relaxed),
            _ => {
                // SAFETY: as the caller promises.
                let origin = unsafe { caught_origin(ctx) };
                let (_, line, column, _) = origin.unwrap_or_default();
                u64::from(if which == 1 { line } else { column })
            }
        }
    }
);

system_stack_fn!(
    /// `rt_trap_caught_text(ctx, which) -> (w0, w1)`: see
    /// `crag_abi::RuntimeFn::TrapCaughtText`.
    fn rt_trap_caught_text(ctx: *const TaskContext, which: u64) -> Words {
        // SAFETY: as the caller promises.
        let ctx = unsafe { &*ctx };
        // SAFETY: as the caller promises.
        let (module, _, _, detail) = unsafe { caught_origin(ctx) }.unwrap_or_default();
        let message = TrapKind::from_index(ctx.caught_kind.load(Ordering::Relaxed))
            .map_or("", TrapKind::message);
        let text = match which {
            0 => module.as_str(),
            1 => message,
            _ => detail.as_str(),
        };
        // SAFETY: called on the system stack by a runtime function.
        let (heap, _) = unsafe { crate::system::worker_of(ctx) };
        let [w0, w1] = make_text(heap, &[text.as_bytes()]);
        Words(w0, w1)
    }
);

framed_fn!(
    /// `rt_trap_keep(ctx)`: see `crag_abi::RuntimeFn::TrapKeep`.
    fn rt_trap_keep(ctx: *const TaskContext) {
        // SAFETY: as the caller promises.
        let (fiber, depth) = unsafe { (fiber_of(&*ctx), calling(&*ctx)) };
        let stack = std::mem::take(&mut fiber.caught_stack);
        let trap = CaughtTrap::take(fiber);
        trap.clone().put(fiber);
        let trap = CaughtTrap { stack, ..trap };
        // The frames of deeper ones are gone, and so is an earlier run of the
        // same handler.
        let same =
            |t: &CaughtTrap| (t.kind, t.position, t.ret) == (trap.kind, trap.position, trap.ret);
        let kept = &mut fiber.kept_traps;
        kept.retain(|k| k.depth < depth || k.depth == depth && !same(&k.trap));
        if kept.len() == KEPT_TRAPS {
            kept.remove(0);
        }
        kept.push(KeptTrap { depth, trap });
    }
);

framed_fn!(
    /// `rt_trap_given(ctx, which, w0, w1, line, column)`: see
    /// `crag_abi::RuntimeFn::TrapGiven`.
    ///
    /// # Safety
    ///
    /// The caller holds the string.
    fn rt_trap_given(
        ctx: *const TaskContext,
        which: u64,
        w0: u64,
        w1: u64,
        line: u64,
        column: u64,
    ) {
        // SAFETY: as the caller promises.
        let (fiber, depth) = unsafe { (fiber_of(&*ctx), calling(&*ctx)) };
        let words = [w0, w1];
        // SAFETY: as the caller promises.
        let text = String::from_utf8_lossy(unsafe { bytes_of(&words) }).into_owned();
        if which == 0 {
            let kind = TrapKind::ALL.iter().find(|k| k.message() == text);
            CaughtTrap {
                kind: *kind.unwrap_or(&TrapKind::Fault) as u64,
                position: NO_POSITION,
                ret: 0,
                stack: Vec::new(),
                origin: Some(Box::new((
                    String::new(),
                    line as u32,
                    column as u32,
                    String::new(),
                ))),
            }
            .put(fiber);
            return;
        }
        let given = fiber
            .caught_origin
            .as_mut()
            .expect("the first part came first");
        if which == 1 {
            given.0 = text;
            return;
        }
        given.3 = text;
        let given = given.clone();
        let kind = fiber.ctx.caught_kind.load(Ordering::Relaxed);
        // The innermost that a handler of this frame or one below it took.
        // SAFETY: as the caller promises.
        let code = unsafe { Worker::code(fiber.ctx.worker.load(Ordering::Relaxed)) };
        let found = fiber.kept_traps.iter().rev().find(|k| {
            k.depth <= depth
                && k.trap.kind == kind
                && k.trap.origin_in(code).as_ref() == Some(&*given)
        });
        if let Some(trap) = found.map(|k| k.trap.clone()) {
            trap.put(fiber);
        }
    }
);

/// How far below the top of the fiber's stack the frame lies that called the
/// `framed_fn!` running on `ctx`: one that a tail call put in its place lies there
/// too.
///
/// # Safety
///
/// As for `fiber_of`.
unsafe fn calling(ctx: &TaskContext) -> usize {
    // SAFETY: as the caller promises.
    let top = unsafe { fiber_of(ctx) }.stack.top();
    top - ctx.call_fp.load(Ordering::Relaxed)
}

/// How many traps a fiber keeps with the frames they unwound: for the handlers
/// that run, as far as no more of them are nested.
const KEPT_TRAPS: usize = 32;

/// Where a trap lies: module, line, column, and what it names.
pub(crate) type Origin = (String, u32, u32, String);

/// The trap a handler took, as the context and the fiber hold it.
#[derive(Clone)]
pub(crate) struct CaughtTrap {
    kind: u64,
    position: u64,
    ret: usize,
    stack: Vec<Frame>,
    origin: Option<Box<Origin>>,
}

/// A trap whose handler runs, and how far below the top of the stack the
/// handler's frame lies (`calling`).
pub(crate) struct KeptTrap {
    depth: usize,
    trap: CaughtTrap,
}

impl CaughtTrap {
    /// Takes it from the fiber.
    pub(crate) fn take(fiber: &mut Fiber) -> CaughtTrap {
        let ctx = &fiber.ctx;
        CaughtTrap {
            kind: ctx.caught_kind.load(Ordering::Relaxed),
            position: ctx.caught_position.load(Ordering::Relaxed),
            ret: ctx.caught_ret.load(Ordering::Relaxed),
            stack: std::mem::take(&mut fiber.caught_stack),
            origin: fiber.caught_origin.take(),
        }
    }

    /// Makes it the one the fiber holds.
    pub(crate) fn put(self, fiber: &mut Fiber) {
        let ctx = &fiber.ctx;
        ctx.caught_kind.store(self.kind, Ordering::Relaxed);
        ctx.caught_position.store(self.position, Ordering::Relaxed);
        ctx.caught_ret.store(self.ret, Ordering::Relaxed);
        fiber.caught_stack = self.stack;
        fiber.caught_origin = self.origin;
    }

    fn origin_in(&self, code: &CodeMap) -> Option<Origin> {
        match self.ret {
            0 => self.origin.as_deref().cloned(),
            ret => code.origin(ret, self.position),
        }
    }
}

/// Where the trap the context holds lies.
///
/// # Safety
///
/// A worker runs the fiber of the context.
unsafe fn caught_origin(ctx: &TaskContext) -> Option<Origin> {
    // SAFETY: as the caller promises.
    let code = unsafe { Worker::code(ctx.worker.load(Ordering::Relaxed)) };
    if ctx.caught_ret.load(Ordering::Relaxed) == 0 {
        // SAFETY: as the caller promises.
        return unsafe { fiber_of(ctx) }.caught_origin.as_deref().cloned();
    }
    code.origin(
        ctx.caught_ret.load(Ordering::Relaxed),
        ctx.caught_position.load(Ordering::Relaxed),
    )
}

/// Continues a frame at a handler: its stack and frame pointers, and where.
///
/// # Safety
///
/// `pc` is the handler of a call of the frame whose pointers these are,
/// which a throw left.
#[unsafe(naked)]
unsafe extern "C" fn land(sp: usize, fp: usize, pc: usize) -> ! {
    std::arch::naked_asm!("mov rsp, rdi", "mov rbp, rsi", "jmp rdx")
}

/// Continues the worker at the switch frame its `resume` left on the
/// system stack, abandoning the Rust frames below it, which own nothing.
///
/// # Safety
///
/// The worker is running a fiber, from whose `resume` it switched.
#[unsafe(naked)]
unsafe extern "C" fn leave(worker: *mut Worker) -> ! {
    std::arch::naked_asm!(
        "mov rsp, [rdi]",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
    )
}
