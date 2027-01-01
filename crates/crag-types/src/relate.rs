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

//! How types relate: subtyping (§3.13.3), unions and their absorption
//! (§3.6.1), the fields of a record type, and substitution of type
//! arguments.

use std::cell::RefCell;
use std::collections::HashMap;

use crag_db::Db;
use crag_hir::{ItemId, ItemKind, Name, Program, item_tree, module_index};

use crate::def::{TypeDefKind, type_def, type_header, type_parent};
use crate::generic::param_bound;
use crate::resource::resource_type;
use crate::ty::{Builtin, Ty, TyKind};

/// How deep a chain of parents is followed. Longer chains are cycles,
/// which the declarations report.
const MAX_PARENTS: usize = 64;

/// Whether a value of type `s` fits where `t` is expected (§3.13.3).
///
/// A resource type fits itself, its resource parents and the unions
/// they are members of, and nothing else: no open record type (§3.8.1)
/// and no parent that is not a resource type, so that a value of a
/// resource type never becomes a plain one (ruling 10 of 2026-12-23;
/// §23.3.3 rule 1). Every check of the relation asks here.
pub fn is_subtype<'db>(db: &'db dyn Db, program: Program, s: Ty<'db>, t: Ty<'db>) -> bool {
    subtype(db, program, s, t, 0, &Walk::default())
}

/// The resource type that keeps `s` from fitting `t`: `s` would fit if
/// a value of that type could become a plain record, which is what a
/// mismatch then says (ruling 10 of 2026-12-23).
pub fn widened_resource<'db>(
    db: &'db dyn Db,
    program: Program,
    s: Ty<'db>,
    t: Ty<'db>,
) -> Option<Ty<'db>> {
    if is_subtype(db, program, s, t) {
        return None;
    }
    let walk = Walk {
        widened: Some(RefCell::default()),
        ..Walk::default()
    };
    let fits = subtype(db, program, s, t, 0, &walk);
    let widened = walk.widened?.into_inner();
    widened.into_iter().next().filter(|_| fits)
}

/// One check of the relation.
#[derive(Default)]
struct Walk<'db> {
    /// The resource types a check lets out of the resource types, when it is
    /// asked what would fit without ruling 10; a check of the relation
    /// itself has none.
    widened: Option<RefCell<Vec<Ty<'db>>>>,
    /// What it found for types with types inside, and the parents followed to
    /// them. Types share their parts, so a type of little depth may have any
    /// number of paths to one.
    found: RefCell<HashMap<(Ty<'db>, Ty<'db>, usize), bool>>,
}

/// Whether a step of the relation may take the declared type `s` to
/// `to`, its parent, or to an open record type: a resource type goes
/// only to a resource type. Only declared types are asked about: what a
/// type parameter is depends on its bounds, which are lowered with this
/// relation. One that takes a resource has a resource type as its named
/// bound, if any (§23.1 item 2): no resource type fits another.
fn leaves<'db>(
    db: &'db dyn Db,
    program: Program,
    s: Ty<'db>,
    to: Option<Ty<'db>>,
    walk: &Walk<'db>,
) -> bool {
    let resource =
        |ty: Ty<'db>| matches!(ty.kind(db), TyKind::Named(..)) && resource_type(db, program, ty);
    if !resource(s) || to.is_some_and(resource) {
        return true;
    }
    walk.widened.as_ref().is_some_and(|widened| {
        widened.borrow_mut().push(s);
        true
    })
}

