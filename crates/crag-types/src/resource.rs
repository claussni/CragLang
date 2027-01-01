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

//! Linear resources (Specification Chapter 23), as far as the binding
//! form of §23.3 reaches.
//!
//! A form with a `consume` function is a resource form, and a type that
//! names one in its `is` clause is a resource type (§23.2). The rules of
//! the declarations are checked per module; the rules of a body are
//! checked by one walk over its structured control flow, beside the
//! effect and escape walks:
//!
//! - only an `ext` binding names a resource (§23.1);
//! - an acquirer call or a resource constructor stands only where an
//!   `ext` binding or an acquirer's result takes it (§23.3.1);
//! - a borrow, a value of a resource type, is not stored, returned,
//!   captured by an escaping closure or released (§23.3.3);
//! - the owner releases its resource exactly once on every path out of
//!   its scope, in its own scope, and uses it no more (§23.3.4).
//!
//! A type parameter that is required to be a resource, by `where T is
//! Resource` or by a resource form as its bound, counts as a resource
//! type inside its function. One that appears only as the `T` of `Ext[T]`
//! takes any type, and every other stands for value types only
//! (`param_kind`; §23.1 item 2).
//! A type whose parent or field is a resource type names a form of its
//! own, and has no other (§23.5.4; ruling 31 of 2026-12-25).
//!
//! What the walk does not follow is closed by what a resource type may
//! take part in (rulings 10 to 12 there): it has only resource types as
//! parents and fits no other type, which `relate::is_subtype` says; a
//! type parameter that takes one has no bound but resource forms and
//! resource types; and a resource form is fitted only by a type that declares it, which
//! `generic::instantiate` asks `declares` here. Where bounds are fitted
//! and lowered, `generic` also says that no ordinary form is asked of a
//! type that holds a resource type, and that a consume function fills
//! only a consume slot (rulings 13 and 14). An `on` handler that names a
//! resource binding holds it for the rest of its block (ruling 15).
//!
//! Traps and cancellation are not paths: `Dispose` is their backstop
//! (§23.6). `using`, moves and types that hold resources (§23.4,
//! §23.3.1, §23.5.4) are not checked here yet.

use std::collections::{HashMap, HashSet};

use crag_db::Db;
use crag_hir::{
    BindingId, BindingKind, Body, Expr, ExprId, FieldArg, ItemId, ItemKind, Marker, ModuleId, Name,
    Owner, Polarity, Program, Resolution, Stmt, StrPart, TypeRef, TypeRefId, hir_body, item_tree,
    module_scope, type_identity,
};

use crate::def::{TypeDefKind, TypeLowerer, signature, type_def, type_header};
use crate::effect::ext_access;
use crate::escape::{EscapeLevel, Escapes};
use crate::generic::{
    Filling, FitError, FormBound, MarkerBound, bind, bounds, bounds_follow, form_def, mentions,
    mentions_any, slots, type_param_names,
};
use crate::group::{Solving, stated_in};
use crate::handler::{declaring, is_dispose_handler};
use crate::relate::{is_subtype, parent, subst, widened_resource};
use crate::result::{Callee, ErrorKind, Escape, Exit, Site, TypeError};
use crate::ty::{Builtin, Ty, TyKind};

/// Whether a form is a resource form: one of its functions is marked
/// `consume` (§23.2).
#[crag_db::tracked(returns(copy))]
pub fn resource_form<'db>(db: &'db dyn Db, program: Program, form: ItemId<'db>) -> bool {
    hir_body(db, program, Owner::Item(form))
        .form
        .as_ref()
        .is_some_and(|f| f.slots.iter().any(|s| s.consume))
}

/// The resource forms a type names in its own `is` clause, which make it
/// a resource type (§23.2 rule 2): defining the functions is not enough,
/// and the forms of a parent are the parent's, since its consume
/// functions would leave the rest unreleased (§23.2 rule 3; ruling 31 of
/// 2026-12-25).
#[crag_db::tracked(returns(ref))]
pub(crate) fn resource_forms<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> Vec<ItemId<'db>> {
    if *item.kind(db) != ItemKind::Type {
        return Vec::new();
    }
    let body = hir_body(db, program, Owner::Item(item));
    let Some(decl) = body.type_decl.as_ref() else {
        return Vec::new();
    };
    let scope = module_scope(db, program, *item.module(db));
    decl.markers
        .iter()
        .filter(|(_, negated)| !negated)
        .filter_map(|(name, _)| match scope.resolve(*name) {
            Some(Resolution::Form(form)) if resource_form(db, program, *form) => Some(*form),
            _ => None,
        })
        .collect()
}

/// The resource forms that bound a type parameter, by its index, which
/// give it their functions (§23.2 rule 2). One that is only required to
/// carry the marker has none that is known.
fn bounding_forms<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    index: u32,
) -> Vec<ItemId<'db>> {
    bounds(db, program, owner)
        .forms
        .iter()
        .filter(|b| {
            resource_form(db, program, b.form)
                && matches!(b.args.first().map(|t| t.kind(db)),
                    Some(TyKind::Param(Some(o), i, _)) if *o == owner && *i == index)
        })
        .map(|b| b.form)
        .collect()
}

/// The named type that bounds a type parameter, as source writes it.
/// Without `where T is Resource` beside it, the parameter stands for value
/// types only, also with a resource type as its bound (§23.1 item 2;
/// ruling 30 of 2026-12-25).
fn named_bound<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    index: u32,
) -> Option<String> {
    let bounds = bounds(db, program, owner);
    let (_, ty) = bounds.types.iter().find(|(i, _)| *i == index)?;
    Some(ty.display(db))
}

/// The resource forms of a type: of a declared type, or of a type
/// parameter by its bounds. None for a type that is no resource type.
fn forms_of<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Vec<ItemId<'db>> {
    match ty.kind(db) {
        TyKind::Named(item, _) => resource_forms(db, program, *item).clone(),
        TyKind::Param(Some(owner), index, _) => bounding_forms(db, program, *owner, *index),
        _ => Vec::new(),
    }
}

/// Whether a type fits a resource form: it names the form with `is`, or
/// is a type parameter the form bounds. Defining the functions is not
/// enough, nor is a parent that names it (§23.2 rule 2; ruling 31 of
/// 2026-12-25).
pub(crate) fn declares<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    form: ItemId<'db>,
) -> bool {
    forms_of(db, program, ty).contains(&form)
}

/// Whether a type is a resource type: a declared type that names a
/// resource form in its `is` clause (§23.2), or a type parameter that is
/// required to be one, by the marker `Resource` or by a resource form
/// (§23.1 item 2).
///
/// A type that holds a resource and names no form is none here: its
/// declaration is refused (§23.5.4), and nothing follows from it.
#[crag_db::tracked(returns(copy))]
pub fn resource_type<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    match ty.kind(db) {
        TyKind::Named(item, _) => !resource_forms(db, program, *item).is_empty(),
        TyKind::Param(Some(owner), index, _) => {
            param_kind(db, program, *owner, *index) == ParamKind::Resource
        }
        // The successes of a type parameter, while it is one (§8.1): a
        // resource type is no error, so it is among them.
        TyKind::Builtin(Builtin::Oks, args) => args
            .iter()
            .any(|&t| !resource_members(db, program, t).is_empty()),
        _ => false,
    }
}

/// What a type parameter stands for (§23.1 item 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub(crate) enum ParamKind {
    /// Resource types only: it is required to carry the marker
    /// `Resource`, by `where` or by a resource form as its bound.
    Resource,
    /// Any type: nothing is required of it, and it appears in the written
    /// signature of a function only as the `T` of `Ext[T]`.
    Either,
    /// Value types only: every other. It counts as `not Resource`.
    Value,
}

/// What the type parameter `index` of `owner` stands for.
#[crag_db::tracked(returns(copy))]
pub(crate) fn param_kind<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    index: u32,
) -> ParamKind {
    // The type parameter of a resource form is the resource type (§23.2
    // rule 4).
    if *owner.kind(db) == ItemKind::Form && resource_form(db, program, owner) && index == 0 {
        return ParamKind::Resource;
    }
    let bounds = bounds(db, program, owner);
    let marker = |polarity| MarkerBound::new(index, Marker::Resource, polarity);
    if bounds.markers.contains(&marker(Polarity::Carries)) {
        return ParamKind::Resource;
    }
    // A bound or a requirement is part of the signature, that of another
    // type parameter included: one that names this parameter only as the
    // `T` of `Ext[T]` leaves it open.
    let outside = |ty: Ty<'db>| outside_ext(db, ty, owner, index);
    let required = bounds
        .types
        .iter()
        .any(|&(i, bound)| i == index || outside(bound))
        || bounds.markers.iter().any(|m| m.param == index)
        || bounds
            .forms
            .iter()
            .chain(bounds.any_of.iter().flatten())
            .any(|f| f.args.iter().any(|&t| outside(t)));
    if required || *owner.kind(db) != ItemKind::Function {
        return ParamKind::Value;
    }
    let sig = signature(db, program, owner);
    let mut written = sig.params.iter().map(|p| p.ty).chain(sig.result);
    let names = |ty: Ty<'db>| mentions(db, ty, owner, &|i| i == index);
    let mut named = written.clone().filter(|&ty| names(ty)).peekable();
    if named.peek().is_some() && !written.any(outside) {
        ParamKind::Either
    } else {
        ParamKind::Value
    }
}

