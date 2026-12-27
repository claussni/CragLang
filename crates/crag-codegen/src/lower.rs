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

//! Lowering from LIR to machine code through Cranelift. Cranelift types stay
//! inside this module.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crag_abi::{
    CELL_STATE_OFFSET, FRAME_BUDGET, FUEL_OFFSET, HandlerKind, InlinedRange, NO_POSITION,
    PROFILE_CALLS_OFFSET, PROFILE_LOOPS_OFFSET, RuntimeFn, SIDE_END_OFFSET, SIDE_PTR_OFFSET,
    STACK_LIMIT_OFFSET,
};
use cranelift_codegen::binemit::Reloc as ClifReloc;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Imm64;
use cranelift_codegen::ir::types::{F64, I64};
use cranelift_codegen::ir::{
    self, AbiParam, AtomicRmwOp, BlockArg, ExceptionTableData, ExceptionTableItem, ExceptionTag,
    ExtFuncData, ExternalName, FuncRef, Function, GlobalValue, GlobalValueData, InstBuilder,
    InstructionData, MemFlagsData, Opcode, Signature, SourceLoc, StackSlot, StackSlotData,
    StackSlotKind, TrapCode, UserExternalName, UserFuncName, UserStackMapEntry, Value,
};
use cranelift_codegen::isa::{self, CallConv, OwnedTargetIsa, TargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{Context, FinalizedMachExceptionHandler, FinalizedRelocTarget};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};

use crate::homes::Homes;
use crate::lir::{BinOp, CallTarget, Cond, Inst, LirFunction, OverflowOp, Term, UnOp, VReg};
use crate::{
    CallHandler, CodeObject, CodegenError, CodegenSettings, FuncId, OptLevel, Reloc, RelocKind,
    RelocTarget, SlotKey, StackCheck, StackMap,
};

/// Namespaces of the external names the lowering declares. A relocation's
/// target is recovered from the namespace and index.
const NS_FUNCTION: u32 = 0;
const NS_RUNTIME: u32 = 1;
const NS_LOCAL: u32 = 2;
/// A slot, by its place in `Imports::keys`, since a slot key does not fit
/// a name's index.
const NS_SLOT: u32 = 3;
/// A value's cell, by its place in `Imports::keys` as for slots.
const NS_CELL: u32 = 4;
/// Static data of the function, by its index.
const NS_DATA: u32 = 5;
/// A C function by its index in `natives`, times two, plus one for its
/// library.
const NS_NATIVE: u32 = 6;

/// A machine the facade can generate code for.
#[derive(Clone)]
pub struct Target {
    baseline: OwnedTargetIsa,
    speed: OwnedTargetIsa,
}

impl Target {
    fn isa(&self, opt: OptLevel) -> &dyn TargetIsa {
        match opt {
            OptLevel::None => &*self.baseline,
            OptLevel::Speed => &*self.speed,
        }
    }
}

#[derive(Debug)]
pub struct UnknownTarget(pub String);

impl std::fmt::Display for UnknownTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown target: {}", self.0)
    }
}

impl std::error::Error for UnknownTarget {}

/// Picks the instruction set and settings for a target triple such as
/// `x86_64-unknown-linux-gnu`.
pub fn target_for(triple: &str) -> Result<Target, UnknownTarget> {
    Ok(Target {
        baseline: build_isa(triple, "none")?,
        speed: build_isa(triple, "speed")?,
    })
}

/// The triple of the machine this process runs on: x86_64 Linux, the only
/// host the toolchain supports.
pub const HOST_TRIPLE: &str = "x86_64-unknown-linux-gnu";

/// The target of code generated for this process: the host's.
pub fn host_target() -> &'static Target {
    static HOST: OnceLock<Target> = OnceLock::new();
    HOST.get_or_init(|| target_for(HOST_TRIPLE).expect("the host is supported"))
}

fn build_isa(triple: &str, opt_level: &str) -> Result<OwnedTargetIsa, UnknownTarget> {
    let unknown = |why: String| UnknownTarget(format!("{triple}: {why}"));
    let mut flags = settings::builder();
    for (name, value) in [
        ("opt_level", opt_level),
        // The runtime walks and rewrites the frame-pointer chain when it
        // copies a stack, and tail calls require frame pointers.
        ("preserve_frame_pointers", "true"),
        // Calls load absolute addresses, so one relocation kind suffices.
        ("is_pic", "false"),
        // Unwinding uses our own tables, not the platform's.
        ("unwind_info", "false"),
    ] {
        flags.set(name, value).map_err(|e| unknown(e.to_string()))?;
    }
    let parsed: target_lexicon::Triple = triple.parse().map_err(|e| unknown(format!("{e}")))?;
    let isa = isa::lookup(parsed)
        .map_err(|e| unknown(e.to_string()))?
        .finish(settings::Flags::new(flags))
        .map_err(|e| unknown(e.to_string()))?;
    if isa.pointer_bytes() != 8 {
        return Err(unknown("only 64-bit targets are supported".into()));
    }
    Ok(isa)
}

/// Compiles one function. The result starts with a stack check: the margin
/// check when the frame fits the budget, otherwise a wrapper with the sized
/// check that tail-calls the body.
pub fn compile(lir: &LirFunction, settings: &CodegenSettings) -> Result<CodeObject, CodegenError> {
    lir.validate().map_err(CodegenError::InvalidLir)?;
    let isa = settings.target.isa(settings.opt);

    let (func, keys) = build_body(lir, isa, settings.metered, settings.profile);
    let body = run_backend(isa, func, &keys)?;
    let footprint = body.footprint(isa, tail_args_growth(lir));
    if footprint <= FRAME_BUDGET {
        let mut code = body.code;
        let mut relocs = body.relocs;
        let align = place_data(&mut code, &mut relocs, &body.data_relocs, &lir.data);
        let align = align.max(body.align);
        return Ok(CodeObject {
            code,
            align,
            entry: 0,
            relocs,
            footprint,
            stack_check: StackCheck::Margin,
            stack_maps: body.stack_maps,
            handlers: body.handlers,
            module: String::new(),
            origins: Vec::new(),
            inlined: Vec::new(),
            inlined_at: body.inlined_at,
            details: Vec::new(),
            natives: lir.natives.clone(),
        });
    }

    // The frame is too large to allocate unchecked. Put a wrapper in front
    // that checks for the whole footprint and then tail-calls the body. The
    // body keeps its own margin check: by then it always fits, and it still
    // serves as a stop point.
    let wrapper = run_backend(isa, build_wrapper(lir, isa, footprint), &[])?;
    let wrapper_footprint = wrapper.footprint(isa, 0);
    if wrapper_footprint > FRAME_BUDGET {
        return Err(CodegenError::FrameTooLarge {
            footprint: wrapper_footprint,
            budget: FRAME_BUDGET,
        });
    }

    let mut align = wrapper.align.max(body.align).max(1);
    let mut code = wrapper.code;
    code.resize(code.len().next_multiple_of(align as usize), 0);
    let body_offset = code.len() as u32;
    code.extend_from_slice(&body.code);
    let mut body_relocs = body.relocs;
    let data_align = place_data(&mut code, &mut body_relocs, &body.data_relocs, &lir.data);
    align = align.max(data_align);

    let mut relocs = wrapper.relocs;
    for reloc in &mut relocs {
        if reloc.target == RelocTarget::Local(0) {
            reloc.target = RelocTarget::Local(body_offset);
        }
    }
    relocs.extend(body_relocs.into_iter().map(|r| Reloc {
        offset: r.offset + body_offset,
        ..r
    }));

    let mut stack_maps = wrapper.stack_maps;
    stack_maps.extend(body.stack_maps.into_iter().map(|m| StackMap {
        return_offset: m.return_offset + body_offset,
        ..m
    }));
    let handlers = body
        .handlers
        .into_iter()
        .map(|h| CallHandler {
            return_offset: h.return_offset + body_offset,
            handler_offset: h.handler_offset + body_offset,
            ..h
        })
        .collect();
    let inlined_at = body
        .inlined_at
        .into_iter()
        .map(|r| InlinedRange {
            start: r.start + body_offset,
            end: r.end + body_offset,
            ..r
        })
        .collect();

    Ok(CodeObject {
        code,
        align,
        entry: 0,
        relocs,
        footprint,
        stack_check: StackCheck::Sized { needed: footprint },
        stack_maps,
        handlers,
        module: String::new(),
        origins: Vec::new(),
        inlined: Vec::new(),
        inlined_at,
        details: Vec::new(),
        natives: lir.natives.clone(),
    })
}

