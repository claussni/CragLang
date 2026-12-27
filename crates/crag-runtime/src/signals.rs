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

//! Signals and their handlers (Plan §11.7.10, §11.7.14, Specification §11.2,
//! §11.3).
//!
//! The runtime never calls Crag code, so it does not run handlers. Outside
//! `atomic` blocks and update closures generated code delivers a signal where
//! it is emitted; an emission in one waits for the end of the outermost
//! (`dropped`).
//!
//! Each fiber keeps the handlers that `on` statements registered: the handler's function value, the type indices of the
//! signal types it takes and how specific its own type is, and the block
//! it belongs to, by the number of handlers below it. Generated code looks
//! up the handler of a signal with `rt_signal_find`, which hides the
//! handler's block and everything above it while the handler runs, so that
//! an `emit` in it passes the signal on outward. A task starts with the
//! handlers its starter sees, which cover it also after their blocks have
//! ended (Specification §11.3), so it holds a reference to the environment
//! of each until it stops and its dispose handlers are through.
//!
//! A trap, a cancellation or a rerun leaves frames whose handlers stay
//! registered until every value created under them is gone (Specification
//! §11.3). So a handler knows how far down the stack the code lies that
//! registered it, as does a range that is hidden while a handler runs, and
//! `leave` ends each at its place.

use std::sync::atomic::Ordering;

use crag_abi::{SIGNAL_DELIVER, SIGNAL_HELD, SIGNAL_NONE, Shapes};

use crate::die;
use crate::dropped::{Signal, boxes, emitted};
use crate::fiber::TaskContext;
use crate::heap::Heap;
use crate::leave::{Step, take};
use crate::rc::{Types, drop_box, retain};
use crate::system::worker_of;
use crate::values::show;

/// Handlers that are set aside, with the notes about them (`outlive`).
pub(crate) struct Aside {
    handlers: Vec<Handler>,
    outlive: Vec<(usize, *mut u8)>,
}

/// A fiber's signal handlers.
#[derive(Default)]
pub(crate) struct Signals {
    /// The handlers registered, innermost last.
    handlers: Vec<Handler>,
    /// How many of `handlers`, the first ones, the task inherited: it owns
    /// a reference to the environment of each. They lie below every mark
    /// it takes, so no reset forgets them. The others are their frames'.
    inherited: usize,
    /// Boxes that values of a frame hold which were there before it
    /// registered the handler at the index, and live on after: by handler.
    /// Generated code names them, and takes them back once they are given
    /// up, only for values that may run a dispose handler.
    outlive: Vec<(usize, *mut u8)>,
    /// Ranges of `handlers` hidden while a handler of the lowest one's
    /// block runs, innermost last.
    hidden: Vec<Hidden>,
}

/// Handlers from `from` to `to` hidden while a handler runs that the code
/// at `depth` below the top of the stack called.
struct Hidden {
    from: usize,
    to: usize,
    depth: usize,
}

/// A handler an `on` statement registered.
#[derive(Clone, Copy)]
pub(crate) struct Handler {
    code: u64,
    /// The environment's box, or zero when it captures nothing.
    env: u64,
    /// The type indices of the signal types it takes, sorted: a `u32`
    /// array in the code's static data.
    types: usize,
    count: usize,
    /// How many parent types its own type has.
    specificity: u32,
    /// The words of its parameter, zero or one.
    words: u64,
    /// Its block, by the number of handlers below it.
    base: usize,
    /// How far below the top of the stack the code called the runtime that
    /// registered it; zero for one inherited, which lies below all frames.
    depth: usize,
}

impl Handler {
    fn takes(&self, index: u32) -> bool {
        // SAFETY: the array is static data of code that stays loaded.
        let types = unsafe { std::slice::from_raw_parts(self.types as *const u32, self.count) };
        types.binary_search(&index).is_ok()
    }
}

impl Signals {
    /// The handler at `k`, with a reference to its environment.
    pub(crate) fn keep(&self, k: usize) -> Handler {
        let handler = self.handlers[k];
        if handler.env != 0 {
            // SAFETY: a handler registered has its environment.
            unsafe { retain(handler.env as *mut u8) };
        }
        handler
    }

    /// Registers a handler that `keep` gave, whose reference the caller
    /// has until it ends it.
    pub(crate) fn register(&mut self, handler: Handler) {
        self.handlers.push(handler);
    }

