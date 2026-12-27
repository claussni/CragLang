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

//! Transactions: `atomic` blocks (Plan §11.7.7, Specification §9.5), by
//! [TL2](https://doi.org/10.1007/11861201_14).
//!
//! Generated code drives a block: `rt_tx_begin`, the block's reads and
//! writes through `rt_tx_read` and `rt_tx_write`, then `rt_tx_commit`. An
//! attempt starts by reading the version clock that ref writes tick
//! (`refs`). Each read checks that its cell is unlocked and not newer than
//! that, so an attempt only ever sees a consistent state; writes go to the
//! log. The commit locks the written cells in address order, ticks the
//! clock, checks the reads again and stores the writes. A read or a commit
//! that finds a conflict makes generated code leave the block's attempt
//! and call `rt_tx_retry`, which backs off and starts another.
//!
//! An inner `atomic` block takes a savepoint; when it ends in an error,
//! `rt_tx_abort` drops the writes since. A conflict anywhere reruns the
//! outermost block.
//!
//! After [`ALONE_AFTER`] reruns, a block runs alone: it sets a bit of the
//! clock, and every other write backs out at its tick until the block is
//! done, so the next attempt cannot fail but for writes already under
//! way. The task is not preempted meanwhile, and a pause waits for the
//! block's end: the writes that wait spin on their threads, so the task
//! they wait for must keep its worker. When a dispose handler in the block
//! suspends, the task gives that up, and the attempt may conflict again. A
//! cancelled task is then given up at a conflict after [`GIVE_UP_AFTER`]
//! reruns, which have written nothing (Specification §10.4).
//!
//! A ref made in the attempt is the attempt's own: no other task can have it,
//! since refs are never stored (Specification §9.2) and nothing in a block
//! starts a task, and it is gone, or made again, whatever becomes of the
//! attempt. So it needs no log. Generated code stamps such a cell with the
//! block it is made in ([`OWN`]), and reads and writes go to the cell itself:
//! its value goes when the ref's scope ends (§13.1), and the commit knows
//! nothing of the cell, whose memory may be another's by then. Only an inner
//! block that fails must take back what it wrote to the refs of the blocks
//! around it, for which [`Undo`] keeps their values and the cells alive.
//!
//! A dispose handler that runs in a block is no part of the attempt. It gets
//! nothing but a value, and a value holds no ref (§9.2), so all refs it can
//! reach are its own, and "an aborted block discards all its ref changes"
//! (§9.5.1) says nothing of them; and it runs once for each value, whatever
//! becomes of the attempt (§13.3). So the transaction is set aside while it
//! runs ([`set_aside`]): its refs change at once, for the tasks it starts
//! too, and a block in it is a transaction of its own.
//!
//! The log belongs to the fiber and is kept between blocks, so a block
//! allocates only when its log outgrows earlier ones. The values a block
//! reads are borrowed, under the epoch's pin (§11.7.6); the values it
//! writes are owned by the log until the commit hands them to the cells.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crag_abi::{HEADER_SIZE, TX_CONFLICT, TX_OK};
use crag_dur::{CommitBatch, CommitOutcome, HeadMove, StoreError};

