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

//! The lowered IR the facade accepts: the M0 subset.
//!
//! A function is a list of blocks over virtual registers. Registers are not
//! in SSA form: any block may assign any register, and the facade builds SSA.
//! Every register holds one machine word.

use crag_abi::{FuncId, HandlerKind, NativeSymbol, RuntimeFn, SlotKey, TrapKind};

/// A virtual register. Registers `0..params` hold the parameters on entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VReg(pub u32);

/// Where a call of another Crag function goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallTarget {
    /// Straight to the function's entry, which the loader patches in.
    Direct(FuncId),
    /// To the entry the function's slot holds when the call is made, so
    /// that replacing the function reaches the call (Implementation Plan
    /// §11.6.4).
    Slot(SlotKey),
}

impl From<FuncId> for CallTarget {
    fn from(func: FuncId) -> CallTarget {
        CallTarget::Direct(func)
    }
}

/// Index into `LirFunction::blocks`. Block 0 is where execution starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

/// Wrapping 64-bit arithmetic and bit operations. Overflow checks are
/// explicit operations in MIR and arrive here as [`Inst::Overflow`],
/// compares and branches. The `F` operations treat the words as the bits
/// of `f64`s and follow IEEE 754.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    /// Division and remainder, which must not see a zero divisor or, signed,
    /// the least value divided by -1.
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Shl,
    /// Shifts right, copying the sign bit or shifting in zeros.
    SShr,
    UShr,
    FAdd,
    FSub,
    FMul,
    FDiv,
}

/// 64-bit comparisons: signed, unsigned, and of `f64` bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    ULt,
    ULe,
    UGt,
    UGe,
    FEq,
    FNe,
    FLt,
    FLe,
    FGt,
    FGe,
}

/// The operations whose 64-bit overflow [`Inst::Overflow`] tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowOp {
    SAdd,
    UAdd,
    SSub,
    USub,
    SMul,
    UMul,
}

/// Operations of one word: conversions between integers and `f64` bits,
/// and the rounding of `f64` bits to whole numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// A signed or an unsigned integer as an `f64`.
    SIntToFloat,
    UIntToFloat,
    /// An `f64` toward zero as a signed integer, saturating; the caller
    /// checks the range first.
    FloatToSInt,
    FloatFloor,
    FloatCeil,
    FloatTrunc,
}