/// Appends the function's static data to its code, each 16-aligned, and
/// points the relocations that name data at it: `named` gives each such
/// relocation's place in `relocs` and the data it names. The alignment
/// the code then needs.
fn place_data(
    code: &mut Vec<u8>,
    relocs: &mut [Reloc],
    named: &[(usize, u32)],
    data: &[Vec<u8>],
) -> u32 {
    if data.is_empty() {
        return 1;
    }
    let mut offsets = Vec::new();
    for bytes in data {
        code.resize(code.len().next_multiple_of(16), 0);
        offsets.push(code.len() as u32);
        code.extend_from_slice(bytes);
    }
    for &(reloc, d) in named {
        relocs[reloc].target = RelocTarget::Local(offsets[d as usize]);
    }
    16
}

/// Compiles the stub through which Rust enters Crag code:
///
/// ```text
/// extern "C" fn(ctx: *mut TaskContext, target: *const u8,
///               args: *const u64, results: *mut u64)
/// ```
///
/// It loads `params` words from `args`, calls `target` with the Crag calling
/// convention and stores `returns` words to `results`. It has no stack check,
/// so the caller must provide `STACK_MARGIN` bytes of stack.
pub fn compile_entry_stub(
    params: u32,
    returns: u32,
    settings: &CodegenSettings,
) -> Result<CodeObject, CodegenError> {
    if returns > 2 {
        return Err(CodegenError::InvalidLir(format!(
            "{returns} results, at most 2 fit in registers"
        )));
    }
    let isa = settings.target.isa(settings.opt);

    let mut sig = Signature::new(isa.default_call_conv());
    sig.params.extend([AbiParam::new(I64); 4]);
    let mut func = Function::with_name_signature(UserFuncName::default(), sig);
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut func, &mut fb_ctx);

    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let (ctx, target, args_ptr, results_ptr) = match *b.block_params(entry) {
        [ctx, target, args, results] => (ctx, target, args, results),
        _ => unreachable!("the stub has four parameters"),
    };
    let mut args = vec![ctx];
    for i in 0..params {
        args.push(
            b.ins()
                .load(I64, MemFlagsData::trusted(), args_ptr, (i * 8) as i32),
        );
    }
    let callee_sig = b.import_signature(crag_signature(params, returns));
    let call = b.ins().call_indirect(callee_sig, target, &args);
    let results = b.inst_results(call).to_vec();
    for (i, value) in results.into_iter().enumerate() {
        b.ins()
            .store(MemFlagsData::trusted(), value, results_ptr, (i * 8) as i32);
    }
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize(isa.frontend_config());

    let stub = run_backend(isa, func, &[])?;
    let footprint = stub.footprint(isa, 0);
    Ok(CodeObject {
        code: stub.code,
        align: stub.align,
        entry: 0,
        relocs: stub.relocs,
        footprint,
        stack_check: StackCheck::None,
        stack_maps: stub.stack_maps,
        handlers: stub.handlers,
        module: String::new(),
        origins: Vec::new(),
        inlined: Vec::new(),
        inlined_at: Vec::new(),
        details: Vec::new(),
        natives: Vec::new(),
    })
}

/// The signature of every Crag function: the task context, then the
/// parameters, with Cranelift's tail calling convention.
fn crag_signature(params: u32, returns: u32) -> Signature {
    let mut sig = Signature::new(CallConv::Tail);
    sig.params.extend((0..=params).map(|_| AbiParam::new(I64)));
    sig.returns.extend((0..returns).map(|_| AbiParam::new(I64)));
    sig
}

/// Upper bound on how far tail calls move this function's frame down. A tail
/// call with more stack-passed arguments than the function received makes
/// the prologue enlarge the incoming argument area. Cranelift does not report
/// that size, so assume every argument of the largest tail call is passed on
/// the stack.
fn tail_args_growth(lir: &LirFunction) -> u32 {
    match lir.max_tail_call_args() {
        Some(args) if args > lir.params => ((args + 1) * 8).next_multiple_of(16),
        _ => 0,
    }
}

/// Imported functions and slots of the function being built, declared
/// once each.
#[derive(Default)]
struct Imports {
    functions: HashMap<(u32, u32, u32, u32), FuncRef>,
    /// The keys of slots and cells, in the order of their names' indices.
    keys: Vec<SlotKey>,
    slot_values: HashMap<SlotKey, GlobalValue>,
    cell_values: HashMap<SlotKey, GlobalValue>,
    data_values: HashMap<u32, GlobalValue>,
    native_values: HashMap<u32, GlobalValue>,
}

/// How a call reaches its callee.
enum Reached {
    Direct(FuncRef),
    /// The entry loaded from a slot.
    Loaded(Value),
}

impl Imports {
    fn get(
        &mut self,
        b: &mut FunctionBuilder,
        (namespace, index): (u32, u32),
        sig: Signature,
    ) -> FuncRef {
        let key = (
            namespace,
            index,
            sig.params.len() as u32,
            sig.returns.len() as u32,
        );
        *self.functions.entry(key).or_insert_with(|| {
            let name = b
                .func
                .declare_imported_user_function(UserExternalName { namespace, index });
            let signature = b.import_signature(sig);
            b.import_function(ExtFuncData {
                name: ExternalName::user(name),
                signature,
                // Not colocated: the call loads an absolute address, so the
                // loader may place code objects anywhere.
                colocated: false,
                patchable: false,
            })
        })
    }

    fn crag(
        &mut self,
        b: &mut FunctionBuilder,
        func: FuncId,
        params: u32,
        returns: u32,
    ) -> FuncRef {
        self.get(b, (NS_FUNCTION, func.0), crag_signature(params, returns))
    }

    /// The callee of a call: the function, or the entry its slot holds,
    /// loaded at the current position.
    fn target(
        &mut self,
        b: &mut FunctionBuilder,
        target: CallTarget,
        params: u32,
        returns: u32,
    ) -> Reached {
        let key = match target {
            CallTarget::Direct(func) => {
                return Reached::Direct(self.crag(b, func, params, returns));
            }
            CallTarget::Slot(key) => key,
        };
        let slot = self.symbol(b, NS_SLOT, key);
        let addr = b.ins().symbol_value(I64, slot);
        // Loaded at every call, never kept: the image replaces the entry
        // between calls.
        Reached::Loaded(b.ins().load(I64, MemFlagsData::trusted(), addr, 0))
    }