    /// Takes out the handlers past the first `count`, if there are any.
    pub(crate) fn set_aside(&mut self, count: usize) -> Option<Aside> {
        let known = self.outlive.partition_point(|&(k, _)| k < count);
        (self.handlers.len() > count).then(|| Aside {
            handlers: self.handlers.split_off(count),
            outlive: self.outlive.split_off(known),
        })
    }

    /// Brings back what `set_aside` took out, now that those that came in
    /// their place have ended.
    pub(crate) fn bring_back(&mut self, mut aside: Aside) {
        self.handlers.append(&mut aside.handlers);
        self.outlive.append(&mut aside.outlive);
    }

    /// How many handlers are registered, and how many ranges hidden.
    pub(crate) fn state(&self) -> (usize, usize) {
        (self.handlers.len(), self.hidden.len())
    }

    /// Ends the handlers past the first `count`, and the hiding past the
    /// first `hidden` ranges.
    pub(crate) fn cut(&mut self, count: usize, hidden: usize) {
        self.handlers.truncate(count);
        let known = self.outlive.partition_point(|&(k, _)| k < count);
        self.outlive.truncate(known);
        self.hidden.truncate(hidden);
    }

    /// How many handlers there are up to those that code no deeper than
    /// `depth` registered, at least `floor`: the first ones, which are not
    /// those of the code that runs. The others are sorted by depth.
    pub(crate) fn registered_by(&self, floor: usize, depth: usize) -> usize {
        floor + self.handlers[floor..].partition_point(|h| h.depth <= depth)
    }

    /// How many ranges there are up to those that code no deeper than
    /// `depth` hid, at least `floor`, as in `registered_by`.
    pub(crate) fn hidden_by(&self, floor: usize, depth: usize) -> usize {
        floor + self.hidden[floor..].partition_point(|h| h.depth <= depth)
    }

    /// The environment of the handler at `k`, or null.
    pub(crate) fn env(&self, k: usize) -> *mut u8 {
        self.handlers[k].env as *mut u8
    }

    /// Notes that the value of the innermost handler's frame that holds the
    /// box was there before the handler.
    pub(crate) fn outlive(&mut self, ptr: *mut u8) {
        if let Some(k) = self.handlers.len().checked_sub(1) {
            self.outlive.push((k, ptr));
        }
    }

    /// Takes back one note about the box for each of the handlers from
    /// `first` on.
    pub(crate) fn forget(&mut self, first: usize, ptr: *mut u8) {
        let mut last = usize::MAX;
        for i in (0..self.outlive.len()).rev() {
            let (k, noted) = self.outlive[i];
            if k < first {
                return;
            }
            if noted == ptr && k != last {
                last = k;
                self.outlive.remove(i);
            }
        }
    }

    /// The outermost handler from `first` on that a value holding the box
    /// was there before.
    pub(crate) fn outlived(&self, first: usize, ptr: *mut u8) -> Option<usize> {
        let from = self.outlive.partition_point(|&(k, _)| k < first);
        let mut notes = self.outlive[from..].iter();
        notes.find(|&&(_, noted)| noted == ptr).map(|&(k, _)| k)
    }

    /// Forgets the handlers that are not inherited, of code that is gone.
    pub(crate) fn only_inherited(&mut self) {
        self.cut(self.inherited, 0);
    }

    /// Gives up the innermost handler inherited, once `only_inherited` left
    /// only those; whether there was one. What its environment held may have
    /// dispose handlers to run, which see the handlers around it.
    pub(crate) fn give_up_inherited(&mut self, heap: &mut Heap, types: &Types) -> bool {
        self.inherited = self.inherited.saturating_sub(1);
        let Some(handler) = self.handlers.pop() else {
            return false;
        };
        if handler.env != 0 {
            // SAFETY: the task owns a reference to it since `inherited`.
            unsafe { drop_box(heap, types, handler.env as *mut u8) };
        }
        true
    }

    /// The handlers a task started now begins with: those the starter
    /// sees, each with a reference to its environment, for `inherit`.
    pub(crate) fn inherited(&self) -> Vec<Handler> {
        let mut out = Vec::new();
        for (k, handler) in self.handlers.iter().enumerate() {
            if !self.is_hidden(k) {
                // A block's base counts the handlers below it that stay.
                let base = (0..handler.base).filter(|&j| !self.is_hidden(j)).count();
                if handler.env != 0 {
                    // SAFETY: a handler registered has its environment: its
                    // block keeps it, or this task its reference.
                    unsafe { retain(handler.env as *mut u8) };
                }
                out.push(Handler {
                    base,
                    depth: 0,
                    ..*handler
                });
            }
        }
        out
    }