fn subtype<'db>(
    db: &'db dyn Db,
    program: Program,
    s: Ty<'db>,
    t: Ty<'db>,
    depth: usize,
    walk: &Walk<'db>,
) -> bool {
    if s == t || s.is_error(db) || t.is_error(db) {
        return true;
    }
    if depth > MAX_PARENTS {
        return false;
    }
    let nests = |ty: Ty<'db>| match ty.kind(db) {
        TyKind::Named(_, args) | TyKind::Builtin(_, args) => !args.is_empty(),
        TyKind::Record { .. } | TyKind::Fn { .. } => true,
        _ => false,
    };
    if !nests(s) || !nests(t) {
        return subtype_by_kind(db, program, s, t, depth, walk);
    }
    let found = walk.found.borrow().get(&(s, t, depth)).copied();
    found.unwrap_or_else(|| {
        let fits = subtype_by_kind(db, program, s, t, depth, walk);
        walk.found.borrow_mut().insert((s, t, depth), fits);
        fits
    })
}

/// `subtype` of two different types, neither of them the error type.
fn subtype_by_kind<'db>(
    db: &'db dyn Db,
    program: Program,
    s: Ty<'db>,
    t: Ty<'db>,
    depth: usize,
    walk: &Walk<'db>,
) -> bool {
    let fits = |a, b| subtype(db, program, a, b, depth, walk);
    match (s.kind(db), t.kind(db)) {
        // Every member of `s` fits `t`; `Never` fits everything.
        (TyKind::Union(members), _) => members.iter().all(|&m| fits(m, t)),
        (_, TyKind::Union(members)) => members.iter().any(|&m| fits(s, m)),
        (TyKind::Named(a, a_args), TyKind::Named(b, b_args)) if a == b => {
            a_args.iter().zip(b_args).all(|(&x, &y)| fits(x, y))
        }
        // A type parameter fits what its named bound fits (§4.2).
        (TyKind::Param(Some(owner), index, _), _) => param_bound(db, program, *owner, *index)
            .is_some_and(|b| subtype(db, program, b, t, depth + 1, walk)),
        (TyKind::Named(..), _) => {
            let by_parent = parent(db, program, s).is_some_and(|p| {
                subtype(db, program, p, t, depth + 1, walk) && leaves(db, program, s, Some(p), walk)
            });
            by_parent
                || (open_record_fits(db, program, s, t, depth, walk)
                    && leaves(db, program, s, None, walk))
        }
        (
            TyKind::Record {
                fields: s_fields,
                open: s_open,
            },
            TyKind::Record {
                fields: t_fields,
                open: t_open,
            },
        ) => {
            if *t_open {
                open_record_fits(db, program, s, t, depth, walk)
            } else {
                !s_open
                    && s_fields.len() == t_fields.len()
                    && s_fields
                        .iter()
                        .zip(t_fields)
                        .all(|((a, x), (b, y))| a == b && fits(*x, *y))
            }
        }
        (TyKind::Builtin(a, a_args), TyKind::Builtin(b, b_args)) if a == b => {
            // Cells are written through, so their types are invariant
            // (§3.13.3, §9.2, §21.2), and a slot's type is the schema it
            // opened.
            if matches!(
                a,
                Builtin::Ref | Builtin::Ext | Builtin::Dur | Builtin::Slot
            ) {
                a_args == b_args
            } else {
                a_args.iter().zip(b_args).all(|(&x, &y)| fits(x, y))
            }
        }
        (
            TyKind::Fn {
                params: s_params,
                result: s_result,
                pure: s_pure,
            },
            TyKind::Fn {
                params: t_params,
                result: t_result,
                pure: t_pure,
            },
        ) => {
            // A Pure function fits where any is expected, never the
            // reverse (§3.13.3).
            (*s_pure || !*t_pure)
                && s_params.len() == t_params.len()
                && t_params.iter().zip(s_params).all(|(&x, &y)| fits(x, y))
                && fits(*s_result, *t_result)
        }
        // An `Expr[F]` is usable anywhere an `F` is (§18.6).
        (TyKind::Builtin(Builtin::Expr, args), _) => fits(args[0], t),
        _ => false,
    }
}