    /// The symbol of a slot or a cell, declared once.
    fn symbol(&mut self, b: &mut FunctionBuilder, namespace: u32, key: SlotKey) -> GlobalValue {
        let values = match namespace {
            NS_SLOT => &mut self.slot_values,
            _ => &mut self.cell_values,
        };
        if let Some(&value) = values.get(&key) {
            return value;
        }
        let index = self.keys.len() as u32;
        self.keys.push(key);
        let name = b
            .func
            .declare_imported_user_function(UserExternalName { namespace, index });
        let value = b.create_global_value(GlobalValueData::Symbol {
            name: ExternalName::user(name),
            offset: Imm64::new(0),
            colocated: false,
            tls: false,
        });
        values.insert(key, value);
        value
    }

    /// The symbol of a C function or its library, declared once.
    fn native(&mut self, b: &mut FunctionBuilder, index: u32) -> GlobalValue {
        if let Some(&value) = self.native_values.get(&index) {
            return value;
        }
        let name = b.func.declare_imported_user_function(UserExternalName {
            namespace: NS_NATIVE,
            index,
        });
        let value = b.create_global_value(GlobalValueData::Symbol {
            name: ExternalName::user(name),
            offset: Imm64::new(0),
            colocated: false,
            tls: false,
        });
        self.native_values.insert(index, value);
        value
    }

    /// The symbol of the function's static data `data`, declared once.
    fn data(&mut self, b: &mut FunctionBuilder, data: u32) -> GlobalValue {
        if let Some(&value) = self.data_values.get(&data) {
            return value;
        }
        let name = b.func.declare_imported_user_function(UserExternalName {
            namespace: NS_DATA,
            index: data,
        });
        let value = b.create_global_value(GlobalValueData::Symbol {
            name: ExternalName::user(name),
            offset: Imm64::new(0),
            colocated: false,
            tls: false,
        });
        self.data_values.insert(data, value);
        value
    }

    /// `rt_morestack` preserves every register, so the call on the cold path
    /// costs the fast path nothing: no value has to move to a callee-saved
    /// register or a stack slot because of it.
    fn morestack(&mut self, b: &mut FunctionBuilder) -> FuncRef {
        let mut sig = Signature::new(CallConv::PreserveAll);
        sig.params.extend([AbiParam::new(I64); 2]);
        self.get(b, (NS_RUNTIME, RuntimeFn::Morestack as u32), sig)
    }

    /// The runtime functions with the C convention: the task context, then
    /// the arguments.
    fn runtime(
        &mut self,
        b: &mut FunctionBuilder,
        call_conv: CallConv,
        func: RuntimeFn,
        params: u32,
        returns: u32,
    ) -> FuncRef {
        let mut sig = Signature::new(call_conv);
        sig.params.extend((0..=params).map(|_| AbiParam::new(I64)));
        sig.returns.extend((0..returns).map(|_| AbiParam::new(I64)));
        self.get(b, (NS_RUNTIME, func as u32), sig)
    }

    /// `rt_refuel` has the same convention, for the same reason.
    fn refuel(&mut self, b: &mut FunctionBuilder) -> FuncRef {
        let mut sig = Signature::new(CallConv::PreserveAll);
        sig.params.push(AbiParam::new(I64));
        self.get(b, (NS_RUNTIME, RuntimeFn::Refuel as u32), sig)
    }

    /// `rt_side_grow` has the same convention, for the same reason.
    fn side_grow(&mut self, b: &mut FunctionBuilder) -> FuncRef {
        let mut sig = Signature::new(CallConv::PreserveAll);
        sig.params.extend([AbiParam::new(I64); 3]);
        self.get(b, (NS_RUNTIME, RuntimeFn::SideGrow as u32), sig)
    }
}

/// Emits the stack check at the current position and leaves the builder in
/// the block that follows it.
///
/// With `needed == 0` this is the margin check, `sp < limit`, for a frame
/// that already exists. Otherwise it is the sized check, `sp - needed <
/// limit`, for a frame about to be allocated. Both compare unsigned, so the
/// sentinel fails them.
///
/// The limit is loaded on every execution and never cached in a register
/// across checks: another thread stores the sentinel into it.
fn emit_stack_check(b: &mut FunctionBuilder, imports: &mut Imports, ctx: Value, needed: u32) {
    let limit = b
        .ins()
        .load(I64, MemFlagsData::trusted(), ctx, STACK_LIMIT_OFFSET);
    let sp = b.ins().get_stack_pointer(I64);
    let lowest = if needed == 0 {
        sp
    } else {
        b.ins().iadd_imm_s(sp, -i64::from(needed))
    };
    let too_low = b.ins().icmp(IntCC::UnsignedLessThan, lowest, limit);

    let slow = b.create_block();
    let done = b.create_block();
    b.set_cold_block(slow);
    b.ins().brif(too_low, slow, &[], done, &[]);

    b.switch_to_block(slow);
    let morestack = imports.morestack(b);
    let needed = b.ins().iconst(I64, i64::from(needed));
    b.ins().call(morestack, &[ctx, needed]);
    b.ins().jump(done, &[]);

    b.switch_to_block(done);
}

/// Emits a statement's step at the current position and leaves the builder
/// in the block that follows it: a load of the step's flag and, when it is
/// set, a call of `rt_step` with the values' words copied to a slot of the
/// frame. The call is a safepoint like any other.
fn emit_step(
    b: &mut FunctionBuilder,
    imports: &mut Imports,
    ctx: Value,
    conv: CallConv,
    (func, step, inlined): (FuncId, u32, u32),
    values: &[Value],
) {
    let cell = imports.symbol(b, NS_CELL, crag_abi::step_cell(func, step));
    let cell = b.ins().symbol_value(I64, cell);
    let flag = b
        .ins()
        .load(I64, MemFlagsData::trusted(), cell, CELL_STATE_OFFSET);
    let slow = b.create_block();
    let done = b.create_block();
    b.set_cold_block(slow);
    b.ins().brif(flag, slow, &[], done, &[]);

    b.switch_to_block(slow);
    let size = (values.len() as u32 * 8).max(8);
    let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
    for (i, &v) in values.iter().enumerate() {
        b.ins().stack_store(I64, v, slot, i as i32 * 8);
    }
    let words = b.ins().stack_addr(I64, slot, 0);
    let fp = b.ins().get_frame_pointer(I64);
    let callee = imports.runtime(b, conv, RuntimeFn::Step, 5, 0);
    let count = b.ins().iconst(I64, values.len() as i64);
    let inlined = b.ins().iconst(I64, i64::from(inlined));
    b.ins()
        .call(callee, &[ctx, cell, words, count, fp, inlined]);
    b.ins().jump(done, &[]);

    b.switch_to_block(done);
}

/// Emits the fuel check of metered code at the current position and leaves
/// the builder in the block that follows it: one step off the fuel, and a
/// call of `rt_refuel` when it went negative. The call is a safepoint, so
/// the runtime can trap there and release what the frame holds.
fn emit_fuel_check(b: &mut FunctionBuilder, imports: &mut Imports, ctx: Value) {
    let fuel = b.ins().load(I64, MemFlagsData::trusted(), ctx, FUEL_OFFSET);
    let left = b.ins().iadd_imm_s(fuel, -1);
    b.ins()
        .store(MemFlagsData::trusted(), left, ctx, FUEL_OFFSET);
    let empty = b.ins().icmp_imm_s(IntCC::SignedLessThan, left, 0);

    let slow = b.create_block();
    let done = b.create_block();
    b.set_cold_block(slow);
    b.ins().brif(empty, slow, &[], done, &[]);

    b.switch_to_block(slow);
    let refuel = imports.refuel(b);
    b.ins().call(refuel, &[ctx]);
    b.ins().jump(done, &[]);

    b.switch_to_block(done);
}

