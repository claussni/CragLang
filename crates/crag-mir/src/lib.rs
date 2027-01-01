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

//! The MIR builder (Implementation Plan §11.4.9): a typed body as a
//! control-flow graph in which every operation is explicit.
//!
//! `mir` builds an instance's graph from its HIR and its types, with
//! `case` lowered through a decision tree. Passes then make the rest
//! explicit: closures that a tail call takes along go on the heap, since
//! the call pops the side stack (§5.6.3); the checks of arithmetic, which
//! trap on overflow and on a zero divisor (§3.1.1, §3.1.4); and the
//! reference counts, which follow from a liveness analysis so that a value
//! is released right after its last use, with the parameters a function
//! only reads borrowed from its caller (§11.10.1). In the optimizing tier,
//! small callees and calls of known small closures are inlined before the
//! counts are placed, a record that dies gives its box and its fields to
//! what is built from it after, and a part read out of a value that
//! outlives it is borrowed from it rather than counted.

extern crate crag_db as salsa;

mod borrow;
mod build;
mod checks;
mod elide;
mod handlers;
mod inline;
mod ir;
mod liveness;
mod points;
mod reuse;
mod tail;

use std::collections::HashSet;

use crag_db::Db;
use crag_hir::{ExprId, Owner, Program};
use crag_types::{Filling, Handler, HandlerCode, Instance, Part, Ty};

pub use borrow::borrows;
pub use build::{has_derived_code, place};
pub use checks::insert_overflow_checks;
pub use elide::elide_rc;
pub use inline::{
    ClosureEnv, InlineCost, KnownClosure, inline_call, known_closure, should_inline,
    specialize_closure_call,
};
pub use ir::{
    BUDGET, BinOp, Block, BlockId, CastOp, ClosurePlacement, CmpOp, Constant, Inlined, Intrinsic,
    Local, LocalDecl, MirBody, Operand, Place, Rvalue, Statement, TREE, TREE_HASH, Terminator,
    TrapKind, WIRE,
};
pub use liveness::{Lent, Liveness, compute_liveness, insert_counts};
pub use reuse::insert_reuse;

/// A function, test or module-level value, or the code of a closure in
/// one: what code is generated for. A generic function has code only per
/// instance (§11.5.10): with concrete type arguments, and the functions
/// that fill its slots, each an instance as concrete.
///
/// Its index is the function's id in images and must not name another
/// instance later in the session, so it is never collected.
#[crag_db::interned(debug, revisions = usize::MAX)]
pub struct InstanceKey<'db> {
    pub owner: Owner<'db>,
    #[returns(ref)]
    pub args: Vec<Ty<'db>>,
    #[returns(ref)]
    pub fillings: Vec<Instance<'db>>,
    /// For a derived function and its walk, the functions of their own
    /// that the parts of its type argument have where it is called
    /// (§19.11), as concrete as the instance.
    #[returns(ref)]
    pub parts: Vec<(Part<'db>, Instance<'db>)>,
    pub entry: Entry,
}

impl<'db> InstanceKey<'db> {
    /// The body of an owner that is not generic.
    pub fn body(db: &'db dyn Db, owner: Owner<'db>) -> InstanceKey<'db> {
        InstanceKey::new(db, owner, Vec::new(), Vec::new(), Vec::new(), Entry::Body)
    }

    /// The body of a concrete instance of a function: its type arguments,
    /// and slot fillings and parts that name no slot.
    pub fn of(db: &'db dyn Db, instance: &Instance<'db>) -> InstanceKey<'db> {
        let function = |f: &Filling<'db>| match f {
            Filling::Function(i) => Some(i.clone()),
            Filling::Slot(_) => None,
        };
        let fillings: Vec<Instance<'db>> = instance.fillings.iter().filter_map(function).collect();
        let parts: Vec<(Part<'db>, Instance<'db>)> = instance
            .parts
            .iter()
            .filter_map(|(part, f)| Some((*part, function(f)?)))
            .collect();
        InstanceKey::new(
            db,
            Owner::Item(instance.function),
            instance.args.clone(),
            fillings,
            parts,
            Entry::Body,
        )
    }

    /// Another entry of the same instance.
    pub fn with_entry(self, db: &'db dyn Db, entry: Entry) -> InstanceKey<'db> {
        InstanceKey::new(
            db,
            *self.owner(db),
            self.args(db).clone(),
            self.fillings(db).clone(),
            self.parts(db).clone(),
            entry,
        )
    }
}