/// The type arguments that give a resource, or a type that may hold one,
/// to a type parameter of `owner` that stands for value types only (§23.1
/// item 2). `owner` is a function or a type; a type that is no resource
/// type takes none for holding one, which is asked of the type itself.
///
/// The routes by which a type parameter gets a type come here:
///
/// - `generic::instantiate`, for a call, a function value, an `on` handler,
///   what fills a slot at any depth, and a value built of a type
///   (`Infer::fit_built`), by a construction, a conversion or the name of a
///   tag or a unit record;
/// - `generic::check_markers`, for the choice among overloads;
/// - `generic::bounds_follow`, for a function of a form at the declaration
///   of its type;
/// - `generic::nominal_fit`, for the arguments of the type a resource form
///   is asked of;
/// - `refused_within`, for the arguments inside a type that is written out,
///   where it stands as a type (`written_arguments`) or builds a value.
///
/// `A[…](x)`, the check of a conditioned alias (`Infer::refine_alias`),
/// does not. An alias of a resource type is no resource type itself, and
/// its declaration is refused (E0683), so there is nothing to ask of the
/// alias. What the arguments make of a value type that the alias names, as
/// `Few[Res]` for `type Few[T] = Q[Token[T]] where …`, is not seen there,
/// nor is it where `Few[Res]` is written as a type.
///
/// The types that inference finds for a parameter the written signature
/// leaves open are asked by `refused_by_result`.
pub(crate) fn refused_arguments<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    args: &[Option<Ty<'db>>],
) -> Vec<FitError<'db>> {
    if *owner.kind(db) == ItemKind::Type && resource_forms(db, program, owner).is_empty() {
        return Vec::new();
    }
    refused_where(db, program, owner, args, ParamKind::Value)
}

/// The type argument refused because the result of `function` that is
/// left to inference names its parameter other than as the `T` of
/// `Ext[T]`, where the written signature lets it stand for any type: the
/// errors of the function, or all of its result. Such a result is a part
/// of the signature the writer left out (§23.1 item 2, §3.13.1), and
/// could hand out a closure that takes the resource as a plain value.
pub(crate) fn refused_by_result<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    result: Ty<'db>,
) -> Option<FitError<'db>> {
    let args: Vec<Option<Ty<'db>>> = args
        .iter()
        .zip(0..)
        .map(|(&arg, index)| outside_ext(db, result, function, index).then_some(arg))
        .collect();
    refused_where(db, program, function, &args, ParamKind::Either)
        .into_iter()
        .next()
}

/// The type arguments that may hold a resource, for the type parameters
/// of `owner` of one kind.
fn refused_where<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    args: &[Option<Ty<'db>>],
    kind: ParamKind,
) -> Vec<FitError<'db>> {
    let names = type_param_names(db, program, owner);
    let given = args.iter().zip(names).zip(0..);
    given
        .filter_map(|((&arg, param), index)| {
            let arg = arg?;
            let refused = may_hold_resource(db, program, arg)
                && param_kind(db, program, owner, index) == kind;
            refused.then(|| FitError::ValueParameter {
                owner,
                param,
                arg,
                other: named_bound(db, program, owner, index),
            })
        })
        .collect()
}

/// Whether a type names a type parameter other than as the `T` of
/// `Ext[T]`.
pub(crate) fn outside_ext<'db>(
    db: &'db dyn Db,
    ty: Ty<'db>,
    owner: ItemId<'db>,
    index: u32,
) -> bool {
    let is_param = |t: Ty<'db>| matches!(t.kind(db), TyKind::Param(Some(o), i, _) if *o == owner && *i == index);
    let go = |t: &Ty<'db>| outside_ext(db, *t, owner, index);
    match ty.kind(db) {
        TyKind::Error => false,
        TyKind::Param(..) => is_param(ty),
        TyKind::Builtin(Builtin::Ext, args) => args.iter().any(|t| !is_param(*t) && go(t)),
        TyKind::Builtin(_, args) | TyKind::Named(_, args) => args.iter().any(go),
        TyKind::Record { fields, .. } => fields.iter().any(|(_, t)| go(t)),
        TyKind::Fn { params, result, .. } => params.iter().any(go) || go(result),
        TyKind::Union(members) => members.iter().any(go),
    }
}

/// Whether a type carries the marker `Resource` (§3.11): it is a resource
/// type or a union with one. A type that mentions one otherwise, as
/// `Ext[Res]` or `(Res) -> Int`, does not. Not known for a type parameter
/// that stands for any type.
pub(crate) fn carries_resource<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Option<bool> {
    let mut known = Some(false);
    for member in ty.members(db) {
        let carried = match member.kind(db) {
            TyKind::Param(Some(owner), index, _) => match param_kind(db, program, *owner, *index) {
                ParamKind::Resource => Some(true),
                ParamKind::Either => None,
                ParamKind::Value => Some(false),
            },
            TyKind::Builtin(Builtin::Oks, args) => carries_resource(db, program, args[0]),
            _ => Some(resource_type(db, program, member)),
        };
        match carried {
            Some(true) => return carried,
            None => known = None,
            Some(false) => {}
        }
    }
    known
}

/// Whether a type argument may hold a resource: it carries the marker, is
/// not known not to, or is such a type under `Ext` (ruling 1 of
/// 2026-12-23; §23.1 item 2).
pub(crate) fn may_hold_resource<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    carries_resource(db, program, ty) != Some(false)
        || ty.members(db).into_iter().any(|m| {
            matches!(m.as_builtin(db), Some((Builtin::Ext, &[inner]))
                if may_hold_resource(db, program, inner))
        })
}

/// Whether a function is the prelude's `use` with a closure on an `ext`
/// binding, `use[T, U](r: Ext[T], f: (T) -> U)`: the one access function
/// a resource binding offers (§23.3.2).
pub(crate) fn use_with_closure<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> bool {
    ext_access(db, program, function)
        && function.name(db).text(db) == "use"
        && signature(db, program, function).params.len() == 2
}

/// The members of a type that are resource types: what makes a function
/// with this result an acquirer (§23.3.1).
pub(crate) fn resource_members<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Vec<Ty<'db>> {
    ty.members(db)
        .into_iter()
        .filter(|&m| resource_type(db, program, m))
        .collect()
}

/// The resource an `ext` cell of this type holds, if it holds one: the
/// type of a resource binding and of an `Ext[T]` parameter that borrows
/// one (§23.3.2, §23.3.3 rule 4).
pub(crate) fn resource_cell<'db>(
    db: &'db dyn Db,
    program: Program,
    cell: Ty<'db>,
) -> Option<Ty<'db>> {
    match cell.as_builtin(db) {
        Some((Builtin::Ext, &[inner])) if !resource_members(db, program, inner).is_empty() => {
            Some(inner)
        }
        _ => None,
    }
}

/// Whether a type contains a resource type: as a member, a type argument,
/// a field of an anonymous record, or in a function type.
pub(crate) fn contains_resource<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    contains(db, program, ty, true)
}

/// As `contains_resource`, for a type written in a bound while the
/// bounds are lowered: a declared resource type only. What a type
/// parameter is depends on those bounds; it is asked when it is given a
/// type.
pub(crate) fn names_resource<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    contains(db, program, ty, false)
}

fn contains<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>, params: bool) -> bool {
    let go = |t: &Ty<'db>| contains(db, program, *t, params);
    match ty.kind(db) {
        TyKind::Error => false,
        TyKind::Param(..) => params && resource_type(db, program, ty),
        TyKind::Named(_, args) => resource_type(db, program, ty) || args.iter().any(go),
        TyKind::Builtin(_, args) => args.iter().any(go),
        TyKind::Record { fields, .. } => fields.iter().any(|(_, t)| go(t)),
        TyKind::Fn { params, result, .. } => params.iter().any(go) || go(result),
        TyKind::Union(members) => members.iter().any(go),
    }
}

/// A function of a resource form of a type.
struct FormFunction<'db> {
    form: ItemId<'db>,
    /// The function as the form declares it.
    slot: ItemId<'db>,
    name: Name<'db>,
    consume: bool,
}

/// The functions of the resource forms of a type, in the order of the
/// forms.
fn form_functions<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Vec<FormFunction<'db>> {
    let mut out = Vec::new();
    for form in forms_of(db, program, ty) {
        let Some(decl) = hir_body(db, program, Owner::Item(form)).form.as_ref() else {
            continue;
        };
        let slots = &form_def(db, program, form).slots;
        out.extend(decl.slots.iter().zip(slots).map(|(s, &slot)| FormFunction {
            form,
            slot,
            name: s.name,
            consume: s.consume,
        }));
    }
    out
}