/// Emits one more of what the word at `offset` of a function's profile
/// cell counts. The add is not atomic: a count that misses a few is good
/// enough to find hot code.
fn emit_count(b: &mut FunctionBuilder, imports: &mut Imports, func: FuncId, offset: i32) {
    let cell = imports.symbol(b, NS_CELL, crag_abi::profile_cell(func));
    let cell = b.ins().symbol_value(I64, cell);
    let count = b.ins().load(I64, MemFlagsData::trusted(), cell, offset);
    let count = b.ins().iadd_imm_s(count, 1);
    b.ins().store(MemFlagsData::trusted(), count, cell, offset);
}

/// Emits a side-stack push at the current position, leaves the builder in
/// the block that follows it and returns the address of the new bytes.
///
/// The bump pointer and the chunk end are read from the task context. If the
/// bytes do not fit, the runtime switches the context to a chunk where they
/// do and the push is repeated, so the call needs no result.
fn emit_side_push(
    b: &mut FunctionBuilder,
    imports: &mut Imports,
    ctx: Value,
    size: u32,
    align: u32,
) -> Value {
    let attempt = b.create_block();
    let grow = b.create_block();
    let done = b.create_block();
    b.set_cold_block(grow);
    b.ins().jump(attempt, &[]);

    b.switch_to_block(attempt);
    let ptr = b
        .ins()
        .load(I64, MemFlagsData::trusted(), ctx, SIDE_PTR_OFFSET);
    let end = b
        .ins()
        .load(I64, MemFlagsData::trusted(), ctx, SIDE_END_OFFSET);
    let start = if align > 1 {
        let bumped = b.ins().iadd_imm_s(ptr, i64::from(align) - 1);
        b.ins().band_imm_s(bumped, -i64::from(align))
    } else {
        ptr
    };
    let new_ptr = b.ins().iadd_imm_s(start, i64::from(size));
    let too_far = b.ins().icmp(IntCC::UnsignedGreaterThan, new_ptr, end);
    b.ins().brif(too_far, grow, &[], done, &[]);

    b.switch_to_block(grow);
    let side_grow = imports.side_grow(b);
    let size = b.ins().iconst(I64, i64::from(size));
    let align = b.ins().iconst(I64, i64::from(align));
    b.ins().call(side_grow, &[ctx, size, align]);
    b.ins().jump(attempt, &[]);

    b.switch_to_block(done);
    b.ins()
        .store(MemFlagsData::trusted(), new_ptr, ctx, SIDE_PTR_OFFSET);
    start
}

/// Emits an instruction that only computes registers from registers
/// (`Inst::computes`).
fn emit_computing(b: &mut FunctionBuilder, regs: &Regs, inst: &Inst) {
    match inst {
        Inst::Const { dst, value } => {
            let v = b.ins().iconst(I64, *value);
            regs.set(b, *dst, v);
        }
        Inst::Move { dst, src } => {
            let v = regs.get(b, *src);
            regs.set(b, *dst, v);
        }
        Inst::Un { op, dst, src } => {
            let x = regs.get(b, *src);
            let float = |b: &mut FunctionBuilder, x| b.ins().bitcast(F64, MemFlagsData::new(), x);
            let bits = |b: &mut FunctionBuilder, f| b.ins().bitcast(I64, MemFlagsData::new(), f);
            let v = match op {
                UnOp::SIntToFloat => {
                    let f = b.ins().fcvt_from_sint(F64, x);
                    bits(b, f)
                }
                UnOp::UIntToFloat => {
                    let f = b.ins().fcvt_from_uint(F64, x);
                    bits(b, f)
                }
                UnOp::FloatToSInt => {
                    let f = float(b, x);
                    b.ins().fcvt_to_sint_sat(I64, f)
                }
                // Through a whole `i64`, without the library calls
                // the instructions need on plain x86-64; a value of
                // 2^63 or more is whole already.
                UnOp::FloatFloor | UnOp::FloatCeil | UnOp::FloatTrunc => {
                    let f = float(b, x);
                    let whole = b.ins().fcvt_to_sint_sat(I64, f);
                    let t = b.ins().fcvt_from_sint(F64, whole);
                    let one = b.ins().f64const(1.0);
                    let r = match op {
                        UnOp::FloatFloor => {
                            let above = b.ins().fcmp(FloatCC::GreaterThan, t, f);
                            let less = b.ins().fsub(t, one);
                            b.ins().select(above, less, t)
                        }
                        UnOp::FloatCeil => {
                            let below = b.ins().fcmp(FloatCC::LessThan, t, f);
                            let more = b.ins().fadd(t, one);
                            b.ins().select(below, more, t)
                        }
                        _ => t,
                    };
                    let magnitude = b.ins().fabs(f);
                    let limit = b.ins().f64const(9223372036854775808.0);
                    let small = b.ins().fcmp(FloatCC::LessThan, magnitude, limit);
                    let r = b.ins().select(small, r, f);
                    bits(b, r)
                }
            };
            regs.set(b, *dst, v);
        }
        Inst::Bin { op, dst, a, b: rhs } => {
            let x = regs.get(b, *a);
            let y = regs.get(b, *rhs);
            let float = |b: &mut FunctionBuilder, x| b.ins().bitcast(F64, MemFlagsData::new(), x);
            let v = match op {
                BinOp::Add => b.ins().iadd(x, y),
                BinOp::Sub => b.ins().isub(x, y),
                BinOp::Mul => b.ins().imul(x, y),
                BinOp::SDiv => b.ins().sdiv(x, y),
                BinOp::UDiv => b.ins().udiv(x, y),
                BinOp::SRem => b.ins().srem(x, y),
                BinOp::URem => b.ins().urem(x, y),
                BinOp::And => b.ins().band(x, y),
                BinOp::Or => b.ins().bor(x, y),
                BinOp::Shl => b.ins().ishl(x, y),
                BinOp::SShr => b.ins().sshr(x, y),
                BinOp::UShr => b.ins().ushr(x, y),
                BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv => {
                    let (fx, fy) = (float(b, x), float(b, y));
                    let r = match op {
                        BinOp::FAdd => b.ins().fadd(fx, fy),
                        BinOp::FSub => b.ins().fsub(fx, fy),
                        BinOp::FMul => b.ins().fmul(fx, fy),
                        _ => b.ins().fdiv(fx, fy),
                    };
                    b.ins().bitcast(I64, MemFlagsData::new(), r)
                }
            };
            regs.set(b, *dst, v);
        }
        Inst::Overflow { op, dst, a, b: rhs } => {
            let x = regs.get(b, *a);
            let y = regs.get(b, *rhs);
            let (_, flag) = match op {
                OverflowOp::SAdd => b.ins().sadd_overflow(x, y),
                OverflowOp::UAdd => b.ins().uadd_overflow(x, y),
                OverflowOp::SSub => b.ins().ssub_overflow(x, y),
                OverflowOp::USub => b.ins().usub_overflow(x, y),
                OverflowOp::SMul => b.ins().smul_overflow(x, y),
                OverflowOp::UMul => b.ins().umul_overflow(x, y),
            };
            let v = b.ins().uextend(I64, flag);
            regs.set(b, *dst, v);
        }
        Inst::Select {
            dst,
            cond,
            a,
            b: rhs,
        } => {
            let c = regs.get(b, *cond);
            let x = regs.get(b, *a);
            let y = regs.get(b, *rhs);
            let v = b.ins().select(c, x, y);
            regs.set(b, *dst, v);
        }
        Inst::Cmp {
            cond,
            dst,
            a,
            b: rhs,
        } => {
            let x = regs.get(b, *a);
            let y = regs.get(b, *rhs);
            let int = |cc| Ok::<IntCC, FloatCC>(cc);
            let cc = match cond {
                Cond::Eq => int(IntCC::Equal),
                Cond::Ne => int(IntCC::NotEqual),
                Cond::Lt => int(IntCC::SignedLessThan),
                Cond::Le => int(IntCC::SignedLessThanOrEqual),
                Cond::Gt => int(IntCC::SignedGreaterThan),
                Cond::Ge => int(IntCC::SignedGreaterThanOrEqual),
                Cond::ULt => int(IntCC::UnsignedLessThan),
                Cond::ULe => int(IntCC::UnsignedLessThanOrEqual),
                Cond::UGt => int(IntCC::UnsignedGreaterThan),
                Cond::UGe => int(IntCC::UnsignedGreaterThanOrEqual),
                Cond::FEq => Err(FloatCC::Equal),
                Cond::FNe => Err(FloatCC::NotEqual),
                Cond::FLt => Err(FloatCC::LessThan),
                Cond::FLe => Err(FloatCC::LessThanOrEqual),
                Cond::FGt => Err(FloatCC::GreaterThan),
                Cond::FGe => Err(FloatCC::GreaterThanOrEqual),
            };
            let flag = match cc {
                Ok(cc) => b.ins().icmp(cc, x, y),
                Err(cc) => {
                    let fx = b.ins().bitcast(F64, MemFlagsData::new(), x);
                    let fy = b.ins().bitcast(F64, MemFlagsData::new(), y);
                    b.ins().fcmp(cc, fx, fy)
                }
            };
            let v = b.ins().uextend(I64, flag);
            regs.set(b, *dst, v);
        }
        Inst::Keep { .. } => {}
        Inst::Inlined(k) => b.set_srcloc(SourceLoc::new(*k)),
        _ => unreachable!("an instruction that does more than compute"),
    }
}

