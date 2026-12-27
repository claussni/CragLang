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

//! Entry points from generated code that run Rust on the system stack.

use std::sync::atomic::Ordering;

use crate::fiber::{TaskContext, Worker};
use crate::heap::Heap;
use crate::rc::Types;

/// Two words a runtime function returns, in `rax` and `rdx`: the words of
/// a string or bytes value, a result and an error number, or whatever the
/// function documents.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words(pub u64, pub u64);

/// Defines a runtime function with the C convention that generated code
/// calls on a fiber stack, whose body runs on the worker's system stack:
/// the function switches to it, keeping the fiber's stack pointer in a
/// callee-saved register, and calls the body there with the same
/// arguments, at most six words, the task context first. The body's
/// result is the function's. The body is `entry` of a module of the
/// function's name, which sees what the enclosing module sees.
///
/// Only generated code calls such a function, on a fiber stack, with the
/// fiber's task context; the function's own `# Safety` section names
/// what else its caller promises. Written with parentheses, so that
/// `rustfmt` formats the body.
macro_rules! system_stack_fn {
    (
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block
    ) => {
        $(#[$meta])*
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub(crate) unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? {
            std::arch::naked_asm!(
                "push rbx",
                "mov rbx, rsp",
                "mov rax, [rdi + {worker}]",
                "mov rsp, [rax]",
                "and rsp, -16",
                "call {entry}",
                "mov rsp, rbx",
                "pop rbx",
                "ret",
                worker = const std::mem::offset_of!($crate::fiber::TaskContext, worker),
                entry = sym $name::entry,
            )
        }

        #[doc(hidden)]
        mod $name {
            use super::*;

            pub(super) unsafe extern "C" fn entry($($arg: $ty),*) $(-> $ret)? $body
        }
    };
}

/// Defines a runtime function as `system_stack_fn!` does, whose body also
/// learns which frame called it: the context's `call_sp` has the stack
/// pointer at the function's entry, just below the calling frame's own, and
/// `call_fp` that frame's frame pointer. When the body sets the context's
/// `raise` word, the function traps instead of returning, as one of
/// `suspending_fn!` does.
macro_rules! framed_fn {
    (
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block
    ) => {
        $(#[$meta])*
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub(crate) unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? {
            std::arch::naked_asm!(
                "mov [rdi + {call_sp}], rsp",
                "mov [rdi + {call_fp}], rbp",
                "push rbx",
                "push r12",
                "mov r12, rdi",
                "mov rbx, rsp",
                "mov rax, [rdi + {worker}]",
                "mov rsp, [rax]",
                "and rsp, -16",
                "call {entry}",
                "mov rsp, rbx",
                "cmp qword ptr [r12 + {raise}], 0",
                "jne 5f",
                "pop r12",
                "pop rbx",
                "ret",
                // Trap: the kind is one less than the word.
                "5:",
                "mov rdi, r12",
                "mov rsi, [r12 + {raise}]",
                "dec rsi",
                "mov rdx, [r12 + {raise_position}]",
                "pop r12",
                "pop rbx",
                "jmp {trap}",
                call_sp = const std::mem::offset_of!($crate::fiber::TaskContext, call_sp),
                call_fp = const std::mem::offset_of!($crate::fiber::TaskContext, call_fp),
                worker = const std::mem::offset_of!($crate::fiber::TaskContext, worker),
                raise = const std::mem::offset_of!($crate::fiber::TaskContext, raise),
                raise_position = const std::mem::offset_of!($crate::fiber::TaskContext, raise_position),
                trap = sym $crate::unwind::rt_trap,
                entry = sym $name::entry,
            )
        }

        #[doc(hidden)]
        mod $name {
            use super::*;

            pub(super) unsafe extern "C" fn entry($($arg: $ty),*) $(-> $ret)? $body
        }
    };
}

/// Defines a runtime function that runs on the system stack, as
/// `system_stack_fn!` does, and may suspend the fiber: when its body has
/// called `sched::suspend`, the function leaves a switch frame on the
/// fiber stack and returns into the worker instead of to its caller. When
/// the fiber is woken and resumed, the switch frame continues it here, and
/// the function returns the two words the waker left in the context.
///
/// Either way, when the context's `raise` word is set, by the body or by
/// whoever woke the fiber, the function traps instead of returning: it
/// jumps to `rt_trap` with the stack as the call left it, as `rt_refuel`
/// does, so the call's stack map releases what the caller holds. That is
/// how a cancelled task stops at a suspension point (Plan §11.7.4).
macro_rules! suspending_fn {
    (
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block
    ) => {
        $(#[$meta])*
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub(crate) unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? {
            std::arch::naked_asm!(
                "mov [rdi + {call_sp}], rsp",
                "push rbx",
                "push r12",
                "mov r12, rdi",
                "mov rbx, rsp",
                "mov rax, [rdi + {worker}]",
                "mov rsp, [rax]",
                "and rsp, -16",
                "call {entry}",
                "mov rsp, rbx",
                "cmp qword ptr [r12 + {park}], 0",
                "jne 3f",
                "cmp qword ptr [r12 + {raise}], 0",
                "jne 5f",
                "pop r12",
                "pop rbx",
                "ret",
                // Suspend: a switch frame as `switch` leaves one, which
                // continues at 4, then back into the worker's `switch`.
                "3:",
                "lea rax, [rip + 4f]",
                "push rax",
                "push rbp",
                "push rbx",
                "push r12",
                "push r13",
                "push r14",
                "push r15",
                "mov [r12 + {saved_sp}], rsp",
                "mov rax, [r12 + {worker}]",
                "mov rsp, [rax]",
                "pop r15",
                "pop r14",
                "pop r13",
                "pop r12",
                "pop rbx",
                "pop rbp",
                "ret",
                // Woken: the switch restored the registers saved above.
                "4:",
                "cmp qword ptr [r12 + {raise}], 0",
                "jne 5f",
                "mov rax, [r12 + {wake0}]",
                "mov rdx, [r12 + {wake1}]",
                "pop r12",
                "pop rbx",
                "ret",
                // Trap: the kind is one less than the word.
                "5:",
                "mov rdi, r12",
                "mov rsi, [r12 + {raise}]",
                "dec rsi",
                "mov rdx, [r12 + {raise_position}]",
                "pop r12",
                "pop rbx",
                "jmp {trap}",
                worker = const std::mem::offset_of!($crate::fiber::TaskContext, worker),
                raise = const std::mem::offset_of!($crate::fiber::TaskContext, raise),
                raise_position = const std::mem::offset_of!($crate::fiber::TaskContext, raise_position),
                trap = sym $crate::unwind::rt_trap,
                call_sp = const std::mem::offset_of!($crate::fiber::TaskContext, call_sp),
                park = const std::mem::offset_of!($crate::fiber::TaskContext, park),
                saved_sp = const std::mem::offset_of!($crate::fiber::TaskContext, saved_sp),
                wake0 = const std::mem::offset_of!($crate::fiber::TaskContext, wake_words),
                wake1 = const std::mem::offset_of!($crate::fiber::TaskContext, wake_words) + 8,
                entry = sym $name::entry,
            )
        }

        #[doc(hidden)]
        mod $name {
            use super::*;

            pub(super) unsafe extern "C" fn entry($($arg: $ty),*) $(-> $ret)? $body
        }
    };
}

/// The heap and the type descriptors of the worker running the fiber of
/// `ctx`, for the body of a runtime function.
///
/// # Safety
///
/// Called on the system stack by a function `system_stack_fn!` defined,
/// while a worker runs the fiber of `ctx`. Nothing else uses the heap
/// until the function returns.
pub(crate) unsafe fn worker_of<'a>(ctx: *const TaskContext) -> (&'a mut Heap, &'a Types) {
    // SAFETY: `Worker::resume` stored the worker in the context.
    unsafe {
        let worker: *mut Worker = (*ctx).worker.load(Ordering::Relaxed);
        Worker::heap_and_types(worker)
    }
}
