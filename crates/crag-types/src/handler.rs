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

//! Lifecycle handlers (Implementation Plan §11.6.11, Specification §11.4):
//! `on H f` on a nominal type, checked against the form its kind `H`
//! prescribes.
//!
//! A kind is a type spreading the prelude's `LifecycleHandler`, whose
//! `where HandlerForm[F]` gives the form: a function type, or a union of
//! them, in the kind's type parameter, which is the declaring type. The
//! handler names a function, and exactly one of its overloads must fit
//! exactly one member of the form; a form marked `is Pure` takes only a
//! function without effects. A type declares at most one handler of a kind.
//!
//! The declaring type of a generic type has its own parameters as its
//! arguments, so a handler fits every instance of it: a generic function
//! whose type arguments the form fixes, or one that takes no type
//! arguments and fits whatever the parameters are.
//!
//! `Dispose` takes a record type only, whose values are boxes with a life
//! to end; a subtype is disposed by the handler of the nearest type it
//! spreads that declares one.
//!
//! A handler may be a closure written in the clause, code of the declaring
//! type. Inference checks it against the one member of the form its
//! written parameter types accept, Pure when the form is.

use crag_db::Db;
use crag_hir::{
    Body, Expr, ExprId, HandlerClause, ItemId, ItemKind, Owner, Program, Resolution, TypeRef,
    TypeTarget, hir_body,
};

use crate::body_types;
use crate::def::{TypeDefKind, TypeLowerer, prelude_item, signature, type_def, type_header};
use crate::effect::filling_effects;
use crate::generic::{CallSite, Filling, Instance, bind, instantiate_handler};
use crate::group::{Stage, function_effects, result_type, success_type};
use crate::overload::{Ranked, most_specific};
use crate::relate::{is_subtype, parent, subst};
use crate::resource::type_parts;
use crate::result::{ErrorKind, Site, TypeError};
use crate::ty::{Ty, TyKind};

/// A lifecycle handler a type declares: its kind, its code, the member of
/// the kind's form it fits, and its type as a function value. In a
/// generic type all may name the type's parameters.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Handler<'db> {
    pub kind: ItemId<'db>,
    pub code: HandlerCode<'db>,
    pub form: Ty<'db>,
    /// Its whole result included, errors and all.
    pub ty: Ty<'db>,
    /// The handler as the clause writes it, in the declaring type's body.
    pub clause: ExprId,
}

/// What a handler runs.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum HandlerCode<'db> {
    /// A declared function, with its type arguments.
    Function(Instance<'db>),
    /// A closure written in the clause: code of the declaring type, with
    /// the type's arguments.
    Closure {
        item: ItemId<'db>,
        args: Vec<Ty<'db>>,
        expr: ExprId,
    },
}

impl<'db> Handler<'db> {
    /// The type of what the handler gives.
    pub fn result(&self, db: &'db dyn Db) -> Ty<'db> {
        result_of(db, self.ty)
    }
}

fn result_of<'db>(db: &'db dyn Db, function: Ty<'db>) -> Ty<'db> {
    match function.kind(db) {
        TyKind::Fn { result, .. } => *result,
        _ => Ty::error(db),
    }
}

/// The handlers of a type declaration, and what is wrong with its `on`
/// clauses.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Handlers<'db> {
    pub handlers: Vec<Handler<'db>>,
    pub errors: Vec<TypeError<'db>>,
}

/// The lifecycle handlers a type declares.
pub fn type_handlers<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> &'db Handlers<'db> {
    Stage::Free.asserts("type_handlers");
    checked_handlers(db, program, item)
}