/// Gives the registers the values they have where the code starts: the
/// parameters theirs, and those that hold a value on some of the paths only
/// none. `entry` is Cranelift's entry block.
fn receive(
    b: &mut FunctionBuilder,
    entry: ir::Block,
    lir: &LirFunction,
    homes: &Homes,
    regs: &Regs,
) {
    for i in 0..lir.params {
        let param = b.block_params(entry)[i as usize + 1];
        regs.set(b, VReg(i), param);
    }
    let at_entry = homes.at_entry();
    if let Some(first) = at_entry.iter().position(|r| r.0 >= lir.params) {
        let zero = b.ins().iconst(I64, 0);
        for &reg in &at_entry[first..] {
            regs.set(b, reg, zero);
        }
    }
}

/// The body and the keys of the slots it calls through and the cells it
/// names.
fn build_body(
    lir: &LirFunction,
    isa: &dyn TargetIsa,
    metered: bool,
    profile: Option<FuncId>,
) -> (Function, Vec<SlotKey>) {
    let sig = crag_signature(lir.params, lir.returns);
    let mut func = Function::with_name_signature(UserFuncName::default(), sig);
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut func, &mut fb_ctx);
    let mut imports = Imports::default();

    // A separate entry block, because LIR block 0 may be a loop header and
    // Cranelift's entry block cannot be a branch target.
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let ctx = b.block_params(entry)[0];
    let homes = Homes::of(lir);
    let regs = Regs::new(&mut b, lir, homes.regs());
    receive(&mut b, entry, lir, &homes, &regs);

    let enter = |b: &mut FunctionBuilder, imports: &mut Imports| {
        let checks = b.func.dfg.num_insts();
        emit_stack_check(b, imports, ctx, 0);
        if metered {
            emit_fuel_check(b, imports, ctx);
        }
        if let Some(func) = profile {
            emit_count(b, imports, func, PROFILE_CALLS_OFFSET);
        }
        regs.map_calls(b, checks, &homes.at_checks());
    };
    if homes.lead() == 0 {
        enter(&mut b, &mut imports);
    }

    // The side-stack mark: both fields as they were on entry. Storing them
    // back frees what this function pushed, whichever chunk it ended up in.
    let side_mark = lir.uses_side_stack().then(|| {
        let ptr = b
            .ins()
            .load(I64, MemFlagsData::trusted(), ctx, SIDE_PTR_OFFSET);
        let end = b
            .ins()
            .load(I64, MemFlagsData::trusted(), ctx, SIDE_END_OFFSET);
        (ptr, end)
    });
    let side_pop = |b: &mut FunctionBuilder| {
        if let Some((ptr, end)) = side_mark {
            b.ins()
                .store(MemFlagsData::trusted(), ptr, ctx, SIDE_PTR_OFFSET);
            b.ins()
                .store(MemFlagsData::trusted(), end, ctx, SIDE_END_OFFSET);
        }
    };

    let blocks: Vec<_> = lir.blocks.iter().map(|_| b.create_block()).collect();
    b.ins().jump(blocks[0], &[]);

    for (n, (block, &clif_block)) in lir.blocks.iter().zip(&blocks).enumerate() {
        b.switch_to_block(clif_block);
        let across = homes.across(block);
        let mut lead = match n {
            0 => homes.lead(),
            _ => 0,
        };
        for (inst, live) in block.insts.iter().zip(&across) {
            let code = b.func.dfg.num_insts();
            match inst {
                Inst::Un { .. }
                | Inst::Const { .. }
                | Inst::Move { .. }
                | Inst::Bin { .. }
                | Inst::Cmp { .. }
                | Inst::Overflow { .. }
                | Inst::Select { .. }
                | Inst::Keep { .. }
                | Inst::Inlined(_) => emit_computing(&mut b, &regs, inst),
                Inst::CallRuntime { func, args, dsts } => {
                    let conv = isa.default_call_conv();
                    let (params, returns) = (args.len() as u32, dsts.len() as u32);
                    let callee = imports.runtime(&mut b, conv, *func, params, returns);
                    let mut values = vec![ctx];
                    values.extend(args.iter().map(|r| regs.get(&mut b, *r)));
                    let call = b.ins().call(callee, &values);
                    let results = b.inst_results(call).to_vec();
                    for (dst, v) in dsts.iter().zip(results) {
                        regs.set(&mut b, *dst, v);
                    }
                }
                Inst::Call { func, args, dsts } => {
                    let (params, returns) = (args.len() as u32, dsts.len() as u32);
                    let callee = imports.target(&mut b, *func, params, returns);
                    let mut values = vec![ctx];
                    values.extend(args.iter().map(|r| regs.get(&mut b, *r)));
                    let call = match callee {
                        Reached::Direct(callee) => b.ins().call(callee, &values),
                        Reached::Loaded(entry) => {
                            let sig = b.import_signature(crag_signature(params, returns));
                            b.ins().call_indirect(sig, entry, &values)
                        }
                    };
                    let results = b.inst_results(call).to_vec();
                    for (dst, v) in dsts.iter().zip(results) {
                        regs.set(&mut b, *dst, v);
                    }
                }
                Inst::TryCall {
                    func,
                    args,
                    dsts,
                    handlers,
                } => {
                    let (params, returns) = (args.len() as u32, dsts.len() as u32);
                    let callee = imports.target(&mut b, *func, params, returns);
                    let target = match callee {
                        Reached::Direct(callee) => Ok(callee),
                        Reached::Loaded(entry) => Err(entry),
                    };
                    let handlers: Vec<_> = handlers
                        .iter()
                        .map(|&(kind, h)| (kind, blocks[h.0 as usize]))
                        .collect();
                    emit_try_call(&mut b, ctx, &regs, target, args, dsts, &handlers);
                }
                Inst::TryCallIndirect {
                    callee,
                    args,
                    dsts,
                    handlers,
                } => {
                    let target = Err(regs.get(&mut b, *callee));
                    let handlers: Vec<_> = handlers
                        .iter()
                        .map(|&(kind, h)| (kind, blocks[h.0 as usize]))
                        .collect();
                    emit_try_call(&mut b, ctx, &regs, target, args, dsts, &handlers);
                }
                Inst::FuncAddr {
                    dst,
                    func,
                    params,
                    returns,
                } => {
                    let v = match imports.target(&mut b, *func, *params, *returns) {
                        Reached::Direct(callee) => b.ins().func_addr(I64, callee),
                        Reached::Loaded(entry) => entry,
                    };
                    regs.set(&mut b, *dst, v);
                }
                Inst::CallIndirect { callee, args, dsts } => {
                    let sig =
                        b.import_signature(crag_signature(args.len() as u32, dsts.len() as u32));
                    let target = regs.get(&mut b, *callee);
                    let mut values = vec![ctx];
                    values.extend(args.iter().map(|r| regs.get(&mut b, *r)));
                    let call = b.ins().call_indirect(sig, target, &values);
                    let results = b.inst_results(call).to_vec();
                    for (dst, v) in dsts.iter().zip(results) {
                        regs.set(&mut b, *dst, v);
                    }
                }
                Inst::Context { dst } => regs.set(&mut b, *dst, ctx),
                Inst::CellAddr { dst, cell } => {
                    let symbol = imports.symbol(&mut b, NS_CELL, *cell);
                    let v = b.ins().symbol_value(I64, symbol);
                    regs.set(&mut b, *dst, v);
                }
                Inst::NativeAddr {
                    dst,
                    native,
                    library,
                } => {
                    let index = native * 2 + u32::from(*library);
                    let symbol = imports.native(&mut b, index);
                    let addr = b.ins().symbol_value(I64, symbol);
                    regs.set(&mut b, *dst, addr);
                }
                Inst::DataAddr { dst, data } => {
                    let symbol = imports.data(&mut b, *data);
                    let v = b.ins().symbol_value(I64, symbol);
                    regs.set(&mut b, *dst, v);
                }
                Inst::Load { dst, addr, offset } => {
                    let p = regs.get(&mut b, *addr);
                    let v = b.ins().load(I64, MemFlagsData::trusted(), p, *offset);
                    regs.set(&mut b, *dst, v);
                }
                Inst::LoadUnaligned { dst, addr, offset } => {
                    let p = regs.get(&mut b, *addr);
                    let v = b
                        .ins()
                        .load(I64, MemFlagsData::new().with_notrap(), p, *offset);
                    regs.set(&mut b, *dst, v);
                }
                Inst::Store { src, addr, offset } => {
                    let p = regs.get(&mut b, *addr);
                    let v = regs.get(&mut b, *src);
                    b.ins().store(MemFlagsData::trusted(), v, p, *offset);
                }
                Inst::AtomicAdd {
                    dst,
                    addr,
                    offset,
                    value,
                } => {
                    let mut p = regs.get(&mut b, *addr);
                    if *offset != 0 {
                        p = b.ins().iadd_imm_s(p, i64::from(*offset));
                    }
                    let x = regs.get(&mut b, *value);
                    let old =
                        b.ins()
                            .atomic_rmw(I64, MemFlagsData::trusted(), AtomicRmwOp::Add, p, x);
                    regs.set(&mut b, *dst, old);
                }
                Inst::SidePush { dst, size, align } => {
                    let p = emit_side_push(&mut b, &mut imports, ctx, *size, *align);
                    regs.set(&mut b, *dst, p);
                }
                Inst::Poll => {
                    emit_stack_check(&mut b, &mut imports, ctx, 0);
                    if metered {
                        emit_fuel_check(&mut b, &mut imports, ctx);
                    }
                    if let Some(func) = profile {
                        emit_count(&mut b, &mut imports, func, PROFILE_LOOPS_OFFSET);
                    }
                }
                // The slot is told by the stack map: an address in the
                // stack could be computed before a call that moves it.
                Inst::Leave { reg } => {
                    let conv = isa.default_call_conv();
                    let leave = imports.runtime(&mut b, conv, RuntimeFn::Leave, 0, 0);
                    b.ins().call(leave, &[ctx]);
                    regs.map_calls(&mut b, code, &[*reg]);
                }
                Inst::Step { .. } if metered => {}
                Inst::Step {
                    func,
                    step,
                    values,
                    inlined,
                } => {
                    let values: Vec<Value> = values.iter().map(|r| regs.get(&mut b, *r)).collect();
                    emit_step(
                        &mut b,
                        &mut imports,
                        ctx,
                        isa.default_call_conv(),
                        (*func, *step, *inlined),
                        &values,
                    );
                }
            }
            regs.map_calls(&mut b, code, live);
            if lead > 0 {
                lead -= 1;
                if lead == 0 {
                    enter(&mut b, &mut imports);
                }
            }
        }
        let code = b.func.dfg.num_insts();
        match &block.term {
            Term::Jump(target) => {
                b.ins().jump(blocks[target.0 as usize], &[]);
            }
            Term::Branch {
                cond,
                then,
                otherwise,
            } => {
                let c = regs.get(&mut b, *cond);
                b.ins().brif(
                    c,
                    blocks[then.0 as usize],
                    &[],
                    blocks[otherwise.0 as usize],
                    &[],
                );
            }
            Term::Return(values) => {
                let values: Vec<_> = values.iter().map(|r| regs.get(&mut b, *r)).collect();
                side_pop(&mut b);
                b.ins().return_(&values);
            }
            Term::TailCall { func, args } => {
                let params = args.len() as u32;
                let callee = imports.target(&mut b, *func, params, lir.returns);
                let mut values = vec![ctx];
                values.extend(args.iter().map(|r| regs.get(&mut b, *r)));
                side_pop(&mut b);
                match callee {
                    Reached::Direct(callee) => b.ins().return_call(callee, &values),
                    Reached::Loaded(entry) => {
                        let sig = b.import_signature(crag_signature(params, lir.returns));
                        b.ins().return_call_indirect(sig, entry, &values)
                    }
                };
            }
            Term::TailCallIndirect { callee, args } => {
                let sig = b.import_signature(crag_signature(args.len() as u32, lir.returns));
                let target = regs.get(&mut b, *callee);
                let mut values = vec![ctx];
                values.extend(args.iter().map(|r| regs.get(&mut b, *r)));
                side_pop(&mut b);
                b.ins().return_call_indirect(sig, target, &values);
            }
            Term::Trap { kind, position } => {
                let conv = isa.default_call_conv();
                let trap = imports.runtime(&mut b, conv, RuntimeFn::Trap, 2, 0);
                let kind = b.ins().iconst(I64, *kind as i64);
                let position = position.map_or(NO_POSITION, u64::from);
                let position = b.ins().iconst(I64, position as i64);
                b.ins().call(trap, &[ctx, kind, position]);
                // `rt_trap` does not return.
                b.ins().trap(TrapCode::unwrap_user(1));
            }
            Term::Rethrow => {
                let conv = isa.default_call_conv();
                let rethrow = imports.runtime(&mut b, conv, RuntimeFn::TrapRethrow, 0, 0);
                b.ins().call(rethrow, &[ctx]);
                b.ins().trap(TrapCode::unwrap_user(1));
            }
            Term::Raise { kind, position } => {
                let conv = isa.default_call_conv();
                let trap = imports.runtime(&mut b, conv, RuntimeFn::Trap, 2, 0);
                let kind = b.ins().iconst(I64, *kind as i64);
                let position = b.ins().iconst(I64, *position as i64);
                b.ins().call(trap, &[ctx, kind, position]);
                b.ins().trap(TrapCode::unwrap_user(1));
            }
            Term::Caught {
                kind,
                position,
                handler,
            } => {
                let conv = isa.default_call_conv();
                let catch = imports.runtime(&mut b, conv, RuntimeFn::TrapCatch, 2, 0);
                let kind = b.ins().iconst(I64, *kind as i64);
                let position = b.ins().iconst(I64, *position as i64);
                b.ins().call(catch, &[ctx, kind, position]);
                b.ins().jump(blocks[handler.0 as usize], &[]);
            }
        }
        regs.map_calls(&mut b, code, &across[block.insts.len()]);
    }

    b.seal_all_blocks();
    b.finalize(isa.frontend_config());
    (func, imports.keys)
}