/// A record fits an open record type when it has every field the type
/// names, each fitting (§3.8.1).
fn open_record_fits<'db>(
    db: &'db dyn Db,
    program: Program,
    s: Ty<'db>,
    t: Ty<'db>,
    depth: usize,
    walk: &Walk<'db>,
) -> bool {
    let TyKind::Record {
        fields: wanted,
        open: true,
    } = t.kind(db)
    else {
        return false;
    };
    let Some(fields) = fields_of(db, program, s) else {
        return false;
    };
    wanted.iter().all(|(name, ty)| {
        fields
            .iter()
            .any(|(n, t)| n == name && subtype(db, program, *t, *ty, depth, walk))
    })
}

/// The union of two types, absorbed (§3.13.2).
pub fn join<'db>(db: &'db dyn Db, program: Program, a: Ty<'db>, b: Ty<'db>) -> Ty<'db> {
    normalize(db, program, vec![a, b]).0
}

/// Whether a test for `t` holds for every value of `s`: each member of `s`
/// fits a member of `t`, but a level of a tag, such as `Empty[Int]`, only
/// its own level, though it fits a wider one where its own is missing
/// (§3.6.1). A union keeps both levels apart for the same reason.
pub fn tested<'db>(db: &'db dyn Db, program: Program, s: Ty<'db>, t: Ty<'db>) -> bool {
    let targets = t.members(db);
    s.members(db).into_iter().all(|m| {
        targets
            .iter()
            .any(|&u| is_subtype(db, program, m, u) && !other_levels(db, program, m, u))
    })
}

/// Whether two types are different levels of one tag.
fn other_levels<'db>(db: &'db dyn Db, program: Program, a: Ty<'db>, b: Ty<'db>) -> bool {
    match (a.kind(db), b.kind(db)) {
        (TyKind::Named(x, xs), TyKind::Named(y, ys)) => {
            x == y && xs != ys && matches!(type_def(db, program, *x).kind, TypeDefKind::Tag)
        }
        _ => false,
    }
}

/// The union of the members, flattened and absorbed: a member that
/// another member contains is dropped (§3.6.1). Returns the union and the
/// dropped members, each with the member containing it. A union with the
/// error type is the error type.
pub fn normalize<'db>(
    db: &'db dyn Db,
    program: Program,
    members: Vec<Ty<'db>>,
) -> (Ty<'db>, Vec<(Ty<'db>, Ty<'db>)>) {
    let mut flat: Vec<Ty<'db>> = Vec::new();
    for member in members {
        for m in member.members(db) {
            if m.is_error(db) {
                return (m, Vec::new());
            }
            if !flat.contains(&m) {
                flat.push(m);
            }
        }
    }
    let mut kept: Vec<Ty<'db>> = Vec::new();
    let mut absorbed = Vec::new();
    for (i, &m) in flat.iter().enumerate() {
        let container = flat.iter().enumerate().find(|&(j, &other)| {
            j != i
                && tested(db, program, m, other)
                // Of two members that fit each other, the first stays.
                && (j < i || !tested(db, program, other, m))
        });
        match container {
            Some((_, &other)) => absorbed.push((m, other)),
            None => kept.push(m),
        }
    }
    kept.sort_by_key(|t| t.order());
    let ty = match kept.as_slice() {
        [one] => *one,
        _ => Ty::new(db, TyKind::Union(kept)),
    };
    (ty, absorbed)
}

/// The fields of a record type, its parent's first; none for a type
/// without fields of its own kind. A tag has none.
pub fn fields_of<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Option<Vec<(Name<'db>, Ty<'db>)>> {
    fields(db, program, ty, 0)
}

