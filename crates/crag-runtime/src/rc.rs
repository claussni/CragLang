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

//! Reference counting (Plan §11.4.12).
//!
//! Generated code retains and releases inline (see `crag_abi`). When a
//! release takes a count to zero it calls `rt_release`, which frees the box
//! and releases its fields, using the descriptor of its type.
//!
//! Freeing does not recurse: a box whose count reaches zero while another
//! is freed goes on a list of boxes to free, linked through their count
//! words, which no one reads once the count is zero. A long chain of boxes
//! is therefore freed in a loop, with no stack to overflow and no memory to
//! allocate.
//!
//! A box of a type with a dispose handler is not freed when its count
//! first reaches zero: it gets a count of one again and goes on the fiber's
//! queue of disposals, which generated code drains, running each handler
//! (Implementation Plan §11.6.11; see `dispose`). The runtime never runs
//! Crag code.

use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use crag_abi::{
    BUFFER_HEADER, COUNT_OFFSET, CountedField, ElementLayout, REF_DISPOSES, STATIC_COUNT,
    TYPE_INDEX_OFFSET, TypeDescriptor, member_box_field,
};

use crate::die;
use crate::dropped::Signal;
use crate::fiber::TaskContext;
use crate::heap::Heap;
use crate::system::worker_of;
use crate::{list, map};

/// The descriptors of an image's types, indexed by type index.
#[derive(Debug, Default)]
pub struct Types {
    descriptors: Vec<Option<TypeDescriptor>>,
}

impl Types {
    pub fn new(descriptors: impl IntoIterator<Item = (u32, TypeDescriptor)>) -> Types {
        let mut types = Types::default();
        for (index, descriptor) in descriptors {
            let index = index as usize;
            if types.descriptors.len() <= index {
                types.descriptors.resize(index + 1, None);
            }
            types.descriptors[index] = Some(descriptor);
        }
        types
    }

    /// The descriptor of a type, or the one received code gave it when
    /// these have none (Plan §11.10.9).
    pub fn get(&self, index: u32) -> Option<&TypeDescriptor> {
        match self.get_own(index) {
            Some(descriptor) => Some(descriptor),
            None => crate::transport::received_type(index),
        }
    }

    /// The descriptor of a type, if these have it.
    pub fn get_own(&self, index: u32) -> Option<&TypeDescriptor> {
        self.descriptors.get(index as usize)?.as_ref()
    }

    /// How a cell holds a value of the elements of list type `list`, which
    /// a lazy value, a stream, a hub or a signal gives for the layout of
    /// its values.
    pub(crate) fn cell_of(&self, list: u64) -> &ElementLayout {
        match u32::try_from(list).ok().and_then(|i| self.get(i)) {
            Some(TypeDescriptor::List { cell, .. }) => cell,
            _ => die(&format!("values of type {list}, which is not a list type")),
        }
    }

    /// How a ref cell holds a value of the elements of list type `list`,
    /// which a ref gives for the layout of its values, marked with
    /// `REF_DISPOSES` or not.
    pub(crate) fn ref_cell_of(&self, list: u64) -> &ElementLayout {
        match u32::try_from(list & !REF_DISPOSES)
            .ok()
            .and_then(|i| self.get(i))
        {
            Some(TypeDescriptor::List { ref_cell, .. }) => ref_cell,
            _ => die(&format!("values of type {list}, which is not a list type")),
        }
    }

    /// The descriptor of the box at `ptr`, which must have one.
    ///
    /// # Safety
    ///
    /// `ptr` points at a live box.
    pub(crate) unsafe fn of(&self, ptr: *mut u8) -> &TypeDescriptor {
        // SAFETY: as the caller promises.
        let index = unsafe { header(ptr) } as u32;
        match self.get(index) {
            Some(descriptor) => descriptor,
            None => die(&format!("a box of type {index}, which has no descriptor")),
        }
    }
}