#[crag_db::tracked(returns(ref), cycle_result = type_handlers_cycle)]
fn checked_handlers<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Handlers<'db> {
    let mut out = Handlers::default();
    if *item.kind(db) != ItemKind::Type {
        return out;
    }
    let body = hir_body(db, program, Owner::Item(item));
    let Some(decl) = &body.type_decl else {
        return out;
    };
    let mut error = |site, kind| out.errors.push(TypeError { site, kind });
    for clause in &decl.handlers {
        let at = Site::Expr(clause.handler);
        // Structural types merge, and a merged type must not end up with
        // two handlers (§11.4).
        if !decl.distinct && !decl.opaque {
            error(Site::Name, ErrorKind::HandlerOnStructural);
            continue;
        }
        let Some(kind) = clause_kind(body, clause) else {
            if !matches!(body.type_ref(clause.kind), TypeRef::Missing) {
                error(Site::Type(clause.kind), ErrorKind::NotALifecycleKind);
            }
            continue;
        };
        let Some(form) = handler_form(db, program, kind, declaring(db, program, item)) else {
            error(Site::Type(clause.kind), ErrorKind::NotALifecycleKind);
            continue;
        };
        if Some(kind) == prelude_item(db, program, "Dispose")
            && !matches!(type_def(db, program, item).kind, TypeDefKind::Record { .. })
        {
            error(at, ErrorKind::DisposeOfNoBox);
            continue;
        }
        if out.handlers.iter().any(|h| h.kind == kind) {
            error(
                at,
                ErrorKind::SecondHandler {
                    kind: *kind.name(db),
                },
            );
            continue;
        }
        let functions = match body.expr(clause.handler) {
            Expr::Name {
                local: None,
                item: Some(Resolution::Value { functions, .. }),
                ..
            } if !functions.is_empty() => functions.clone(),
            // Inference checked the closure against the member it fits,
            // and reported what does not.
            Expr::Closure { .. } => {
                let types = body_types(db, program, Owner::Item(item));
                let ty = types.expr(clause.handler);
                let fits: Vec<Ty<'db>> = form
                    .members
                    .iter()
                    .copied()
                    .filter(|&m| ty.is_some_and(|t| is_subtype(db, program, t, m)))
                    .collect();
                if !types.errors.is_empty() {
                    continue;
                }
                let Some(ty) = ty else {
                    continue;
                };
                if let [member] = fits[..] {
                    out.handlers.push(Handler {
                        kind,
                        code: HandlerCode::Closure {
                            item,
                            args: declaring_args(db, program, item),
                            expr: clause.handler,
                        },
                        form: member,
                        ty,
                        clause: clause.handler,
                    });
                } else {
                    error(
                        at,
                        ErrorKind::ClosureDoesNotFit {
                            kind: *kind.name(db),
                            form: form.ty,
                        },
                    );
                }
                continue;
            }
            Expr::Missing | Expr::Name { item: None, .. } => continue,
            _ => {
                error(
                    at,
                    ErrorKind::Unsupported(
                        "lifecycle handlers that are neither functions nor closures",
                    ),
                );
                continue;
            }
        };
        let name = *functions[0].name(db);
        let at_type = CallSite::new(*item.module(db), Some(item));
        let fits = fitting(db, program, &functions, &form, at_type);
        match &fits[..] {
            [(function, member)] => {
                let (function, member) = (Filling::Function(function.clone()), *member);
                let effects_of = |f| function_effects(db, program, f);
                if form.pure && filling_effects(&function, &effects_of).has_effects() {
                    error(
                        at,
                        ErrorKind::HandlerNotPure {
                            kind: *kind.name(db),
                            name,
                        },
                    );
                    continue;
                }
                // The clause is a use of the form (§4 item 3).
                let allowed = result_of(db, member);
                if let Some(unstated) = function.unstated(db, program, allowed, at_type) {
                    error(at, ErrorKind::Unstated(unstated));
                }
                let Filling::Function(function) = function else {
                    unreachable!("made above");
                };
                let ty = whole_type(db, program, &function);
                out.handlers.push(Handler {
                    kind,
                    code: HandlerCode::Function(function),
                    form: member,
                    ty,
                    clause: clause.handler,
                });
            }
            [] => error(
                at,
                ErrorKind::HandlerDoesNotFit {
                    kind: *kind.name(db),
                    name,
                    form: form.ty,
                },
            ),
            _ => error(
                at,
                ErrorKind::Ambiguous {
                    name,
                    candidates: fits.iter().map(|(i, _)| i.function).collect(),
                },
            ),
        }
    }
    out
}

