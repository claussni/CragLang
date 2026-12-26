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

//! Which functions serve a resource type for its forms (Specification §23.2
//! rule 3, §23.3.4 rule 7).
//!
//! A function of the type's module that a slot of a form could take does not
//! serve the type if what it requires asks for that form of the type again,
//! itself or through another function: the type fits the form only once the
//! function exists (ruling 39 of 2026-12-26). So no instance that is made of
//! the functions given here holds itself.
//!
//! The forms are taken in the order in which they can be fitted: first those
//! with a function for every slot that asks for nothing, then those that
//! these allow, and so on. A function serves if all it asks for comes before
//! its own form. Thus `qa(t: Two)` lets `pa[U: Q]` serve `Two`, and not
//! `qa[U: P]` beside it.
//!
//! Only declarations are read, never bodies, and every function and every
//! requirement once, so the time is linear in what the type's forms reach.

use std::collections::{HashMap, HashSet};

use crag_db::Db;
use crag_hir::{ItemId, ItemKind, ModuleId, Program, Resolution, module_scope, type_identity};

use crate::def::signature;
use crate::generic::{FormBound, bind, bounds, form_def, nominal_fit, type_param_names};
use crate::handler::declaring;
use crate::relate::subst;
use crate::resource::{consume_slot, resource_form, resource_forms, type_parts};
use crate::ty::{Ty, TyKind};

/// What a requirement asks for, as far as circles go.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Asked<'db> {
    /// A resource form of a declared type, whatever its type arguments.
    Resource(ItemId<'db>, ItemId<'db>),
    /// An ordinary form, whatever it is asked of, where the functions
    /// visible in the module fill it. One of them may ask for a resource
    /// form of a type it names.
    Ordinary(ModuleId, ItemId<'db>),
}

/// A function that could fill a slot of what is asked for.
struct Candidate<'db> {
    asked: Asked<'db>,
    slot: ItemId<'db>,
    function: ItemId<'db>,
    /// What it asks for in turn, each once.
    asks: Vec<Asked<'db>>,
}

/// The functions that serve a type for its resource forms, each with the
/// slot. Whether one takes every instance of a generic type, and gives what
/// the slot gives, is not asked here (`resource::defined`).
#[crag_db::tracked(returns(ref))]
pub(crate) fn serving<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> Vec<(ItemId<'db>, ItemId<'db>)> {
    let own = resource_forms(db, program, item).iter();
    let mut reached: Vec<Asked<'db>> = own.map(|&form| Asked::Resource(item, form)).collect();
    let mut seen: HashSet<Asked<'db>> = reached.iter().copied().collect();
    let mut all: Vec<Candidate<'db>> = Vec::new();
    let mut next = 0;
    while let Some(&asked) = reached.get(next) {
        next += 1;
        let found = candidates(db, program, asked);
        let asks = found.iter().flat_map(|c| c.asks.iter().copied());
        reached.extend(asks.filter(|&a| seen.insert(a)));
        all.extend(found);
    }
    let rounds = rounds(&all, &reached);
    all.iter()
        .filter(|c| {
            let own = rounds.get(&c.asked);
            let before = |a| rounds.get(a).is_some_and(|r| own.is_none_or(|o| r < o));
            matches!(c.asked, Asked::Resource(of, _) if of == item) && c.asks.iter().all(before)
        })
        .map(|c| (c.slot, c.function))
        .collect()
}