use crate::cancel::{due_after_block, leave_counted, stop_if_due};
use crate::dur::{DurCell, DurStore};
use crate::epoch::{pin, retire, unpin};
use crate::fiber::{Fiber, TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::{Types, drop_box, release_value, retain};
use crate::refs::{Cell, back_off, clock, enter_alone, leave_alone, tick, tick_alone, wait_alone};
use crate::sentinel::{StopReason, request};
use crate::signals::signals_of;

/// The reruns after which a block runs alone.
pub(crate) const ALONE_AFTER: u32 = 8;

/// The reruns after which a conflict ends the block of a cancelled task.
const GIVE_UP_AFTER: u32 = 2 * ALONE_AFTER;

/// The transaction of a fiber.
#[derive(Default)]
pub(crate) struct TxLog {
    /// How many blocks are open, the outermost first.
    depth: u32,
    /// The clock when the attempt started.
    read_version: u64,
    /// The cells read, with the versions read.
    reads: Vec<(*const Cell, u64)>,
    /// The values written, the latest last, with their list types.
    writes: Vec<Write>,
    /// The refs of blocks around that inner blocks changed.
    undo: Vec<Undo>,
    /// The lengths of `writes` and `undo` when each inner block began.
    savepoints: Vec<(usize, usize)>,
    /// The reruns of the outermost block.
    attempts: u32,
    /// Whether the block runs alone.
    alone: bool,
    /// Whether a transaction around does, in whose dispose handler this one
    /// is.
    alone_around: bool,
    /// Whether the attempt must rerun, while the transaction is set aside.
    conflict: bool,
    /// A pause that came while the block ran alone.
    paused: bool,
    /// The regions that `no_cancel` counted when the outermost block began,
    /// and whether the task was pinned: by an update whose dispose handler
    /// the block is in.
    region: usize,
    pinned: bool,
    /// How many blocks held signals around the outermost: updates in whose
    /// dispose handlers it is.
    around: u32,
    /// The state of the random backoff.
    seed: u64,
    /// The durable cells the attempt touched: the head versions read and
    /// the latest values written (Plan §11.11.4).
    durable: Vec<DurAccess>,
    /// The one store the block's durable cells may be in
    /// (Specification §21.6): the store of the first one touched.
    dur_store: Option<Arc<DurStore>>,
    /// Whether the attempt touched durable cells of a second store. The
    /// body runs on, and the commit returns `MixedStores` (§21.6).
    mixed: bool,
}

/// A durable cell in the attempt. Inner blocks are not savepointed here
/// yet: nothing makes durable writes under generated code until the
/// `dur` entry points land.
pub(crate) struct DurAccess {
    cell: Arc<DurCell>,
    /// The head version the attempt read, which the backend validates.
    read: u64,
    /// The latest value the attempt wrote, none for a plain read.
    write: Option<[u64; 2]>,
}

/// The values a commit's cells held, with their list types, to retire.
type Retired = Vec<([u64; 2], u64)>;

struct Write {
    cell: *const Cell,
    words: [u64; 2],
    list: u64,
}

/// Marks the version of a cell that belongs to the attempt it was made in,
/// with the number of blocks open then in the bits above the lock's. The clock
/// never gets there.
const OWN: u64 = 1 << 62;

/// The value a cell of a block around had before an inner block changed it.
struct Undo {
    /// The cell, with a reference to its box.
    cell: *const Cell,
    words: [u64; 2],
    list: u64,
}

impl Undo {
    /// The box the cell lies in.
    fn boxed(cell: *const Cell) -> *mut u8 {
        // SAFETY: a cell that generated code made lies behind its header.
        unsafe { cell.cast::<u8>().sub(HEADER_SIZE as usize).cast_mut() }
    }

    /// Keeps the value, with the cell's reference to it, and the cell.
    ///
    /// # Safety
    ///
    /// The cell is one that generated code made, and live.
    unsafe fn keep(cell: *const Cell, words: [u64; 2], list: u64) -> Undo {
        // SAFETY: as the caller promises.
        unsafe { retain(Undo::boxed(cell)) };
        Undo { cell, words, list }
    }

    /// Gives up the value and the reference to the cell.
    fn drop(self, heap: &mut Heap, types: &Types) {
        // SAFETY: it owns both.
        unsafe {
            give_up(heap, types, self.words, self.list);
            drop_box(heap, types, Undo::boxed(self.cell));
        }
    }
}

/// Gives up the references of a value of the elements of list type `list`.
///
/// # Safety
///
/// The caller owns them, and nothing borrows the value.
unsafe fn give_up(heap: &mut Heap, types: &Types, mut words: [u64; 2], list: u64) {
    let element = types.ref_cell_of(list);
    // SAFETY: as the caller promises.
    unsafe { release_value(heap, types, words.as_mut_ptr().cast(), element) };
}

// SAFETY: the cells outlive the attempts that log them, those of the attempt
// itself are not logged, and a log is used by its fiber's worker only.
unsafe impl Send for TxLog {}

impl TxLog {
    /// The latest value the attempt wrote to `cell`.
    fn written(&self, cell: *const Cell) -> Option<&Write> {
        self.writes.iter().rev().find(|w| w.cell == cell)
    }

    /// Gives up the values written since the `from`th.
    fn drop_writes(&mut self, from: usize, heap: &mut Heap, types: &Types) {
        for w in self.writes.drain(from..) {
            // SAFETY: the log owns the values it holds, which no cell has.
            unsafe { give_up(heap, types, w.words, w.list) };
        }
    }

    /// Whether the block runs alone, or one around does.
    fn runs_alone(&self) -> bool {
        self.alone || self.alone_around
    }

    /// Sets how many blocks are open, and with that the version of the cells
    /// that generated code makes from here on.
    fn set_depth(&mut self, ctx: &TaskContext, depth: u32) {
        self.depth = depth;
        ctx.ref_version.store(self.made_at(), Ordering::Relaxed);
    }

    /// The version of a cell made in the innermost block.
    fn made_at(&self) -> u64 {
        match self.depth {
            0 => 0,
            depth => OWN | u64::from(depth) << 1,
        }
    }

    /// Writes `words` to `cell` in the attempt, in the log or, for a cell of
    /// the attempt's own, at once: not when the cell has that value already,
    /// and then the caller keeps its references.
    ///
    /// # Safety
    ///
    /// The cell is live, and nothing borrows its value.
    pub(crate) unsafe fn put(
        &mut self,
        (heap, types): (&mut Heap, &Types),
        cell: *const Cell,
        words: [u64; 2],
        list: u64,
    ) -> bool {
        // SAFETY: as the caller promises.
        let c = unsafe { &*cell };
        let version = c.version();
        if version & OWN == 0 {
            // SAFETY: as the caller promises.
            return unsafe { self.write(cell, words, list) };
        }
        if c.words() == words {
            return false;
        }
        let old = c.store(words);
        let made = (version & !OWN) >> 1;
        let from = self.savepoints.last().map_or(0, |&(_, undo)| undo);
        let known = self.undo[from..].iter().any(|u| u.cell == cell);
        if made < u64::from(self.depth) && !known {
            // SAFETY: only generated code makes cells with such a version.
            self.undo.push(unsafe { Undo::keep(cell, old, list) });
        } else {
            // SAFETY: the cell owned it.
            unsafe { give_up(heap, types, old, list) };
        }
        true
    }

    /// The innermost block, inside another, ends and keeps what it wrote.
    fn keep_inner(&mut self, ctx: &TaskContext, heap: &mut Heap, types: &Types) {
        let (_, from) = self.savepoints.pop().expect("an inner block");
        self.set_depth(ctx, self.depth - 1);
        let around = self.savepoints.last().map_or(0, |&(_, undo)| undo);
        for u in self.undo.split_off(from) {
            // SAFETY: the entry keeps the cell alive.
            let made = (unsafe { &*u.cell }.version() & !OWN) >> 1;
            let known = self.undo[around..].iter().any(|v| v.cell == u.cell);
            if made < u64::from(self.depth) && !known {
                self.undo.push(u);
            } else {
                u.drop(heap, types);
            }
        }
    }

    /// The innermost block, inside another, fails: what it wrote is undone.
    fn undo_inner(&mut self, ctx: &TaskContext, heap: &mut Heap, types: &Types) {
        let (writes, undo) = self.savepoints.pop().expect("an inner block");
        self.set_depth(ctx, self.depth - 1);
        self.drop_writes(writes, heap, types);
        for mut u in self.undo.split_off(undo).into_iter().rev() {
            // SAFETY: the entry keeps the cell alive, which has a value of
            // the same type.
            u.words = unsafe { &*u.cell }.store(u.words);
            u.drop(heap, types);
        }
    }

    /// Starts an attempt of the outermost block.
    fn start(&mut self, ctx: &TaskContext) {
        if !self.runs_alone() {
            wait_alone();
        }
        pin(ctx);
        self.set_depth(ctx, 1);
        self.read_version = clock();
        ctx.tx_conflict.store(0, Ordering::Relaxed);
    }

    /// Forgets the attempt: its writes are given up and the task is
    /// unpinned, unless an update around the block pinned it.
    fn clear(&mut self, ctx: &TaskContext, heap: &mut Heap, types: &Types) {
        self.drop_writes(0, heap, types);
        for u in std::mem::take(&mut self.undo) {
            u.drop(heap, types);
        }
        self.reads.clear();
        self.savepoints.clear();
        self.durable.clear();
        self.dur_store = None;
        self.mixed = false;
        self.set_depth(ctx, 0);
        if !self.pinned {
            unpin(ctx, heap);
        }
    }

    /// Ends the outermost block, committed or not.
    fn finish(&mut self, ctx: &TaskContext, heap: &mut Heap, types: &Types) {
        self.clear(ctx, heap, types);
        self.attempts = 0;
        self.no_longer_alone(ctx);
    }

    /// Lets the others write again, if the block runs alone.
    fn no_longer_alone(&mut self, ctx: &TaskContext) {
        if self.alone {
            self.alone = false;
            leave_alone();
            if std::mem::take(&mut self.paused) {
                request(ctx, StopReason::Pause);
            }
        }
    }

    /// A random number below `2^bits`, by xorshift.
    fn random(&mut self, bits: u32) -> u64 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        x & ((1 << bits) - 1)
    }
}