/// The names of the consume functions of a resource type: the calls that
/// end it (§23.2).
pub(crate) fn consume_functions<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Vec<Name<'db>> {
    let mut names = Vec::new();
    for member in ty.members(db) {
        for f in form_functions(db, program, member) {
            if f.consume && !names.contains(&f.name) {
                names.push(f.name);
            }
        }
    }
    names
}

/// Whether `function` is the function a resource form asks of the type
/// `ty` for `slot`, a function of the form (§23.2 rule 3): it has the
/// slot's name, takes the type first, and takes what the slot takes with
/// the type for the form's parameter. Another function of that name,
/// with other parameters, is an overload the form does not declare.
fn defines<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    form: ItemId<'db>,
    slot: ItemId<'db>,
    ty: Ty<'db>,
) -> bool {
    defined_with(db, program, function, form, slot, ty).is_some()
}

/// The type arguments with which `function` is what `defines` asks for:
/// the function of a generic type is generic itself, as `close[T](b:
/// Box[T])` for `Box[T]` (§23.5.3).
fn defined_with<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    form: ItemId<'db>,
    slot: ItemId<'db>,
    ty: Ty<'db>,
) -> Option<Vec<Ty<'db>>> {
    if *function.kind(db) != ItemKind::Function || function.name(db) != slot.name(db) {
        return None;
    }
    let sig = signature(db, program, function);
    // It is written for its type: one that takes a type parameter there,
    // however bounded, is none (§23.2 rule 3; ruling 47 of 2026-12-26).
    let first = sig.params.first()?;
    if !matches!(first.ty.kind(db), TyKind::Named(..)) {
        return None;
    }
    let wanted: Vec<Ty<'db>> = signature(db, program, slot)
        .params
        .iter()
        .map(|w| subst(db, program, w.ty, form, &[ty]))
        .collect();
    if sig.params.len() != wanted.len() {
        return None;
    }
    let mut args = vec![None; sig.type_params];
    for (p, &w) in sig.params.iter().zip(&wanted) {
        bind(db, program, function, p.ty, w, &mut args);
    }
    let args = args.into_iter().collect::<Option<Vec<_>>>()?;
    let at_args = |t: Ty<'db>| subst(db, program, t, function, &args);
    let takes = at_args(first.ty) == ty
        && wanted
            .iter()
            .zip(&sig.params)
            .all(|(&w, p)| is_subtype(db, program, w, at_args(p.ty)));
    takes.then_some(args)
}

/// Whether `function` is what a resource form asks of a declared type for
/// `slot`: it takes the type with whatever arguments the declaration
/// allows, so not `Box[Int]` alone, nor `Box[T]` only for some `T`, and
/// gives what the slot gives (§23.2 rule 3). `ty` is the type with its own type parameters.
fn defines_for_every<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    form: ItemId<'db>,
    slot: ItemId<'db>,
    ty: Ty<'db>,
    solving: Option<&Solving<'db>>,
) -> bool {
    let TyKind::Named(item, _) = ty.kind(db) else {
        return false;
    };
    defined_with(db, program, function, form, slot, ty).is_some_and(|args| {
        let given = stated_in(db, program, solving, function);
        gives(db, program, (function, &args, given), (form, slot), ty)
            && bounds_follow(db, program, function, &args, *item, solving)
    })
}

/// The functions of the module of a declared type that have the name of
/// `slot`.
fn functions_of_module<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
    slot: ItemId<'db>,
) -> impl Iterator<Item = ItemId<'db>> {
    let module = *item.module(db);
    let found = match module_scope(db, program, module).resolve(*slot.name(db)) {
        Some(Resolution::Value { functions, .. }) => functions.as_slice(),
        _ => &[],
    };
    let own = move |f: &ItemId<'db>| *f.module(db) == module;
    found.iter().copied().filter(own)
}

/// Whether the module of a declared type defines what a resource form
/// asks of it for `slot` (§23.2 rule 3).
fn defined<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
    form: ItemId<'db>,
    slot: ItemId<'db>,
    solving: Option<&Solving<'db>>,
) -> bool {
    let ty = declaring(db, program, type_identity(db, program, item));
    functions_of_module(db, program, item, slot)
        .any(|f| defines_for_every(db, program, f, form, slot, ty, solving))
}

/// Whether the module of the resource type that `bound` is asked of lacks
/// the function `slot` of the form. This is what `resource_errors` reports
/// at the declaration of the type (E0668), of every type of every module,
/// so an error that follows from it may be left out (ruling 25 of
/// 2026-12-25). False for a type parameter, which no declaration defines.
pub(crate) fn lacks_function<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    slot: ItemId<'db>,
    solving: Option<&Solving<'db>>,
) -> bool {
    let Some(TyKind::Named(item, _)) = bound.args.first().map(|ty| ty.kind(db)) else {
        return false;
    };
    resource_forms(db, program, *item).contains(&bound.form)
        && !defined(db, program, *item, bound.form, slot, solving)
}

/// The functions that the type a resource form is asked of has for `slot`:
/// those its own module defines, visible where the form is asked or not. A
/// resource form is nominal, so nothing else stands in for them (§23.2
/// rules 2 and 3, §23.3.4 rule 7; ruling 12 in `docs/agents/decisions.md`).
/// Those of a parent are none (ruling 31 of 2026-12-25), and a type
/// parameter has none. Of the results only what is written counts here.
pub(crate) fn own_functions<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    slot: ItemId<'db>,
) -> Vec<ItemId<'db>> {
    let Some(&ty) = bound.args.first() else {
        return Vec::new();
    };
    let TyKind::Named(item, _) = ty.kind(db) else {
        return Vec::new();
    };
    let own = |f: ItemId<'db>| {
        let args = defined_with(db, program, f, bound.form, slot, ty)?;
        let written = signature(db, program, f).result;
        gives(db, program, (f, &args, written), (bound.form, slot), ty).then_some(f)
    };
    functions_of_module(db, program, *item, slot)
        .filter_map(own)
        .collect()
}

/// Whether what a function gives with its type arguments is what a slot of
/// a form gives for the type `ty`. A result that is not known is not wrong.
fn gives<'db>(
    db: &'db dyn Db,
    program: Program,
    (function, args, given): (ItemId<'db>, &[Ty<'db>], Option<Ty<'db>>),
    (form, slot): (ItemId<'db>, ItemId<'db>),
    ty: Ty<'db>,
) -> bool {
    let wanted = signature(db, program, slot).result;
    given.zip(wanted).is_none_or(|(given, wanted)| {
        let given = subst(db, program, given, function, args);
        is_subtype(db, program, given, subst(db, program, wanted, form, &[ty]))
    })
}

/// The resource type a function is a consume function of, and the form
/// that declares it `consume`: it is declared in the type's module and
/// is the function a consume function of a form of the type asks for
/// (§23.2 rule 3). Its name alone does not make it one.
fn consuming<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<(Ty<'db>, ItemId<'db>)> {
    if *function.kind(db) != ItemKind::Function {
        return None;
    }
    let first = signature(db, program, function).params.first()?.ty;
    let TyKind::Named(item, _) = first.kind(db) else {
        return None;
    };
    if item.module(db) != function.module(db) {
        return None;
    }
    form_functions(db, program, first)
        .iter()
        .find(|f| f.consume && defines(db, program, function, f.form, f.slot, first))
        .map(|f| (first, f.form))
}

/// The resource type a function is a consume function of.
pub(crate) fn consumed_by<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    consuming(db, program, function).map(|(ty, _)| ty)
}

/// The name of a function of a form, when the form marks it `consume`
/// (§23.2 rule 1).
pub(crate) fn consume_slot<'db>(
    db: &'db dyn Db,
    program: Program,
    form: ItemId<'db>,
    function: ItemId<'db>,
) -> Option<Name<'db>> {
    let index = form_def(db, program, form)
        .slots
        .iter()
        .position(|&s| s == function)?;
    let decl = hir_body(db, program, Owner::Item(form)).form.as_ref()?;
    decl.slots.get(index).filter(|s| s.consume).map(|s| s.name)
}

/// The form whose consume function a filling of a slot is: a consume
/// function of a declared type, or a consume slot of the generic caller.
/// Such a function ends the resource, so it fills only a slot that is
/// marked `consume` (ruling 14 of 2026-12-24; §23.2 rule 7).
pub(crate) fn consume_filler<'db>(
    db: &'db dyn Db,
    program: Program,
    caller: Option<ItemId<'db>>,
    filling: &Filling<'db>,
) -> Option<ItemId<'db>> {
    match filling {
        Filling::Function(instance) => {
            consuming(db, program, instance.function).map(|(_, form)| form)
        }
        Filling::Slot(k) => {
            let caller = caller?;
            let slot = slots(db, program, caller).get(*k as usize)?;
            let form = bounds(db, program, caller)
                .forms
                .get(slot.bound as usize)?
                .form;
            consume_slot(db, program, form, slot.function).map(|_| form)
        }
    }
}