/// Which code of an owner an instance is (§11.5.9). Every entry but the
/// body, a default, dispose code and its like is called as a function value: its
/// first parameter is the environment, a box or null.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Entry {
    Body,
    /// A closure literal or `lazy` expression, or the body of a local
    /// function, by its expression.
    Closure(ExprId),
    /// A declared function used as a value, by the expression that names
    /// it: it calls the function with its arguments, split by the members
    /// of union parameters when the value is lifted (§11.5.5).
    Function(ExprId),
    /// The default of a parameter or a field, by its expression: called
    /// with the parameters before it where a call or a construction
    /// leaves it out.
    Default(ExprId),
    /// The dispose code of a type with an `on Dispose` handler: called
    /// with a box of the type, or of a subtype, whose count reached zero,
    /// it calls the handler (§11.6.11).
    Dispose,
    /// The code of the type `TrapSignal`: emits the trap that the calling
    /// code took last as a signal, as the dispose code of a type does with
    /// the one that ended its handler (Specification §8.3, §13.3).
    TrapSignal,
    /// The code that delivers a signal of the type that is its key's type
    /// argument: called with the signal, it runs the handler (Specification
    /// §11.3).
    Deliver,
    /// The part of a module-level `let` with a pattern that its value
    /// binds to the item's name: the whole value, which its code keeps,
    /// matched against the pattern.
    Part,
    /// The value conditions of a type: called with a value of the type,
    /// it gives the number, from one, of the first that fails, or zero
    /// (§3.10.1).
    Check,
    /// A function value called as a value of another function type, whose
    /// parameters or result are laid out differently, as a member is from
    /// its union: its environment holds the value, and it converts the
    /// arguments to the value's parameters and the value's result to its
    /// own. Its key's type arguments are the two function types.
    Adapter,
}

impl Entry {
    /// Whether the code takes an environment first.
    pub fn takes_env(self) -> bool {
        !matches!(
            self,
            Entry::Body
                | Entry::Default(_)
                | Entry::Dispose
                | Entry::TrapSignal
                | Entry::Deliver
                | Entry::Part
                | Entry::Check
        )
    }
}

/// The code a lifecycle handler runs: a function's body, or the code of a
/// closure of the declaring type, which takes an environment first.
pub fn handler_code<'db>(db: &'db dyn Db, handler: &Handler<'db>) -> InstanceKey<'db> {
    match &handler.code {
        HandlerCode::Function(function) => InstanceKey::of(db, function),
        HandlerCode::Closure { item, args, expr } => InstanceKey::new(
            db,
            Owner::Item(*item),
            args.clone(),
            Vec::new(),
            Vec::new(),
            Entry::Closure(*expr),
        ),
    }
}

/// How code is compiled (Compiler Architecture §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Tier {
    Baseline,
    /// The MIR optimizer's passes and Cranelift's speed setting
    /// (Implementation Plan §11.10.1, §11.10.2), still behind slots.
    Optimizing,
    /// The baseline tier with fuel checks (Implementation Plan §11.6.6),
    /// for code run at compile time or received from elsewhere. Its MIR is
    /// the baseline tier's.
    Metered,
    /// The optimizing tier without the debugger's steps, for the functions
    /// that baseline code counted as hot (Implementation Plan §11.10.2). No
    /// task stops in it: a breakpoint sends the function back to its
    /// baseline code (Specification §20.3).
    Hot,
    /// The optimizing tier for release builds (Implementation Plan
    /// §11.10.3): no steps either, and calls go straight to their callees
    /// instead of through slots. Its MIR is the `Hot` tier's.
    Release,
}