/// Becomes the task that runs alone, unless it already is.
fn enter_alone_once(log: &mut TxLog) {
    if !log.runs_alone() {
        enter_alone();
        log.alone = true;
    }
}

/// The fiber running on `ctx` and its log, made on first use.
///
/// # Safety
///
/// Called by the body of a runtime function for the fiber of `ctx`.
unsafe fn log_of<'a>(ctx: &TaskContext) -> &'a mut TxLog {
    // SAFETY: as the caller promises, a worker runs the fiber.
    let fiber = unsafe { &mut *ctx.fiber.load(Ordering::Relaxed) };
    fiber.tx.get_or_insert_with(|| {
        Box::new(TxLog {
            seed: ctx as *const TaskContext as u64 | 1,
            ..TxLog::default()
        })
    })
}

/// The heap and the shared type descriptors of the worker running the
/// fiber of `ctx`.
///
/// # Safety
///
/// As for `system::worker_of`.
unsafe fn parts<'a>(ctx: &TaskContext) -> (&'a mut Heap, &'a Arc<Types>) {
    // SAFETY: as the caller promises.
    unsafe { Worker::heap_and_shared_types(ctx.worker.load(Ordering::Relaxed)) }
}

/// A fiber that suspends in its block, as a dispose handler there may, runs
/// alone no longer: the writes that wait hold their workers, so none might be
/// left to go on with it, and it may wait for one of them. If others write
/// what it read meanwhile, it reruns once more.
pub(crate) fn suspends(fiber: &mut Fiber, ctx: &TaskContext) {
    for log in logs(fiber) {
        log.no_longer_alone(ctx);
        log.alone_around = false;
    }
}