/// Where the registers of the function being built are.
struct Regs {
    vars: Vec<Variable>,
    /// The slot of each register that has one, which it is written to and
    /// read from: those with a home (see `homes`).
    slots: Vec<Option<StackSlot>>,
}

impl Regs {
    /// `homes` are the registers with a slot, in the order of their numbers.
    fn new(
        b: &mut FunctionBuilder,
        lir: &LirFunction,
        homes: impl IntoIterator<Item = VReg>,
    ) -> Regs {
        let mut slots = vec![None; lir.vregs as usize];
        // Cranelift lays the slots out in the order in which they are made.
        for reg in homes {
            let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3);
            slots[reg.0 as usize] = Some(b.create_sized_stack_slot(slot));
        }
        Regs {
            vars: (0..lir.vregs).map(|_| b.declare_var(I64)).collect(),
            slots,
        }
    }

    fn get(&self, b: &mut FunctionBuilder, reg: VReg) -> Value {
        match self.slots[reg.0 as usize] {
            Some(slot) => b.ins().stack_load(I64, I64, slot, 0),
            None => b.use_var(self.vars[reg.0 as usize]),
        }
    }

    fn set(&self, b: &mut FunctionBuilder, reg: VReg, value: Value) {
        match self.slots[reg.0 as usize] {
            Some(slot) => {
                b.ins().stack_store(I64, value, slot, 0);
            }
            None => b.def_var(self.vars[reg.0 as usize], value),
        }
    }

    /// Lists the registers `live` in the stack maps of the calls among the
    /// instructions made since there were `from`.
    fn map_calls(&self, b: &mut FunctionBuilder, from: usize, live: &[VReg]) {
        if live.is_empty() {
            return;
        }
        let dfg = &mut b.func.dfg;
        for inst in (from..dfg.num_insts()).map(|i| ir::Inst::from_u32(i as u32)) {
            if !dfg.insts[inst].opcode().is_safepoint() {
                continue;
            }
            for reg in live {
                let slot = self.slots[reg.0 as usize].expect("what a stack map lists has a slot");
                let entry = UserStackMapEntry {
                    ty: I64,
                    slot,
                    offset: 0,
                };
                dfg.append_user_stack_map_entry(inst, entry);
            }
        }
    }
}