impl Tier {
    /// The tier `crag run`, `crag test` and the images compile in: the
    /// baseline, or the optimizing tier with `CRAG_OPT=1` in the
    /// environment, so that a whole test run goes through the MIR
    /// optimizer. Read once.
    pub fn compiled() -> Tier {
        static OPT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        match *OPT.get_or_init(|| std::env::var("CRAG_OPT").is_ok_and(|v| v == "1")) {
            true => Tier::Optimizing,
            false => Tier::Baseline,
        }
    }
}

/// The MIR of an instance; none for what has no body, such as a builtin
/// function of the prelude (§19.2) or a type.
#[crag_db::tracked(returns(ref))]
pub fn mir<'db>(
    db: &'db dyn Db,
    program: Program,
    instance: InstanceKey<'db>,
    tier: Tier,
) -> Option<MirBody<'db>> {
    if tier == Tier::Metered {
        return mir(db, program, instance, Tier::Baseline).clone();
    }
    if tier == Tier::Release {
        return mir(db, program, instance, Tier::Hot).clone();
    }
    if tier == Tier::Hot {
        let mut body = mir(db, program, instance, Tier::Optimizing).clone()?;
        for block in &mut body.blocks {
            block
                .statements
                .retain(|s| !matches!(s, Statement::Step { .. }));
        }
        return Some(body);
    }
    let mut body = built(db, program, instance).clone()?;
    if tier == Tier::Optimizing {
        inline::inline_calls(db, program, instance, &mut body);
    }
    let lent = borrow::lend(db, program, instance, &mut body);
    let live = compute_liveness(&body, lent.clone());
    let types: Vec<_> = body.locals.iter().map(|l| l.ty).collect();
    insert_counts(&mut body, &live, &|l| {
        crag_types::may_dispose(db, program, types[l.index()])
    });
    if tier == Tier::Optimizing {
        insert_reuse(db, program, &mut body);
        elide_rc(db, program, &mut body, &lent);
    }
    if cfg!(debug_assertions) {
        let points = points::Points::of(db, program, &body);
        let references = || points::check_references(&points, &body, &lent);
        if let Err(wrong) = handlers::check_exits(&body).and_then(|()| references()) {
            panic!("the MIR leaves wrongly: {wrong}\n{}", body.pretty(db));
        }
    }
    Some(body)
}

/// The MIR of an instance before its reference counts, which depend on
/// the parameters its callees borrow.
#[crag_db::tracked(returns(ref))]
fn built<'db>(
    db: &'db dyn Db,
    program: Program,
    instance: InstanceKey<'db>,
) -> Option<MirBody<'db>> {
    let mut body = build::build(db, program, instance)?;
    let types: Vec<_> = body.locals.iter().map(|l| l.ty).collect();
    tail::place_closures(&mut body, &|l| {
        crag_types::may_dispose(db, program, types[l.index()])
    });
    insert_overflow_checks(&mut body);
    Some(body)
}

/// The instances the roots reach (§11.5.10): the roots, those with MIR
/// that they call or whose code they make as values, and so on, each
/// once, in the order a depth-first walk reaches them. A generic function is reached only as
/// instances, with the type arguments and slot fillings of each call.
pub fn collect_instances<'db>(
    db: &'db dyn Db,
    program: Program,
    roots: &[InstanceKey<'db>],
    tier: Tier,
) -> Vec<InstanceKey<'db>> {
    let mut seen: HashSet<InstanceKey<'db>> = HashSet::new();
    let mut out = Vec::new();
    let mut pending: Vec<InstanceKey<'db>> = roots.iter().rev().copied().collect();
    while let Some(instance) = pending.pop() {
        if !seen.insert(instance) {
            continue;
        }
        let Some(body) = mir(db, program, instance, tier) else {
            continue;
        };
        out.push(instance);
        pending.extend(body.callees().into_iter().rev());
        // Inlined callees are compiled too, so that reports know them.
        pending.extend(body.inlined.iter().rev().map(|call| call.func));
    }
    out
}