#[derive(Clone, Debug)]
pub enum Inst {
    /// `dst` becomes the operation applied to `src`.
    Un {
        op: UnOp,
        dst: VReg,
        src: VReg,
    },
    Const {
        dst: VReg,
        value: i64,
    },
    /// `dst` becomes `src`.
    Move {
        dst: VReg,
        src: VReg,
    },
    Bin {
        op: BinOp,
        dst: VReg,
        a: VReg,
        b: VReg,
    },
    /// `dst` becomes 1 if the comparison holds, else 0.
    Cmp {
        cond: Cond,
        dst: VReg,
        a: VReg,
        b: VReg,
    },
    /// `dst` becomes 1 if the operation overflows 64 bits, else 0.
    Overflow {
        op: OverflowOp,
        dst: VReg,
        a: VReg,
        b: VReg,
    },
    /// `dst` becomes `a` if `cond` is not zero, else `b`.
    Select {
        dst: VReg,
        cond: VReg,
        a: VReg,
        b: VReg,
    },
    /// A normal call. `dsts` receive the results, at most two.
    Call {
        func: CallTarget,
        args: Vec<VReg>,
        dsts: Vec<VReg>,
    },
    /// `dst` becomes the address of a function with `params` parameters
    /// and `returns` results, for calls through a register: through a
    /// slot, the entry the slot holds now.
    FuncAddr {
        dst: VReg,
        func: CallTarget,
        params: u32,
        returns: u32,
    },
    /// A call of the function whose address `callee` holds, with the Crag
    /// calling convention; `dsts` receive the results, at most two.
    CallIndirect {
        callee: VReg,
        args: Vec<VReg>,
        dsts: Vec<VReg>,
    },
    /// A call, as `Call`, that continues at a handler instead when the
    /// code it called leaves a transaction's attempt with `rt_tx_throw`, or
    /// traps, by the kind of each. A handler sees the registers as they
    /// were before the call.
    TryCall {
        func: CallTarget,
        args: Vec<VReg>,
        dsts: Vec<VReg>,
        handlers: Vec<(HandlerKind, BlockId)>,
    },
    /// A call, as `CallIndirect`, with handlers, as `TryCall` has.
    TryCallIndirect {
        callee: VReg,
        args: Vec<VReg>,
        dsts: Vec<VReg>,
        handlers: Vec<(HandlerKind, BlockId)>,
    },
    /// A call of a runtime function with the C calling convention. The task
    /// context goes first, before `args`; `dsts` receive the results, at
    /// most two.
    CallRuntime {
        func: RuntimeFn,
        args: Vec<VReg>,
        dsts: Vec<VReg>,
    },
    /// `dst` becomes the address of the task context.
    Context {
        dst: VReg,
    },
    /// `dst` becomes the address of the cell of a module-level value
    /// (`crag_abi::CELL_SIZE`), named by the slot key of the code that
    /// computes it.
    CellAddr {
        dst: VReg,
        cell: SlotKey,
    },
    /// `dst` becomes the address of the function's static data `data`,
    /// aligned to 16 bytes, which stays where it is while the code is
    /// loaded.
    DataAddr {
        dst: VReg,
        data: u32,
    },
    /// `dst` becomes the address of the C function `natives[native]`, or,
    /// with `library`, of its `crag_abi::NativeLibrary`.
    NativeAddr {
        dst: VReg,
        native: u32,
        library: bool,
    },
    /// Reads the word at `addr + offset`.
    Load {
        dst: VReg,
        addr: VReg,
        offset: i32,
    },
    /// Reads the word at `addr + offset`, which need not be aligned: in a
    /// value a collection stores in fewer bytes than its words.
    LoadUnaligned {
        dst: VReg,
        addr: VReg,
        offset: i32,
    },
    /// Writes `src` to the word at `addr + offset`.
    Store {
        src: VReg,
        addr: VReg,
        offset: i32,
    },
    /// Adds `value` to the word at `addr + offset` atomically, with
    /// sequentially consistent ordering; `dst` becomes the word before.
    AtomicAdd {
        dst: VReg,
        addr: VReg,
        offset: i32,
        value: VReg,
    },
    /// Allocates `size` bytes on the side stack and puts their address in
    /// `dst`. The address stays valid when the machine stack moves. The
    /// function frees everything it pushed when it returns or tail-calls, so
    /// the address must not be passed to a tail call or returned.
    SidePush {
        dst: VReg,
        size: u32,
        align: u32,
    },
    /// Hands the reference in `reg` over to the runtime (`RuntimeFn::Leave`)
    /// where the code is about to be left. The stack map of the call lists
    /// the slot of `reg` alone.
    Leave {
        reg: VReg,
    },
    /// Reads `reg` and does nothing: a tracked register is alive up to here.
    Keep {
        reg: VReg,
    },
    /// The stack check without a frame: a point where the runtime may stop
    /// the fiber. Producers place one on every loop back-edge.
    Poll,
    /// The start of a statement (Implementation Plan §11.8.6): while the
    /// first word of the cell `crag_abi::step_cell(func, step)` is not
    /// zero, the code copies `values` to its frame and calls `rt_step` with
    /// them, and how many inlined calls deep the step is. Metered code
    /// has no steps.
    Step {
        func: FuncId,
        step: u32,
        values: Vec<VReg>,
        inlined: u32,
    },
    /// The code from here on, until the next mark, is that of an inlined
    /// call, by its number from one in `CodeObject::inlined`, or the
    /// function's own, with zero (Implementation Plan §11.10.1). The code
    /// object's `inlined_at` tells where it lies.
    Inlined(u32),
}

impl Inst {
    /// The registers it reads.
    pub fn reads(&self) -> Vec<VReg> {
        match self {
            Inst::Move { src, .. } | Inst::Un { src, .. } => vec![*src],
            Inst::Bin { a, b, .. } | Inst::Cmp { a, b, .. } | Inst::Overflow { a, b, .. } => {
                vec![*a, *b]
            }
            Inst::Select { cond, a, b, .. } => vec![*cond, *a, *b],
            Inst::Call { args, .. }
            | Inst::TryCall { args, .. }
            | Inst::CallRuntime { args, .. } => args.clone(),
            Inst::CallIndirect { callee, args, .. }
            | Inst::TryCallIndirect { callee, args, .. } => {
                args.iter().copied().chain([*callee]).collect()
            }
            Inst::Load { addr, .. } | Inst::LoadUnaligned { addr, .. } => vec![*addr],
            Inst::Leave { reg } | Inst::Keep { reg } => vec![*reg],
            Inst::Store { src, addr, .. } => vec![*src, *addr],
            Inst::AtomicAdd { addr, value, .. } => vec![*addr, *value],
            Inst::Step { values, .. } => values.clone(),
            Inst::Const { .. }
            | Inst::FuncAddr { .. }
            | Inst::Context { .. }
            | Inst::CellAddr { .. }
            | Inst::DataAddr { .. }
            | Inst::NativeAddr { .. }
            | Inst::SidePush { .. }
            | Inst::Poll
            | Inst::Inlined(_) => Vec::new(),
        }
    }