    /// Starts a task's handlers: what `inherited` gave, with its
    /// references.
    pub(crate) fn inherit(&mut self, handlers: Vec<Handler>) {
        self.inherited = handlers.len();
        self.handlers = handlers;
        self.hidden.clear();
    }

    fn is_hidden(&self, k: usize) -> bool {
        self.hidden.iter().any(|h| (h.from..h.to).contains(&k))
    }
}

/// The signals of the fiber running on `ctx`.
///
/// # Safety
///
/// Called by the body of a runtime function for the fiber of `ctx`.
pub(crate) unsafe fn signals_of<'a>(ctx: &TaskContext) -> &'a mut Signals {
    // SAFETY: as the caller promises, a worker runs the fiber.
    unsafe { &mut (*ctx.fiber.load(Ordering::Relaxed)).signals }
}

/// How far below the top of the fiber's stack the call of the `framed_fn!` or
/// `suspending_fn!` running on `ctx` lies.
///
/// # Safety
///
/// As for `signals_of`.
pub(crate) unsafe fn call_depth(ctx: &TaskContext) -> usize {
    // SAFETY: as the caller promises.
    let top = unsafe { (*ctx.fiber.load(Ordering::Relaxed)).stack.top() };
    top - ctx.call_sp.load(Ordering::Relaxed)
}

system_stack_fn!(
    /// `rt_signal_emit(ctx, qualifier, list, w0, w1, code) -> status`: see
    /// `crag_abi::RuntimeFn::SignalEmit`.
    ///
    /// # Safety
    ///
    /// The signal is laid out as the elements of list type `list`, whose
    /// references the caller owns.
    fn rt_signal_emit(
        ctx: *const TaskContext,
        qualifier: u64,
        list: u64,
        w0: u64,
        w1: u64,
        code: u64,
    ) -> u64 {
        // SAFETY: as the caller promises.
        let (fiber, heap) = unsafe {
            let fiber = &mut *(*ctx).fiber.load(Ordering::Relaxed);
            (fiber, worker_of(ctx).0)
        };
        if !fiber.dropped.in_block() {
            return SIGNAL_DELIVER;
        }
        let words = [w0, w1];
        emitted(fiber, heap, qualifier, Signal { list, words, code });
        SIGNAL_HELD
    }
);

system_stack_fn!(
    /// `rt_signal_next(ctx, out) -> list`: see
    /// `crag_abi::RuntimeFn::SignalNext`.
    ///
    /// # Safety
    ///
    /// There is room for two words at `out`.
    fn rt_signal_next(ctx: *const TaskContext, out: *mut u64) -> u64 {
        // SAFETY: as the caller promises.
        let (fiber, (heap, types)) =
            unsafe { (&mut *(*ctx).fiber.load(Ordering::Relaxed), worker_of(ctx)) };
        while let Some(step) = fiber.leaving.steps.pop_front() {
            if let Step::Signal(_, signal) = step {
                // SAFETY: as the caller promises.
                unsafe { out.cast::<[u64; 2]>().write_unaligned(signal.words) };
                let list = signal.list;
                signal.give_up(heap, types);
                return list;
            }
            // SAFETY: a worker runs the fiber, whose heap it is.
            unsafe { take(fiber, heap, types, step) };
        }
        SIGNAL_NONE
    }
);

system_stack_fn!(
    /// `rt_signal_mark(ctx) -> mark`: see `crag_abi::RuntimeFn::SignalMark`.
    fn rt_signal_mark(ctx: *const TaskContext) -> u64 {
        // SAFETY: as the caller promises.
        unsafe { signals_of(&*ctx) }.handlers.len() as u64
    }
);

system_stack_fn!(
    /// `rt_signal_reset(ctx, mark)`: see `crag_abi::RuntimeFn::SignalReset`.
    ///
    /// # Safety
    ///
    /// `mark` is a mark of the fiber.
    fn rt_signal_reset(ctx: *const TaskContext, mark: u64) {
        // SAFETY: as the caller promises.
        let fiber = unsafe { &mut *(*ctx).fiber.load(Ordering::Relaxed) };
        let hidden = fiber.signals.hidden.len();
        // SAFETY: as the caller promises.
        crate::dropped::cut(fiber, unsafe { worker_of(ctx) }.0, mark as usize, hidden);
    }
);