/// The transaction the fiber runs, and those set aside around it.
fn logs(fiber: &mut Fiber) -> impl Iterator<Item = &mut TxLog> {
    let aside = fiber.disposing.iter_mut().filter_map(|d| d.tx.as_mut());
    fiber.tx.iter_mut().chain(aside).map(|log| &mut **log)
}

/// A dispose handler starts: the transaction it runs in, if any, waits for its
/// end, for `bring_back`.
pub(crate) fn set_aside(fiber: &mut Fiber) -> Option<Box<TxLog>> {
    let mut log = fiber.tx.take_if(|log| log.depth > 0)?;
    log.conflict = fiber.ctx.tx_conflict.swap(0, Ordering::Relaxed) != 0;
    fiber.ctx.ref_version.store(0, Ordering::Relaxed);
    Some(log)
}

/// A dispose handler is over, and with it what it had begun: the transaction
/// around it goes on.
pub(crate) fn bring_back(
    fiber: &mut Fiber,
    around: Option<Box<TxLog>>,
    heap: &mut Heap,
    types: &Types,
) {
    let ctx = fiber.ctx.clone();
    stopped(fiber, &ctx, heap, types);
    if let Some(log) = around {
        ctx.tx_conflict
            .store(u64::from(log.conflict), Ordering::Relaxed);
        ctx.ref_version.store(log.made_at(), Ordering::Relaxed);
        fiber.tx = Some(log);
    }
}

/// Whether the fiber runs a block alone, so that it is not preempted.
pub(crate) fn runs_alone(fiber: &Fiber) -> bool {
    let aside = fiber.disposing.iter().filter_map(|d| d.tx.as_ref());
    fiber.tx.iter().chain(aside).any(|log| log.alone)
}

/// Keeps a pause of a fiber that runs alone for the block's end.
pub(crate) fn defer_pause(fiber: &mut Fiber) {
    if let Some(log) = logs(fiber).find(|log| log.alone) {
        log.paused = true;
    }
}

/// Ends the block of a fiber that stopped in it: its writes are given up
/// and it no longer runs alone.
pub(crate) fn stopped(fiber: &mut Fiber, ctx: &TaskContext, heap: &mut Heap, types: &Types) {
    if let Some(log) = &mut fiber.tx
        && (log.depth > 0 || log.alone)
    {
        log.finish(ctx, heap, types);
    }
    ctx.tx_conflict.store(0, Ordering::Relaxed);
}

/// The log of the transaction the fiber of `ctx` runs, if it runs one:
/// the ref functions then read and write through it, as the block's own
/// accesses do (Plan §11.7.14).
///
/// # Safety
///
/// A worker runs the fiber.
pub(crate) unsafe fn running<'a>(ctx: &TaskContext) -> Option<&'a mut TxLog> {
    // SAFETY: as the caller promises.
    let fiber = unsafe { &mut *ctx.fiber.load(Ordering::Relaxed) };
    fiber.tx.as_deref_mut().filter(|log| log.depth > 0)
}

/// Records that the running attempt must rerun, for generated code to
/// leave it (`crag_abi::TX_CONFLICT_OFFSET`), and leaves the regions entered
/// in it that `no_cancel` counts, with their locks: as after a trap, before the
/// dispose handlers of what the attempt held run (`leave`).
pub(crate) fn conflicted(ctx: &TaskContext) {
    ctx.tx_conflict.store(1, Ordering::Relaxed);
    // SAFETY: called by a runtime function for the fiber of `ctx`.
    let fiber = unsafe { &mut *ctx.fiber.load(Ordering::Relaxed) };
    let region = fiber.tx.as_ref().map_or(0, |log| log.region);
    leave_counted(fiber, region);
}

system_stack_fn!(
    /// `rt_tx_begin(ctx) -> depth`: see `crag_abi::RuntimeFn::TxBegin`.
    fn rt_tx_begin(ctx: *const TaskContext) -> u64 {
        // SAFETY: as the caller promises.
        let (ctx, log, signals) = unsafe { (&*ctx, log_of(&*ctx), signals_of(&*ctx)) };
        signals.open();
        if log.depth == 0 {
            // SAFETY: as the caller promises, a worker runs the fiber.
            log.alone_around = runs_alone(unsafe { &*ctx.fiber.load(Ordering::Relaxed) });
            log.around = signals.blocks() - 1;
            log.region = ctx.no_cancel.load(Ordering::Relaxed);
            log.pinned = ctx.pinned.load(Ordering::Relaxed) != 0;
            log.start(ctx);
        } else {
            log.savepoints.push((log.writes.len(), log.undo.len()));
            log.set_depth(ctx, log.depth + 1);
        }
        u64::from(log.depth)
    }
);

system_stack_fn!(
    /// `rt_tx_read(ctx, cell, out) -> status`: see
    /// `crag_abi::RuntimeFn::TxRead`.
    ///
    /// # Safety
    ///
    /// The caller is in a block, the cell is live, and there is room for two words
    /// at `out`.
    fn rt_tx_read(ctx: *const TaskContext, cell: *const Cell, out: *mut u64) -> u64 {
        // SAFETY: as the caller promises.
        let log = unsafe { log_of(&*ctx) };
        // SAFETY: as the caller promises.
        match unsafe { log.read(cell) } {
            Some(words) => {
                // SAFETY: as the caller promises.
                unsafe { out.cast::<[u64; 2]>().write_unaligned(words) };
                TX_OK
            }
            None => {
                // SAFETY: as the caller promises.
                conflicted(unsafe { &*ctx });
                TX_CONFLICT
            }
        }
    }
);