fn fields<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    depth: usize,
) -> Option<Vec<(Name<'db>, Ty<'db>)>> {
    match ty.kind(db) {
        TyKind::Record { fields, .. } => Some(fields.clone()),
        TyKind::Param(Some(owner), index, _) if depth <= MAX_PARENTS => fields(
            db,
            program,
            param_bound(db, program, *owner, *index)?,
            depth + 1,
        ),
        TyKind::Named(item, args) if depth <= MAX_PARENTS => {
            match &type_def(db, program, *item).kind {
                TypeDefKind::Tag => Some(Vec::new()),
                TypeDefKind::Record {
                    parent,
                    fields: own,
                } => {
                    let mut all = match parent {
                        Some(p) => {
                            fields(db, program, subst(db, program, *p, *item, args), depth + 1)?
                        }
                        None => Vec::new(),
                    };
                    for field in own {
                        let ty = subst(db, program, field.ty, *item, args);
                        match all.iter_mut().find(|(n, _)| *n == field.name) {
                            // A field the type amends replaces its parent's.
                            Some(existing) => existing.1 = ty,
                            None => all.push((field.name, ty)),
                        }
                    }
                    Some(all)
                }
                // A conditioned alias has its target's fields.
                TypeDefKind::Refined(target) => fields(
                    db,
                    program,
                    subst(db, program, *target, *item, args),
                    depth + 1,
                ),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The fields a named record type declares itself, with whether each has
/// a default, in declaration order, its parent's first.
pub fn declared_fields<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
) -> Option<Vec<(Name<'db>, Ty<'db>, bool)>> {
    let TyKind::Named(item, args) = ty.kind(db) else {
        return None;
    };
    let TypeDefKind::Record { parent, fields } = &type_def(db, program, *item).kind else {
        return None;
    };
    let mut all: Vec<(Name<'db>, Ty<'db>, bool)> = match parent {
        Some(p) => {
            let p = subst(db, program, *p, *item, args);
            match declared_fields(db, program, p) {
                Some(fields) => fields,
                None => fields_of(db, program, p)?
                    .into_iter()
                    .map(|(n, t)| (n, t, false))
                    .collect(),
            }
        }
        None => Vec::new(),
    };
    for field in fields {
        let ty = subst(db, program, field.ty, *item, args);
        match all.iter_mut().find(|(n, ..)| *n == field.name) {
            Some(existing) => *existing = (field.name, ty, field.default),
            None => all.push((field.name, ty, field.default)),
        }
    }
    Some(all)
}

/// The parent a named type spreads, with its arguments substituted.
/// A conditioned alias's target, through any number of them; the type
/// itself for any other. Its values are laid out as the target's
/// (§3.10.1).
pub fn unrefined<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Ty<'db> {
    let mut ty = ty;
    for _ in 0..=MAX_PARENTS {
        let TyKind::Named(item, _) = ty.kind(db) else {
            return ty;
        };
        if !matches!(type_def(db, program, *item).kind, TypeDefKind::Refined(_)) {
            return ty;
        }
        match parent(db, program, ty) {
            Some(target) => ty = target,
            None => return ty,
        }
    }
    ty
}

pub fn parent<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Option<Ty<'db>> {
    let TyKind::Named(item, args) = ty.kind(db) else {
        return None;
    };
    let parent = type_parent(db, program, *item)?;
    Some(subst(db, program, parent, *item, args))
}

/// `Oks[x]` or `Errs[x]`: the members of `x` that are not errors, or
/// those that are (§8.1). A member that names a type parameter keeps the
/// function applied.
pub fn type_function<'db>(db: &'db dyn Db, program: Program, f: Builtin, x: Ty<'db>) -> Ty<'db> {
    let error = crate::group::error_type(db, program);
    let members = x
        .members(db)
        .into_iter()
        .filter_map(|m| {
            if m.is_error(db) {
                return Some(m);
            }
            if crate::generic::mentions_any(db, m) {
                return Some(Ty::new(db, TyKind::Builtin(f, vec![m])));
            }
            let is_error = error.is_some_and(|e| is_subtype(db, program, m, e));
            (is_error == (f == Builtin::Errs)).then_some(m)
        })
        .collect();
    normalize(db, program, members).0
}

/// `ty` with the type parameters of `owner` replaced by `args`.
pub fn subst<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    owner: ItemId<'db>,
    args: &[Ty<'db>],
) -> Ty<'db> {
    let go = |t: Ty<'db>| subst(db, program, t, owner, args);
    let kind = match ty.kind(db) {
        TyKind::Param(Some(o), index, _) if *o == owner => {
            return args
                .get(*index as usize)
                .copied()
                .unwrap_or_else(|| Ty::error(db));
        }
        TyKind::Error | TyKind::Param(..) => return ty,
        TyKind::Builtin(b, a) if a.is_empty() => return Ty::builtin(db, *b),
        TyKind::Builtin(b @ (Builtin::Oks | Builtin::Errs), a) => {
            return type_function(db, program, *b, go(a[0]));
        }
        TyKind::Builtin(b, a) => TyKind::Builtin(*b, a.iter().map(|&t| go(t)).collect()),
        TyKind::Named(_, a) if a.is_empty() => return ty,
        TyKind::Named(item, a) => TyKind::Named(*item, a.iter().map(|&t| go(t)).collect()),
        TyKind::Record { fields, open } => TyKind::Record {
            fields: fields.iter().map(|&(n, t)| (n, go(t))).collect(),
            open: *open,
        },
        TyKind::Fn {
            params,
            result,
            pure,
        } => TyKind::Fn {
            params: params.iter().map(|&t| go(t)).collect(),
            result: go(*result),
            pure: *pure,
        },
        // A member can become a union, or contain another member.
        TyKind::Union(members) => {
            let members: Vec<Ty<'db>> = members.iter().map(|&t| go(t)).collect();
            return normalized(db, program, Ty::new(db, TyKind::Union(members)));
        }
    };
    Ty::new(db, kind)
}

