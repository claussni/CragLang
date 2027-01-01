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

//! Crag's types and type inference (Implementation Plan §11.4.7).
//!
//! Written types are lowered to interned `Ty` terms: `type_def` and
//! `signature` lower declarations, `result_type` and `value_type` give
//! the types other bodies use: a call gives the callee's success type and
//! the errors inferred for its recursive group (§11.5.2). `bounds`,
//! `form_def` and `slots` lower what generic functions require, and
//! `instantiate` fits type arguments to them (§11.5.3). `body_types`
//! infers one body: a type for every expression, pattern and binding, the
//! target of every call, and the type errors.

extern crate crag_db as salsa;

mod c;
mod canonical;
pub use c::{CForm, NON_FINITE};
mod case;
mod decision;
mod def;
mod derive;
mod effect;
mod escape;
mod generic;
mod group;
mod handler;
mod infer;
mod marker;
mod overload;
mod refine;
mod relate;
mod resource;
mod result;
mod transport;
mod ty;

use crag_db::Db;
use crag_hir::{ItemKind, ModuleId, Owner, Program, c_function, owners};

pub use canonical::{TypeHash, type_hash};
pub use case::{ListLen, Value};
pub use decision::{Bindings, DecisionTree, Position, Step, decision_tree};
pub use def::{
    FieldDef, HeaderKind, SigParam, Signature, TypeDef, TypeDefKind, TypeHeader, alias_target,
    c_out, c_signature, is_cstr, is_public, place_positional, prelude_item, signature, type_def,
    type_header, type_parent,
};
pub use derive::{Derived, derived_op, derived_parts, hidden_types, opens};
pub use effect::{EffectSet, Restriction};
pub use escape::{BindingsOnly, EscapeLevel, Escapes, may_dispose};
pub use generic::{
    Bounds, CallSite, Filling, FitError, FormBound, FormDef, Instance, MarkerBound, Part, Slot,
    Unstated, Written, bounds, form_def, instantiate, param_bound, part_of, slots,
    type_param_names, written_show,
};
pub use group::{
    Group, GroupMember, error_members, error_type, function_effects, group_errors, group_of,
    param_escapes, reaches, recursion_errors, recursive_group, result_type, success_members,
    success_type, value_type,
};
pub use handler::{
    Handler, HandlerCode, Handlers, dispose_handler, lifecycle_handler, type_handlers,
};
pub use infer::{constant as literal_value, is_source, is_text};
pub use marker::{NotSolid, SolidStep, Why, carries, holds_function, holds_secret};
pub use overload::{
    FinalError, Ranked, Specificity, compare_param, final_errors, most_specific, overload_errors,
};
pub use refine::int_bounds;
pub use relate::{
    declared_fields, fields_of, is_subtype, join, normalize, parent, record_subtypes, subst,
    tested, unrefined,
};
pub use resource::{resource_form, resource_type};
pub use result::{
    Callee, Dispatch, DispatchArm, ErrorKind, Escape, Exit, InferenceResult, Iteration, Optional,
    Site, TypeError,
};
pub use transport::{Untransported, module_values};
pub use ty::{Builtin, Ty, TyKind};

/// The types of a body: a function, a module-level `let`, a test, or the
/// field defaults of a type declaration.
pub fn body_types<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: Owner<'db>,
) -> &'db InferenceResult<'db> {
    group::Stage::Free.asserts("body_types");
    checked_types(db, program, owner)
}

#[crag_db::tracked(returns(ref), cycle_result = body_types_cycle)]
fn checked_types<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: Owner<'db>,
) -> InferenceResult<'db> {
    infer::infer_checked(db, program, owner)
}

/// What inference needs of another body is in a solution (`group`). Only the
/// check of an `embed` asks for the types of a body, that of a type, which asks
/// for no other. Should there be a circle all the same, Salsa gives this result
/// to every body in it, whatever they computed, so it carries an error.
fn body_types_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _owner: Owner<'db>,
) -> InferenceResult<'db> {
    InferenceResult {
        errors: vec![group::unresolved()],
        ..InferenceResult::default()
    }
}

/// Every type error of a module, with the owner of the body it is in,
/// whose source map gives its range.
pub fn module_type_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(Owner<'db>, TypeError<'db>)> {
    let mut errors: Vec<(Owner<'db>, TypeError<'db>)> = overload_errors(db, program, module)
        .iter()
        .chain(recursion_errors(db, program, module))
        .chain(&derive::ban_errors(db, program, module))
        .chain(&c::c_errors(db, program, module))
        .chain(&marker::marker_errors(db, program, module))
        .chain(&resource::resource_errors(db, program, module))
        .map(|(item, e)| (Owner::Item(*item), e.clone()))
        .collect();
    for owner in owners(db, module) {
        // `c_errors` checks the types of C functions. The general checks
        // would refuse a plain `CPtr` for its missing argument, although it
        // "is `void*`" (§16.2), which the checker doesn't know yet.
        if let Owner::Item(item) = owner
            && c_function(db, item).is_some()
        {
            continue;
        }
        if let Owner::Item(item) = owner
            && *item.kind(db) == ItemKind::Type
        {
            let def = type_def(db, program, item);
            errors.extend(def.errors.iter().map(|e| (owner, e.clone())));
            let handlers = type_handlers(db, program, item);
            errors.extend(handlers.errors.iter().map(|e| (owner, e.clone())));
        }
        if let Owner::Item(item) = owner {
            let found = match *item.kind(db) {
                ItemKind::Function | ItemKind::Type => &bounds(db, program, item).errors,
                ItemKind::Form => &form_def(db, program, item).errors,
                _ => &Vec::new(),
            };
            errors.extend(found.iter().map(|e| (owner, e.clone())));
        }
        let result = body_types(db, program, owner);
        errors.extend(result.errors.iter().map(|e| (owner, e.clone())));
        let private = transport::private_type_errors(db, program, owner);
        errors.extend(private.into_iter().map(|e| (owner, e)));
    }
    errors
}
