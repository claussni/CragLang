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

//! `ext` (Plan §11.7.9, Specification §9.6): a lock for state that cannot
//! be retried, held while an access closure runs once.
//!
//! The value stays where generated code keeps it, which only the holder
//! of the lock touches; the runtime keeps the lock. A fiber that finds it
//! held suspends instead of blocking its thread, and unlocking hands it to
//! the fiber that waited longest. Access closures never nest (§9.6), but a
//! dispose handler that runs in one may take another lock, so a fiber
//! records those it holds or waits for, innermost last. A task that stops
//! gives them up, a trap those taken since the block of its handler began,
//! and a task cancelled while it waits leaves the queue.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crag_abi::TrapKind;

use crate::cancel::{Waiting, raise, stop_if_due, wait_for};
use crate::fiber::{Fiber, TaskContext};
use crate::sched::{FiberRef, WaitReason, scheduler_of, suspend, wake};

/// The lock of an `ext`.
pub(crate) struct ExtLock {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The token of the lock call that holds it.
    holder: Option<u64>,
    /// The fibers waiting for it, oldest first, with their tokens.
    waiters: VecDeque<(FiberRef, u64)>,
    next_token: u64,
}

/// What a fiber holds or waits for: the lock, the token of its call, and
/// how many regions `no_cancel` counted then.
pub(crate) type Held = (Arc<ExtLock>, u64, usize);

impl ExtLock {
    /// Gives the lock to the next waiter, or frees it: the fiber to wake.
    fn pass(state: &mut State) -> Option<FiberRef> {
        let (fiber, token) = state.waiters.pop_front()?;
        state.holder = Some(token);
        Some(fiber)
    }

    /// Calls off the wait with `token`, giving its fiber back; none when it
    /// no longer waits.
    pub(crate) fn call_off(&self, token: u64) -> Option<FiberRef> {
        let mut state = self.state.lock().unwrap();
        let at = state.waiters.iter().position(|&(_, t)| t == token)?;
        state.waiters.remove(at).map(|(fiber, _)| fiber)
    }

    /// Ends the hold or the wait of the call with `token`.
    fn leave(&self, token: u64) {
        let mut state = self.state.lock().unwrap();
        let next = if state.holder == Some(token) {
            state.holder = None;
            ExtLock::pass(&mut state)
        } else {
            state.waiters.retain(|&(_, t)| t != token);
            None
        };
        drop(state);
        if let Some(fiber) = next {
            wake(fiber, [0, 0]);
        }
    }
}

/// The lock behind the word generated code holds, with a count of its own.
///
/// # Safety
///
/// `ext` came from `rt_ext_new` and has not been freed.
unsafe fn share(ext: *const ExtLock) -> Arc<ExtLock> {
    // SAFETY: as the caller promises.
    unsafe {
        Arc::increment_strong_count(ext);
        Arc::from_raw(ext)
    }
}

/// The fiber running on `ctx`.
///
/// # Safety
///
/// Called by the body of a runtime function for the fiber of `ctx`.
unsafe fn fiber_of<'a>(ctx: &TaskContext) -> &'a mut Fiber {
    // SAFETY: as the caller promises.
    unsafe { &mut *ctx.fiber.load(Ordering::Relaxed) }
}

/// Whether the fiber is in an access closure, for whose end a cancellation
/// waits. Its region counts from the closure on, not while the fiber waits for
/// the lock.
pub(crate) fn in_closure(fiber: &Fiber) -> bool {
    let regions = fiber.ctx.no_cancel.load(Ordering::Relaxed);
    fiber.ext.first().is_some_and(|held| held.2 < regions)
}

/// Gives up the locks a task held or waited for when it stopped.
pub(crate) fn stopped(fiber: &mut Fiber) {
    unwind(fiber, 0);
}

/// Gives up the locks taken in regions past the first `count` that
/// `no_cancel` counts, the innermost first.
pub(crate) fn unwind(fiber: &mut Fiber, count: usize) {
    while let Some((lock, token, _)) = fiber.ext.pop_if(|held| held.2 >= count) {
        lock.leave(token);
    }
}

system_stack_fn!(
    /// `rt_ext_new(ctx) -> ext`: see `crag_abi::RuntimeFn::ExtNew`.
    fn rt_ext_new(_ctx: *const TaskContext) -> u64 {
        let lock = ExtLock {
            state: Mutex::new(State::default()),
        };
        Arc::into_raw(Arc::new(lock)) as u64
    }
);

suspending_fn!(
    /// `rt_ext_lock(ctx, ext)`: see `crag_abi::RuntimeFn::ExtLock`.
    ///
    /// Suspends while another holds the lock.
    ///
    /// # Safety
    ///
    /// The lock has not been freed, and the fiber neither holds nor waits for it.
    fn rt_ext_lock(ctx: *const TaskContext, ext: *const ExtLock) {
        // SAFETY: as the caller promises.
        let (ctx, lock, fiber) = unsafe { (&*ctx, share(ext), fiber_of(&*ctx)) };
        if stop_if_due(ctx) {
            return;
        }
        let region = ctx.no_cancel.load(Ordering::Relaxed);
        let mut state = lock.state.lock().unwrap();
        let token = state.next_token;
        state.next_token += 1;
        if state.holder.is_none() {
            state.holder = Some(token);
            drop(state);
            fiber.ext.push((lock, token, region));
            return;
        }
        // SAFETY: as the caller promises.
        if unsafe { scheduler_of(ctx) }.is_none() {
            raise(ctx, TrapKind::Unsupported, None);
            return;
        }
        // The hold the wake gives is the fiber's from the hand-over on.
        fiber.ext.push((lock.clone(), token, region));
        // SAFETY: as the caller promises.
        let waiter = unsafe { suspend(ctx, WaitReason::Ext) };
        state.waiters.push_back((waiter, token));
        drop(state);
        wait_for(ctx, Waiting::Ext { lock, token });
    }
);

system_stack_fn!(
    /// `rt_ext_unlock(ctx, ext)`: see `crag_abi::RuntimeFn::ExtUnlock`.
    ///
    /// # Safety
    ///
    /// The fiber holds the lock.
    fn rt_ext_unlock(ctx: *const TaskContext, _ext: *const ExtLock) {
        // SAFETY: as the caller promises.
        let fiber = unsafe { fiber_of(&*ctx) };
        match fiber.ext.pop() {
            Some((lock, token, _)) => lock.leave(token),
            None => crate::die("unlocked an ext that was not locked"),
        }
    }
);

/// Frees the lock of an `ext` box being freed, which no task holds or
/// waits for any more.
///
/// # Safety
///
/// `ext` came from `rt_ext_new` and is freed once.
pub(crate) unsafe fn free(ext: u64) {
    // SAFETY: as the caller promises.
    drop(unsafe { Arc::from_raw(ext as *const ExtLock) });
}

system_stack_fn!(
    /// `rt_ext_free(ctx, ext)`: see `crag_abi::RuntimeFn::ExtFree`.
    ///
    /// # Safety
    ///
    /// Called once, with a lock no fiber holds or waits for.
    fn rt_ext_free(_ctx: *const TaskContext, ext: *const ExtLock) {
        // SAFETY: as the caller promises.
        drop(unsafe { Arc::from_raw(ext) });
    }
);