/// The round in which each form asked for has a function for every slot: one
/// that asks only for forms of earlier rounds. None for a form that never
/// has. A slot without any function is refused for that alone.
fn rounds<'db>(all: &[Candidate<'db>], reached: &[Asked<'db>]) -> HashMap<Asked<'db>, usize> {
    let mut open: HashMap<Asked<'db>, HashSet<ItemId<'db>>> = HashMap::new();
    let mut waiting: HashMap<Asked<'db>, Vec<usize>> = HashMap::new();
    for (i, c) in all.iter().enumerate() {
        open.entry(c.asked).or_default().insert(c.slot);
        for &asked in &c.asks {
            waiting.entry(asked).or_default().push(i);
        }
    }
    let mut left: Vec<usize> = all.iter().map(|c| c.asks.len()).collect();
    let mut ready: Vec<usize> = (0..all.len()).filter(|&i| left[i] == 0).collect();
    let mut fitted = reached.to_vec();
    fitted.retain(|asked| !open.contains_key(asked));
    let mut rounds: HashMap<_, _> = fitted.iter().map(|&asked| (asked, 0)).collect();
    for round in 1.. {
        for &i in fitted.drain(..).flat_map(|a| waiting.get(&a)).flatten() {
            left[i] -= 1;
            if left[i] == 0 {
                ready.push(i);
            }
        }
        if ready.is_empty() {
            break;
        }
        for c in ready.drain(..).map(|i| &all[i]) {
            let slots = open.get_mut(&c.asked).expect("each candidate is in it");
            if slots.remove(&c.slot) && slots.is_empty() {
                rounds.insert(c.asked, round);
                fitted.push(c.asked);
            }
        }
    }
    rounds
}

/// The functions that could fill the slots of what is asked for. For a
/// resource form, those of the type's module that take the type first, some
/// instance of it at least, or a type parameter where the slot only borrows
/// (ruling 37 of 2026-12-26).
fn candidates<'db>(db: &'db dyn Db, program: Program, asked: Asked<'db>) -> Vec<Candidate<'db>> {
    let (module, form, ty) = match asked {
        Asked::Resource(item, form) => {
            let ty = declaring(db, program, type_identity(db, program, item));
            (*item.module(db), form, Some(ty))
        }
        Asked::Ordinary(module, form) => (module, form, None),
    };
    let scope = module_scope(db, program, module);
    let mut out = Vec::new();
    for &slot in &form_def(db, program, form).slots {
        let Some(Resolution::Value { functions, .. }) = scope.resolve(*slot.name(db)) else {
            continue;
        };
        let taken = &signature(db, program, slot).params;
        for &function in functions {
            let sig = signature(db, program, function);
            if *function.kind(db) != ItemKind::Function || sig.params.len() != taken.len() {
                continue;
            }
            let mut args = vec![None; sig.type_params];
            if let Some(ty) = ty {
                let takes = sig.params.first().is_some_and(|p| match p.ty.kind(db) {
                    TyKind::Named(..) => named(db, p.ty) == named(db, ty),
                    TyKind::Param(..) => consume_slot(db, program, form, slot).is_none(),
                    _ => false,
                });
                if *function.module(db) != module || !takes {
                    continue;
                }
                for (p, w) in sig.params.iter().zip(taken) {
                    let wanted = subst(db, program, w.ty, form, &[ty]);
                    bind(db, program, function, p.ty, wanted, &mut args);
                }
            }
            // A type parameter that the slot leaves open stands for itself.
            let names = type_param_names(db, program, function);
            let args: Vec<Ty<'db>> = (0..)
                .zip(names)
                .zip(args)
                .map(|((i, name), arg)| {
                    arg.unwrap_or_else(|| Ty::new(db, TyKind::Param(Some(function), i, name)))
                })
                .collect();
            out.push(Candidate {
                asked,
                slot,
                function,
                asks: asks(db, program, function, &args, module),
            });
        }
    }
    out
}

fn named<'db>(db: &'db dyn Db, ty: Ty<'db>) -> Option<ItemId<'db>> {
    match ty.kind(db) {
        TyKind::Named(item, _) => Some(*item),
        _ => None,
    }
}

/// What the requirements of a function with these type arguments ask for,
/// in the module where they are met. What they ask of a type parameter is
/// asked of a part of the type the function serves, so it leads to no
/// circle.
fn asks<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    module: ModuleId,
) -> Vec<Asked<'db>> {
    let required = bounds(db, program, function);
    let at = |f: &FormBound<'db>| f.subst(db, program, function, args);
    // A union asks for a form when no other of it can hold.
    let only = |union: &Vec<FormBound<'db>>| {
        let mut held = union
            .iter()
            .map(at)
            .filter(|f| !matches!(nominal_fit(db, program, f), Some(Err(_))));
        held.next().filter(|_| held.next().is_none())
    };
    let unions = required.any_of.iter().filter_map(only);
    let mut out = HashSet::new();
    for bound in required.forms.iter().map(at).chain(unions) {
        if !resource_form(db, program, bound.form) {
            out.insert(Asked::Ordinary(module, bound.form));
            continue;
        }
        // Of the type itself the form is asked. The function that fits it may
        // ask any form of the types inside it.
        let own = bound.args.first().and_then(|&ty| named(db, ty));
        let own = own.filter(|&item| resource_forms(db, program, item).contains(&bound.form));
        out.extend(own.map(|item| Asked::Resource(item, bound.form)));
        let mut inside: Vec<_> = bound.args.iter().flat_map(|&t| type_parts(db, t)).collect();
        while let Some(part) = inside.pop() {
            if let Some(item) = named(db, part) {
                let forms = resource_forms(db, program, item).iter();
                out.extend(forms.map(|&form| Asked::Resource(item, form)));
            }
            inside.extend(type_parts(db, part));
        }
    }
    out.into_iter().collect()
}