system_stack_fn!(
    /// `rt_tx_write(ctx, cell, list, w0, w1)`: see
    /// `crag_abi::RuntimeFn::TxWrite`.
    ///
    /// # Safety
    ///
    /// The caller is in a block, the cell is live, and the value is of the elements
    /// of list type `list`, whose references the caller owns.
    fn rt_tx_write(ctx: *const TaskContext, cell: *const Cell, list: u64, w0: u64, w1: u64) {
        // SAFETY: as the caller promises.
        let (log, (heap, types)) = unsafe { (log_of(&*ctx), parts(&*ctx)) };
        let words = [w0, w1];
        // SAFETY: as the caller promises.
        if !unsafe { log.put((heap, types), cell, words, list) } {
            // SAFETY: the cell or the log holds a reference besides the
            // caller's, and the pin keeps the cell's.
            unsafe { give_up(heap, types, words, list) };
        }
    }
);

framed_fn!(
    /// `rt_tx_commit(ctx) -> status`: see `crag_abi::RuntimeFn::TxCommit`.
    ///
    /// # Safety
    ///
    /// The caller is in a block.
    fn rt_tx_commit(ctx: *const TaskContext) -> u64 {
        // SAFETY: as the caller promises.
        let (ctx, log, (heap, types)) = unsafe { (&*ctx, log_of(&*ctx), parts(&*ctx)) };
        let status = commit(ctx, log, heap, types);
        if status == TX_OK {
            // SAFETY: as the caller promises.
            unsafe { signals_of(ctx) }.commit(heap, types);
            stop_if_due(ctx);
        }
        status
    }
);

/// Commits the innermost block.
fn commit(ctx: &TaskContext, log: &mut TxLog, heap: &mut Heap, types: &Arc<Types>) -> u64 {
    if log.depth > 1 {
        log.keep_inner(ctx, heap, types);
        return TX_OK;
    }
    if log.writes.is_empty() {
        // Every read was checked against the start: nothing to do.
        log.finish(ctx, heap, types);
        return TX_OK;
    }
    // SAFETY: as the caller promises, the cells are live.
    let Some(old) = (unsafe { log.store() }) else {
        conflicted(ctx);
        return TX_CONFLICT;
    };
    for (words, list) in old {
        retire(heap, types, words, list);
    }
    log.finish(ctx, heap, types);
    TX_OK
}

impl TxLog {
    /// Reads `cell` in the attempt: what it wrote there, or the cell's
    /// value, logged with its version; none on a conflict.
    ///
    /// # Safety
    ///
    /// The cell is live.
    pub(crate) unsafe fn read(&mut self, cell: *const Cell) -> Option<[u64; 2]> {
        // SAFETY: as the caller promises.
        let c = unsafe { &*cell };
        if c.version() & OWN != 0 {
            return Some(c.words());
        }
        if let Some(w) = self.written(cell) {
            return Some(w.words);
        }
        let mut spins = 0;
        let (version, words) = loop {
            match c.try_read() {
                Some(read) => break read,
                // Writes under way end soon; they make the others
                // conflict.
                None if self.runs_alone() => back_off(&mut spins),
                None => return None,
            }
        };
        if version > self.read_version {
            return None;
        }
        self.reads.push((cell, version));
        Some(words)
    }

    /// Logs a write of `words` to `cell`; not when the attempt sees that
    /// value there already, and then the caller keeps its references.
    ///
    /// # Safety
    ///
    /// The cell is live.
    pub(crate) unsafe fn write(&mut self, cell: *const Cell, words: [u64; 2], list: u64) -> bool {
        let seen = match self.written(cell) {
            Some(w) => Some(w.words),
            // SAFETY: as the caller promises.
            None => unsafe { &*cell }
                .try_read()
                .filter(|(v, _)| self.reads.iter().any(|&(c, r)| c == cell && r == *v))
                .map(|(_, w)| w),
        };
        if seen == Some(words) {
            return false;
        }
        self.writes.push(Write { cell, words, list });
        true
    }

    /// A log for a transaction driven without a fiber: the headless
    /// update of a durable cell (`DurCell::update`), and tests. The
    /// values such a log holds must carry no references, since nothing
    /// releases what it drops.
    pub(crate) fn headless() -> TxLog {
        TxLog {
            depth: 1,
            read_version: clock(),
            ..TxLog::default()
        }
    }

    /// Records the store of a durable cell the attempt touches. A block's
    /// durable cells are of one store (Specification §21.6); a second
    /// one is remembered for the commit, which returns `MixedStores`.
    fn touch_store(&mut self, cell: &DurCell) {
        match &self.dur_store {
            None => self.dur_store = Some(cell.store.clone()),
            Some(store) if DurStore::same(store, &cell.store) => {}
            Some(_) => self.mixed = true,
        }
    }