/// Which of the functions that a clause names fit which member of the form of
/// its kind. Of several that fit one member, the most specific one, as for
/// any form (§5.6.1).
fn fitting<'db>(
    db: &'db dyn Db,
    program: Program,
    functions: &[ItemId<'db>],
    form: &Form<'db>,
    at_type: CallSite<'_, 'db>,
) -> Vec<(Instance<'db>, Ty<'db>)> {
    let mut fits = Vec::new();
    for &function in functions {
        for &member in &form.members {
            if let Some(fitted) = fit(db, program, function, member, at_type) {
                fits.push((fitted, member));
            }
        }
    }
    if !fits.iter().all(|(_, member)| *member == fits[0].1) {
        return fits;
    }
    let ranked = |function: ItemId<'db>| Ranked {
        function,
        module: *function.module(db),
        params: {
            let params = signature(db, program, function).params.iter();
            params.map(|p| Some(p.ty)).collect()
        },
    };
    let ranks: Vec<Ranked<'db>> = fits.iter().map(|(i, _)| ranked(i.function)).collect();
    let best = most_specific(db, program, &ranks);
    best.into_iter().map(|i| fits[i].clone()).collect()
}

/// Which only `body_types` and what comes after it asks for, and no check of a
/// type's body (`is_dispose_handler`). A circle would be an error, as there.
fn type_handlers_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _item: ItemId<'db>,
) -> Handlers<'db> {
    Handlers {
        handlers: Vec::new(),
        errors: vec![crate::group::unresolved()],
    }
}

/// The handler of a kind of the prelude, by its name, that a type
/// declares, for the type's arguments: none for a type that is not
/// nominal or declares none.
pub fn lifecycle_handler<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    kind: &str,
) -> Option<Handler<'db>> {
    let TyKind::Named(item, args) = ty.kind(db) else {
        return None;
    };
    let kind = prelude_item(db, program, kind)?;
    let handler = type_handlers(db, program, *item)
        .handlers
        .iter()
        .find(|h| h.kind == kind)?;
    if args.is_empty() {
        return Some(handler.clone());
    }
    let in_args = |t: Ty<'db>| subst(db, program, t, *item, args);
    let code = match &handler.code {
        // The fillings of the function's slots depend on its type
        // arguments, so it is instantiated again.
        HandlerCode::Function(function) => {
            let function_args: Vec<Ty<'db>> = function.args.iter().map(|&t| in_args(t)).collect();
            let caller = args.iter().find_map(|&t| param_owner(db, t));
            let at_type = CallSite::new(*item.module(db), caller);
            let function =
                instantiate_handler(db, program, function.function, &function_args, at_type)
                    .ok()?;
            HandlerCode::Function(function)
        }
        HandlerCode::Closure { expr, .. } => HandlerCode::Closure {
            item: *item,
            args: args.clone(),
            expr: *expr,
        },
    };
    Some(Handler {
        kind,
        code,
        form: in_args(handler.form),
        ty: in_args(handler.ty),
        clause: handler.clause,
    })
}

/// The declaration whose type parameters a type names, if it names any: in
/// its body, their slots fill what a handler of the type asks of them.
fn param_owner<'db>(db: &'db dyn Db, ty: Ty<'db>) -> Option<ItemId<'db>> {
    match ty.kind(db) {
        TyKind::Param(owner, ..) => *owner,
        _ => type_parts(db, ty)
            .into_iter()
            .find_map(|t| param_owner(db, t)),
    }
}

/// The `Dispose` handler of a type, or of the nearest type it spreads that
/// declares one, and that type.
pub fn dispose_handler<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Option<(Ty<'db>, Handler<'db>)> {
    let mut current = Some(ty);
    while let Some(t) = current {
        if !matches!(t.kind(db), TyKind::Named(..)) {
            return None;
        }
        if let Some(handler) = lifecycle_handler(db, program, t, "Dispose") {
            return Some((t, handler));
        }
        current = parent(db, program, t);
    }
    None
}

/// Whether `function` is the `Dispose` handler of `ty`, or of the nearest type
/// it spreads that declares one. This asks nothing of the bodies of types, on
/// which `type_handlers` depends, since the check of such a body asks it.
pub(crate) fn is_dispose_handler<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    function: ItemId<'db>,
) -> bool {
    let mut chain = std::iter::successors(Some(ty), |&t| parent(db, program, t));
    let declared = chain.find_map(|t| Some((t, handler_clause(db, program, t, "Dispose")?)));
    let Some((declares, (Clause::Functions(functions), _))) = declared else {
        return false;
    };
    let TyKind::Named(item, _) = declares.kind(db) else {
        return false;
    };
    if !functions.contains(&function) {
        return false;
    }
    let form = prelude_item(db, program, "Dispose")
        .and_then(|kind| handler_form(db, program, kind, declaring(db, program, *item)));
    let at_type = CallSite::new(*item.module(db), Some(*item));
    form.is_some_and(|form| {
        let fits = fitting(db, program, functions, &form, at_type);
        matches!(fits.as_slice(), [(handler, _)] if handler.function == function)
    })
}