/// The union of the members of `members`, a union as substitution left
/// it, kept: types such as `Option[T]` of a large union are substituted
/// at every step of the walks over fields.
#[crag_db::tracked(returns(copy))]
fn normalized<'db>(db: &'db dyn Db, program: Program, members: Ty<'db>) -> Ty<'db> {
    normalize(db, program, members.members(db)).0
}

/// The record types of the program without type parameters that are
/// subtypes of `ty`, other than `ty`; none when `ty` is not a named type
/// without arguments. A record whose chain of parents does not resolve is
/// left out: the error type fits every type, so it would count as a
/// subtype of every record, and such a program never reaches code anyway.
pub fn record_subtypes<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Vec<Ty<'db>> {
    subtypes_of(db, program, ty).clone()
}

/// Whether a parent in the chain of parents of `ty` is the error type.
fn unresolved_parent<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> bool {
    let mut seen = vec![ty];
    let mut ty = ty;
    while let Some(p) = parent(db, program, ty) {
        if p.is_error(db) {
            return true;
        }
        if seen.contains(&p) {
            return false;
        }
        seen.push(p);
        ty = p;
    }
    false
}

/// `record_subtypes`, kept: layouts ask for it at every step of their
/// walks over the fields of types.
#[crag_db::tracked(returns(ref))]
fn subtypes_of<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Vec<Ty<'db>> {
    let mut out = Vec::new();
    if !matches!(ty.kind(db), TyKind::Named(_, args) if args.is_empty()) {
        return out;
    }
    for &module in module_index(db, program).modules.values() {
        for item in &item_tree(db, module).items {
            let id = item.id;
            if *id.kind(db) != ItemKind::Type || !type_header(db, program, id).params.is_empty() {
                continue;
            }
            let candidate = Ty::new(db, TyKind::Named(id, Vec::new()));
            if candidate != ty
                && matches!(type_def(db, program, id).kind, TypeDefKind::Record { .. })
                && !unresolved_parent(db, program, candidate)
                && is_subtype(db, program, candidate, ty)
            {
                out.push(candidate);
            }
        }
    }
    out
}
