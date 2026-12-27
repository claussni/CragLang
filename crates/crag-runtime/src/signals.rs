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
//! Each fiber keeps the handlers that `on` statements registered: the
//! handler's function value, the type indices of the signal types it takes and
//! how specific its own type is, and the block it belongs to, by the number of
//! handlers below it. Generated code looks up the handler of a signal with
//! `rt_signal_find`, which hides the handler's block and everything above it
//! while the handler runs, so that an `emit` in it passes the signal on
//! outward. A task starts with the handlers its starter sees, which cover it
//! also after their blocks have ended (Specification §11.3), so it holds a
//! reference to the environment of each until it stops and its dispose
//! handlers are through.
//!
//! A handler stays active until every value created under it is gone, also
//! where its block has ended or was left. So what waits to be given up or
//! delivered (`leave`, `dropped`) has a [`Place`]: the handlers active there,
//! counted, with their environments. A handler ends with the last place that
//! has it.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crag_abi::{SIGNAL_DELIVER, SIGNAL_HELD, SIGNAL_NONE, Shapes};

use crate::die;
use crate::dropped::{Signal, emitted, note_drops};
use crate::fiber::TaskContext;
use crate::leave::Act;
use crate::rc::{drop_box, retain};
use crate::system::worker_of;
use crate::values::show;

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
}

impl Handler {
    fn takes(&self, index: u32) -> bool {
        // SAFETY: the array is static data of code that stays loaded.
        let types = unsafe { std::slice::from_raw_parts(self.types as *const u32, self.count) };
        types.binary_search(&index).is_ok()
    }
}

/// The signal handlers active at a point of a task's run: a list that never
/// changes, innermost first, of which each point has the part below it. What
/// waits to be done keeps that of its own place, whatever the code registers,
/// ends or calls meanwhile.
#[derive(Clone, Default)]
pub(crate) struct Place(Option<Arc<Entry>>);

struct Entry {
    /// The handler, with a reference to its environment that [`Place::pop`]
    /// hands on.
    handler: Handler,
    below: Place,
    /// How many handlers there are up to here.
    count: usize,
    /// How far below the top of the stack the code called the runtime that
    /// registered it; zero for one inherited, which lies below all frames.
    depth: usize,
}

impl Drop for Entry {
    /// Frees a long list without recursion. Only a task that never ended
    /// leaves handlers here.
    fn drop(&mut self) {
        let mut next = self.below.0.take();
        while let Some(entry) = next {
            next = Arc::into_inner(entry).and_then(|mut entry| entry.below.0.take());
        }
    }
}

impl Place {
    fn count(&self) -> usize {
        self.0.as_ref().map_or(0, |top| top.count)
    }

    /// Adds a handler, with a reference of its own to its environment.
    ///
    /// # Safety
    ///
    /// The environment is live, or zero.
    unsafe fn register(&mut self, handler: Handler, depth: usize) {
        if handler.env != 0 {
            // SAFETY: as the caller promises.
            unsafe { retain(handler.env as *mut u8) };
        }
        self.0 = Some(Arc::new(Entry {
            count: self.count() + 1,
            handler,
            below: std::mem::take(self),
            depth,
        }));
    }

    /// Goes one handler down. When no other place has it, no value created
    /// under it is left (Specification §11.3): gives its environment, or null,
    /// whose reference the caller gives up at the place now reached.
    fn pop(&mut self) -> *mut u8 {
        let Some(top) = self.0.take() else {
            return std::ptr::null_mut();
        };
        *self = top.below.clone();
        Arc::into_inner(top).map_or(0, |top| top.handler.env) as *mut u8
    }

    /// Gives up the place: the innermost environment that no other place has
    /// and the place to give that up at, which is what is left to give up.
    pub(crate) fn give_up(mut self) -> Option<(*mut u8, Place)> {
        // A handler that another place has keeps those below.
        while self
            .0
            .as_ref()
            .is_some_and(|top| Arc::strong_count(top) == 1)
        {
            let env = self.pop();
            if !env.is_null() {
                return Some((env, self));
            }
        }
        None
    }

    /// The handlers, innermost first.
    fn entries(&self) -> impl Iterator<Item = &Entry> {
        std::iter::successors(self.0.as_deref(), |entry| entry.below.0.as_deref())
    }
}

/// The signal handlers of the code that runs.
#[derive(Default)]
pub(crate) struct Signals {
    /// Those active now.
    place: Place,
    /// How many were there when the task or the handler that runs started.
    /// They are not its code's, whatever their depth.
    floor: usize,
    /// Boxes that values of a frame hold which were there before it
    /// registered the handler with the number, and live on after: by handler.
    /// Generated code names them, and takes them back once they are given
    /// up, only for values that may run a dispose handler.
    outlive: Vec<(usize, *mut u8)>,
    /// What the code had that called the handlers which run, innermost last:
    /// while one runs, the handlers of its block and of the blocks in that are
    /// not active.
    calls: Vec<Call>,
}

struct Call {
    place: Place,
    floor: usize,
    outlive: Vec<(usize, *mut u8)>,
    /// How far below the top of the stack the call lies.
    depth: usize,
}

impl Signals {
    /// Those of code that starts at the place.
    pub(crate) fn at(place: Place) -> Signals {
        Signals {
            floor: place.count(),
            place,
            ..Signals::default()
        }
    }

    /// The handlers active now.
    pub(crate) fn place(&self) -> Place {
        self.place.clone()
    }

    pub(crate) fn into_place(self) -> Place {
        self.place
    }

    /// Whether the code that runs has registered none that is still there, and
    /// calls none.
    pub(crate) fn only_started(&self) -> bool {
        self.calls.is_empty() && self.place.count() == self.floor
    }