/// The consume function a callee is, with the resource type it ends: a
/// declared function, a slot of a resource form that bounds a type
/// parameter of `owner`, the function being checked, or a call lifted
/// over the members of a union, one of whose arms is one. The function
/// a call resolves to decides, never the name it is written with.
pub(crate) fn consume_callee<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: Option<ItemId<'db>>,
    callee: &Callee<'db>,
) -> Option<(Name<'db>, Ty<'db>)> {
    match callee {
        Callee::Function(f) => Some((*f.name(db), consumed_by(db, program, *f)?)),
        Callee::Instance(instance) => {
            let f = instance.function;
            Some((*f.name(db), consumed_by(db, program, f)?))
        }
        Callee::Slot(k) => {
            let owner = owner?;
            let slot = slots(db, program, owner).get(*k as usize)?;
            let form = bounds(db, program, owner)
                .forms
                .get(slot.bound as usize)?
                .form;
            let consume = consume_slot(db, program, form, slot.function)?;
            Some((consume, slot.params.first()?.ty))
        }
        Callee::Dispatch(dispatch) => dispatch
            .arms
            .iter()
            .find_map(|arm| consume_callee(db, program, owner, &arm.callee)),
        _ => None,
    }
}

/// The resource type whose `on Dispose` handler a function is, which the
/// runtime alone calls (§23.2 rule 3).
fn disposes<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> Option<Ty<'db>> {
    if *function.kind(db) != ItemKind::Function {
        return None;
    }
    let first = signature(db, program, function).params.first()?.ty;
    if !resource_type(db, program, first) {
        return None;
    }
    is_dispose_handler(db, program, first, function).then_some(first)
}

/// The resource a declared type holds, as a parent or as a field.
struct HeldResource<'db> {
    /// The field, or none for the parent.
    field: Option<Name<'db>>,
    /// The resource type: that of the parent or the field, or a member of
    /// it.
    resource: Ty<'db>,
    /// Where the parent or the field's type is written.
    site: TypeRefId,
}

impl<'db> HeldResource<'db> {
    /// The error of a type `item` that holds it and names no form.
    fn error(&self, db: &'db dyn Db, program: Program, item: ItemId<'db>) -> ErrorKind<'db> {
        let def = type_def(db, program, item);
        ErrorKind::ResourceInValueType {
            ty: declaring(db, program, type_identity(db, program, item)),
            field: self.field,
            resource: self.resource,
            nominal: def.opaque || def.distinct,
        }
    }
}

/// The first resource a declared type holds, which makes it a resource
/// type itself (§23.1 item 2, §23.5.4): its parent, that of a conditioned
/// alias being what it conditions (§3.10.1), or the type of a field, or
/// with one as a member. The target of a plain alias is not held: the
/// alias is another name for it.
fn held_resource<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> Option<HeldResource<'db>> {
    let decl = hir_body(db, program, Owner::Item(item))
        .type_decl
        .as_ref()?;
    let member = |ty: Ty<'db>| resource_members(db, program, ty).first().copied();
    let (parent, fields) = match &type_def(db, program, item).kind {
        TypeDefKind::Record { parent, fields } => (
            parent.map(|p| (p, decl.parent)),
            fields.iter().collect::<Vec<_>>(),
        ),
        TypeDefKind::Refined(target) => (Some((*target, decl.alias)), Vec::new()),
        _ => return None,
    };
    if let Some((ty, Some(site))) = parent
        && let Some(resource) = member(ty)
    {
        return Some(HeldResource {
            field: None,
            resource,
            site,
        });
    }
    fields.into_iter().find_map(|field| {
        Some(HeldResource {
            field: Some(field.name),
            resource: member(field.ty)?,
            site: decl.fields.iter().find(|f| f.name == field.name)?.ty,
        })
    })
}

/// What the resource forms and resource types of a module declare wrongly
/// (§23.2 rules 3, 4 and 6, §23.5.4).
pub(crate) fn resource_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(ItemId<'db>, TypeError<'db>)> {
    let tree = item_tree(db, module);
    let mut errors = Vec::new();
    let mut error = |item: ItemId<'db>, site: Site, kind: ErrorKind<'db>| {
        errors.push((item, TypeError { site, kind }));
    };
    for item in tree.items.iter().map(|i| i.id) {
        if matches!(*item.kind(db), ItemKind::Type | ItemKind::Form) {
            for e in written_arguments(db, program, Owner::Item(item)) {
                error(item, e.site, e.kind);
            }
        }
        match *item.kind(db) {
            ItemKind::Form if resource_form(db, program, item) => {
                let found = type_header(db, program, item).params.len();
                if found != 1 {
                    error(
                        item,
                        Site::Name,
                        ErrorKind::ResourceFormParameters { found },
                    );
                }
                let body = hir_body(db, program, Owner::Item(item));
                let slots = &form_def(db, program, item).slots;
                let decls = body.form.iter().flat_map(|f| &f.slots);
                for (decl, &slot) in decls.zip(slots).filter(|(d, _)| d.consume) {
                    let Some(result) = signature(db, program, slot).result else {
                        continue;
                    };
                    // The form's type parameter is the resource type.
                    if contains_resource(db, program, result) || mentions_any(db, result) {
                        let kind = ErrorKind::ConsumeResult {
                            function: decl.name,
                            result,
                        };
                        error(item, Site::Type(decl.result), kind);
                    }
                }
            }
            ItemKind::Type => {
                // What the type names itself; the forms of a parent ask
                // nothing of it here.
                let forms = resource_forms(db, program, item);
                let Some(&first) = forms.first() else {
                    // An unknown name in the clause may be the form's,
                    // misspelt, and is reported already (ruling 25).
                    let decl = hir_body(db, program, Owner::Item(item)).type_decl.as_ref();
                    if decl.is_some_and(|d| d.unknown_marker) {
                        continue;
                    }
                    // A type that holds a resource and names no form is
                    // reported for that alone (§23.5.4).
                    if let Some(held) = held_resource(db, program, item) {
                        error(item, Site::Type(held.site), held.error(db, program, item));
                        continue;
                    }
                    for kind in false_claims(db, program, item) {
                        error(item, Site::Name, kind);
                    }
                    continue;
                };
                for kind in false_claims(db, program, item) {
                    error(item, Site::Name, kind);
                }
                let ty = declaring(db, program, type_identity(db, program, item));
                let def = type_def(db, program, item);
                if !def.opaque && !def.distinct {
                    let form = *first.name(db);
                    error(
                        item,
                        Site::Name,
                        ErrorKind::ResourceTypeNotNominal { ty, form },
                    );
                }
                // A resource type has only resource types as parents
                // (§23.2 rule 3). One that holds a resource and names no
                // form is a mistake of its own, reported there.
                if let Some(parent) = parent(db, program, ty)
                    && !parent.is_error(db)
                    && !resource_type(db, program, parent)
                    && !matches!(parent.kind(db), TyKind::Named(p, _)
                        if held_resource(db, program, *p).is_some())
                {
                    error(item, Site::Name, ErrorKind::ResourceParent { ty, parent });
                }
                // A function of a form that is not marked `consume`
                // borrows: the type's consume function of that name does
                // not stand for it (ruling 14 of 2026-12-24).
                for f in form_functions(db, program, ty) {
                    let filler = tree.items.iter().map(|other| other.id).find(|&other| {
                        !f.consume
                            && defines_for_every(db, program, other, f.form, f.slot, ty, None)
                    });
                    if let Some((_, consume)) = filler.and_then(|g| consuming(db, program, g))
                        && forms.contains(&f.form)
                    {
                        let bound = FormBound {
                            form: f.form,
                            args: vec![ty],
                        };
                        let kind = ErrorKind::Unfit(FitError::ConsumeFills {
                            bound,
                            slot: f.name,
                            consume,
                        });
                        error(item, Site::Name, kind);
                    }
                }
                for &form in forms {
                    let missing: Vec<Name<'db>> = form_functions(db, program, ty)
                        .iter()
                        .filter(|f| {
                            f.form == form && !defined(db, program, item, form, f.slot, None)
                        })
                        .map(|f| f.name)
                        .collect();
                    if !missing.is_empty() {
                        let form = *form.name(db);
                        let kind = ErrorKind::ResourceFormFunctions { ty, form, missing };
                        error(item, Site::Name, kind);
                    }
                }
            }
            _ => {}
        }
    }
    errors
}

