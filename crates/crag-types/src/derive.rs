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

//! Which types the prelude's derived forms fit (Specification §19.11).
//!
//! The prelude's generic `equals`, `compare`, `hash` and `show` serve a
//! type through its structure: a record when each of its fields fits the
//! form, by functions of its own or by its structure in turn, a union when
//! each of its members does (§18.2). Function types fit none of the four,
//! an `opaque` type shows no fields outside its module, and a type that is
//! `not F` never fits `F`, through a field neither (§3.11).

use crag_db::Db;
use crag_hir::{
    ItemId, ItemKind, ModuleId, Name, Owner, PRELUDE, Program, Resolution, hir_body, item_tree,
    module_scope,
};

use crate::def::{TypeDefKind, signature, type_def};
use crate::generic::{CallSite, Filling, Part, Within, form_def, own_filling, part_of};
use crate::relate::{fields_of, parent, record_subtypes, subst};
use crate::result::{ErrorKind, Site, TypeError};
use crate::ty::{Builtin, Ty, TyKind};

/// One of the prelude's derived functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Derived {
    Equals,
    Compare,
    Hash,
    Show,
}

impl Derived {
    /// The function's name.
    pub fn name(self) -> &'static str {
        match self {
            Derived::Equals => "equals",
            Derived::Compare => "compare",
            Derived::Hash => "hash",
            Derived::Show => "show",
        }
    }

    /// The form it derives.
    pub fn form(self) -> &'static str {
        match self {
            Derived::Equals => "Eq",
            Derived::Compare => "Ordered",
            Derived::Hash => "Hash",
            Derived::Show => "Show",
        }
    }

    /// How many values it takes.
    pub fn arity(self) -> usize {
        match self {
            Derived::Equals | Derived::Compare => 2,
            Derived::Hash | Derived::Show => 1,
        }
    }
}

/// The prelude's generic function the form derives, which serves every
/// type by its structure.
pub(crate) fn derived_function<'db>(
    db: &'db dyn Db,
    program: Program,
    op: Derived,
) -> Option<ItemId<'db>> {
    let module = *crag_hir::module_index(db, program).modules.get(PRELUDE)?;
    let name = Name::new(db, op.name().to_string());
    let Some(Resolution::Value { functions, .. }) = module_scope(db, program, module).resolve(name)
    else {
        return None;
    };
    functions
        .iter()
        .copied()
        .find(|&f| derived_op(db, program, f) == Some(op))
}

/// The derived function a function is, if it is one of the prelude's.
pub fn derived_op(db: &dyn Db, program: Program, function: ItemId<'_>) -> Option<Derived> {
    if function.module(db).path(db) != PRELUDE {
        return None;
    }
    let op = match function.name(db).text(db).as_str() {
        "equals" => Derived::Equals,
        "compare" => Derived::Compare,
        "hash" => Derived::Hash,
        "show" => Derived::Show,
        _ => return None,
    };
    let sig = signature(db, program, function);
    let generic = sig.type_params == 1
        && sig
            .params
            .first()
            .is_some_and(|p| matches!(p.ty.kind(db), TyKind::Param(..)));
    generic.then_some(op)
}