    /// Reads a durable cell in the attempt: as `read`, with the head
    /// version recorded for the commit's batch.
    pub(crate) fn read_dur(&mut self, cell: &Arc<DurCell>) -> Option<[u64; 2]> {
        self.touch_store(cell);
        if let Some(access) = self.durable.iter().find(|a| Arc::ptr_eq(&a.cell, cell))
            && let Some(words) = access.write
        {
            return Some(words);
        }
        let mut spins = 0;
        let (version, words, head) = loop {
            match cell.snapshot() {
                Some(read) => break read,
                // Writes under way end soon; they make the others
                // conflict.
                None if self.runs_alone() => back_off(&mut spins),
                None => return None,
            }
        };
        if version > self.read_version {
            return None;
        }
        self.reads.push((&cell.cell as *const Cell, version));
        if !self.durable.iter().any(|a| Arc::ptr_eq(&a.cell, cell)) {
            self.durable.push(DurAccess {
                cell: cell.clone(),
                read: head,
                write: None,
            });
        }
        Some(words)
    }

    /// Logs a write of a durable cell: the value for the in-memory cell
    /// and the head move of the commit's batch. A write to a second
    /// store fails the commit, not the write (Specification §21.6).
    pub(crate) fn write_dur(&mut self, cell: &Arc<DurCell>, words: [u64; 2]) {
        self.touch_store(cell);
        if !self.durable.iter().any(|a| Arc::ptr_eq(&a.cell, cell)) {
            let (_, _, head) = cell.snapshot_blocking();
            self.durable.push(DurAccess {
                cell: cell.clone(),
                read: head,
                write: None,
            });
        }
        // SAFETY: the caller's cell is live.
        if unsafe { self.write(&cell.cell as *const Cell, words, cell.list) } {
            let access = self
                .durable
                .iter_mut()
                .find(|a| Arc::ptr_eq(&a.cell, cell))
                .expect("entered above");
            access.write = Some(words);
        }
    }

    /// Commits the outermost block when it touched durable cells: TL2's
    /// commit with the store's writer between validation and the stores
    /// (Plan §11.11.4). The clock ticks before the durable wait, so a
    /// success after the writer cannot conflict in memory any more; on a
    /// conflict or a storage error the cells unlock unchanged and the
    /// tick lapses. `Ok(Some(old))` carries the values the cells held,
    /// to retire; `Ok(None)` is a conflict and the block reruns.
    ///
    /// A block that touched cells of two stores returns `MixedStores`
    /// and writes nothing (Specification §21.6). A descriptor no commit
    /// stored yet rides the batch that moves a head to it (Plan
    /// §11.11.7).
    ///
    /// # Safety
    ///
    /// The cells are live.
    pub(crate) unsafe fn store_durable(&mut self) -> Result<Option<Retired>, StoreError> {
        let log = self;
        if log.mixed {
            return Err(StoreError::MixedStores);
        }
        if log.writes.is_empty() {
            // Every read was checked against the start: nothing to do.
            return Ok(Some(Vec::new()));
        }
        let store = log.dur_store.clone().expect("durable writes have a store");
        // The latest write of each cell, in address order.
        let mut cells: Vec<usize> = (0..log.writes.len()).collect();
        cells.sort_by_key(|&i| (log.writes[i].cell, std::cmp::Reverse(i)));
        cells.dedup_by_key(|&mut i| log.writes[i].cell);
        let mut locked: Vec<u64> = Vec::with_capacity(cells.len());
        let unlock = |locked: &[u64], log: &TxLog| {
            for (&i, &version) in cells.iter().zip(locked) {
                // SAFETY: the cell is live; the commit holds its lock.
                unsafe { &*log.writes[i].cell }.unlock(version);
            }
        };
        for &i in &cells {
            // SAFETY: as the caller promises, the cells are live.
            let cell = unsafe { &*log.writes[i].cell };
            let mut spins = 0;
            loop {
                let version = cell.version();
                if version & 1 == 0 {
                    if cell.lock(version) {
                        locked.push(version);
                        break;
                    }
                } else if !log.runs_alone() {
                    unlock(&locked, log);
                    return Ok(None);
                }
                back_off(&mut spins);
            }
        }
        let version = if log.runs_alone() {
            tick_alone()
        } else {
            match tick() {
                Some(version) => version,
                None => {
                    unlock(&locked, log);
                    return Ok(None);
                }
            }
        };
        if version != log.read_version + 2 {
            let valid = log.reads.iter().all(|&(cell, read)| {
                match cells.iter().position(|&i| log.writes[i].cell == cell) {
                    Some(k) => locked[k] == read,
                    // SAFETY: the cell is live.
                    None => unsafe { &*cell }.version() == read,
                }
            });
            if !valid {
                unlock(&locked, log);
                return Ok(None);
            }
        }
        // The batch: a fresh node per written durable cell, its head
        // moved from the version read. The cells stay locked while the
        // writer works, so no task sees a value that is not yet durable.
        let mut batch = CommitBatch::default();
        for access in log.durable.iter().filter(|a| a.write.is_some()) {
            let words = access.write.expect("filtered");
            let id = store.nodes().allocate(1);
            batch.nodes.push((id, access.cell.encode(words)));
            batch.heads.push(HeadMove {
                key: access.cell.key.clone(),
                root: id,
                descriptor: access.cell.descriptor,
                read: access.read,
            });
        }
        // The descriptors the moved heads name that no commit stored
        // yet, each once.
        {
            let descriptors = store
                .descriptors
                .lock()
                .expect("a poisoned descriptor table");
            for head in &batch.heads {
                if !batch
                    .descriptors
                    .iter()
                    .any(|(id, _)| *id == head.descriptor)
                    && let Some(bytes) = descriptors.pending(head.descriptor)
                {
                    batch.descriptors.push((head.descriptor, bytes));
                }
            }
        }
        let carried: Vec<_> = batch.descriptors.iter().map(|(id, _)| *id).collect();
        let head_version = match store.commit(batch) {
            Ok(CommitOutcome::Committed { version }) => {
                if !carried.is_empty() {
                    let mut descriptors = store
                        .descriptors
                        .lock()
                        .expect("a poisoned descriptor table");
                    for id in carried {
                        descriptors.mark_stored(id);
                    }
                }
                version
            }
            Ok(CommitOutcome::Conflict { .. }) => {
                unlock(&locked, log);
                return Ok(None);
            }
            Err(e) => {
                unlock(&locked, log);
                return Err(e);
            }
        };
        let mut old = Vec::with_capacity(cells.len());
        for &i in &cells {
            let w = &log.writes[i];
            // SAFETY: the cell is live and locked by this commit.
            let cell = unsafe { &*w.cell };
            old.push((cell.store(w.words), w.list));
            if let Some(access) = log
                .durable
                .iter()
                .find(|a| std::ptr::eq(&a.cell.cell as *const Cell, w.cell))
            {
                // Under the cell's lock, so a snapshot sees the pair.
                access.cell.head.store(head_version, Ordering::Release);
            }
            cell.unlock(version);
        }
        // The cells took the values that won; the others are given up.
        let mut won = vec![false; log.writes.len()];
        for &i in &cells {
            won[i] = true;
        }
        let mut k = 0;
        log.writes.retain(|_| {
            k += 1;
            !won[k - 1]
        });
        Ok(Some(old))
    }