/// The written types of a body that give a resource to a type parameter of
/// a generic resource type which stands for value types only, as
/// `Holder[Res]` for `opaque type Holder[T](x: T) is Closable`: such a
/// type asks for its resource, as `Pool[T: Closable]` does (§23.1 item 2,
/// §23.5.3). All of them are lowered here, wherever they stand: inference
/// lowers those it needs, and not the bounds of a function.
fn written_arguments<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: Owner<'db>,
) -> Vec<TypeError<'db>> {
    let body = hir_body(db, program, owner);
    let item = match owner {
        Owner::Item(item) => Some(item),
        Owner::Test(_) => None,
    };
    let mut lower = TypeLowerer::new(db, program, body, item);
    let mut errors: Vec<TypeError<'db>> = Vec::new();
    for (i, written) in body.types.iter().enumerate() {
        // A name without arguments is reported where it is declared, and
        // the parts of any other type are written types themselves.
        if !matches!(written, TypeRef::Named { args, .. } if !args.is_empty()) {
            continue;
        }
        let id = TypeRefId(i as u32);
        let ty = lower.lower(id);
        for fit in refused_within(db, program, ty) {
            let kind = ErrorKind::Unfit(fit);
            if !errors.iter().any(|e| e.kind == kind) {
                let site = Site::Type(id);
                errors.push(TypeError { site, kind });
            }
        }
    }
    errors
}

/// The types a type is written with: its arguments, fields, parameters and
/// result, or members.
pub(crate) fn type_parts<'db>(db: &'db dyn Db, ty: Ty<'db>) -> Vec<Ty<'db>> {
    match ty.kind(db) {
        TyKind::Error | TyKind::Param(..) => Vec::new(),
        TyKind::Builtin(_, args) | TyKind::Named(_, args) => args.clone(),
        TyKind::Record { fields, .. } => fields.iter().map(|(_, t)| *t).collect(),
        TyKind::Fn { params, result, .. } => params.iter().copied().chain([*result]).collect(),
        TyKind::Union(members) => members.clone(),
    }
}

/// The type arguments in a type, at any depth, that `refused_arguments`
/// refuses.
pub(crate) fn refused_within<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Vec<FitError<'db>> {
    let mut refused = Vec::new();
    if let TyKind::Named(item, args) = ty.kind(db) {
        let args: Vec<Option<Ty<'db>>> = args.iter().copied().map(Some).collect();
        refused.extend(refused_arguments(db, program, *item, &args));
    }
    for part in type_parts(db, ty) {
        refused.extend(refused_within(db, program, part));
    }
    refused
}

/// The false claims of an `is` clause: `is Resource` where the type is no
/// resource type, `is not Resource` where it is one. Writing out what the
/// compiler infers is no error and changes nothing (§3.11; ruling 32 of
/// 2026-12-25). A type or a form of the program that is named `Resource`
/// is not the marker.
fn false_claims<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Vec<ErrorKind<'db>> {
    let Some(decl) = hir_body(db, program, Owner::Item(item)).type_decl.as_ref() else {
        return Vec::new();
    };
    let scope = module_scope(db, program, *item.module(db));
    // A plain alias is its target (§3.5).
    let resource = match type_def(db, program, item).kind {
        TypeDefKind::Alias(target) => carries_resource(db, program, target) == Some(true),
        _ => !resource_forms(db, program, item).is_empty(),
    };
    decl.markers
        .iter()
        .filter(|(name, negated)| {
            name.text(db) == Marker::Resource.name()
                && scope.resolve(*name).is_none()
                && *negated == resource
        })
        .map(|&(_, negated)| ErrorKind::FalseResourceMarker {
            ty: declaring(db, program, type_identity(db, program, item)),
            negated,
        })
        .collect()
}

/// What a body knows of its types when its resources are checked.
pub(crate) struct Checker<'a, 'db> {
    pub db: &'db dyn Db,
    pub program: Program,
    pub owner: Owner<'db>,
    pub body: &'a Body<'db>,
    pub exprs: &'a [Option<Ty<'db>>],
    pub bindings: &'a [Option<Ty<'db>>],
    pub callees: &'a [(ExprId, Callee<'db>)],
    /// The consume calls made on a resource binding.
    pub consumes: &'a [ExprId],
    pub escapes: &'a Escapes,
    /// The result type of the function the body is of.
    pub result: Option<Ty<'db>>,
}

/// Where an expression stands, for what may stand there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    /// The initializer of an `ext` binding, which takes a resource.
    Initializer,
    /// The result of a function or a closure, an acquirer or not.
    Result {
        acquirer: bool,
    },
    /// Where a value is kept: an element, a field, a cell.
    Stored,
    /// The value of a binding already refused.
    Refused,
    Plain,
}

/// The state of an owned resource binding at a point of the body.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State<'db> {
    Live,
    /// Released by the consume function of this name.
    Released(Name<'db>),
    /// Released on some paths only, which was reported.
    Unknown,
}

/// An `ext` binding that owns a resource, and where it was declared.
#[derive(Clone, Copy)]
struct Owned<'db> {
    binding: BindingId,
    ty: Ty<'db>,
    /// The closures, loops and `atomic` blocks around its declaration.
    frames: u32,
    loops: u32,
    atomics: u32,
    state: State<'db>,
}

/// The states at a point, and whether control reaches it.
type Snapshot<'db> = (Vec<State<'db>>, bool);

struct Walk<'a, 'db> {
    cx: Checker<'a, 'db>,
    callees: HashMap<ExprId, &'a Callee<'db>>,
    consumes: HashSet<ExprId>,
    /// Whether the body is the input at a REPL's prompt, whose resource
    /// bindings have the session as their scope (§23.8 item 7).
    session: bool,
    owned: Vec<Owned<'db>>,
    /// The local closures and local functions, by their binding, with
    /// the bindings each captures or names: a resource binding, or
    /// another holder, which is followed when the holder is used, since
    /// a closure sees what a captured `var` is assigned later. A holder
    /// is dead once a resource binding it reaches is released (§23.3.4
    /// rule 2). A binding keeps what it held.
    holders: HashMap<BindingId, Vec<BindingId>>,
    /// The resource bindings whose scope has ended, with the consume
    /// function that released each: what holds one is dead for good.
    ended: HashMap<BindingId, Name<'db>>,
    /// The bindings that the `on` handlers covering this point capture
    /// or name, in the order of the handlers: a handler covers the rest
    /// of its block and may run at any point of it, so it holds what
    /// they reach (§11.3, §8.3.1; ruling 15 of 2026-12-24).
    handlers: Vec<BindingId>,
    reachable: bool,
    frames: u32,
    loops: u32,
    atomics: u32,
    /// Where the result of the function and of each closure around stands,
    /// the innermost last: what a `return` gives.
    results: Vec<Position>,
    errors: Vec<TypeError<'db>>,
}

impl<'a, 'db> Checker<'a, 'db> {
    /// The errors of the body's resources.
    pub(crate) fn check(self) -> Vec<TypeError<'db>> {
        let (db, program) = (self.db, self.program);
        let function = match self.owner {
            Owner::Item(item) if *item.kind(db) == ItemKind::Function => Some(item),
            _ => None,
        };
        let acquirer = self
            .result
            .is_some_and(|r| !resource_members(db, program, r).is_empty());
        let roots: Vec<(ExprId, Position)> = self
            .body
            .root
            .map(|root| match function {
                Some(_) => (root, Position::Result { acquirer }),
                None => (root, Position::Plain),
            })
            .into_iter()
            .chain(
                self.body
                    .defaults()
                    .into_iter()
                    .map(|d| (d, Position::Plain)),
            )
            .collect();
        let mut walk = Walk {
            callees: self.callees.iter().map(|(e, c)| (*e, c)).collect(),
            consumes: self.consumes.iter().copied().collect(),
            session: function.is_some_and(|f| {
                program
                    .session_scope(db)
                    .as_ref()
                    .is_some_and(|(module, name)| {
                        f.module(db) == module && f.name(db).text(db) == name
                    })
            }),
            owned: Vec::new(),
            holders: HashMap::new(),
            ended: HashMap::new(),
            handlers: Vec::new(),
            reachable: true,
            frames: 0,
            loops: 0,
            atomics: 0,
            results: Vec::new(),
            errors: Vec::new(),
            cx: self,
        };
        // A module-level `let` is a `let` as any (§23.1 item 1, §5.5): of
        // a resource type it is refused as the binding it is, and its
        // value is then not refused a second time for where it stands.
        let global = match walk.cx.owner {
            Owner::Item(item) if *item.kind(db) == ItemKind::Value => walk.cx.body.root,
            _ => None,
        };
        for (root, mut position) in roots {
            if Some(root) == global
                && let Some(&ty) = walk.resources(walk.ty(root)).first()
            {
                let kind = ErrorKind::ResourceBinding {
                    name: None,
                    ty,
                    kind: BindingKind::Let,
                };
                walk.error(Site::Expr(root), kind);
                position = Position::Refused;
            }
            walk.reachable = true;
            walk.results = vec![position];
            walk.expr(root, position);
        }
        walk.captures();
        let mut errors = walk.errors;
        // The written types of a declaration are checked with it.
        let cx = walk.cx;
        if !matches!(cx.owner, Owner::Item(item) if *item.kind(db) == ItemKind::Type) {
            errors.extend(written_arguments(db, program, cx.owner));
        }
        errors
    }
}