/// Whether a type's declaration has an `on` clause for a kind of the prelude,
/// by its name. The clause alone says so, whatever is wrong with its handler,
/// so this may be asked while the body of the handler is inferred, on which
/// `type_handlers` depends.
pub(crate) fn declares_handler<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    kind: &str,
) -> bool {
    handler_clause(db, program, ty, kind).is_some()
}

/// What an `on` clause of a type declaration says its handler is.
pub(crate) enum Clause<'db> {
    /// One of these functions, of one name.
    Functions(&'db [ItemId<'db>]),
    /// A closure in the declaration of a type.
    Closure(ItemId<'db>),
    /// Nothing that can be one.
    Other,
}

/// The clause for a kind of the prelude, by its name, in the declaration of a
/// type, read as it is written, with its handler there.
pub(crate) fn handler_clause<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    kind: &str,
) -> Option<(Clause<'db>, ExprId)> {
    let TyKind::Named(item, _) = ty.kind(db) else {
        return None;
    };
    let kind = prelude_item(db, program, kind)?;
    let body = hir_body(db, program, Owner::Item(*item));
    let mut clauses = body.type_decl.iter().flat_map(|decl| &decl.handlers);
    let clause = clauses.find(|clause| clause_kind(body, clause) == Some(kind))?;
    let code = match body.expr(clause.handler) {
        Expr::Name {
            item: Some(Resolution::Value { functions, .. }),
            ..
        } => Clause::Functions(functions),
        Expr::Closure { .. } => Clause::Closure(*item),
        _ => Clause::Other,
    };
    Some((code, clause.handler))
}

/// Whether a type has a `Dispose` handler, its own or that of a type it
/// spreads, as `dispose_handler` finds it.
pub(crate) fn has_dispose_handler<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    std::iter::successors(Some(ty), |&t| parent(db, program, t))
        .any(|t| declares_handler(db, program, t, "Dispose"))
}

/// The type a closure written as the handler of a clause of `item` is
/// checked against, given the types its parameters are written with: the
/// one member of the form that takes as many parameters and passes what
/// the written types accept, Pure when the form is. None when there is no
/// form, and no type when no member or several fit: the closure is then
/// inferred alone, and its parameters need their types.
pub(crate) fn closure_expectation<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
    clause: &HandlerClause,
    written: &[Option<Ty<'db>>],
) -> Option<Option<Ty<'db>>> {
    let body = hir_body(db, program, Owner::Item(item));
    let form = handler_form(
        db,
        program,
        clause_kind(body, clause)?,
        declaring(db, program, item),
    )?;
    let fitting: Vec<Ty<'db>> = form
        .members
        .iter()
        .copied()
        .filter(|m| match m.kind(db) {
            TyKind::Fn { params, .. } => {
                params.len() == written.len()
                    && params
                        .iter()
                        .zip(written)
                        .all(|(&p, w)| w.is_none_or(|w| is_subtype(db, program, p, w)))
            }
            _ => false,
        })
        .collect();
    Some(match fitting[..] {
        [member] => {
            let TyKind::Fn { params, result, .. } = member.kind(db) else {
                unreachable!("filtered above");
            };
            Some(Ty::new(
                db,
                TyKind::Fn {
                    params: params.clone(),
                    result: *result,
                    pure: form.pure,
                },
            ))
        }
        _ => None,
    })
}

/// The kind a clause names, if it names a type without arguments.
fn clause_kind<'db>(body: &Body<'db>, clause: &HandlerClause) -> Option<ItemId<'db>> {
    match body.type_ref(clause.kind) {
        TypeRef::Named {
            target: TypeTarget::Item(kind),
            args,
            ..
        } if args.is_empty() => Some(*kind),
        _ => None,
    }
}