    /// The registers it assigns.
    pub fn writes(&self) -> &[VReg] {
        match self {
            Inst::Un { dst, .. }
            | Inst::Const { dst, .. }
            | Inst::Move { dst, .. }
            | Inst::Bin { dst, .. }
            | Inst::Cmp { dst, .. }
            | Inst::Overflow { dst, .. }
            | Inst::Select { dst, .. }
            | Inst::FuncAddr { dst, .. }
            | Inst::Context { dst }
            | Inst::CellAddr { dst, .. }
            | Inst::DataAddr { dst, .. }
            | Inst::NativeAddr { dst, .. }
            | Inst::Load { dst, .. }
            | Inst::LoadUnaligned { dst, .. }
            | Inst::AtomicAdd { dst, .. }
            | Inst::SidePush { dst, .. } => std::slice::from_ref(dst),
            Inst::Call { dsts, .. }
            | Inst::CallIndirect { dsts, .. }
            | Inst::TryCall { dsts, .. }
            | Inst::TryCallIndirect { dsts, .. }
            | Inst::CallRuntime { dsts, .. } => dsts,
            Inst::Store { .. }
            | Inst::Leave { .. }
            | Inst::Keep { .. }
            | Inst::Poll
            | Inst::Step { .. }
            | Inst::Inlined(_) => &[],
        }
    }

    /// Where the code goes on when the code it calls is left.
    pub(crate) fn handlers(&self) -> &[(HandlerKind, BlockId)] {
        match self {
            Inst::TryCall { handlers, .. } | Inst::TryCallIndirect { handlers, .. } => handlers,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug)]
pub enum Term {
    Jump(BlockId),
    /// Goes to `then` if `cond` is not zero.
    Branch {
        cond: VReg,
        then: BlockId,
        otherwise: BlockId,
    },
    Return(Vec<VReg>),
    /// A guaranteed tail call: the callee replaces this frame. The callee
    /// must return as many values as this function.
    TailCall {
        func: CallTarget,
        args: Vec<VReg>,
    },
    /// A tail call of the function whose address `callee` holds.
    TailCallIndirect {
        callee: VReg,
        args: Vec<VReg>,
    },
    /// Calls `rt_trap`, which does not return, with the source position
    /// of what trapped, if known.
    Trap {
        kind: TrapKind,
        position: Option<u32>,
    },
    /// Calls `rt_trap_rethrow`, which raises the trap a handler took again.
    Rethrow,
    /// Calls `rt_trap`, as `Trap` does, with a position word whose upper
    /// half names a detail of the code object.
    Raise {
        kind: TrapKind,
        position: u64,
    },
    /// A trap that a handler of this function takes (Specification
    /// §8.3.1): records it with `rt_trap_catch` and goes on at `handler`.
    /// The position word's upper half may name a detail.
    Caught {
        kind: TrapKind,
        position: u64,
        handler: BlockId,
    },
}

impl Term {
    /// The registers it reads.
    pub fn reads(&self) -> Vec<VReg> {
        match self {
            Term::Branch { cond, .. } => vec![*cond],
            Term::Return(values) => values.clone(),
            Term::TailCall { args, .. } => args.clone(),
            Term::TailCallIndirect { callee, args } => {
                args.iter().copied().chain([*callee]).collect()
            }
            Term::Jump(_)
            | Term::Trap { .. }
            | Term::Rethrow
            | Term::Raise { .. }
            | Term::Caught { .. } => Vec::new(),
        }
    }