/// The exception tag of a handler kind, which the code object's handlers
/// carry back.
fn handler_tag(kind: HandlerKind) -> ExceptionTag {
    ExceptionTag::from_u32(match kind {
        HandlerKind::Transaction => 1,
        HandlerKind::Trap => 2,
        HandlerKind::Dispose => 3,
    })
}

/// A call that continues at a handler when the code it called leaves a
/// transaction's attempt or traps (`Inst::TryCall`): Cranelift's
/// `try_call`, whose results arrive in a new block that the rest of the
/// LIR block goes on in. The callee is a function reference, or an
/// address.
fn emit_try_call(
    b: &mut FunctionBuilder,
    ctx: Value,
    regs: &Regs,
    callee: Result<FuncRef, Value>,
    args: &[VReg],
    dsts: &[VReg],
    handlers: &[(HandlerKind, cranelift_codegen::ir::Block)],
) {
    let (params, returns) = (args.len() as u32, dsts.len() as u32);
    let mut values = vec![ctx];
    values.extend(args.iter().map(|r| regs.get(b, *r)));
    let next = b.create_block();
    for _ in 0..returns {
        b.append_block_param(next, I64);
    }
    let rets: Vec<BlockArg> = (0..returns).map(BlockArg::TryCallRet).collect();
    let normal = b.func.dfg.block_call(next, &rets);
    let items: Vec<ExceptionTableItem> = handlers
        .iter()
        .map(|&(kind, handler)| {
            let exceptional = b.func.dfg.block_call(handler, &[]);
            ExceptionTableItem::Tag(handler_tag(kind), exceptional)
        })
        .collect();
    let sig = match callee {
        Ok(func) => b.func.dfg.ext_funcs[func].signature,
        Err(_) => b.import_signature(crag_signature(params, returns)),
    };
    let table = ExceptionTableData::new(sig, normal, items);
    let table = b.func.dfg.exception_tables.push(table);
    match callee {
        Ok(func) => b.ins().try_call(func, &values, table),
        Err(addr) => b.ins().try_call_indirect(addr, &values, table),
    };
    b.switch_to_block(next);
    let results = b.block_params(next).to_vec();
    for (dst, v) in dsts.iter().zip(results) {
        regs.set(b, *dst, v);
    }
}

/// The wrapper for a function whose frame exceeds the budget: the sized
/// check, then a tail call to the body, which follows in the same code
/// object.
///
/// The check may stop the task, and then it is the wrapper that holds what
/// was passed. So the wrapper is the start of the function itself, up to the
/// body's own check (`Homes::lead`): it computes the same registers from the
/// parameters and lists the same ones across its check. What a function
/// takes over is said in one place, for either check.
fn build_wrapper(lir: &LirFunction, isa: &dyn TargetIsa, needed: u32) -> Function {
    let sig = crag_signature(lir.params, lir.returns);
    let mut func = Function::with_name_signature(UserFuncName::default(), sig.clone());
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut func, &mut fb_ctx);
    let mut imports = Imports::default();

    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let args = b.block_params(entry).to_vec();
    let homes = Homes::of(lir);
    let held = homes.at_checks();
    let regs = Regs::new(&mut b, lir, held.iter().copied());
    receive(&mut b, entry, lir, &homes, &regs);
    for inst in &lir.blocks[0].insts[..homes.lead()] {
        emit_computing(&mut b, &regs, inst);
    }

    let check = b.func.dfg.num_insts();
    emit_stack_check(&mut b, &mut imports, args[0], needed);
    regs.map_calls(&mut b, check, &held);

    // `Local(0)` stands for the body; `compile` fills in its offset.
    let body = imports.get(&mut b, (NS_LOCAL, 0), sig);
    b.ins().return_call(body, &args);

    b.seal_all_blocks();
    b.finalize(isa.frontend_config());
    func
}

