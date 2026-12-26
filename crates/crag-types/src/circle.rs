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

//! Functions of a resource form that go in a circle (Specification §23.2
//! rule 3).
//!
//! A function that only borrows may fill a slot of a resource form with the
//! form itself as its bound, as `look[U: Looks]` for `Looks`: whether a type
//! fits the form is known from its declaration. Its instance for `Two` then
//! asks for all functions of the form for `Two`, itself among them, and so
//! on. `generic::instantiate` ends this by an instance without fillings.
//! That is all a body needs that calls nothing through the slots left open.
//! One that does has no code to call yet, and the call that makes the
//! instance is refused here, once every body is typed: while they are, what
//! a body calls is not known.

use crag_db::Db;
use crag_hir::{ExprId, ItemId, ItemKind, ModuleId, Owner, Program, owners};

use crate::body_types;
use crate::generic::{Filling, Instance, bounds, form_def, slots};
use crate::handler::{HandlerCode, type_handlers};
use crate::resource::lacks_function;
use crate::result::{Callee, ErrorKind, InferenceResult, Iteration, Site, TypeError};

/// The calls of a module, and the handlers of its types, whose instance
/// calls through a slot that was left open to end a circle.
pub(crate) fn circle_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(Owner<'db>, TypeError<'db>)> {
    let mut errors = Vec::new();
    for owner in owners(db, module) {
        let mut check = |id: ExprId, instance: &Instance<'db>| {
            if calls_open(db, program, instance) {
                let kind = ErrorKind::Unsupported(
                    "functions of a resource form that call the form's functions through a bound \
                     on the form itself, in a circle,",
                );
                let site = Site::Expr(id);
                errors.push((owner, TypeError { site, kind }));
            }
        };
        for (id, filling) in fillings(body_types(db, program, owner)) {
            if let Filling::Function(instance) = filling {
                check(id, &instance);
            }
        }
        if let Owner::Item(item) = owner
            && *item.kind(db) == ItemKind::Type
        {
            for handler in &type_handlers(db, program, item).handlers {
                if let HandlerCode::Function(instance) = &handler.code {
                    check(handler.clause, instance);
                }
            }
        }
    }
    errors
}

/// Whether running an instance reaches an instance that calls through one
/// of its slots and has no fillings.
fn calls_open<'db>(db: &'db dyn Db, program: Program, instance: &Instance<'db>) -> bool {
    let function = instance.function;
    let used = used_slots(db, program, function);
    if instance.fillings.len() < slots(db, program, function).len() {
        return !used.is_empty() && !lacks_any(db, program, instance);
    }
    let called = used
        .iter()
        .filter_map(|&k| instance.fillings.get(k as usize));
    called
        .chain(instance.parts.iter().map(|(_, part)| part))
        .any(|filling| matches!(filling, Filling::Function(i) if calls_open(db, program, i)))
}

/// Whether an instance has no fillings because a type lacks a function of
/// its form, which the declaration of the type reports (E0668).
fn lacks_any<'db>(db: &'db dyn Db, program: Program, instance: &Instance<'db>) -> bool {
    let function = instance.function;
    bounds(db, program, function).forms.iter().any(|bound| {
        let bound = bound.subst(db, program, function, &instance.args);
        form_def(db, program, bound.form)
            .slots
            .iter()
            .any(|&slot| lacks_function(db, program, &bound, slot))
    })
}

/// The slots of a generic function that its body calls, or hands to what it
/// calls, by their index.
#[crag_db::tracked(returns(ref))]
fn used_slots<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> Vec<u32> {
    fn collect<'db>(filling: &Filling<'db>, used: &mut Vec<u32>) {
        match filling {
            Filling::Slot(k) => used.push(*k),
            Filling::Function(instance) => {
                let parts = instance.parts.iter().map(|(_, part)| part);
                for f in instance.fillings.iter().chain(parts) {
                    collect(f, used);
                }
            }
        }
    }
    let mut used = Vec::new();
    if !slots(db, program, function).is_empty() {
        for (_, filling) in fillings(body_types(db, program, Owner::Item(function))) {
            collect(&filling, &mut used);
        }
        used.sort_unstable();
        used.dedup();
    }
    used
}

/// What a body calls that is an instance of a generic function or a slot,
/// with where it does.
fn fillings<'db>(types: &InferenceResult<'db>) -> Vec<(ExprId, Filling<'db>)> {
    fn collect<'db>(id: ExprId, callee: &Callee<'db>, out: &mut Vec<(ExprId, Filling<'db>)>) {
        match callee {
            Callee::Instance(instance) => out.push((id, Filling::Function(instance.clone()))),
            Callee::Slot(k) => out.push((id, Filling::Slot(*k))),
            Callee::Dispatch(dispatch) => {
                for arm in &dispatch.arms {
                    collect(id, &arm.callee, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (id, callee) in &types.callees {
        collect(*id, callee, &mut out);
    }
    for (id, iteration) in &types.iterations {
        match iteration {
            Iteration::Listed(f) => out.push((*id, f.clone())),
            Iteration::Stepped { next, compare } => {
                out.extend([(*id, next.clone()), (*id, compare.clone())]);
            }
        }
    }
    out.extend(types.shows.iter().cloned());
    out
}