/// The parts of a type's values that the derived function of a form
/// meets: the fields of a record, the subtypes of a record type, a
/// conditioned alias's target, the members of a union, the elements of a
/// list, and the entries of a map or set. Map keys and set members are
/// found by their structure, so they count only for `show`; maps and sets
/// have no order.
pub fn derived_parts<'db>(
    db: &'db dyn Db,
    program: Program,
    op: Derived,
    ty: Ty<'db>,
) -> Vec<Ty<'db>> {
    match ty.kind(db) {
        TyKind::Named(item, args) => match &type_def(db, program, *item).kind {
            TypeDefKind::Record { .. } => {
                let fields = fields_of(db, program, ty).unwrap_or_default();
                let mut parts: Vec<Ty<'db>> = fields.into_iter().map(|(_, t)| t).collect();
                parts.extend(record_subtypes(db, program, ty));
                parts
            }
            TypeDefKind::Refined(target) | TypeDefKind::Alias(target) => {
                vec![subst(db, program, *target, *item, args)]
            }
            _ => Vec::new(),
        },
        TyKind::Record {
            fields,
            open: false,
        } => fields.iter().map(|&(_, t)| t).collect(),
        TyKind::Union(members) => members.clone(),
        TyKind::Builtin(Builtin::List, args) => args.clone(),
        TyKind::Builtin(Builtin::Map, args) => match op {
            Derived::Show => args.clone(),
            Derived::Equals | Derived::Hash => args.iter().skip(1).copied().collect(),
            Derived::Compare => Vec::new(),
        },
        TyKind::Builtin(Builtin::Set, args) if op == Derived::Show => args.clone(),
        _ => Vec::new(),
    }
}

/// Whether a type forbids the form named `form`, itself or through a
/// parent (§3.11).
pub fn bans(db: &dyn Db, program: Program, ty: Ty<'_>, form: &str) -> bool {
    let mut current = Some(ty);
    while let Some(t) = current {
        if let TyKind::Named(item, _) = t.kind(db) {
            let body = hir_body(db, program, Owner::Item(*item));
            let banned = body.type_decl.as_ref().is_some_and(|d| {
                d.markers
                    .iter()
                    .any(|(name, negated)| *negated && name.text(db) == form)
            });
            if banned {
                return true;
            }
        }
        current = parent(db, program, t);
    }
    false
}

/// Whether an opaque type exposes no fields in this module, being declared
/// in another (§3.9).
fn hidden<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>, at: ModuleId) -> bool {
    let body = hir_body(db, program, Owner::Item(item));
    body.type_decl.as_ref().is_some_and(|d| d.opaque) && *item.module(db) != at
}

/// A type that a derived form is being asked of, around the one asked now.
/// A type that comes back to itself fits if the rest of it does.
#[derive(Clone, Copy)]
pub(crate) struct Asked<'a, 'db> {
    op: Derived,
    ty: Ty<'db>,
    outer: Option<&'a Asked<'a, 'db>>,
}

/// The parts of a derived function and the module it is called in, as
/// `Instance` holds them.
type Parts<'db> = (Vec<(Part<'db>, Filling<'db>)>, Option<ModuleId>);

/// Whether a type fits a derived form by its structure where `at` is: the
/// parts of its values, at any depth, that have a function of the form of
/// their own there, each with that function, which the derived one calls
/// (§19.11). None if some part has neither such a function nor a structure
/// that fits. This is the one place that says which function writes or
/// compares a part; what it names none for, MIR walks into. As for any form,
/// a function is taken by its signature (§4 item 3): one that states more
/// than the form says is passed over, and one that can give an error that
/// neither states is taken, which `Infer::check_forms` reports.
///
/// A type asked for while it is being asked has no parts here: it is the
/// one around it (`Asked`).
pub(crate) fn derive<'db>(
    db: &'db dyn Db,
    program: Program,
    op: Derived,
    ty: Ty<'db>,
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
) -> Option<Parts<'db>> {
    let around = std::iter::successors(within.asked, |a| a.outer);
    if around.into_iter().any(|a| a.op == op && a.ty == ty) {
        return Some((Vec::new(), None));
    }
    let asked = Asked {
        op,
        ty,
        outer: within.asked,
    };
    let within = within.asking(&asked);
    let result = derived_function(db, program, op).and_then(|f| signature(db, program, f).result);
    let mut walk = Walk {
        db,
        program,
        op,
        result,
        at,
        within,
        seen: Vec::new(),
        own: Vec::new(),
        subtypes: Vec::new(),
        open: false,
    };
    if !walk.derives(ty) {
        return None;
    }
    // A value may be of a subtype, whose own functions count; whether the
    // subtype fits is not asked, as the type fits by its own fields.
    while let Some(subtype) = walk.subtypes.pop() {
        walk.fits(subtype);
    }
    let module = (!walk.open).then_some(at.module);
    Some((walk.own, module))
}