impl<'a, 'db> Walk<'a, 'db> {
    fn error(&mut self, site: Site, kind: ErrorKind<'db>) {
        self.errors.push(TypeError { site, kind });
    }

    fn ty(&self, expr: ExprId) -> Option<Ty<'db>> {
        self.cx.exprs.get(expr.index()).copied().flatten()
    }

    fn binding_ty(&self, binding: BindingId) -> Option<Ty<'db>> {
        self.cx.bindings.get(binding.index()).copied().flatten()
    }

    /// The resource members of a type.
    fn resources(&self, ty: Option<Ty<'db>>) -> Vec<Ty<'db>> {
        ty.map(|t| resource_members(self.cx.db, self.cx.program, t))
            .unwrap_or_default()
    }

    fn name(&self, binding: BindingId) -> Option<Name<'db>> {
        self.cx.body.binding(binding).name
    }

    /// The local binding an expression names.
    fn local(&self, expr: ExprId) -> Option<BindingId> {
        match self.cx.body.expr(expr) {
            Expr::Name { local, .. } => *local,
            _ => None,
        }
    }

    fn snapshot(&self) -> Snapshot<'db> {
        (self.owned.iter().map(|o| o.state).collect(), self.reachable)
    }

    fn restore(&mut self, snapshot: &Snapshot<'db>) {
        for (owned, &state) in self.owned.iter_mut().zip(&snapshot.0) {
            owned.state = state;
        }
        self.reachable = snapshot.1;
    }

    /// Joins the paths that reach a point, each with what a message calls
    /// it: a binding released on some of them only is an error at `site`
    /// (§23.3.4 rule 3).
    fn join(&mut self, site: ExprId, paths: Vec<(String, Snapshot<'db>)>) {
        let reaching: Vec<&(String, Snapshot<'db>)> = paths
            .iter()
            .filter(|(_, (_, reachable))| *reachable)
            .collect();
        self.reachable = !reaching.is_empty();
        for i in 0..self.owned.len() {
            let states: Vec<(&str, State<'db>)> = reaching
                .iter()
                .filter_map(|(label, (states, _))| Some((label.as_str(), *states.get(i)?)))
                .collect();
            let Some(&(_, first)) = states.first() else {
                continue;
            };
            let labels = |released: bool| -> Vec<String> {
                states
                    .iter()
                    .filter(|(_, s)| matches!(s, State::Released(_)) == released)
                    .map(|(label, _)| label.to_string())
                    .collect()
            };
            let (released, live) = (labels(true), labels(false));
            let unknown = states.iter().any(|(_, s)| *s == State::Unknown);
            self.owned[i].state = if unknown {
                State::Unknown
            } else if released.is_empty() || live.is_empty() {
                first
            } else {
                if let Some(name) = self.name(self.owned[i].binding) {
                    let kind = ErrorKind::ResourceStatesDiffer {
                        name,
                        released,
                        live,
                    };
                    self.error(Site::Expr(site), kind);
                }
                State::Unknown
            };
        }
    }

    /// A way out of the scopes of the bindings `leaving` picks: each must
    /// be released (§23.3.4 rule 1).
    fn exit(
        &mut self,
        exit: Exit,
        site: Option<Site>,
        leaving: impl Fn(usize, &Owned<'db>) -> bool,
    ) {
        if !self.reachable {
            return;
        }
        for i in 0..self.owned.len() {
            let owned = self.owned[i];
            if owned.state != State::Live || !leaving(i, &owned) {
                continue;
            }
            let Some(name) = self.name(owned.binding) else {
                continue;
            };
            let consumes = consume_functions(self.cx.db, self.cx.program, owned.ty);
            let kind = ErrorKind::ResourceNotReleased {
                name,
                exit,
                consumes,
            };
            self.error(site.unwrap_or(Site::Binding(owned.binding)), kind);
        }
    }

    /// A `return` or a `pass`: the way out of every scope of the function
    /// or the closure it is written in.
    fn leave(&mut self, exit: Exit, site: Option<Site>) {
        let frames = self.frames;
        self.exit(exit, site, |_, o| o.frames == frames);
        self.reachable = false;
    }

    fn exprs(&mut self, exprs: &[ExprId], position: Position) {
        for &e in exprs {
            self.expr(e, position);
        }
    }

    fn fields(&mut self, fields: Option<&[FieldArg<'db>]>, position: Position) {
        for field in fields.unwrap_or_default() {
            match field {
                FieldArg::Field { value, .. } | FieldArg::Spread(value) => {
                    self.expr(*value, position)
                }
            }
        }
    }

    /// The code of a closure, a `lazy` value or a local function: it may
    /// run zero times, several times or after the owner, so it releases
    /// nothing of the scopes around it (§23.3.4 rule 4).
    fn frame(&mut self, root: ExprId, position: Position) {
        let reachable = self.reachable;
        self.frames += 1;
        self.reachable = true;
        self.results.push(position);
        self.expr(root, position);
        self.results.pop();
        self.frames -= 1;
        self.reachable = reachable;
    }

    fn expr(&mut self, id: ExprId, position: Position) {
        let body = self.cx.body;
        let db = self.cx.db;
        match body.expr(id) {
            Expr::Missing | Expr::Hole | Expr::Literal(_) | Expr::Embed => {}
            // The unhandled alternatives leave the function or the closure
            // with the error values among them (§8.2, §23.3.4 rule 1).
            Expr::Pass => self.leave(Exit::Pass, Some(Site::Expr(id))),
            Expr::Str(parts) => {
                for part in parts {
                    if let StrPart::Expr(e) = part {
                        self.expr(*e, Position::Plain);
                    }
                }
            }
            Expr::Name { local, .. } => match *local {
                Some(binding) => self.named(id, binding, position),
                None => self.function_value(id),
            },
            Expr::Call {
                callee,
                args,
                fields,
            } => {
                self.expr(*callee, Position::Plain);
                self.call(id, None, args, fields.as_deref(), position);
            }
            Expr::MethodCall {
                receiver,
                args,
                fields,
                ..
            } => self.call(id, Some(*receiver), args, fields.as_deref(), position),
            Expr::TypedCall { args, fields, .. } => {
                self.call(id, None, args, fields.as_deref(), position)
            }
            Expr::Field { receiver, .. } => self.call(id, Some(*receiver), &[], None, position),
            Expr::Index { base, args } => {
                self.expr(*base, Position::Plain);
                self.exprs(args, Position::Plain);
            }
            Expr::TypeArgs { base, .. } => {
                self.function_value(id);
                self.expr(*base, Position::Plain)
            }
            Expr::And(a, b) | Expr::Or(a, b) => {
                self.expr(*a, Position::Plain);
                let skipped = self.snapshot();
                self.expr(*b, Position::Plain);
                let ran = self.snapshot();
                self.restore(&skipped);
                let paths = vec![
                    ("the right operand".to_string(), ran),
                    ("the path that skips it".to_string(), skipped),
                ];
                self.join(id, paths);
            }
            Expr::Not(a) => self.expr(*a, Position::Plain),
            Expr::Atomic(inner) => {
                self.atomics += 1;
                self.expr(*inner, position);
                self.atomics -= 1;
            }
            Expr::Lazy(inner) => self.frame(*inner, Position::Plain),
            Expr::Range { start, end } => {
                self.expr(*start, Position::Plain);
                if let Some(end) = end {
                    self.expr(*end, Position::Plain);
                }
            }
            Expr::Is { expr, .. } => self.expr(*expr, Position::Plain),
            Expr::Record(fields) => self.fields(Some(fields), Position::Stored),
            Expr::List(items) => self.exprs(items, Position::Stored),
            Expr::Map(entries) => {
                for &(key, value) in entries {
                    self.expr(key, Position::Stored);
                    self.expr(value, Position::Stored);
                }
            }
            Expr::Grid(rows) => {
                for row in rows {
                    self.exprs(row, Position::Stored);
                }
            }
            Expr::Block { stmts, tail } => self.block(id, stmts, *tail, position),
            Expr::Closure { body: inner, .. } => {
                let acquirer = self
                    .ty(id)
                    .and_then(|t| t.as_fn(db))
                    .is_some_and(|(_, result, _)| !self.resources(Some(result)).is_empty());
                self.frame(*inner, Position::Result { acquirer });
            }
            Expr::If {
                condition,
                then,
                otherwise,
            } => {
                self.expr(*condition, Position::Plain);
                let start = self.snapshot();
                self.expr(*then, position);
                let then = self.snapshot();
                self.restore(&start);
                if let Some(otherwise) = otherwise {
                    self.expr(*otherwise, position);
                }
                let label = match otherwise {
                    Some(_) => "the `else` arm",
                    None => "the `else` arm, which is not written",
                };
                let paths = vec![
                    ("the `if` arm".to_string(), then),
                    (label.to_string(), self.snapshot()),
                ];
                self.join(id, paths);
            }
            Expr::Case { subject, arms } => {
                self.expr(*subject, Position::Plain);
                let start = self.snapshot();
                let mut paths = Vec::new();
                for (i, arm) in arms.iter().enumerate() {
                    self.restore(&start);
                    self.holds_all(arm.pat, *subject);
                    if let Some(guard) = arm.guard {
                        self.expr(guard, Position::Plain);
                    }
                    self.expr(arm.body, position);
                    paths.push((format!("arm {} of the `case`", i + 1), self.snapshot()));
                }
                self.restore(&start);
                self.join(id, paths);
            }
        }
        if self.ty(id).is_some_and(|t| t.is_never(db)) {
            self.reachable = false;
        }
    }

    /// A use of a local binding: an owned resource must be live (§23.3.4
    /// rule 2), and a borrow stays where its call is (§23.3.3 rule 1).
    fn named(&mut self, id: ExprId, binding: BindingId, position: Position) {
        if let Some(owned) = self.owned.iter().find(|o| o.binding == binding)
            && let State::Released(consume) = owned.state
            && let Some(name) = self.name(binding)
        {
            let kind = ErrorKind::ResourceUsedAfterRelease {
                name,
                consume,
                again: false,
                through: None,
            };
            self.error(Site::Expr(id), kind);
        }
        // A closure that captured a resource binding is dead once the
        // binding is released (ruling 3 of 2026-12-23), and stays dead
        // when the scope of the binding has ended.
        let held = self.holders.get(&binding).cloned().unwrap_or_default();
        let dead = self.reached(&held).into_iter().find_map(|resource| {
            let consume = match self.owned.iter().find(|o| o.binding == resource) {
                Some(owned) => match owned.state {
                    State::Released(consume) => consume,
                    _ => return None,
                },
                None => *self.ended.get(&resource)?,
            };
            Some((self.name(resource)?, consume))
        });
        if let Some((name, consume)) = dead {
            let kind = ErrorKind::ResourceUsedAfterRelease {
                name,
                consume,
                again: false,
                through: self.name(binding),
            };
            self.error(Site::Expr(id), kind);
        }
        let Some(ty) = self.binding_ty(binding) else {
            return;
        };
        if self.resources(Some(ty)).is_empty() {
            return;
        }
        let how = match position {
            Position::Stored | Position::Initializer => Escape::Stored,
            Position::Result { .. } => Escape::Returned,
            Position::Refused | Position::Plain => return,
        };
        self.error(Site::Expr(id), ErrorKind::ResourceEscape { ty, how });
    }

    /// A call, a method call or a field access that calls: where an
    /// acquirer stands (§23.3.1), what releases (§23.3.3, §23.3.4), and
    /// the `on Dispose` handler that only the runtime calls (§23.2).
    fn call(
        &mut self,
        id: ExprId,
        receiver: Option<ExprId>,
        args: &[ExprId],
        fields: Option<&[FieldArg<'db>]>,
        position: Position,
    ) {
        let (db, program) = (self.cx.db, self.cx.program);
        let callee = self.callees.get(&id).copied();
        let function = match callee {
            Some(Callee::Function(f)) => Some(*f),
            Some(Callee::Instance(instance)) => Some(instance.function),
            _ => None,
        };
        let consumed = callee.and_then(|c| self.consume_of(c));
        let first = receiver.or(args.first().copied());
        // The receiver of a consume call on its owner is released, not
        // used. Anything else a consume function is called on is a
        // borrow, in a consume function too (§23.3.3 rule 2), unless it
        // is a resource made on the spot, which is no borrow and is
        // refused for where it is made (§23.3.1).
        let mut released = false;
        if let (Some((consume, ty)), Some(first)) = (consumed, first) {
            let owner = self.local(first).filter(|&b| {
                self.consumes.contains(&id)
                    && self.owned.iter().any(|o| o.binding == b)
                    && self.cx.body.binding(b).kind == BindingKind::Ext
            });
            match owner {
                Some(binding) => {
                    released = true;
                    self.release(id, binding, consume);
                }
                None if self.acquires(first) => {}
                None => self.error(Site::Expr(id), ErrorKind::ReleaseOfBorrow { consume, ty }),
            }
        }
        if let Some(f) = function
            && let Some(ty) = disposes(db, program, f)
        {
            let kind = ErrorKind::DisposeHandlerCall { function: f, ty };
            self.error(Site::Expr(id), kind);
        }
        let kept = match callee {
            Some(Callee::Construct(_) | Callee::Update(_) | Callee::Refine(_)) => Position::Stored,
            _ => Position::Plain,
        };
        if let Some(receiver) = receiver.filter(|_| !released) {
            self.expr(receiver, Position::Plain);
        }
        let rest = match (released, receiver) {
            (true, None) => args.get(1..).unwrap_or_default(),
            _ => args,
        };
        self.exprs(rest, kept);
        self.fields(fields, kept);
        let allowed = matches!(
            position,
            Position::Initializer | Position::Result { acquirer: true } | Position::Refused
        );
        if self.acquires(id)
            && !allowed
            && let Some(&ty) = self.resources(self.ty(id)).first()
        {
            self.error(Site::Expr(id), ErrorKind::AcquirerPosition { ty });
        }
    }

    /// Whether an expression makes a resource where it stands: an
    /// acquirer call or the constructor of a resource type (§23.3.1).
    fn acquires(&self, expr: ExprId) -> bool {
        self.callees.contains_key(&expr) && !self.resources(self.ty(expr)).is_empty()
    }

    /// The consume function a callee is, with the resource type it ends.
    fn consume_of(&self, callee: &Callee<'db>) -> Option<(Name<'db>, Ty<'db>)> {
        let owner = match self.cx.owner {
            Owner::Item(owner) => Some(owner),
            Owner::Test(_) => None,
        };
        consume_callee(self.cx.db, self.cx.program, owner, callee)
    }

    /// A function named as a value. A consume function is only called,
    /// on the binding that owns its resource: as a value it could only
    /// ever be applied to a borrow (§23.3.3 rule 2, §23.3.4).
    fn function_value(&mut self, id: ExprId) {
        if let Some((consume, ty)) = self.callees.get(&id).and_then(|c| self.consume_of(c)) {
            self.error(Site::Expr(id), ErrorKind::ReleaseOfBorrow { consume, ty });
        }
    }

    /// The resource bindings a `let` or a `var` of a closure or a `lazy`
    /// value, or a local function, holds on to: those the closures in
    /// its value capture, and those of the closures its value names.
    fn holds(&mut self, binding: BindingId, value: ExprId) {
        let db = self.cx.db;
        // Only what can carry a binding: a function, a `lazy` value, or
        // the cell itself under another name.
        let carries = self.binding_ty(binding).is_some_and(|ty| {
            ty.members(db).into_iter().any(|m| {
                m.is_fn(db) || matches!(m.as_builtin(db), Some((Builtin::Lazy | Builtin::Ext, _)))
            })
        });
        if !carries {
            return;
        }
        let held = self.held(value);
        // A `var` keeps what its earlier values held: which of them it
        // has when it is used is not followed.
        let known = self.holders.entry(binding).or_default();
        for resource in held {
            if !known.contains(&resource) {
                known.push(resource);
            }
        }
    }

    /// The bindings a value holds on to: those the closures in it
    /// capture, and those it names.
    fn held(&self, value: ExprId) -> Vec<BindingId> {
        let body = self.cx.body;
        let mut held: Vec<BindingId> = Vec::new();
        let mut pending = vec![value];
        while let Some(e) = pending.pop() {
            let captured = self.cx.escapes.captures.iter().find(|(c, _)| *c == e);
            let captured = captured.into_iter().flat_map(|(_, bindings)| bindings);
            for &b in captured.chain(&self.local(e)) {
                if !held.contains(&b) {
                    held.push(b);
                }
            }
            pending.extend(body.children(e));
        }
        held
    }

    /// The bindings reached from these: themselves, and what the
    /// holders among them hold, as it is now.
    fn reached(&self, from: &[BindingId]) -> Vec<BindingId> {
        let mut reached: Vec<BindingId> = Vec::new();
        let mut pending = from.to_vec();
        while let Some(b) = pending.pop() {
            if reached.contains(&b) {
                continue;
            }
            reached.push(b);
            pending.extend(self.holders.get(&b).into_iter().flatten());
        }
        reached
    }

    /// A consume call on the binding that owns a resource: it ends the
    /// binding, once, in the owner's own scope (§23.3.4 rules 2 and 4).
    fn release(&mut self, call: ExprId, binding: BindingId, consume: Name<'db>) {
        let Some(name) = self.name(binding) else {
            return;
        };
        let Some(i) = self.owned.iter().position(|o| o.binding == binding) else {
            return;
        };
        let owned = self.owned[i];
        let kind = if self.frames > owned.frames {
            ErrorKind::ReleaseOutsideOwner {
                name,
                atomic: false,
            }
        } else if self.atomics > owned.atomics {
            ErrorKind::ReleaseOutsideOwner { name, atomic: true }
        } else if self.loops > owned.loops {
            ErrorKind::ReleaseInLoop { name }
        } else if let State::Released(first) = owned.state {
            ErrorKind::ResourceUsedAfterRelease {
                name,
                consume: first,
                again: true,
                through: None,
            }
        } else {
            // A handler that names the binding may run after this point
            // and would use what the call released (ruling 15).
            if self.reached(&self.handlers).contains(&binding) {
                let kind = ErrorKind::ReleaseUnderHandler { name, consume };
                self.error(Site::Expr(call), kind);
            }
            self.owned[i].state = State::Released(consume);
            return;
        };
        self.error(Site::Expr(call), kind);
    }

    fn block(&mut self, id: ExprId, stmts: &[Stmt], tail: Option<ExprId>, position: Position) {
        let body = self.cx.body;
        let db = self.cx.db;
        let start = self.owned.len();
        let covered = self.handlers.len();
        for stmt in stmts {
            match stmt {
                Stmt::Expr(e) => self.expr(*e, Position::Plain),
                Stmt::Let { pat, value, .. } => {
                    let position = self.bound(*pat, BindingKind::Let);
                    self.expr(*value, position);
                    self.holds_all(*pat, *value);
                }
                Stmt::LetElse {
                    pat,
                    value,
                    rest,
                    otherwise,
                    ..
                } => {
                    let position = self.bound(*pat, BindingKind::Let);
                    self.expr(*value, position);
                    self.holds_all(*pat, *value);
                    if let Some(rest) = rest {
                        self.holds_all(*rest, *value);
                    }
                    self.otherwise(*otherwise);
                }
                Stmt::Bind {
                    binding,
                    value,
                    otherwise,
                    ..
                } => {
                    let kind = body.binding(*binding).kind;
                    let position = match kind {
                        BindingKind::Ext => Position::Initializer,
                        BindingKind::Var | BindingKind::Ref => {
                            match self.resources(self.ty(*value)).first() {
                                Some(&ty) => {
                                    let name = self.name(*binding);
                                    let kind = ErrorKind::ResourceBinding { name, ty, kind };
                                    self.error(Site::Binding(*binding), kind);
                                    Position::Refused
                                }
                                None => Position::Stored,
                            }
                        }
                        _ => Position::Plain,
                    };
                    self.expr(*value, position);
                    if kind == BindingKind::Var {
                        self.holds(*binding, *value);
                    }
                    if let Some((rest, otherwise)) = otherwise {
                        if let Some(rest) = rest {
                            self.holds_all(*rest, *value);
                        }
                        self.otherwise(*otherwise);
                    }
                    if kind == BindingKind::Ext
                        && let Some(ty) = self
                            .binding_ty(*binding)
                            .and_then(|cell| resource_cell(db, self.cx.program, cell))
                    {
                        self.owned.push(Owned {
                            binding: *binding,
                            ty,
                            frames: self.frames,
                            loops: self.loops,
                            atomics: self.atomics,
                            state: State::Live,
                        });
                    }
                }
                Stmt::Assign { binding, value } => {
                    self.expr(*value, Position::Stored);
                    self.holds(*binding, *value);
                }
                Stmt::For {
                    pat,
                    iterable,
                    body: inner,
                } => {
                    self.expr(*iterable, Position::Plain);
                    self.holds_all(*pat, *iterable);
                    let reachable = self.reachable;
                    self.loops += 1;
                    // The outermost loop is walked once before, for what
                    // its passes leave to the next.
                    if self.loops == 1 {
                        self.rehearse(*inner);
                    }
                    self.expr(*inner, Position::Plain);
                    self.loops -= 1;
                    self.reachable = reachable;
                }
                Stmt::Emit { value, .. } => self.expr(*value, Position::Stored),
                Stmt::Return(value) => {
                    if let Some(value) = value {
                        let position = self.results.last().copied();
                        self.expr(*value, position.unwrap_or(Position::Plain));
                    }
                    self.leave(Exit::Return, value.map(Site::Expr));
                }
                // The handler holds what it names for the rest of the
                // block.
                Stmt::On { handler, .. } => {
                    self.expr(*handler, Position::Plain);
                    let named = self.held(*handler);
                    self.handlers.extend(named);
                }
                Stmt::Fn { binding, function } => {
                    for default in function.params.iter().filter_map(|p| p.default) {
                        self.expr(default, Position::Plain);
                    }
                    if let Some(root) = function.body {
                        self.frame(root, Position::Result { acquirer: false });
                        self.holds(*binding, root);
                    }
                }
            }
        }
        if let Some(tail) = tail {
            self.expr(tail, position);
        }
        // A resource binding at the prompt has the session as its scope
        // (§23.8 item 7).
        let session = self.session && self.frames == 0 && Some(id) == body.root;
        if !session {
            self.exit(Exit::End, None, |i, _| i >= start);
        }
        self.handlers.truncate(covered);
        for owned in self.owned.drain(start..) {
            if let State::Released(consume) = owned.state {
                self.ended.insert(owned.binding, consume);
            }
        }
    }

    /// The bindings of a pattern hold what the value they are taken from
    /// holds: of a `let`, an `else` part, a `case` arm or a `for`.
    fn holds_all(&mut self, pat: crag_hir::PatId, value: ExprId) {
        let mut bound = Vec::new();
        self.cx.body.pat_bindings(pat, &mut bound);
        for binding in bound {
            self.holds(binding, value);
        }
    }

    /// A first walk over the body of a loop, kept only for what it
    /// learns: the holders the body makes and the bindings whose scope
    /// ends in it. The walk that follows then sees, at the top of the
    /// body, what an earlier pass of the loop left: a closure over the
    /// resource of that pass, which is dead (ruling 3 of 2026-12-23).
    fn rehearse(&mut self, body: ExprId) {
        let start = self.snapshot();
        let errors = self.errors.len();
        self.expr(body, Position::Plain);
        self.errors.truncate(errors);
        self.restore(&start);
    }

    /// The `else` part of a binding: a path of its own that leaves
    /// (§7.1.1), in the owner's scope (§23.3.4 rule 4).
    fn otherwise(&mut self, otherwise: ExprId) {
        let start = self.snapshot();
        self.expr(otherwise, Position::Plain);
        self.restore(&start);
    }

    /// Where the value of a `let` stands: refused when the pattern would
    /// bind a resource, which only an `ext` binding names (§23.1).
    fn bound(&mut self, pat: crag_hir::PatId, kind: BindingKind) -> Position {
        let mut bindings = Vec::new();
        self.cx.body.pat_bindings(pat, &mut bindings);
        let mut position = Position::Plain;
        for binding in bindings {
            if let Some(&ty) = self.resources(self.binding_ty(binding)).first() {
                let name = self.name(binding);
                let kind = ErrorKind::ResourceBinding { name, ty, kind };
                self.error(Site::Binding(binding), kind);
                position = Position::Refused;
            }
        }
        position
    }

    /// A borrow captured by a closure that escapes (§23.3.3 rule 1).
    fn captures(&mut self) {
        let escaping: Vec<ExprId> = self
            .cx
            .escapes
            .closures
            .iter()
            .filter(|(_, level)| *level == EscapeLevel::Escaping)
            .map(|(closure, _)| *closure)
            .collect();
        for closure in escaping {
            let captured = self
                .cx
                .escapes
                .captures
                .iter()
                .find(|(c, _)| *c == closure)
                .map(|(_, bindings)| bindings.clone())
                .unwrap_or_default();
            for binding in captured {
                if let Some(&ty) = self.resources(self.binding_ty(binding)).first() {
                    let how = Escape::Captured;
                    self.error(Site::Expr(closure), ErrorKind::ResourceEscape { ty, how });
                }
            }
        }
    }
}

/// Says what a mismatch is when a resource type is what keeps the value
/// from fitting: it would fit as a plain record, which a value of a
/// resource type never becomes (ruling 10 of 2026-12-23). The relation
/// itself refuses the conversion, wherever it is asked
/// (`relate::is_subtype`); this only names the rule in the errors that
/// follow from it.
pub(crate) fn widenings<'db>(db: &'db dyn Db, program: Program, errors: &mut [TypeError<'db>]) {
    for error in errors {
        let (found, expected) = match &error.kind {
            ErrorKind::Mismatch { expected, found } => (*found, *expected),
            ErrorKind::Unfit(FitError::Bound { arg, bound, .. }) => (*arg, *bound),
            _ => continue,
        };
        if let Some(ty) = widened_resource(db, program, found, expected) {
            error.kind = ErrorKind::ResourceWidened {
                ty,
                found,
                expected,
            };
        }
    }
}