    /// How many handlers are registered.
    pub(crate) fn count(&self) -> usize {
        self.place.count()
    }

    /// Ends the innermost handler: `Place::pop`.
    pub(crate) fn end(&mut self) -> *mut u8 {
        let env = self.place.pop();
        let count = self.count();
        let known = self.outlive.partition_point(|&(k, _)| k < count);
        self.outlive.truncate(known);
        env
    }

    /// Calls a handler of the block with `base` handlers below it, from
    /// `depth`.
    fn call(&mut self, base: usize, depth: usize) {
        let mut seen = &self.place;
        while let Some(top) = seen.0.as_ref().filter(|top| top.count > base) {
            seen = &top.below;
        }
        let seen = seen.clone();
        let floor = seen.count();
        self.calls.push(Call {
            place: std::mem::replace(&mut self.place, seen),
            floor: std::mem::replace(&mut self.floor, floor),
            outlive: std::mem::take(&mut self.outlive),
            depth,
        });
    }

    /// The handler called last returned, or was left.
    fn called(&mut self) {
        if let Some(call) = self.calls.pop() {
            // Those active in it are among those of the code that called.
            self.place = call.place;
            self.floor = call.floor;
            self.outlive = call.outlive;
        }
    }

    /// Ends the innermost handler that code deeper on the stack than `entry`
    /// registered, once it left the handler that it called from below `base`:
    /// as `end`, or none when no such code has any.
    pub(crate) fn leave(&mut self, entry: usize, base: usize) -> Option<*mut u8> {
        while self.count() == self.floor && self.calls.last().is_some_and(|c| c.depth > base) {
            self.called();
        }
        (self.registered_by(entry) < self.count()).then(|| self.end())
    }

    /// How many handlers there are up to those that code no deeper than
    /// `depth` registered, and those that were there before the code that runs.
    pub(crate) fn registered_by(&self, depth: usize) -> usize {
        let mut entries = self.place.entries();
        let last = entries.find(|entry| entry.count == self.floor || entry.depth <= depth);
        last.map_or(0, |entry| entry.count)
    }

    /// Notes that the value of the innermost handler's frame that holds the
    /// box was there before the handler.
    pub(crate) fn outlive(&mut self, ptr: *mut u8) {
        if let Some(k) = self.count().checked_sub(1) {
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

    /// The handlers a task started now begins with: those the starter sees,
    /// each with a reference to its environment.
    pub(crate) fn inherited(&self) -> Signals {
        let mut seen: Vec<&Handler> = self.place.entries().map(|entry| &entry.handler).collect();
        let mut place = Place::default();
        while let Some(&handler) = seen.pop() {
            // SAFETY: a place has the environments of its handlers.
            unsafe { place.register(handler, 0) };
        }
        Signals {
            place,
            ..Signals::default()
        }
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
        let signal = Signal {
            list,
            words,
            code,
            disposes: false,
        };
        emitted(fiber, heap, qualifier, signal);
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
            let taken = match &step.act {
                Act::Signal(_, signal) => Some((signal.list, signal.words)),
                _ => None,
            };
            if let Some(step) = step.give_up(heap, types) {
                fiber.leaving.steps.push_front(step);
            }
            if let Some((list, words)) = taken {
                // SAFETY: as the caller promises.
                unsafe { out.cast::<[u64; 2]>().write_unaligned(words) };
                return list;
            }
        }
        SIGNAL_NONE
    }
);

system_stack_fn!(
    /// `rt_signal_mark(ctx) -> mark`: see `crag_abi::RuntimeFn::SignalMark`.
    fn rt_signal_mark(ctx: *const TaskContext) -> u64 {
        // SAFETY: as the caller promises.
        unsafe { signals_of(&*ctx) }.count() as u64
    }
);

system_stack_fn!(
    /// `rt_signal_reset(ctx, mark)`: see `crag_abi::RuntimeFn::SignalReset`.
    ///
    /// # Safety
    ///
    /// `mark` is a mark of the fiber.
    fn rt_signal_reset(ctx: *const TaskContext, mark: u64) {
        // SAFETY: as the caller promises, a worker runs the fiber.
        let (fiber, (heap, types)) =
            unsafe { (&mut *(*ctx).fiber.load(Ordering::Relaxed), worker_of(ctx)) };
        note_drops(fiber, heap);
        while fiber.signals.count() > mark as usize {
            let env = fiber.signals.end();
            if !env.is_null() {
                // SAFETY: the handler had the reference.
                unsafe { drop_box(heap, types, env) };
            }
        }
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
        // SAFETY: as the caller promises, a worker runs the fiber.
        note_drops(fiber, unsafe { worker_of(ctx) }.0);
        let handler = Handler {
            code,
            env,
            types: types as usize,
            count: (packed >> 32) as usize,
            specificity: ((packed >> 8) & 0xff_ffff) as u32,
            words: packed & 0xff,
            base: base as usize,
        };
        // SAFETY: the caller has the environment.
        unsafe { fiber.signals.place.register(handler, depth) };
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
        // The innermost block's handlers that take it, and of those the most
        // specific, the last if there are several.
        let mut takes = signals.place.entries().filter(|e| e.handler.takes(index));
        let Some(innermost) = takes.next() else {
            return 0;
        };
        let base = innermost.handler.base;
        let handler = takes
            .take_while(|entry| entry.count > base)
            .filter(|entry| entry.handler.base == base)
            .fold(innermost.handler, |most, entry| {
                match entry.handler.specificity > most.specificity {
                    true => entry.handler,
                    false => most,
                }
            });
        signals.call(base, depth);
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
        unsafe { signals_of(&*ctx) }.called();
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