struct Walk<'a, 'db> {
    db: &'db dyn Db,
    program: Program,
    op: Derived,
    /// What the form's function gives. None without one in the prelude.
    result: Option<Ty<'db>>,
    at: CallSite<'a, 'db>,
    within: Within<'a, 'db>,
    seen: Vec<Ty<'db>>,
    own: Vec<(Part<'db>, Filling<'db>)>,
    /// The subtypes of the record types met.
    subtypes: Vec<Ty<'db>>,
    /// Whether it met a type parameter that no function writes or compares.
    open: bool,
}

impl<'db> Walk<'_, 'db> {
    /// Whether a part fits: by a function of its own, or by its structure.
    fn fits(&mut self, ty: Ty<'db>) -> bool {
        if self.seen.contains(&ty) {
            return true;
        }
        if bans(self.db, self.program, ty, self.op.form()) {
            return false;
        }
        match self.own_function(ty) {
            Some(own) => {
                self.seen.push(ty);
                self.own.push((Part { ty, within: None }, own));
                true
            }
            None => self.derives(ty),
        }
    }

    /// The function of its own a part has. The prelude's functions of
    /// numbers and text agree with the runtime's walk.
    fn own_function(&self, ty: Ty<'db>) -> Option<Filling<'db>> {
        match ty.kind(self.db) {
            TyKind::Error => return None,
            TyKind::Builtin(_, args) if args.is_empty() => return None,
            _ => {}
        }
        let params = vec![ty; self.op.arity()];
        let (name, result) = (self.op.name(), self.result?);
        own_filling(
            self.db,
            self.program,
            name,
            &params,
            result,
            self.at,
            self.within,
        )
    }

    /// Whether a type fits by its structure.
    fn derives(&mut self, ty: Ty<'db>) -> bool {
        let (db, program, op) = (self.db, self.program, self.op);
        if self.seen.contains(&ty) {
            return true;
        }
        if bans(db, program, ty, op.form()) {
            return false;
        }
        // The automatic forms that compare values are switched off for a
        // resource type (§23.2 rule 8).
        if matches!(op, Derived::Equals | Derived::Compare)
            && crate::resource::resource_type(db, program, ty)
        {
            return false;
        }
        self.seen.push(ty);
        match ty.kind(db) {
            TyKind::Error => true,
            // What a type parameter stands for is shown by the caller's
            // `show`, which a bound asks for (§4.2, §19.11). The prelude
            // still compares and hashes values of any type.
            TyKind::Param(..) => {
                self.open = true;
                op != Derived::Show
            }
            TyKind::Fn { .. } => false,
            TyKind::Union(members) => {
                let (params, rest): (Vec<_>, Vec<_>) = members
                    .iter()
                    .partition(|m| matches!(m.kind(db), TyKind::Param(..)));
                let mut fit = self.all(rest);
                for member in params {
                    match self.own_function(member) {
                        Some(own) => {
                            let within = Some(ty);
                            self.own.push((Part { ty: member, within }, own));
                        }
                        None => fit &= self.fits(member),
                    }
                }
                fit
            }
            TyKind::Record { fields, .. } => self.all(fields.iter().map(|(_, t)| *t).collect()),
            TyKind::Builtin(builtin, args) => match builtin {
                Builtin::List => self.all(args.clone()),
                // Maps and sets have no order.
                Builtin::Map | Builtin::Set => op != Derived::Compare && self.all(args.clone()),
                Builtin::Ref | Builtin::Ext | Builtin::Dur | Builtin::Slot | Builtin::Lazy => false,
                // A 32-bit float's bits do not order it.
                Builtin::CF32 => op != Derived::Compare,
                _ => true,
            },
            TyKind::Named(item, _) => {
                if hidden(db, program, *item, self.at.module) {
                    return false;
                }
                let Some(fields) = fields_of(db, program, ty) else {
                    return self.all(derived_parts(db, program, op, ty));
                };
                self.subtypes.extend(record_subtypes(db, program, ty));
                self.all(fields.into_iter().map(|(_, t)| t).collect())
            }
        }
    }

    /// Whether all the parts fit. Each is asked, also after one that does
    /// not: a subtype that doesn't fit is walked with what its parts have.
    fn all(&mut self, parts: Vec<Ty<'db>>) -> bool {
        parts.into_iter().fold(true, |fit, ty| self.fits(ty) & fit)
    }
}