framed_fn!(
    /// `rt_signal_on(ctx, code, env, types, packed, base)`: see
    /// `crag_abi::RuntimeFn::SignalOn`.
    ///
    /// # Safety
    ///
    /// The caller keeps the function value, which is on the heap, until it
    /// resets the fiber's handlers to `base`, and the type indices are a sorted
    /// array in static data.
    fn rt_signal_on(
        ctx: *const TaskContext,
        code: u64,
        env: u64,
        types: u64,
        packed: u64,
        base: u64,
    ) {
        // SAFETY: as the caller promises.
        let (fiber, depth) = unsafe {
            (
                &mut *(*ctx).fiber.load(Ordering::Relaxed),
                call_depth(&*ctx),
            )
        };
        if fiber.dropped.in_block() {
            // SAFETY: as the caller promises.
            boxes(fiber, unsafe { worker_of(ctx) }.0);
        }
        fiber.signals.handlers.push(Handler {
            code,
            env,
            types: types as usize,
            count: (packed >> 32) as usize,
            specificity: ((packed >> 8) & 0xff_ffff) as u32,
            words: packed & 0xff,
            base: base as usize,
            depth,
        });
    }
);

framed_fn!(
    /// `rt_signal_find(ctx, index, out) -> found`: see
    /// `crag_abi::RuntimeFn::SignalFind`.
    ///
    /// # Safety
    ///
    /// There is room for three words at `out`.
    fn rt_signal_find(ctx: *const TaskContext, index: u64, out: *mut u64) -> u64 {
        // SAFETY: as the caller promises.
        let (signals, depth) = unsafe { (signals_of(&*ctx), call_depth(&*ctx)) };
        let index = index as u32;
        let visible = |k: usize| !signals.is_hidden(k);
        let Some(innermost) = (0..signals.handlers.len())
            .rev()
            .find(|&k| visible(k) && signals.handlers[k].takes(index))
        else {
            return 0;
        };
        // The most specific of the block's handlers that take it.
        let base = signals.handlers[innermost].base;
        let chosen = (base..signals.handlers.len())
            .filter(|&k| {
                visible(k) && signals.handlers[k].base == base && signals.handlers[k].takes(index)
            })
            .max_by_key(|&k| (signals.handlers[k].specificity, k))
            .unwrap_or(innermost);
        let handler = signals.handlers[chosen];
        signals.hidden.push(Hidden {
            from: base,
            to: signals.handlers.len(),
            depth,
        });
        // SAFETY: as the caller promises.
        unsafe {
            out.cast::<[u64; 3]>()
                .write_unaligned([handler.code, handler.env, handler.words])
        };
        1
    }
);

system_stack_fn!(
    /// `rt_signal_leave(ctx)`: see `crag_abi::RuntimeFn::SignalLeave`.
    fn rt_signal_leave(ctx: *const TaskContext) {
        // SAFETY: as the caller promises.
        unsafe { signals_of(&*ctx) }.hidden.pop();
    }
);

system_stack_fn!(
    /// `rt_signal_default(ctx, info, w0)`: see
    /// `crag_abi::RuntimeFn::SignalDefault`.
    ///
    /// The root's handler.
    ///
    /// # Safety
    ///
    /// `info` is static data of the kind that `SignalDefault` describes, for
    /// the type of a live signal with the word `w0`.
    fn rt_signal_default(ctx: *const TaskContext, info: *const u8, w0: u64) {
        // SAFETY: as the caller promises, laid out as `SignalDefault` says.
        let (bytes, root) = unsafe {
            let sizes = info.cast::<[u32; 2]>().read_unaligned();
            let bytes = std::slice::from_raw_parts(info.add(8), sizes[0] as usize);
            (bytes, sizes[1])
        };
        let shapes = Shapes::decode(bytes).unwrap_or_else(|e| die(&format!("signal shapes: {e}")));
        // SAFETY: as the caller promises.
        let text = unsafe { show(ctx, &[w0, 0], &shapes, root) };
        eprintln!("signal: {text}");
    }
);