    /// The blocks it may go on at.
    pub(crate) fn targets(&self) -> Vec<BlockId> {
        match self {
            Term::Jump(b) | Term::Caught { handler: b, .. } => vec![*b],
            Term::Branch {
                then, otherwise, ..
            } => vec![*then, *otherwise],
            Term::Return(_)
            | Term::TailCall { .. }
            | Term::TailCallIndirect { .. }
            | Term::Trap { .. }
            | Term::Rethrow
            | Term::Raise { .. } => Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    pub insts: Vec<Inst>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub struct LirFunction {
    /// Number of parameters, not counting the implicit task context.
    pub params: u32,
    /// Number of results, at most two (Compiler Architecture §11).
    pub returns: u32,
    /// Number of virtual registers, parameters included.
    pub vregs: u32,
    /// Registers holding owned values the runtime must be able to find while
    /// the function is suspended at a call: the unwinder drops them, the
    /// debugger shows them, hot reload checks them (Compiler Architecture
    /// §10). Each owns a reference of its own while it is alive, also when
    /// others hold the same box, and at every call the live ones are in
    /// stack slots listed in the code object's stack maps. The slots lie in
    /// the order of the registers' numbers, which producers give in the order
    /// in which the values are created (Specification §13.1).
    pub tracked: Vec<VReg>,
    pub blocks: Vec<Block>,
    /// Bytes the code reads, such as the buffers of long string literals:
    /// placed after the code, in the code object.
    pub data: Vec<Vec<u8>>,
    /// The C functions the code calls.
    pub natives: Vec<NativeSymbol>,
}

impl LirFunction {
    /// The tracked registers that the stack maps of the checks at the entry
    /// list, what the code gives up when it is stopped there, and the
    /// registers that they were copied from before.
    pub fn held_at_entry(&self) -> Vec<VReg> {
        let homes = crate::homes::Homes::of(self);
        let mut held = homes.at_checks();
        for inst in self.blocks[0].insts[..homes.lead()].iter().rev() {
            match inst {
                Inst::Move { dst, src } if held.contains(dst) => held.push(*src),
                Inst::Select { dst, a, b, .. } if held.contains(dst) => held.extend([*a, *b]),
                _ => {}
            }
        }
        held
    }

    /// Checks the structural rules the lowering relies on.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.returns > 2 {
            return Err(format!(
                "{} results, at most 2 fit in registers",
                self.returns
            ));
        }
        if self.params > self.vregs {
            return Err("fewer registers than parameters".into());
        }
        if self.blocks.is_empty() {
            return Err("no blocks".into());
        }
        let reg = |r: &VReg| {
            if r.0 < self.vregs {
                Ok(())
            } else {
                Err(format!("register {} out of range", r.0))
            }
        };
        let block = |b: &BlockId| {
            if (b.0 as usize) < self.blocks.len() {
                Ok(())
            } else {
                Err(format!("block {} out of range", b.0))
            }
        };
        self.tracked.iter().try_for_each(reg)?;
        for b in &self.blocks {
            for inst in &b.insts {
                inst.reads().iter().try_for_each(reg)?;
                inst.writes().iter().try_for_each(reg)?;
                inst.handlers().iter().try_for_each(|(_, h)| block(h))?;
                match inst {
                    Inst::NativeAddr { native, .. } if *native as usize >= self.natives.len() => {
                        return Err(format!("C function {native} out of range"));
                    }
                    Inst::DataAddr { data, .. } if *data as usize >= self.data.len() => {
                        return Err(format!("static data {data} out of range"));
                    }
                    Inst::Step { step, .. } if *step & crag_abi::STEP_CELL != 0 => {
                        return Err(format!("step {step} out of range"));
                    }
                    Inst::CallRuntime { dsts, .. } if dsts.len() > 2 => {
                        return Err("a runtime call with more than 2 results".into());
                    }
                    Inst::Call { dsts, .. }
                    | Inst::CallIndirect { dsts, .. }
                    | Inst::TryCall { dsts, .. }
                    | Inst::TryCallIndirect { dsts, .. }
                        if dsts.len() > 2 =>
                    {
                        return Err("a call with more than 2 results".into());
                    }
                    Inst::FuncAddr { returns, .. } if *returns > 2 => {
                        return Err("a function with more than 2 results".into());
                    }
                    Inst::SidePush { align, .. } if !align.is_power_of_two() || *align > 4096 => {
                        return Err(format!("side-stack alignment {align}"));
                    }
                    _ => {}
                }
            }
            b.term.reads().iter().try_for_each(reg)?;
            b.term.targets().iter().try_for_each(block)?;
            if let Term::Return(values) = &b.term
                && values.len() != self.returns as usize
            {
                return Err(format!(
                    "return of {} values in a function with {} results",
                    values.len(),
                    self.returns
                ));
            }
        }
        Ok(())
    }

    /// Whether the function allocates on the side stack.
    pub(crate) fn uses_side_stack(&self) -> bool {
        self.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| matches!(i, Inst::SidePush { .. }))
    }

    /// The most arguments any tail call passes, if there is one.
    pub(crate) fn max_tail_call_args(&self) -> Option<u32> {
        self.blocks
            .iter()
            .filter_map(|b| match &b.term {
                Term::TailCall { args, .. } | Term::TailCallIndirect { args, .. } => {
                    Some(args.len() as u32)
                }
                _ => None,
            })
            .max()
    }
}