/// The opaque types of other modules than `at` that a value of a type may
/// hold, whose fields are not to be shown there (§3.9).
pub fn hidden_types<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    at: ModuleId,
) -> Vec<ItemId<'db>> {
    let (mut seen, mut pending, mut out) = (Vec::new(), vec![ty], Vec::new());
    while let Some(ty) = pending.pop() {
        if seen.contains(&ty) {
            continue;
        }
        seen.push(ty);
        match ty.kind(db) {
            TyKind::Named(item, _) if hidden(db, program, *item, at) => out.push(*item),
            _ => pending.extend(derived_parts(db, program, Derived::Show, ty)),
        }
    }
    out
}

/// The `opaque` type of another module than `at` that the walk of a derived
/// function would open, though no function was found for it. Where type
/// checking passed there is none, so that is a mistake of the compiler. The
/// subtypes that a value may be of are not asked: whether a hidden one is
/// shown as its parent is open.
pub fn opens<'db, F>(
    db: &'db dyn Db,
    program: Program,
    op: Derived,
    ty: Ty<'db>,
    parts: &[(Part<'db>, F)],
    at: ModuleId,
) -> Option<Ty<'db>> {
    let (mut seen, mut pending) = (Vec::new(), vec![ty]);
    while let Some(ty) = pending.pop() {
        if seen.contains(&ty) {
            continue;
        }
        seen.push(ty);
        if matches!(ty.kind(db), TyKind::Named(item, _) if hidden(db, program, *item, at)) {
            return Some(ty);
        }
        let subtypes = record_subtypes(db, program, ty);
        let walked = derived_parts(db, program, op, ty).into_iter();
        pending.extend(
            walked.filter(|p| !subtypes.contains(p) && part_of(parts, *p, Some(ty)).is_none()),
        );
    }
    None
}

/// The functions of a module that would make a type fit a form it forbids:
/// one of the form's functions by name whose first parameter is the type
/// (§3.11).
pub(crate) fn ban_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(ItemId<'db>, TypeError<'db>)> {
    let scope = module_scope(db, program, module);
    let forms: Vec<ItemId<'db>> = scope
        .names
        .values()
        .filter_map(|r| match r {
            Resolution::Form(form) => Some(*form),
            _ => None,
        })
        .collect();
    let mut errors = Vec::new();
    for item in &item_tree(db, module).items {
        let function = item.id;
        if *function.kind(db) != ItemKind::Function {
            continue;
        }
        let Some(first) = signature(db, program, function)
            .params
            .first()
            .map(|p| p.ty)
        else {
            continue;
        };
        for &form in &forms {
            let slot = form_def(db, program, form)
                .slots
                .iter()
                .any(|s| s.name(db) == function.name(db));
            let name = form.name(db).text(db);
            if slot && bans(db, program, first, name) {
                let kind = ErrorKind::FitsBanned {
                    ty: first,
                    form: name.clone(),
                };
                errors.push((
                    function,
                    TypeError {
                        site: Site::Name,
                        kind,
                    },
                ));
            }
        }
    }
    errors
}