    /// Commits the outermost block's writes, TL2's commit: the values the
    /// cells held, with their list types, to retire; none on a conflict.
    /// The writes that lost to later ones of the same cell stay in the log.
    ///
    /// # Safety
    ///
    /// The cells are live.
    unsafe fn store(&mut self) -> Option<Retired> {
        let log = self;
        // The latest write of each cell, in address order.
        let mut cells: Vec<usize> = (0..log.writes.len()).collect();
        cells.sort_by_key(|&i| (log.writes[i].cell, std::cmp::Reverse(i)));
        cells.dedup_by_key(|&mut i| log.writes[i].cell);
        // The versions the locks were taken from.
        let mut locked: Vec<u64> = Vec::with_capacity(cells.len());
        let unlock = |locked: &[u64], log: &TxLog| {
            for (&i, &version) in cells.iter().zip(locked) {
                // SAFETY: the cell is live; the commit holds its lock.
                unsafe { &*log.writes[i].cell }.unlock(version);
            }
        };
        for &i in &cells {
            // SAFETY: as the caller promises, the cells are live.
            let cell = unsafe { &*log.writes[i].cell };
            let mut spins = 0;
            loop {
                let version = cell.version();
                if version & 1 == 0 {
                    if cell.lock(version) {
                        locked.push(version);
                        break;
                    }
                } else if !log.runs_alone() {
                    unlock(&locked, log);
                    return None;
                }
                back_off(&mut spins);
            }
        }
        let version = if log.runs_alone() {
            tick_alone()
        } else {
            match tick() {
                Some(version) => version,
                None => {
                    unlock(&locked, log);
                    return None;
                }
            }
        };
        // No other write came in between when the clock moved by this one.
        if version != log.read_version + 2 {
            let valid = log.reads.iter().all(|&(cell, read)| {
                match cells.iter().position(|&i| log.writes[i].cell == cell) {
                    Some(k) => locked[k] == read,
                    // SAFETY: the cell is live.
                    None => unsafe { &*cell }.version() == read,
                }
            });
            if !valid {
                unlock(&locked, log);
                return None;
            }
        }
        let mut old = Vec::with_capacity(cells.len());
        for &i in &cells {
            let w = &log.writes[i];
            // SAFETY: the cell is live and locked by this commit.
            let cell = unsafe { &*w.cell };
            old.push((cell.store(w.words), w.list));
            cell.unlock(version);
        }
        // The cells took the values that won; the others are given up.
        let mut won = vec![false; log.writes.len()];
        for &i in &cells {
            won[i] = true;
        }
        let mut k = 0;
        log.writes.retain(|_| {
            k += 1;
            !won[k - 1]
        });
        Some(old)
    }
}