/// The type parameters of a type as types.
fn declaring_args<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Vec<Ty<'db>> {
    let params = &type_header(db, program, item).params;
    (0..params.len() as u32)
        .zip(params)
        .map(|(i, &name)| Ty::new(db, TyKind::Param(Some(item), i, name)))
        .collect()
}

/// A type with its own parameters as its arguments: what its handlers are
/// declared for.
pub(crate) fn declaring<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Ty<'db> {
    Ty::new(db, TyKind::Named(item, declaring_args(db, program, item)))
}

/// The instance of `function` that by its signature fits a member of a
/// form, if one does (§4 item 3): a generic function takes the type
/// arguments the member fixes.
fn fit<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    member: Ty<'db>,
    at: CallSite<'_, 'db>,
) -> Option<Instance<'db>> {
    let ty = function_type(db, program, function)?;
    let count = signature(db, program, function).type_params;
    let mut args = vec![None; count];
    // The function may give less than the form allows, such as no error
    // at all, so its result meets each member of the form's.
    if let (
        TyKind::Fn { params, result, .. },
        TyKind::Fn {
            params: form_params,
            result: form_result,
            ..
        },
    ) = (ty.kind(db), member.kind(db))
    {
        for (&p, &f) in params.iter().zip(form_params) {
            bind(db, program, function, p, f, &mut args);
        }
        for m in form_result.members(db) {
            bind(db, program, function, *result, m, &mut args);
        }
    }
    let args: Vec<Ty<'db>> = args.into_iter().collect::<Option<_>>()?;
    let ty = match count {
        0 => ty,
        _ => subst(db, program, ty, function, &args),
    };
    if !is_subtype(db, program, ty, member) {
        return None;
    }
    instantiate_handler(db, program, function, &args, at).ok()
}

/// The form of a kind's handlers for a declaring type.
struct Form<'db> {
    ty: Ty<'db>,
    members: Vec<Ty<'db>>,
    pure: bool,
}

/// The form a lifecycle kind prescribes for the handlers of `declaring`:
/// none when `kind` spreads no `LifecycleHandler` or has no form.
fn handler_form<'db>(
    db: &'db dyn Db,
    program: Program,
    kind: ItemId<'db>,
    declaring: Ty<'db>,
) -> Option<Form<'db>> {
    let lifecycle = prelude_item(db, program, "LifecycleHandler")?;
    if type_header(db, program, kind).params.len() != 1 {
        return None;
    }
    let kind_ty = Ty::new(db, TyKind::Named(kind, vec![declaring]));
    let parent = Ty::new(db, TyKind::Named(lifecycle, Vec::new()));
    if !is_subtype(db, program, kind_ty, parent) {
        return None;
    }
    let body = hir_body(db, program, Owner::Item(kind));
    let form = body.type_decl.as_ref()?.form.as_ref()?;
    let mut lower = TypeLowerer::new(db, program, body, Some(kind));
    let ty = subst(db, program, lower.lower(form.ty), kind, &[declaring]);
    let members = ty.members(db);
    if !members
        .iter()
        .all(|m| matches!(m.kind(db), TyKind::Fn { .. }))
    {
        return None;
    }
    Some(Form {
        ty,
        members,
        pure: form.pure,
    })
}

/// The type of a function as a value by its signature, in its own type
/// parameters.
fn function_type<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> Option<Ty<'db>> {
    let sig = signature(db, program, function);
    let result = success_type(db, program, function)?;
    let params = sig.params.iter().map(|p| p.ty).collect();
    Some(Ty::new(
        db,
        TyKind::Fn {
            params,
            result,
            pure: false,
        },
    ))
}

/// The type of an instance as a value, with its whole result, errors and
/// all.
fn whole_type<'db>(db: &'db dyn Db, program: Program, instance: &Instance<'db>) -> Ty<'db> {
    let function = instance.function;
    let at_args = |t: Ty<'db>| subst(db, program, t, function, &instance.args);
    let result = result_type(db, program, function).unwrap_or(Ty::error(db));
    let params = signature(db, program, function).params.iter();
    Ty::new(
        db,
        TyKind::Fn {
            params: params.map(|p| at_args(p.ty)).collect(),
            result: at_args(result),
            pure: false,
        },
    )
}