/// The type index word of the box at `ptr`: the index, and in its upper
/// half the kind of a collection's node.
///
/// # Safety
///
/// `ptr` points at a live box.
pub(crate) unsafe fn header(ptr: *mut u8) -> u64 {
    // SAFETY: as the caller promises.
    unsafe { ptr.offset(TYPE_INDEX_OFFSET as isize).cast::<u64>().read() }
}

/// The count of the box at `ptr`.
///
/// # Safety
///
/// `ptr` points at a live box.
unsafe fn count<'a>(ptr: *mut u8) -> &'a AtomicU64 {
    // SAFETY: as the caller promises; the count is an aligned word.
    unsafe { &*ptr.offset(COUNT_OFFSET as isize).cast::<AtomicU64>() }
}

/// Adds a reference to a box, unless it is static.
///
/// # Safety
///
/// The caller holds a reference to the box at `ptr`.
pub(crate) unsafe fn retain(ptr: *mut u8) {
    // SAFETY: as the caller promises.
    let count = unsafe { count(ptr) };
    if count.load(Ordering::Relaxed) & STATIC_COUNT == 0 {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Whether a box is static or on the side stack, and so not counted.
///
/// # Safety
///
/// `ptr` points at a live box.
pub(crate) unsafe fn is_static(ptr: *mut u8) -> bool {
    // SAFETY: as the caller promises.
    unsafe { count(ptr).load(Ordering::Relaxed) & STATIC_COUNT != 0 }
}

/// Gives up a reference to a box; whether it was the last. A static box is
/// not counted.
///
/// # Safety
///
/// The caller owns a reference to the box at `ptr`.
unsafe fn release(ptr: *mut u8) -> bool {
    // SAFETY: as the caller promises.
    let count = unsafe { count(ptr) };
    if count.load(Ordering::Relaxed) & STATIC_COUNT != 0 {
        return false;
    }
    if count.fetch_sub(1, Ordering::Release) != 1 {
        return false;
    }
    // What other threads did with the box before they released it happens
    // before it is freed.
    fence(Ordering::Acquire);
    true
}

/// Gives up a reference to a box, and frees it with the last.
///
/// # Safety
///
/// As for [`release_box`], once the reference given up was the last.
pub(crate) unsafe fn drop_box(heap: &mut Heap, types: &Types, ptr: *mut u8) {
    // SAFETY: as the caller promises.
    unsafe {
        if release(ptr) {
            release_box(heap, types, ptr);
        }
    }
}

/// Whether the caller's reference to a box is its only one, so the box may
/// change in place. A static box is never unique.
///
/// # Safety
///
/// The caller owns a reference to the box at `ptr`.
pub(crate) unsafe fn is_unique(ptr: *mut u8) -> bool {
    // SAFETY: as the caller promises. Acquire, so that what other threads
    // did with the box before they released it happens before the change.
    unsafe { count(ptr).load(Ordering::Acquire) == 1 }
}

/// Calls `f` with each box the counted fields at `base` hold. A box field
/// may hold none: it is null, the environment of a function value without
/// one, or has its lowest bit set, the first word of an inline string.
///
/// # Safety
///
/// `base` points at words that hold what `fields` says.
pub(crate) unsafe fn boxes_in(base: *mut u8, fields: &[CountedField], mut f: impl FnMut(*mut u8)) {
    for field in fields {
        // SAFETY: as the caller promises.
        unsafe {
            match field {
                CountedField::Box(offset) => {
                    let ptr = base.add(*offset as usize).cast::<*mut u8>().read();
                    if holds_box(ptr) {
                        f(ptr);
                    }
                }
                CountedField::Union { offset, boxed } => {
                    let at = base.add(*offset as usize).cast::<u64>();
                    if boxed.binary_search(&(at.read() as u32)).is_ok() {
                        f(at.add(1).cast::<*mut u8>().read());
                    }
                }
                CountedField::Guarded { offset, guards } => {
                    let end = guards.iter().map(|g| g.end()).max().unwrap_or(0);
                    let bytes = std::slice::from_raw_parts(base, end as usize);
                    if guards.iter().all(|g| g.holds(bytes)) {
                        let ptr = base
                            .add(*offset as usize)
                            .cast::<*mut u8>()
                            .read_unaligned();
                        if holds_box(ptr) {
                            f(ptr);
                        }
                    }
                }
                CountedField::Ext(_)
                | CountedField::Lazy(_)
                | CountedField::Stream(_)
                | CountedField::Hub(_)
                | CountedField::Socket(_) => {}
            }
        }
    }
}

/// Whether a word of a box field points at a box: it is not null and its
/// lowest bit is clear.
pub(crate) fn holds_box(ptr: *mut u8) -> bool {
    !ptr.is_null() && ptr as usize & 1 == 0
}

/// Adds a reference to each box a value of `layout` at `base` holds.
///
/// # Safety
///
/// The caller holds the value at `base`.
pub(crate) unsafe fn retain_value(base: *mut u8, layout: &ElementLayout) {
    // SAFETY: as the caller promises.
    unsafe { boxes_in(base, &layout.counted, |b| retain(b)) }
}

/// Gives up the references a value of `layout` at `base` holds.
///
/// # Safety
///
/// The caller owns the value at `base`, which it does not use again.
pub(crate) unsafe fn release_value(
    heap: &mut Heap,
    types: &Types,
    base: *mut u8,
    layout: &ElementLayout,
) {
    // SAFETY: as the caller promises.
    unsafe { boxes_in(base, &layout.counted, |b| drop_box(heap, types, b)) }
}

/// Frees a box whose count has reached zero, and releases its fields,
/// freeing those whose counts reach zero in turn.
///
/// # Safety
///
/// The count of the box at `ptr` has just reached zero, so nothing else
/// refers to it. Every box it reaches was allocated with a type index that
/// `types` describes, and its fields hold what the descriptor says.
pub unsafe fn release_box(heap: &mut Heap, types: &Types, ptr: *mut u8) {
    // SAFETY: as the caller promises.
    unsafe {
        let mut pending = start_chain(ptr);
        free_chain(heap, types, &mut pending, usize::MAX, &mut |heap, ptr| {
            heap.queue_disposal(ptr)
        });
    }
}

/// The list of boxes to free, holding the box at `ptr` alone.
///
/// # Safety
///
/// The count of the box at `ptr` has just reached zero.
pub(crate) unsafe fn start_chain(ptr: *mut u8) -> *mut u8 {
    // SAFETY: as the caller promises, the count word is free to hold the
    // link to the next box.
    unsafe { ptr.cast::<*mut u8>().write(null_mut()) };
    ptr
}

/// Frees up to `budget` boxes from the list at `pending`, with what they
/// release in turn, and leaves the rest there, null once all are freed. A
/// box whose dispose handler has yet to run gets a count of one again and
/// goes to `dispose`, which takes that reference.
///
/// # Safety
///
/// As for [`release_box`], for every box on the list.
pub(crate) unsafe fn free_chain(
    heap: &mut Heap,
    types: &Types,
    pending: &mut *mut u8,
    budget: usize,
    dispose: &mut dyn FnMut(&mut Heap, *mut u8),
) {
    let link = |ptr: *mut u8| ptr.cast::<*mut u8>();
    let mut freed = 0;
    // SAFETY: as the caller promises. A box on the list is dead, so its
    // count word is free to hold the link to the next.
    unsafe {
        while !pending.is_null() && freed < budget {
            freed += 1;
            let ptr = *pending;
            *pending = link(ptr).read();
            if header(ptr) == BUFFER_HEADER {
                // A buffer of a string or bytes holds no references.
                heap.free(ptr);
                continue;
            }
            let kind = (header(ptr) >> 32) as u32;
            let mut dead = |child: *mut u8| {
                if release(child) {
                    link(child).write(*pending);
                    *pending = child;
                }
            };
            if let Some(at) = member_box_field(header(ptr)) {
                // A member box of a union holds the member's words.
                boxes_in(ptr, &[CountedField::Box(at)], &mut dead);
                heap.free(ptr);
                continue;
            }
            match types.of(ptr) {
                // Its handler has yet to run, and takes the reference.
                TypeDescriptor::Record { .. } if disposes(types, ptr) => {
                    count(ptr).store(1, Ordering::Relaxed);
                    dispose(heap, ptr);
                    continue;
                }
                TypeDescriptor::Record { counted, .. } => {
                    boxes_in(ptr, counted, &mut dead);
                    for field in counted {
                        match field {
                            CountedField::Ext(at) => {
                                crate::ext::free(ptr.add(*at as usize).cast::<u64>().read())
                            }
                            CountedField::Lazy(at) => crate::lazy::free(
                                ptr.add(*at as usize).cast::<u64>().read(),
                                heap,
                                types,
                            ),
                            CountedField::Stream(at) => crate::stream::dispose(
                                ptr.add(*at as usize).cast::<u64>().read(),
                                heap,
                                types,
                            ),
                            CountedField::Socket(at) => {
                                crate::net::close(ptr.add(*at as usize).cast::<u64>().read())
                            }
                            CountedField::Hub(at) => crate::stream::drop_hub(
                                ptr.add(*at as usize).cast::<u64>().read(),
                                heap,
                                types,
                            ),
                            _ => {}
                        }
                    }
                }
                TypeDescriptor::List { element, .. } => {
                    list::boxes_of(ptr, kind, element, &mut dead)
                }
                TypeDescriptor::Map { key, value, .. } => {
                    map::boxes_of(ptr, kind, key, value, &mut dead)
                }
            }
            heap.free(ptr);
        }
    }
}

system_stack_fn!(
    /// `rt_release(ctx, ptr)`: see `crag_abi::RuntimeFn::Release`.
    ///
    /// # Safety
    ///
    /// Generated code has just taken the box's count to zero.
    fn rt_release(ctx: *const TaskContext, ptr: *mut u8) -> u64 {
        // SAFETY: as the caller promises.
        unsafe {
            let (heap, types) = worker_of(ctx);
            release_box(heap, types, ptr);
            waiting(&*ctx, heap)
        }
    }
);

/// How many boxes wait whose dispose handlers the code that dropped them can
/// run now: none in an `atomic` block or update closure (`dropped`).
///
/// # Safety
///
/// Called for the fiber of `ctx` while its worker, whose heap it is, runs it.
pub(crate) unsafe fn waiting(ctx: &TaskContext, heap: &Heap) -> u64 {
    match heap.disposals() {
        0 => 0,
        // SAFETY: as the caller promises.
        _ if unsafe { &*ctx.fiber.load(Ordering::Relaxed) }
            .dropped
            .in_block() =>
        {
            0
        }
        n => n as u64,
    }
}

/// Two words of a runtime function's result, in its two result registers.
#[repr(C)]
pub struct Disposal {
    pub(crate) ptr: *mut u8,
    pub(crate) code: u64,
}

impl Disposal {
    pub(crate) const NONE: Disposal = Disposal {
        ptr: null_mut(),
        code: 0,
    };

    /// The delivery of a signal, whose code takes the reference.
    pub(crate) fn signal(signal: Signal) -> Disposal {
        Disposal {
            ptr: signal.words[0] as *mut u8,
            code: signal.code,
        }
    }

    /// Whether no handler is to run.
    pub(crate) fn is_none(&self) -> bool {
        self.code == 0
    }
}

/// The next box whose handler must run and its dispose code, which takes
/// the queue's reference, with the box's word of the code cleared; or null
/// and zero.
///
/// # Safety
///
/// Every box queued is live, with the reference the queue holds.
pub unsafe fn next_disposal(heap: &mut Heap, types: &Types) -> Disposal {
    let Some(ptr) = heap.next_disposal() else {
        return Disposal::NONE;
    };
    // SAFETY: as the caller promises.
    let code = unsafe { take_dispose_code(types, ptr) };
    Disposal { ptr, code }
}

/// Whether a box has a dispose handler of its own that has yet to run.
///
/// # Safety
///
/// The box at `ptr` is live.
pub(crate) unsafe fn disposes(types: &Types, ptr: *mut u8) -> bool {
    // SAFETY: as the caller promises.
    unsafe {
        let header = header(ptr);
        if header == BUFFER_HEADER || member_box_field(header).is_some() {
            return false;
        }
        match types.of(ptr) {
            TypeDescriptor::Record {
                dispose: Some(at), ..
            } => ptr.add(*at as usize).cast::<u64>().read() != 0,
            _ => false,
        }
    }
}

/// The dispose code of a box whose handler is about to run, with the box's
/// word of it cleared, so that the box is freed when its count next
/// reaches zero.
///
/// # Safety
///
/// The box at `ptr` is live, of a type with a dispose word.
pub(crate) unsafe fn take_dispose_code(types: &Types, ptr: *mut u8) -> u64 {
    // SAFETY: as the caller promises.
    unsafe {
        let TypeDescriptor::Record {
            dispose: Some(at), ..
        } = types.of(ptr)
        else {
            die("a box queued for disposal whose type has no handler");
        };
        let word = ptr.add(*at as usize).cast::<u64>();
        let code = word.read();
        word.write(0);
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heap::alloc_box;

    fn record(counted: Vec<CountedField>) -> TypeDescriptor {
        TypeDescriptor::Record {
            counted,
            dispose: None,
        }
    }

    const NODE: u32 = 7;
    const PAIR: u32 = 9;

    fn types() -> Types {
        Types::new([
            (NODE, record(vec![CountedField::Box(16)])),
            (
                PAIR,
                record(vec![CountedField::Union {
                    offset: 16,
                    boxed: vec![NODE],
                }]),
            ),
        ])
    }

    /// A node holding `next`, or a static box when `next` is null.
    fn node(heap: &mut Heap, next: *mut u8) -> *mut u8 {
        let ptr = alloc_box(heap, 24, NODE.into());
        // SAFETY: the box has a field.
        unsafe { ptr.add(16).cast::<*mut u8>().write(next) };
        ptr
    }

    #[test]
    fn a_long_chain_is_freed_without_recursion() {
        let mut heap = Heap::new();
        let types = types();
        let mut end = [STATIC_COUNT, u64::from(NODE), 0];
        let mut head = end.as_mut_ptr().cast::<u8>();
        for _ in 0..1_000_000 {
            head = node(&mut heap, head);
        }
        assert!(heap.pages_in_use() > 100);
        // SAFETY: the head's only reference is ours.
        unsafe {
            assert!(release(head));
            release_box(&mut heap, &types, head);
        }
        assert_eq!(heap.pages_in_use(), 1);
        assert_eq!(heap.segments(), 1);
        assert_eq!(end[0], STATIC_COUNT);
    }

    #[test]
    fn shared_fields_stay_until_their_last_reference() {
        let mut heap = Heap::new();
        let types = types();
        let mut end = [STATIC_COUNT, u64::from(NODE), 0];
        let shared = node(&mut heap, end.as_mut_ptr().cast());
        let a = node(&mut heap, shared);
        let b = alloc_box(&mut heap, 32, PAIR.into());
        // A union holding something other than a box.
        let c = alloc_box(&mut heap, 32, PAIR.into());
        // SAFETY: the boxes are live while they are counted.
        unsafe {
            count(shared).store(2, Ordering::Relaxed);
            b.add(16).cast::<u64>().write(NODE.into());
            b.add(24).cast::<*mut u8>().write(shared);
            c.add(16).cast::<u64>().write(1);
            c.add(24).cast::<u64>().write(12345);
            assert!(release(a));
            release_box(&mut heap, &types, a);
            assert_eq!(count(shared).load(Ordering::Relaxed), 1);
            assert!(release(b));
            release_box(&mut heap, &types, b);
            assert!(release(c));
            release_box(&mut heap, &types, c);
        }
        // Each box went back to its page's free list, the last freed first.
        assert_eq!([heap.alloc(24), heap.alloc(24)], [shared, a]);
        assert_eq!([heap.alloc(32), heap.alloc(32)], [c, b]);
    }
}