/// How many `atomic` blocks the fiber is in.
pub(crate) fn blocks(fiber: &Fiber) -> u64 {
    fiber.tx.as_deref().map_or(0, |log| u64::from(log.depth))
}

/// Aborts the blocks of the fiber of `ctx` begun inside `depth`.
///
/// # Safety
///
/// Called on the system stack while a worker runs the fiber of `ctx`.
pub(crate) unsafe fn unwind(ctx: *const TaskContext, depth: u64) {
    // SAFETY: as the caller promises.
    unsafe {
        while blocks(&*(*ctx).fiber.load(Ordering::Relaxed)) > depth {
            abort(ctx);
        }
    }
}

framed_fn!(
    /// `rt_tx_abort(ctx)`: see `crag_abi::RuntimeFn::TxAbort`.
    ///
    /// # Safety
    ///
    /// The caller is in a block.
    fn rt_tx_abort(ctx: *const TaskContext) {
        // SAFETY: as the caller promises.
        unsafe { abort(ctx) };
        // SAFETY: as the caller promises.
        stop_if_due(unsafe { &*ctx });
    }
);

/// Aborts the innermost block of the fiber of `ctx`.
///
/// # Safety
///
/// Called on the system stack while a worker runs the fiber of `ctx`,
/// which is in a block.
unsafe fn abort(ctx: *const TaskContext) {
    // SAFETY: as the caller promises.
    let (ctx, log, (heap, types)) = unsafe { (&*ctx, log_of(&*ctx), parts(&*ctx)) };
    // SAFETY: as the caller promises.
    unsafe { signals_of(ctx) }.fail(heap, types);
    match log.depth {
        0 | 1 => log.finish(ctx, heap, types),
        _ => log.undo_inner(ctx, heap, types),
    }
}

framed_fn!(
    /// `rt_tx_retry(ctx)`: see `crag_abi::RuntimeFn::TxRetry`.
    ///
    /// # Safety
    ///
    /// The caller is in a block.
    fn rt_tx_retry(ctx: *const TaskContext) {
        // SAFETY: as the caller promises.
        let (ctx, log, (heap, types)) = unsafe { (&*ctx, log_of(&*ctx), parts(&*ctx)) };
        // SAFETY: as the caller promises.
        let signals = unsafe { signals_of(ctx) };
        if log.attempts >= GIVE_UP_AFTER && log.around == 0 && due_after_block(ctx) {
            signals.conflict(0, false, heap, types);
            log.finish(ctx, heap, types);
            stop_if_due(ctx);
            return;
        }
        signals.conflict(log.around, true, heap, types);
        log.clear(ctx, heap, types);
        log.attempts += 1;
        if log.attempts >= ALONE_AFTER {
            enter_alone_once(log);
        } else {
            // Randomized exponential backoff, so that the attempts that
            // collided do not collide again.
            let spins = log.random(log.attempts.min(10) + 4);
            for _ in 0..spins {
                std::hint::spin_loop();
            }
        }
        log.start(ctx);
    }
);

/// Loom model (Plan §11.7.13): two transfers between two cells commit or
/// conflict, and a third transaction that reads both sees their total.
#[cfg(all(test, loom))]
mod loom_models {
    use super::*;
    use crate::sync::Arc;

    /// One attempt of a transfer of `amount` from `from` to `to`: whether
    /// it committed.
    fn transfer(from: &Cell, to: &Cell, amount: u64) -> bool {
        let mut log = TxLog {
            depth: 1,
            read_version: clock(),
            ..TxLog::default()
        };
        // SAFETY: the cells outlive the attempt.
        unsafe {
            let (Some(x), Some(y)) = (log.read(from), log.read(to)) else {
                return false;
            };
            log.write(from, [x[0] - amount, 0], 0);
            log.write(to, [y[0] + amount, 0], 0);
            log.store().is_some()
        }
    }

    #[test]
    fn loom_model_tx_commit() {
        crate::sync::model(|| {
            let a = Arc::new(Cell::new([10, 0]));
            let b = Arc::new(Cell::new([10, 0]));
            let one = {
                let (a, b) = (a.clone(), b.clone());
                loom::thread::spawn(move || transfer(&a, &b, 1))
            };
            let two = {
                let (a, b) = (a.clone(), b.clone());
                loom::thread::spawn(move || transfer(&b, &a, 2))
            };
            let mut log = TxLog {
                depth: 1,
                read_version: clock(),
                ..TxLog::default()
            };
            // The transfers may commit between the two reads.
            // SAFETY: the cells outlive the attempt.
            let x = unsafe { log.read(&*a) };
            loom::thread::yield_now();
            // SAFETY: as above.
            let y = unsafe { log.read(&*b) };
            if let (Some(x), Some(y)) = (x, y) {
                assert_eq!(x[0] + y[0], 20, "an inconsistent read");
            }
            let (one, two) = (one.join().unwrap(), two.join().unwrap());
            let (x, y) = (a.read().1[0], b.read().1[0]);
            let moved = i64::from(one) - 2 * i64::from(two);
            assert_eq!((x as i64, y as i64), (10 - moved, 10 + moved));
        });
    }
}