/// What the backend produced for one Cranelift function.
struct Compiled {
    code: Vec<u8>,
    align: u32,
    relocs: Vec<Reloc>,
    /// The relocations that name static data, by their place in `relocs`,
    /// with the data; their target is a placeholder until the data is
    /// placed.
    data_relocs: Vec<(usize, u32)>,
    stack_maps: Vec<StackMap>,
    handlers: Vec<CallHandler>,
    inlined_at: Vec<InlinedRange>,
    /// Distance from the frame pointer down to the stack pointer.
    frame_below_fp: u32,
}

impl Compiled {
    /// See `CodeObject::footprint`.
    fn footprint(&self, isa: &dyn TargetIsa, tail_args_growth: u32) -> u32 {
        // Return address and saved frame pointer, then the frame.
        2 * u32::from(isa.pointer_bytes()) + self.frame_below_fp + tail_args_growth
    }
}

/// Computes what depends on where the stack lies anew before each instruction
/// that uses it: the address of a slot, the stack or frame pointer, and sums
/// of these. The optimizer gives equal values one register and may keep it
/// across a call, but a call can move the stack (Plan §11.3.2), and then the
/// value points into the old one.
fn addresses_at_uses(func: &mut Function) {
    let mut fixed = HashSet::new();
    let mut cursor = FuncCursor::new(func);
    while cursor.next_block().is_some() {
        while let Some(inst) = cursor.next_inst() {
            // A sum is made anew where it is used, not where it stands.
            if cursor.func.dfg.insts[inst].opcode() == Opcode::Iadd {
                continue;
            }
            let args: Vec<Value> = cursor.func.dfg.inst_values(inst).collect();
            for arg in args {
                if let Some(anew) = address_anew(&mut cursor, arg, &mut fixed) {
                    let dfg = &mut cursor.func.dfg;
                    dfg.map_inst_values(inst, |v| if v == arg { anew } else { v });
                }
            }
        }
    }
}

/// The value computed anew at the cursor, if it depends on where the stack
/// lies; else it is one of the `fixed` ones from then on.
fn address_anew(
    cursor: &mut FuncCursor,
    value: Value,
    fixed: &mut HashSet<Value>,
) -> Option<Value> {
    if fixed.contains(&value) {
        return None;
    }
    let def = cursor.func.dfg.value_def(value).inst();
    let anew = def.and_then(|def| {
        let data = cursor.func.dfg.insts[def];
        match (data.opcode(), data) {
            (
                _,
                InstructionData::StackAddr {
                    stack_slot, offset, ..
                },
            ) => Some(cursor.ins().stack_addr(I64, stack_slot, offset)),
            (Opcode::GetStackPointer, _) => Some(cursor.ins().get_stack_pointer(I64)),
            (Opcode::GetFramePointer, _) => Some(cursor.ins().get_frame_pointer(I64)),
            (Opcode::Iadd, InstructionData::Binary { args: [a, b], .. }) => {
                let x = address_anew(cursor, a, fixed);
                let y = address_anew(cursor, b, fixed);
                (x.is_some() || y.is_some())
                    .then(|| cursor.ins().iadd(x.unwrap_or(a), y.unwrap_or(b)))
            }
            _ => None,
        }
    });
    if anew.is_none() {
        fixed.insert(value);
    }
    anew
}

fn run_backend(
    isa: &dyn TargetIsa,
    func: Function,
    keys: &[SlotKey],
) -> Result<Compiled, CodegenError> {
    let failed = |e| CodegenError::Backend(format!("{e:?}"));
    let mut ctx = Context::for_function(func);
    // What `Context::compile` does, with a step in between.
    let control = &mut ControlPlane::default();
    ctx.optimize(isa, control).map_err(failed)?;
    addresses_at_uses(&mut ctx.func);
    let compiled = isa
        .compile_function(
            &ctx.func,
            &ctx.domtree,
            &mut Default::default(),
            false,
            control,
        )
        .map_err(failed)?
        .apply_params(&ctx.func.params);
    let buffer = &compiled.buffer;
    let names = ctx.func.params.user_named_funcs();

    let mut relocs = Vec::new();
    let mut data_relocs = Vec::new();
    for reloc in buffer.relocs() {
        let unsupported = || CodegenError::UnsupportedRelocation(format!("{reloc:?}"));
        if reloc.kind != ClifReloc::Abs8 {
            return Err(unsupported());
        }
        let FinalizedRelocTarget::ExternalName(ExternalName::User(name)) = &reloc.target else {
            return Err(unsupported());
        };
        let name = &names[*name];
        let target = match name.namespace {
            NS_FUNCTION => RelocTarget::Function(FuncId(name.index)),
            NS_RUNTIME => RelocTarget::Runtime(
                RuntimeFn::from_index(u64::from(name.index)).ok_or_else(unsupported)?,
            ),
            NS_LOCAL => RelocTarget::Local(name.index),
            NS_SLOT => RelocTarget::Slot(*keys.get(name.index as usize).ok_or_else(unsupported)?),
            NS_CELL => RelocTarget::Cell(*keys.get(name.index as usize).ok_or_else(unsupported)?),
            NS_DATA => {
                data_relocs.push((relocs.len(), name.index));
                RelocTarget::Local(0)
            }
            NS_NATIVE if name.index.is_multiple_of(2) => RelocTarget::Native(name.index / 2),
            NS_NATIVE => RelocTarget::NativeLibrary(name.index / 2),
            _ => return Err(unsupported()),
        };
        relocs.push(Reloc {
            offset: reloc.offset,
            kind: RelocKind::Abs64,
            target,
            addend: reloc.addend,
        });
    }

    let mut stack_maps: Vec<StackMap> = buffer
        .user_stack_maps()
        .iter()
        .map(|(return_offset, _, map)| StackMap {
            return_offset: *return_offset,
            slots: map.entries().map(|(_, offset)| offset).collect(),
        })
        .collect();
    stack_maps.sort_by_key(|m| m.return_offset);

    // `Inst::Inlined` numbers the code of inlined calls from one.
    let mut inlined_at: Vec<InlinedRange> = Vec::new();
    for s in buffer.get_srclocs_sorted() {
        if s.loc.is_default() || s.loc.bits() == 0 || s.start == s.end {
            continue;
        }
        match inlined_at.last_mut() {
            Some(last) if last.end == s.start && last.inlined == s.loc.bits() => last.end = s.end,
            _ => inlined_at.push(InlinedRange {
                start: s.start,
                end: s.end,
                inlined: s.loc.bits(),
            }),
        }
    }

    let mut handlers = Vec::new();
    for site in buffer.call_sites() {
        for handler in site.exception_handlers {
            if let FinalizedMachExceptionHandler::Tag(tag, handler_offset) = handler {
                let frame_offset = site.frame_offset.ok_or_else(|| {
                    CodegenError::Backend("a call with a handler has no frame offset".into())
                })?;
                let kind = match tag.as_u32() {
                    1 => HandlerKind::Transaction,
                    3 => HandlerKind::Dispose,
                    _ => HandlerKind::Trap,
                };
                handlers.push(CallHandler {
                    return_offset: site.ret_addr,
                    handler_offset: *handler_offset,
                    frame_offset,
                    kind,
                });
            }
        }
    }
    handlers.sort_by_key(|h| h.return_offset);

    let frame = buffer
        .frame_layout()
        .ok_or_else(|| CodegenError::Backend("the backend reported no frame layout".into()))?;
    Ok(Compiled {
        code: buffer.data().to_vec(),
        align: buffer.alignment,
        relocs,
        data_relocs,
        stack_maps,
        handlers,
        inlined_at,
        frame_below_fp: frame.frame_to_fp_offset,
    })
}
