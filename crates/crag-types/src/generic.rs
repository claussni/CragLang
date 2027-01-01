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

//! Generic functions and forms (Implementation Plan §11.5.3).
//!
//! A generic function is checked once, its type parameters opaque: a
//! parameter bounded by a named type fits that type and has its fields,
//! and one bounded by a form can be passed to the form's functions, its
//! slots. The forms of a function's bounds, those a form requires in its
//! `where` clause or stands for included, give the function its slots in
//! a fixed order.
//!
//! A call infers the type arguments from the arguments and the expected
//! type, and instantiates the function: each type argument must fit its
//! bound, and for every slot a function visible where the call is written
//! must accept the slot's parameters and give its result. The functions
//! found are the call's slot fillings; in a generic caller a slot may be
//! filled by one of the caller's own.

use crag_db::Db;
use crag_hir::{
    ItemId, ItemKind, Marker, ModuleId, Name, Owner, Polarity, Program, Requirement, Resolution,
    TypeArg, TypeRef, TypeRefId, TypeTarget, hir_body, module_scope,
};

use crate::def::{SigParam, TypeLowerer, own_type_params, signature, type_header};
use crate::derive::{Asked, Derived, derive, derived_function, derived_op};
use crate::group::{result_in, stated_in, success_type, unstated_errors};
use crate::marker::{NotSolid, NotStorable, Why, carries_in, solid, storable};
use crate::overload::{Ranked, most_specific};
use crate::relate::{is_subtype, join, normalize, parent, subst};
use crate::resource::{
    consume_filler, consume_slot, contains_resource, declares, lacks_function, names_resource,
    own_functions, refused_arguments, refused_by_result, resource_form,
};
use crate::result::{ErrorKind, Site, TypeError};
use crate::solve::Solving;
use crate::ty::{Builtin, Ty, TyKind};

/// A form applied to types: what a requirement asks of them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub struct FormBound<'db> {
    pub form: ItemId<'db>,
    pub args: Vec<Ty<'db>>,
}

impl<'db> FormBound<'db> {
    pub fn display(&self, db: &'db dyn Db) -> String {
        let args: Vec<String> = self.args.iter().map(|t| t.display(db)).collect();
        format!("{}[{}]", self.form.name(db).text(db), args.join(", "))
    }

    pub(crate) fn subst(
        &self,
        db: &'db dyn Db,
        program: Program,
        owner: ItemId<'db>,
        args: &[Ty<'db>],
    ) -> Self {
        FormBound {
            form: self.form,
            args: self
                .args
                .iter()
                .map(|&t| subst(db, program, t, owner, args))
                .collect(),
        }
    }
}

/// What the type parameters of a generic function must fit (§4.2–4.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Bounds<'db> {
    /// The named type a type parameter must fit, by its index.
    pub types: Vec<(u32, Ty<'db>)>,
    /// The forms, with those they require or stand for, each once.
    pub forms: Vec<FormBound<'db>>,
    /// Unions of forms, of which at least one must fit (§4.7). They give
    /// no slots.
    pub any_of: Vec<Vec<FormBound<'db>>>,
    /// The markers a type parameter must carry or lack (§4.2).
    pub markers: Vec<MarkerBound>,
    pub errors: Vec<TypeError<'db>>,
}

/// A marker a type parameter must carry or lack, by the parameter's
/// index: `where T is Solid` (§4.2). `Deferred` is kept as lacking
/// `Immediate`, which it means (§3.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub struct MarkerBound {
    pub param: u32,
    pub marker: Marker,
    pub polarity: Polarity,
}

impl MarkerBound {
    pub(crate) fn new(param: u32, marker: Marker, polarity: Polarity) -> MarkerBound {
        let flip = |p| match p {
            Polarity::Carries => Polarity::Lacks,
            Polarity::Lacks => Polarity::Carries,
        };
        match marker {
            Marker::Deferred => MarkerBound {
                param,
                marker: Marker::Immediate,
                polarity: flip(polarity),
            },
            _ => MarkerBound {
                param,
                marker,
                polarity,
            },
        }
    }

    /// As source writes it, for type parameter `name`.
    pub fn display(self, name: &str) -> String {
        match self.polarity {
            Polarity::Carries => format!("{name} is {}", self.marker.name()),
            Polarity::Lacks => format!("{name} is not {}", self.marker.name()),
        }
    }
}

/// A form's requirements, in its own type parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct FormDef<'db> {
    /// The forms it requires in its `where` clause and bounds, or the one
    /// it stands for.
    pub requires: Vec<FormBound<'db>>,
    /// The union of forms it stands for, or required unions.
    pub any_of: Vec<Vec<FormBound<'db>>>,
    /// The markers its type parameters must carry or lack (§4.2).
    pub markers: Vec<MarkerBound>,
    /// Its functions.
    pub slots: Vec<ItemId<'db>>,
    pub errors: Vec<TypeError<'db>>,
}

/// One function a generic function's bounds require: the form's function
/// with the bound's type arguments.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Slot<'db> {
    /// The index of its form in `Bounds::forms`.
    pub bound: u32,
    /// The form's function.
    pub function: ItemId<'db>,
    pub params: Vec<SigParam<'db>>,
    pub result: Ty<'db>,
}

/// A generic function with its type arguments and slot fillings, as a
/// call uses it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub struct Instance<'db> {
    pub function: ItemId<'db>,
    pub args: Vec<Ty<'db>>,
    /// One per slot of the function, in the order of `slots`. None at all
    /// where the module of a resource type lacks a function that a slot
    /// asks for, which the declaration of the type is refused for (E0668).
    pub fillings: Vec<Filling<'db>>,
    /// For one of the prelude's derived functions, the functions of their
    /// own that the parts of its type argument have where the call is
    /// written (§19.11).
    pub parts: Vec<(Part<'db>, Filling<'db>)>,
    /// For a derived function, the module the call is written in, by which
    /// lowering checks that its walk opens no `opaque` type of another
    /// (`crate::opens`). None where that is not known here: for a type that
    /// is being asked around it, and for one that names a type parameter
    /// without the bound, which `Eq`, `Ordered` and `Hash` still accept.
    pub at: Option<ModuleId>,
}

/// A part of a type that has a function of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub struct Part<'db> {
    pub ty: Ty<'db>,
    /// The union it is a member of, for a type parameter among the members:
    /// what stands for it may be a union, whose members are then members of
    /// this one and keep the function there. None for a type anywhere.
    pub within: Option<Ty<'db>>,
}

/// What writes or compares a part, among the parts of a derived function;
/// `of` is the type it is a part of, if that may be a union.
pub fn part_of<'a, 'db, F>(
    parts: &'a [(Part<'db>, F)],
    ty: Ty<'db>,
    of: Option<Ty<'db>>,
) -> Option<&'a F> {
    let find = |within| parts.iter().find(|(p, _)| *p == Part { ty, within });
    find(of).or_else(|| find(None)).map(|(_, by)| by)
}

/// A function chosen for a form that can also give an error neither its
/// signature states nor the form allows (§4 item 3).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Unstated<'db> {
    pub function: ItemId<'db>,
    /// The function's type, by its signature.
    pub ty: Ty<'db>,
    /// Those errors alone.
    pub errors: Ty<'db>,
}

impl<'db> Filling<'db> {
    /// The first function here or among what fills its slots and writes its
    /// parts that gives an error neither its signature states nor its form
    /// allows. `allowed` is what the form gives here, and `at` is where the
    /// functions were looked up.
    pub fn unstated(
        &self,
        db: &'db dyn Db,
        program: Program,
        allowed: Ty<'db>,
        at: CallSite<'_, 'db>,
    ) -> Option<Unstated<'db>> {
        self.unstated_within(db, program, allowed, at, 0)
    }

    fn unstated_within(
        &self,
        db: &'db dyn Db,
        program: Program,
        allowed: Ty<'db>,
        at: CallSite<'_, 'db>,
        depth: u32,
    ) -> Option<Unstated<'db>> {
        let Filling::Function(instance) = self else {
            return None;
        };
        let function = instance.function;
        let at_args = |t: Ty<'db>| subst(db, program, t, function, &instance.args);
        let errors = at_args(unstated_errors(db, program, function)).members(db);
        let beyond = errors.into_iter();
        let beyond = beyond.filter(|&e| !is_subtype(db, program, e, allowed));
        let errors = normalize(db, program, beyond.collect()).0;
        if errors.is_never(db) {
            return instance.unstated_within(db, program, at, depth);
        }
        let params = &signature(db, program, function).params;
        let kind = TyKind::Fn {
            params: params.iter().map(|p| at_args(p.ty)).collect(),
            result: at_args(success_type(db, program, function)?),
            pure: false,
        };
        Some(Unstated {
            function,
            ty: Ty::new(db, kind),
            errors,
        })
    }
}

impl<'db> Filling<'db> {
    /// The declared functions here and among what fills its slots and
    /// writes its parts.
    pub(crate) fn functions(&self) -> Vec<ItemId<'db>> {
        match self {
            Filling::Function(instance) => instance.functions(),
            _ => Vec::new(),
        }
    }
}

impl<'db> Instance<'db> {
    /// The declared functions here and among what fills its slots and writes
    /// its parts.
    pub(crate) fn functions(&self) -> Vec<ItemId<'db>> {
        let parts = self.parts.iter().map(|(_, by)| by);
        let inside = self.fillings.iter().chain(parts);
        let mut functions = vec![self.function];
        functions.extend(inside.flat_map(Filling::functions));
        functions
    }

    /// As `Filling::unstated`, for a call of the instance: its own result is
    /// the caller's to handle.
    pub fn unstated(
        &self,
        db: &'db dyn Db,
        program: Program,
        at: CallSite<'_, 'db>,
    ) -> Option<Unstated<'db>> {
        self.unstated_within(db, program, at, 0)
    }

    fn unstated_within(
        &self,
        db: &'db dyn Db,
        program: Program,
        at: CallSite<'_, 'db>,
        depth: u32,
    ) -> Option<Unstated<'db>> {
        let mut slots = slots(db, program, self.function).iter().zip(&self.fillings);
        let filled = slots.find_map(|(slot, by)| {
            let allowed = subst(db, program, slot.result, self.function, &self.args);
            by.unstated_within(db, program, allowed, at, depth)
        });
        let of_parts = || {
            let allowed = signature(db, program, self.function).result?;
            let mut parts = self.parts.iter();
            parts.find_map(|(_, by)| by.unstated_within(db, program, allowed, at, depth))
        };
        // A union of forms fills no slots, so what would is asked again. As
        // deep as this, no function was found for it either.
        let of_unions = || {
            let mut unions = bounds(db, program, self.function).any_of.iter();
            let at_args = |f: &FormBound<'db>| f.subst(db, program, self.function, &self.args);
            unions.find_map(|union| {
                let union: Vec<FormBound<'db>> = union.iter().map(at_args).collect();
                unstated_union(db, program, &union, at, depth + 1)
            })
        };
        let unions = || (depth < MAX_DEPTH).then(of_unions).flatten();
        filled.or_else(of_parts).or_else(unions)
    }
}

/// What `Filling::unstated` finds for a union of forms that holds: nothing
/// if one of its forms fits without, which is enough (§4.7), or what the
/// first that fits has.
fn unstated_union<'db>(
    db: &'db dyn Db,
    program: Program,
    union: &[FormBound<'db>],
    at: CallSite<'_, 'db>,
    depth: u32,
) -> Option<Unstated<'db>> {
    let within = Within::default();
    let fitting = union
        .iter()
        .filter(|f| fits(db, program, f, at, within).is_ok());
    let mut found = None;
    for form in fitting {
        let unstated = unstated_form(db, program, form, at, depth)?;
        found.get_or_insert(unstated);
    }
    found
}

/// As `unstated_union`, for a form that fits, with those it requires.
fn unstated_form<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    at: CallSite<'_, 'db>,
    depth: u32,
) -> Option<Unstated<'db>> {
    let (mut forms, mut any_of) = (Vec::new(), Vec::new());
    expand(db, program, bound.clone(), &mut forms, &mut any_of);
    let mut own = forms.iter().filter_map(|form| {
        let fillings = fit_slots(db, program, form, at, Within::default()).ok()??;
        let mut slots = form_def(db, program, form.form).slots.iter().zip(fillings);
        slots.find_map(|(&slot, by)| {
            let result = signature(db, program, slot).result?;
            let allowed = subst(db, program, result, form.form, &form.args);
            by.unstated_within(db, program, allowed, at, depth)
        })
    });
    own.next().or_else(|| {
        let mut unions = any_of.iter();
        unions.find_map(|union| unstated_union(db, program, union, at, depth))
    })
}

/// The function that fills a slot.
#[derive(Clone, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Filling<'db> {
    /// A declared function, generic or not.
    Function(Instance<'db>),
    /// A slot of the generic function the call is written in, by index.
    Slot(u32),
}

/// Why type arguments do not fit a generic function's bounds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum FitError<'db> {
    /// A type argument does not fit its named bound.
    Bound {
        param: Name<'db>,
        arg: Ty<'db>,
        bound: Ty<'db>,
    },
    /// No visible function meets a form's function.
    Missing {
        bound: FormBound<'db>,
        slot: Name<'db>,
        wanted: Ty<'db>,
    },
    /// Several do equally well.
    Ambiguous {
        bound: FormBound<'db>,
        slot: Name<'db>,
        wanted: Ty<'db>,
        candidates: Vec<ItemId<'db>>,
    },
    /// No form of a union fits.
    NoneOf { forms: Vec<FormBound<'db>> },
    /// A type does not fit a derived form by its structure, or forbids
    /// the form (§19.11, §3.11).
    NotDerived { form: String, ty: Ty<'db> },
    /// A type argument is not `Solid` where its parameter is required to
    /// be (§3.11, §4.2).
    NotSolid {
        param: Name<'db>,
        arg: Ty<'db>,
        why: NotSolid<'db>,
    },
    /// A type argument is not `Storable` where its parameter is required
    /// to be (§21.5, §4.2).
    NotStorable {
        param: Name<'db>,
        arg: Ty<'db>,
        why: NotStorable<'db>,
    },
    /// A type argument does not carry or lack a marker as its parameter
    /// is required to, or is a type parameter not known to (§4.2).
    Marker {
        param: Name<'db>,
        arg: Ty<'db>,
        bound: MarkerBound,
    },
    /// A type does not declare the resource form that bounds its
    /// parameter: such a form is fitted by declaring it, not by having
    /// its functions (§23.2 rule 2; ruling 12 of 2026-12-23).
    NotDeclared { bound: FormBound<'db>, ty: Ty<'db> },
    /// An ordinary form asked of a type that contains the resource type
    /// `ty`: a function that fills its slots would receive a resource
    /// (ruling 13 of 2026-12-24; §23.3.3 rules 1 and 2).
    OrdinaryForm { bound: FormBound<'db>, ty: Ty<'db> },
    /// A resource, or a type that may hold one, given for a type parameter
    /// of a function or a resource type that stands for value types only
    /// (§23.1 item 2).
    ValueParameter {
        owner: ItemId<'db>,
        param: Name<'db>,
        arg: Ty<'db>,
        /// The named type that alone bounds the parameter, as source
        /// writes it (ruling 30 of 2026-12-25).
        other: Option<String>,
    },
    /// A slot that is not marked `consume` would be filled by a consume
    /// function, of the form `consume` (ruling 14 of 2026-12-24; §23.2
    /// rule 7).
    ConsumeFills {
        bound: FormBound<'db>,
        slot: Name<'db>,
        consume: ItemId<'db>,
    },
}

impl<'db> FitError<'db> {
    pub fn code(&self) -> crag_diag::DiagCode {
        match self {
            FitError::Bound { .. } => crag_diag::FIT_BOUND,
            FitError::Missing { .. } => crag_diag::FORM_MISSING,
            FitError::Ambiguous { .. } => crag_diag::FORM_AMBIGUOUS,
            FitError::NoneOf { .. } => crag_diag::NONE_OF_FORMS,
            FitError::NotDerived { .. } => crag_diag::NOT_DERIVED,
            FitError::NotSolid { .. } => crag_diag::PARAM_NOT_SOLID,
            FitError::NotStorable { .. } => crag_diag::PARAM_NOT_STORABLE,
            FitError::Marker { .. } => crag_diag::MARKER_NOT_MET,
            FitError::NotDeclared { .. } => crag_diag::RESOURCE_FORM_NOT_DECLARED,
            FitError::OrdinaryForm { .. } => crag_diag::RESOURCE_TYPE_ARGUMENT,
            FitError::ValueParameter { .. } => crag_diag::RESOURCE_TYPE_ARGUMENT,
            FitError::ConsumeFills { .. } => crag_diag::CONSUME_FUNCTION_FILLS_SLOT,
        }
    }

    pub fn message(&self, db: &'db dyn Db) -> String {
        match self {
            FitError::Bound { param, arg, bound } => format!(
                "{} does not fit the bound {} of `{}`",
                arg.display(db),
                bound.display(db),
                param.text(db)
            ),
            FitError::Missing {
                bound,
                slot,
                wanted,
            } => format!(
                "{} does not hold: no visible function `{}` has the type {}",
                bound.display(db),
                slot.text(db),
                wanted.display(db)
            ),
            FitError::Ambiguous {
                bound,
                slot,
                wanted,
                ..
            } => format!(
                "{} is ambiguous: several functions `{}` have the type {}",
                bound.display(db),
                slot.text(db),
                wanted.display(db)
            ),
            FitError::NoneOf { forms } => {
                let forms: Vec<String> = forms.iter().map(|f| f.display(db)).collect();
                format!("none of {} holds", forms.join(" | "))
            }
            FitError::NotDerived { form, ty } => format!(
                "{} does not fit `{form}`: it forbids it, or holds a function or a part that does not fit; declare its own",
                ty.display(db)
            ),
            FitError::NotSolid { param, arg, why } => format!(
                "the requirement `{} is Solid` does not hold: {}",
                param.text(db),
                why.message(db, *arg)
            ),
            FitError::NotStorable { param, arg, why } => format!(
                "the requirement `{} is Storable` does not hold: {}",
                param.text(db),
                why.message(db, *arg)
            ),
            FitError::Marker { param, arg, bound } => {
                let mut message = format!(
                    "the requirement `{}` does not hold for {}",
                    bound.display(param.text(db)),
                    arg.display(db)
                );
                // The way out for a type parameter that says neither: a
                // function that accesses an `Ext[T]` says which (§9.6).
                if bound.marker == Marker::Resource
                    && let TyKind::Param(..) = arg.kind(db)
                {
                    let arg = arg.display(db);
                    message += &format!(
                        ": say `where {arg} is Resource` or `where {arg} is not Resource`"
                    );
                }
                message
            }
            FitError::NotDeclared { bound, ty } => format!(
                "{} does not hold: `{}` is a resource form, which a type fits only by \
                 declaring it with `is`, and {} does not; defining the functions is not enough",
                bound.display(db),
                bound.form.name(db).text(db),
                ty.display(db)
            ),
            FitError::OrdinaryForm { bound, ty } => format!(
                "{} is not asked: `{}` is no resource form, and {} holds a resource, which \
                 takes part in resource forms only; a function that fills `{}` would get the \
                 resource as a plain value",
                bound.display(db),
                bound.form.name(db).text(db),
                ty.display(db),
                bound.form.name(db).text(db)
            ),
            FitError::ValueParameter {
                owner,
                param,
                arg,
                other: None,
            } => format!(
                "the type parameter `{0}` of `{1}` stands for value types only and does not take \
                 {2}, which is a resource or may hold one: `{1}` could store it or hand it out. \
                 It takes a resource when it is required to be one, by `where {0} is Resource` \
                 or by a resource form as its bound, as `{0}: Closable`",
                param.text(db),
                owner.name(db).text(db),
                arg.display(db)
            ),
            FitError::ValueParameter {
                owner,
                param,
                arg,
                other: Some(other),
            } => format!(
                "the type parameter `{0}` of `{1}` is bounded by {2} alone, so it stands for \
                 value types only and does not take {3}, which is a resource or may hold one; a \
                 type bounds a resource only beside `where {0} is Resource`",
                param.text(db),
                owner.name(db).text(db),
                other,
                arg.display(db)
            ),
            FitError::ConsumeFills {
                bound,
                slot,
                consume,
            } => format!(
                "{} does not hold: `{}` is not marked `consume` in `{}`, and the function that \
                 would fill it is the consume function of `{}`, which ends the resource; a \
                 consume function fills only a consume slot",
                bound.display(db),
                slot.text(db),
                bound.form.name(db).text(db),
                consume.name(db).text(db)
            ),
        }
    }
}

/// A requirement as lowered: a named bound, a form, or a union of forms.
enum Req<'db> {
    Type(u32, Ty<'db>),
    Marker(MarkerBound),
    Form(FormBound<'db>),
    AnyOf(Vec<FormBound<'db>>),
}

/// The form a written type names, with its written arguments.
fn form_ref<'db>(
    db: &'db dyn Db,
    lower: &TypeLowerer<'_, 'db>,
    ty: TypeRefId,
) -> Option<(ItemId<'db>, Vec<TypeArg>)> {
    match lower.body.type_ref(ty) {
        TypeRef::Named {
            target: TypeTarget::Item(item),
            args,
            ..
        } if *item.kind(db) == ItemKind::Form => Some((*item, args.clone())),
        _ => None,
    }
}

/// A written form applied to its arguments; a bound in brackets gives the
/// form its type parameter as the first argument.
fn form_bound<'db>(
    lower: &mut TypeLowerer<'_, 'db>,
    ty: TypeRefId,
    param: Option<Ty<'db>>,
) -> Option<FormBound<'db>> {
    let db = lower.db;
    let (form, written) = form_ref(db, lower, ty)?;
    let arity = type_header(db, lower.program, form).params.len();
    let mut args: Vec<Ty<'db>> = param.into_iter().collect();
    let given = args.len();
    for arg in &written {
        match arg {
            TypeArg::Type(t) => args.push(lower.lower(*t)),
            _ => {
                lower.error(Site::Type(ty), ErrorKind::TypeArgKind);
                return None;
            }
        }
    }
    if args.len() != arity {
        let kind = ErrorKind::TypeArgCount {
            expected: arity.saturating_sub(given),
            found: written.len(),
        };
        lower.error(Site::Type(ty), kind);
        return None;
    }
    Some(FormBound { form, args })
}

/// Lowers an entry of a `where` clause or a bound in brackets, reporting
/// what is wrong with it. What a `where` clause requires, it requires of a
/// type parameter of the declaration: the first type of a form, or the
/// subject of a marker (§4.4; ruling 42 of 2026-12-26). A requirement on
/// another type is refused and counts as absent.
fn requirement<'db>(lower: &mut TypeLowerer<'_, 'db>, req: &Requirement) -> Option<Req<'db>> {
    let db = lower.db;
    if req.param.is_none() && req.marker.is_some() {
        let ty = lower.lower(req.ty);
        specific(lower, req.ty, ty);
        return None;
    }
    let lowered = lowered_requirement(lower, req)?;
    if let (Req::Form(bound), None) = (&lowered, req.param)
        && let Some(&ty) = bound.args.first()
        && !matches!(ty.kind(db), TyKind::Param(o, ..) if *o == lower.owner)
    {
        specific(lower, req.ty, ty);
        return None;
    }
    Some(lowered)
}

/// Reports a requirement on a type that is no type parameter.
fn specific<'db>(lower: &mut TypeLowerer<'_, 'db>, at: TypeRefId, ty: Ty<'db>) {
    if !ty.is_error(lower.db) {
        lower.error(Site::Type(at), ErrorKind::SpecificRequirement { ty });
    }
}

/// As `requirement`, whatever type a form is asked of: a form may stand
/// for another with any types.
fn lowered_requirement<'db>(
    lower: &mut TypeLowerer<'_, 'db>,
    req: &Requirement,
) -> Option<Req<'db>> {
    let db = lower.db;
    // `T is M` names a marker, never a form or a type (§4.2).
    if req.marker.is_some()
        && !matches!(
            lower.body.type_ref(req.ty),
            TypeRef::Missing
                | TypeRef::Named {
                    target: TypeTarget::Marker(_),
                    ..
                }
        )
    {
        lower.error(Site::Type(req.ty), ErrorKind::NotAMarker);
        return None;
    }
    let param = req.param.map(|i| {
        let name = lower.body.type_params[i as usize];
        Ty::new(db, TyKind::Param(lower.owner, i, name))
    });
    if let TypeRef::Union(members) = lower.body.type_ref(req.ty) {
        let members = members.clone();
        let forms = members
            .iter()
            .filter(|&&m| form_ref(db, lower, m).is_some())
            .count();
        if forms > 0 {
            if forms < members.len() {
                lower.error(Site::Type(req.ty), ErrorKind::MixedBound);
                return None;
            }
            let bounds: Option<Vec<_>> = members
                .iter()
                .map(|&m| form_bound(lower, m, param))
                .collect();
            return bounds.map(Req::AnyOf);
        }
    }
    if form_ref(db, lower, req.ty).is_some() {
        return form_bound(lower, req.ty, param).map(Req::Form);
    }
    if let TypeRef::Named {
        target: TypeTarget::Marker(marker),
        ..
    } = lower.body.type_ref(req.ty)
    {
        let marker = *marker;
        return match (req.param, req.marker) {
            (Some(i), Some(polarity)) => Some(Req::Marker(MarkerBound::new(i, marker, polarity))),
            (Some(i), None) => {
                let param = lower.body.type_params[i as usize];
                let kind = ErrorKind::MarkerBound { param, marker };
                lower.error(Site::Type(req.ty), kind);
                None
            }
            (None, _) => {
                lower.error(Site::Type(req.ty), ErrorKind::MarkerNotAType { marker });
                None
            }
        };
    }
    if req.marker.is_some() {
        return None;
    }
    let ty = lower.lower(req.ty);
    match req.param {
        Some(i) => Some(Req::Type(i, ty)),
        None => {
            if !ty.is_error(db) {
                lower.error(Site::Type(req.ty), ErrorKind::NotAForm { ty });
            }
            None
        }
    }
}

/// A form's requirements and functions.
#[crag_db::tracked(returns(ref))]
pub fn form_def<'db>(db: &'db dyn Db, program: Program, form: ItemId<'db>) -> FormDef<'db> {
    let body = hir_body(db, program, Owner::Item(form));
    let mut lower = TypeLowerer::new(db, program, body, Some(form));
    let mut def = FormDef {
        slots: crag_hir::form_slots(db, form),
        ..FormDef::default()
    };
    let alias = body
        .form
        .as_ref()
        .and_then(|f| f.alias)
        .map(|ty| Requirement {
            param: None,
            ty,
            marker: None,
        });
    let mut written = Vec::new();
    let mut requirements: Vec<_> = body
        .requirements
        .iter()
        .map(|req| (requirement(&mut lower, req), req.ty))
        .collect();
    requirements.extend(alias.map(|req| (lowered_requirement(&mut lower, &req), req.ty)));
    for (req, site) in requirements {
        match req {
            Some(Req::Form(bound)) => {
                written.push((bound.clone(), site));
                def.requires.push(bound);
            }
            Some(Req::AnyOf(bounds)) => {
                written.extend(bounds.iter().map(|b| (b.clone(), site)));
                def.any_of.push(bounds);
            }
            Some(Req::Type(..)) => {
                let kind = ErrorKind::Unsupported("named types as bounds of forms");
                lower.error(Site::Type(site), kind);
            }
            Some(Req::Marker(bound)) => def.markers.push(bound),
            None => {}
        }
    }
    // The type parameter of a resource form is a resource type.
    let resource = body
        .form
        .as_ref()
        .is_some_and(|f| f.slots.iter().any(|s| s.consume));
    let mut params = resource_params(&def.markers);
    params.extend(resource.then_some(0));
    refuse_ordinary(&mut lower, form, &written, &params);
    for slot in body.form.iter().flat_map(|f| &f.slots) {
        for &(_, ty) in &slot.params {
            lower.lower(ty);
        }
        lower.lower(slot.result);
        if slot.generic {
            let kind = ErrorKind::GenericSlot;
            lower.error(Site::Type(slot.result), kind);
        }
    }
    def.errors = lower.errors;
    def
}

/// Adds a form bound and what its form requires, each once.
fn expand<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: FormBound<'db>,
    forms: &mut Vec<FormBound<'db>>,
    any_of: &mut Vec<Vec<FormBound<'db>>>,
) {
    if forms.contains(&bound) {
        return;
    }
    let def = form_def(db, program, bound.form);
    forms.push(bound.clone());
    for required in &def.requires {
        let required = required.subst(db, program, bound.form, &bound.args);
        expand(db, program, required, forms, any_of);
    }
    for union in &def.any_of {
        let union = union
            .iter()
            .map(|b| b.subst(db, program, bound.form, &bound.args))
            .collect();
        if !any_of.contains(&union) {
            any_of.push(union);
        }
    }
}

/// The markers a form bound requires of its type arguments (§4.2): each
/// argument, with the requirement on the form's type parameter it fills.
fn form_markers<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
) -> Vec<(Ty<'db>, MarkerBound)> {
    form_def(db, program, bound.form)
        .markers
        .iter()
        .filter_map(|m| bound.args.get(m.param as usize).map(|&arg| (arg, *m)))
        .collect()
}

/// Whether a type argument carries or lacks a marker as required.
fn check_marker<'db>(
    db: &'db dyn Db,
    program: Program,
    param: Name<'db>,
    arg: Ty<'db>,
    bound: MarkerBound,
    solving: Option<&Solving<'db>>,
) -> Result<(), FitError<'db>> {
    if arg.is_error(db) {
        return Ok(());
    }
    // What makes a type not `Solid` or not `Storable` is worth naming.
    if bound.marker == Marker::Solid
        && bound.polarity == Polarity::Carries
        && let Err(why) = solid(db, program, arg, solving)
        && why.why != Why::Param
    {
        return Err(FitError::NotSolid { param, arg, why });
    }
    if bound.marker == Marker::Storable
        && bound.polarity == Polarity::Carries
        && let Err(why) = storable(db, program, arg, solving)
        && !why.why.unknown()
    {
        return Err(FitError::NotStorable { param, arg, why });
    }
    let wanted = bound.polarity == Polarity::Carries;
    if carries_in(db, program, arg, bound.marker, solving) != Some(wanted) {
        return Err(FitError::Marker { param, arg, bound });
    }
    Ok(())
}

/// The bounds of a generic function's type parameters, those of its form
/// typed parameters included (§4.3), or of a generic type's, which its
/// constructions must fit (§4.7).
#[crag_db::tracked(returns(ref))]
pub fn bounds<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Bounds<'db> {
    let body = hir_body(db, program, Owner::Item(item));
    let mut lower = TypeLowerer::new(db, program, body, Some(item));
    let mut bounds = Bounds::default();
    let own = own_type_params(db, item) as u32;
    let mut forms = Vec::new();
    let mut written = Vec::new();
    for req in &body.requirements {
        // Those of local functions, which cannot be generic yet.
        if req.param.is_some_and(|p| p >= own) {
            continue;
        }
        match requirement(&mut lower, req) {
            Some(Req::Type(i, ty)) => {
                // Lowering the bound asked for the bound itself.
                if param_bound(db, program, item, i).is_none() {
                    let kind = ErrorKind::Unsupported("bounds that lead back to themselves");
                    lower.error(Site::Type(req.ty), kind);
                }
                bounds.types.push((i, ty));
            }
            Some(Req::Marker(bound)) => {
                if !bounds.markers.contains(&bound) {
                    bounds.markers.push(bound);
                }
            }
            Some(Req::Form(bound)) => {
                written.push((bound.clone(), req.ty));
                forms.push(bound);
            }
            Some(Req::AnyOf(union)) => {
                written.extend(union.iter().map(|b| (b.clone(), req.ty)));
                bounds.any_of.push(union);
            }
            None => {}
        }
    }
    for ty in lower.implicit.clone() {
        let param = lower.lower(ty);
        if let Some(bound) = form_bound(&mut lower, ty, Some(param)) {
            written.push((bound.clone(), ty));
            forms.push(bound);
        }
    }
    for bound in forms {
        expand(db, program, bound, &mut bounds.forms, &mut bounds.any_of);
    }
    // A marker a form requires is required of the type parameter that
    // the bound gives the form (§4.2).
    for form in bounds.forms.clone() {
        for (arg, mut marker) in form_markers(db, program, &form) {
            match arg.kind(db) {
                TyKind::Param(Some(o), i, _) if *o == item => {
                    marker.param = *i;
                    if !bounds.markers.contains(&marker) {
                        bounds.markers.push(marker);
                    }
                }
                _ => {
                    let kind = ErrorKind::Unsupported(
                        "a form's markers required of a type that is not a type parameter",
                    );
                    lower.errors.push(TypeError {
                        site: Site::Name,
                        kind,
                    });
                }
            }
        }
    }
    // A resource form as a bound implies the marker `Resource` (§23.2
    // rule 2), and the type parameters that carry it are resource types
    // inside the declaration.
    for bound in &bounds.forms {
        if let Some(i) = resource_param(db, program, item, bound) {
            let marker = MarkerBound::new(i, Marker::Resource, Polarity::Carries);
            if !bounds.markers.contains(&marker) {
                bounds.markers.push(marker);
            }
        }
    }
    refuse_ordinary(
        &mut lower,
        item,
        &written,
        &resource_params(&bounds.markers),
    );
    bounds.errors = lower.errors;
    bounds
}

/// The type parameter of `owner` that a resource form bounds, by its
/// index: none for another bound.
fn resource_param<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    bound: &FormBound<'db>,
) -> Option<u32> {
    match bound.args.first()?.kind(db) {
        TyKind::Param(Some(o), i, _) if *o == owner && resource_form(db, program, bound.form) => {
            Some(*i)
        }
        _ => None,
    }
}

/// The type parameters required to be resources, by their index.
fn resource_params(markers: &[MarkerBound]) -> Vec<u32> {
    markers
        .iter()
        .filter(|m| m.marker == Marker::Resource && m.polarity == Polarity::Carries)
        .map(|m| m.param)
        .collect()
}

/// Whether the markers `function` requires of its type arguments hold,
/// for those that are known, and the first that does not. A marker is
/// decided from its type argument alone (§4.2), so another that is still
/// open changes nothing.
///
/// A type parameter that stands for value types only counts as `not
/// Resource` without saying so (§23.1 item 2), so a resource for one is
/// refused here too.
///
/// `Resource` of a parameter that a resource form bounds is left to the
/// form with `written`, whose error says that the type does not name it.
pub(crate) fn check_markers<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Option<Ty<'db>>],
    written: bool,
    solving: Option<&Solving<'db>>,
) -> Result<(), FitError<'db>> {
    check_written_markers(db, program, function, args, written, solving)?;
    check_value_parameters(db, program, function, args)
}

/// Whether no type argument gives a resource to a type parameter of
/// `owner` that stands for value types only.
fn check_value_parameters<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    args: &[Option<Ty<'db>>],
) -> Result<(), FitError<'db>> {
    let refused = refused_arguments(db, program, owner, args);
    refused.into_iter().next().map_or(Ok(()), Err)
}

/// The markers that `function` states, as `check_markers` has them.
fn check_written_markers<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Option<Ty<'db>>],
    written: bool,
    solving: Option<&Solving<'db>>,
) -> Result<(), FitError<'db>> {
    let b = bounds(db, program, function);
    if b.markers.is_empty() {
        return Ok(());
    }
    let names = type_param_names(db, program, function);
    for &bound in &b.markers {
        let i = bound.param as usize;
        let implied = || {
            b.forms
                .iter()
                .any(|f| resource_param(db, program, function, f) == Some(bound.param))
        };
        if written && !resource_params(&[bound]).is_empty() && implied() {
            continue;
        }
        if let Some(&Some(arg)) = args.get(i) {
            check_marker(db, program, names[i], arg, bound, solving)?;
        }
    }
    Ok(())
}

/// The named type a type parameter is bounded by (§4.2). Subtyping asks
/// for it, so it lowers nothing else.
#[crag_db::tracked(returns(copy), cycle_result = param_bound_cycle)]
pub fn param_bound<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
    index: u32,
) -> Option<Ty<'db>> {
    let body = hir_body(db, program, Owner::Item(item));
    let mut lower = TypeLowerer::new(db, program, body, Some(item));
    let req = body.requirements.iter().find(|r| {
        r.param == Some(index)
            && r.marker.is_none()
            && !matches!(
                body.type_ref(r.ty),
                TypeRef::Named {
                    target: TypeTarget::Marker(_),
                    ..
                }
            )
            && form_ref(db, &lower, r.ty).is_none()
            && !matches!(body.type_ref(r.ty), TypeRef::Union(m)
                if m.iter().any(|&m| form_ref(db, &lower, m).is_some()))
    })?;
    Some(lower.lower(req.ty))
}

fn param_bound_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _item: ItemId<'db>,
    _index: u32,
) -> Option<Ty<'db>> {
    None
}

/// The slots of a generic function: for each form of its bounds, each of
/// the form's functions with the bound's type arguments.
#[crag_db::tracked(returns(ref))]
pub fn slots<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Vec<Slot<'db>> {
    let mut slots = Vec::new();
    for (i, bound) in bounds(db, program, item).forms.iter().enumerate() {
        for &function in &form_def(db, program, bound.form).slots {
            let sig = signature(db, program, function);
            let at = |t: Ty<'db>| subst(db, program, t, bound.form, &bound.args);
            slots.push(Slot {
                bound: i as u32,
                function,
                params: sig
                    .params
                    .iter()
                    .map(|p| SigParam {
                        name: p.name,
                        ty: at(p.ty),
                        default: false,
                    })
                    .collect(),
                result: sig.result.map_or_else(|| Ty::error(db), at),
            });
        }
    }
    slots
}

/// Where a call is written: the module whose functions fill slots, and the
/// generic function, if any, whose own slots may.
#[derive(Clone, Copy)]
pub struct CallSite<'a, 'db> {
    pub module: ModuleId,
    pub caller: Option<ItemId<'db>>,
    /// While the group of the function around the call is solved, what is
    /// known of its members, which no query answers then (`group_errors`).
    pub(crate) solving: Option<&'a Solving<'db>>,
}

impl<'db> CallSite<'db, 'db> {
    pub fn new(module: ModuleId, caller: Option<ItemId<'db>>) -> Self {
        CallSite {
            module,
            caller,
            solving: None,
        }
    }
}

/// How deep generic functions may fill each other's slots.
const MAX_DEPTH: u32 = 8;

/// What a lookup is made for.
#[derive(Clone, Copy, Default)]
pub(crate) struct Within<'a, 'db> {
    /// How many generic functions are being fitted around it.
    depth: u32,
    /// Only whether bounds hold is asked, for the declaration of a resource
    /// type: that a type fits a resource form its own declaration says, so
    /// no function of the form is looked up and nothing is asked twice.
    declared: bool,
    /// The function asked for runs where a value dies. The caller is the
    /// type then, and of its slots only those of resource forms are known
    /// there: what fills them, the type argument itself says.
    dying: bool,
    /// The types a derived form is being asked of around it.
    pub(crate) asked: Option<&'a Asked<'a, 'db>>,
}

impl<'a, 'db> Within<'a, 'db> {
    /// For the parts of a type that a derived form is asked of. That ends
    /// with the types met, so what fits a part is as deep as it is.
    pub(crate) fn asking(self, asked: &'a Asked<'a, 'db>) -> Within<'a, 'db> {
        Within {
            depth: 0,
            asked: Some(asked),
            ..self
        }
    }
}

/// The instance of a generic function with these type arguments, if they
/// fit its bounds where the call is written.
pub fn instantiate<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    at: CallSite<'_, 'db>,
) -> Result<Instance<'db>, FitError<'db>> {
    instantiate_at(db, program, function, args, at, Within::default())
}

/// As `instantiate`, for a function that a lifecycle handler names: `at` is
/// where its type is declared.
pub(crate) fn instantiate_handler<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    at: CallSite<'_, 'db>,
) -> Result<Instance<'db>, FitError<'db>> {
    let within = Within {
        dying: true,
        ..Within::default()
    };
    instantiate_at(db, program, function, args, at, within)
}

/// How `fill` looks a function up.
#[derive(Clone, Copy)]
enum Lookup<'a, 'db> {
    /// For a call: every function of the name is a candidate.
    Call,
    /// For this function of a resource form, asked of this type: as for a
    /// call, but only a declared type's own functions are candidates, and for
    /// a type parameter the same slot of the caller (§23.3.4 rule 7).
    Own(ItemId<'db>, &'a FormBound<'db>),
    /// For a function of a type's own: the derived one is no candidate.
    Part,
}

fn instantiate_at<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
) -> Result<Instance<'db>, FitError<'db>> {
    let (mut parts, mut module) = (Vec::new(), None);
    if let Some(op) = derived_op(db, program, function)
        && let Some(&ty) = args.first()
    {
        let form = op.form().to_string();
        (parts, module) =
            derive(db, program, op, ty, at, within).ok_or(FitError::NotDerived { form, ty })?;
    }
    let b = bounds(db, program, function);
    for &(i, bound) in &b.types {
        let bound = subst(db, program, bound, function, args);
        let arg = args
            .get(i as usize)
            .copied()
            .unwrap_or_else(|| Ty::error(db));
        if !is_subtype(db, program, arg, bound) {
            let param = type_param_names(db, program, function)[i as usize];
            return Err(FitError::Bound { param, arg, bound });
        }
    }
    let known: Vec<Option<Ty<'db>>> = args.iter().copied().map(Some).collect();
    check_written_markers(db, program, function, &known, true, at.solving)?;
    let mut fillings = Vec::new();
    // Without all of them, the instance has none (`Instance::fillings`).
    let mut lacks = false;
    for bound in &b.forms {
        let bound = bound.subst(db, program, function, args);
        match fit_slots(db, program, &bound, at, within)? {
            Some(more) => fillings.extend(more),
            None => lacks = true,
        }
    }
    if lacks {
        fillings.clear();
    }
    for union in &b.any_of {
        let union: Vec<FormBound<'db>> = union
            .iter()
            .map(|f| f.subst(db, program, function, args))
            .collect();
        if let Some(refused) = union.iter().find_map(|f| {
            ordinary_of_resource(db, program, f, &|ty| contains_resource(db, program, ty))
        }) {
            return Err(refused);
        }
        let holds = |f: &FormBound<'db>| fits(db, program, f, at, within).is_ok();
        if !union.iter().any(holds) {
            return Err(FitError::NoneOf { forms: union });
        }
    }
    // What the bounds ask is reported first, being more precise.
    check_value_parameters(db, program, function, &known)?;
    Ok(Instance {
        function,
        args: args.to_vec(),
        fillings,
        parts,
        at: module,
    })
}

/// Whether the bounds of `function` hold at `args`, whatever types the
/// type parameters of `owner` stand for that `args` name: what they ask
/// of a type parameter, `owner` asks of it already. An ordinary form of a
/// type parameter is taken only as `owner` writes it, since whether another
/// type fits one is known where the function is called; whether a type fits
/// a resource form, its declaration says.
///
/// The result that the function leaves to inference is asked too, as it is
/// of a call (`refused_by_result`).
pub(crate) fn bounds_follow<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
    args: &[Ty<'db>],
    owner: ItemId<'db>,
    solving: Option<&Solving<'db>>,
) -> bool {
    let (asked, given) = (bounds(db, program, function), bounds(db, program, owner));
    let at = CallSite {
        module: *owner.module(db),
        caller: Some(owner),
        solving,
    };
    let within = Within {
        declared: true,
        ..Within::default()
    };
    let fixed = |f: &FormBound<'db>| {
        (resource_form(db, program, f.form) || !f.args.iter().any(|&t| mentions_any(db, t)))
            && fits(db, program, f, at, within).is_ok()
    };
    let names = type_param_names(db, program, function);
    let known: Vec<Option<Ty<'db>>> = args.iter().copied().map(Some).collect();
    asked.types.iter().all(|&(i, bound)| {
        let bound = subst(db, program, bound, function, args);
        args.get(i as usize)
            .is_some_and(|&arg| is_subtype(db, program, arg, bound))
    }) && asked.markers.iter().all(|&marker| {
        let i = marker.param as usize;
        args.get(i)
            .is_some_and(|&arg| check_marker(db, program, names[i], arg, marker, solving).is_ok())
    }) && asked.forms.iter().all(|f| {
        let form = f.subst(db, program, function, args);
        given.forms.contains(&form) || fixed(&form)
    }) && asked.any_of.iter().all(|union| {
        let union: Vec<FormBound<'db>> = union
            .iter()
            .map(|f| f.subst(db, program, function, args))
            .collect();
        given.any_of.contains(&union) || union.iter().any(|f| given.forms.contains(f) || fixed(f))
    }) && check_value_parameters(db, program, function, &known).is_ok()
        && result_in(db, program, solving, function)
            .is_none_or(|given| refused_by_result(db, program, function, args, given).is_none())
}

/// Whether a form bound holds where the call is written, with what it
/// requires. The functions of a resource form are not looked up: the
/// declaration of the type answers for them.
fn fits<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
) -> Result<(), FitError<'db>> {
    let mut forms = Vec::new();
    let mut any_of = Vec::new();
    expand(db, program, bound.clone(), &mut forms, &mut any_of);
    for form in &forms {
        let names = &type_header(db, program, form.form).params;
        for (arg, marker) in form_markers(db, program, form) {
            check_marker(
                db,
                program,
                names[marker.param as usize],
                arg,
                marker,
                at.solving,
            )?;
        }
        let within = Within {
            declared: true,
            ..within
        };
        fit_slots(db, program, form, at, within)?;
    }
    for union in &any_of {
        if let Some(refused) = union.iter().find_map(|f| {
            ordinary_of_resource(db, program, f, &|ty| contains_resource(db, program, ty))
        }) {
            return Err(refused);
        }
        if !union
            .iter()
            .any(|f| fits(db, program, f, at, within).is_ok())
        {
            return Err(FitError::NoneOf {
                forms: union.clone(),
            });
        }
    }
    Ok(())
}

/// What refuses an ordinary form asked of these types: one of them, or
/// a parameter of one of the form's functions with them, holds a
/// resource type. No function that fills a slot of an ordinary form
/// receives a resource, since such a function is chosen where the call
/// is written and knows nothing of resources (ruling 13 of 2026-12-24 in
/// `docs/agents/decisions.md`; §23.3.3 rules 1 and 2).
fn ordinary_of_resource<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    holds: &dyn Fn(Ty<'db>) -> bool,
) -> Option<FitError<'db>> {
    if resource_form(db, program, bound.form) {
        return None;
    }
    // The form's functions are asked of the declaration, not of
    // `form_def`: a bound is lowered while forms that require each other
    // are.
    let received = || {
        crag_hir::form_slots(db, bound.form)
            .iter()
            .flat_map(|&slot| &signature(db, program, slot).params)
            .map(|p| subst(db, program, p.ty, bound.form, &bound.args))
            .find(|&ty| holds(ty))
    };
    let asked = bound.args.iter().copied().find(|&ty| holds(ty));
    let ty = asked.or_else(received)?;
    let bound = bound.clone();
    Some(FitError::OrdinaryForm { bound, ty })
}

/// Reports the bounds written in a declaration that ask an ordinary form
/// of a resource type: of a declared one, or of one of the type
/// parameters `params` of `owner`, which resource forms bound. The
/// declaration is refused for it, whether or not anything is called
/// through the bound (ruling 13). What a type parameter is otherwise
/// given is asked where the bound is fitted.
fn refuse_ordinary<'db>(
    lower: &mut TypeLowerer<'_, 'db>,
    owner: ItemId<'db>,
    written: &[(FormBound<'db>, TypeRefId)],
    params: &[u32],
) {
    let (db, program) = (lower.db, lower.program);
    let holds = |ty: Ty<'db>| {
        names_resource(db, program, ty) || mentions(db, ty, owner, &|i| params.contains(&i))
    };
    for (bound, site) in written {
        if let Some(refused) = ordinary_of_resource(db, program, bound, &holds) {
            lower.error(Site::Type(*site), ErrorKind::Unfit(refused));
        }
    }
}

/// Whether the type a resource form is asked of fits it, by its
/// declaration alone (§23.2 rule 2); none for an ordinary form. A type that
/// is itself given a resource wrongly has no functions, and that is what is
/// wrong with it.
pub(crate) fn nominal_fit<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
) -> Option<Result<(), FitError<'db>>> {
    let ty = *bound.args.first()?;
    if !resource_form(db, program, bound.form) || ty.is_error(db) {
        return None;
    }
    if !declares(db, program, ty, bound.form) {
        let bound = bound.clone();
        return Some(Err(FitError::NotDeclared { bound, ty }));
    }
    let TyKind::Named(item, args) = ty.kind(db) else {
        return Some(Ok(()));
    };
    let args: Vec<Option<Ty<'db>>> = args.iter().copied().map(Some).collect();
    Some(check_value_parameters(db, program, *item, &args))
}

/// The fillings of a form bound's own functions. What a resource type may
/// take part in is decided here: an ordinary form is not asked of it, a
/// resource form asks that its type declares it, and a consume function
/// fills only a consume slot.
///
/// None when the functions of a resource form are not looked up
/// (`Within::declared`), and when the type's module lacks one of them. The
/// declaration of the type is refused for that (E0668), and the type fits
/// the form all the same: whatever asks for the form is no second mistake
/// (ruling 25 of 2026-12-25).
fn fit_slots<'db>(
    db: &'db dyn Db,
    program: Program,
    bound: &FormBound<'db>,
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
) -> Result<Option<Vec<Filling<'db>>>, FitError<'db>> {
    let holds = |ty: Ty<'db>| contains_resource(db, program, ty);
    if let Some(refused) = ordinary_of_resource(db, program, bound, &holds) {
        return Err(refused);
    }
    // A resource form is nominal (§23.2 rule 2): its type declares it,
    // and the type's own functions fill its slots, or the same slots of
    // a generic caller that the form bounds.
    let nominal = nominal_fit(db, program, bound).transpose()?.is_some();
    if nominal && within.declared {
        return Ok(None);
    }
    let lookup = |slot| match nominal {
        true => Lookup::Own(slot, bound),
        false => Lookup::Call,
    };
    let mut fillings = Vec::new();
    let mut lacks = false;
    for &slot in &form_def(db, program, bound.form).slots {
        let sig = signature(db, program, slot);
        let at_bound = |t: Ty<'db>| subst(db, program, t, bound.form, &bound.args);
        let params: Vec<Ty<'db>> = sig.params.iter().map(|p| at_bound(p.ty)).collect();
        let result = sig.result.map_or_else(|| Ty::error(db), at_bound);
        let name = *slot.name(db);
        let wanted = Ty::new(
            db,
            TyKind::Fn {
                params: params.clone(),
                result,
                pure: false,
            },
        );
        let missing = || FitError::Missing {
            bound: bound.clone(),
            slot: name,
            wanted,
        };
        let filled = fill(db, program, name, &params, result, at, within, lookup(slot));
        if filled.is_err() && lacks_function(db, program, bound, slot, at.solving) {
            lacks = true;
            continue;
        }
        match filled {
            Ok(filling) => {
                // A consume function ends the resource it is given, and a
                // slot that is not marked `consume` only borrows (§23.2
                // rule 7; ruling 14).
                if consume_slot(db, program, bound.form, slot).is_none()
                    && let Some(consume) = consume_filler(db, program, at.caller, &filling)
                {
                    return Err(FitError::ConsumeFills {
                        bound: bound.clone(),
                        slot: name,
                        consume,
                    });
                }
                fillings.push(filling);
            }
            Err(candidates) if candidates.is_empty() => return Err(missing()),
            Err(candidates) => {
                return Err(FitError::Ambiguous {
                    bound: bound.clone(),
                    slot: name,
                    wanted,
                    candidates,
                });
            }
        }
    }
    Ok((!lacks).then_some(fillings))
}

/// The function a construct of the language calls with these parameter
/// and result types where `at` is: as a slot is filled, so a generic
/// caller's own slots count.
pub fn function_at<'db>(
    db: &'db dyn Db,
    program: Program,
    name: &str,
    params: &[Ty<'db>],
    result: Ty<'db>,
    at: CallSite<'_, 'db>,
) -> Option<Filling<'db>> {
    let name = Name::new(db, name.to_string());
    let within = Within::default();
    fill(db, program, name, params, result, at, within, Lookup::Call).ok()
}

/// How a value of a type is written where `at` is (§19.11).
pub enum Written<'db> {
    /// By this `show`: the type's own, or the derived one when the value
    /// has parts with a `show` of their own there.
    By(Filling<'db>),
    /// By the runtime's walk of its structure.
    Walked,
    /// Not at all: the type does not fit `Show`.
    Unfit,
}

/// How a value of a type is written where `at` is. The function chosen may
/// give an error that is no `Str` (`Filling::unstated`).
pub fn written_show<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: Ty<'db>,
    at: CallSite<'_, 'db>,
) -> Written<'db> {
    let text = Ty::new(db, TyKind::Builtin(Builtin::Str, Vec::new()));
    let within = Within::default();
    if let Some(own) = own_filling(db, program, "show", &[ty], text, at, within) {
        return Written::By(own);
    }
    // Showing a borrow only reads it (§23.1 item 2), so the derived
    // function serves a resource type too, though its `T` is unmarked.
    let Some((parts, at)) = derive(db, program, Derived::Show, ty, at, within) else {
        return Written::Unfit;
    };
    match derived_function(db, program, Derived::Show) {
        Some(function) if !parts.is_empty() => Written::By(Filling::Function(Instance {
            function,
            args: vec![ty],
            fillings: Vec::new(),
            parts,
            at,
        })),
        _ => Written::Walked,
    }
}

/// The function of the name that these parameter and result types call
/// where `at` is, beside the prelude's derived one (§19.11).
pub(crate) fn own_filling<'db>(
    db: &'db dyn Db,
    program: Program,
    name: &str,
    params: &[Ty<'db>],
    result: Ty<'db>,
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
) -> Option<Filling<'db>> {
    let name = Name::new(db, name.to_string());
    fill(db, program, name, params, result, at, within, Lookup::Part).ok()
}

/// The function that fills a slot with these parameter and result types:
/// the most specific of the visible functions that accept the parameters
/// and by their signatures give the result, and the slots of the caller (§4
/// item 3, §5.6.1). Without one, the functions that tie.
#[allow(clippy::too_many_arguments)]
fn fill<'db>(
    db: &'db dyn Db,
    program: Program,
    name: Name<'db>,
    params: &[Ty<'db>],
    result: Ty<'db>,
    at: CallSite<'_, 'db>,
    within: Within<'_, 'db>,
    lookup: Lookup<'_, 'db>,
) -> Result<Filling<'db>, Vec<ItemId<'db>>> {
    let fits = |s: Ty<'db>, t: Ty<'db>| is_subtype(db, program, s, t);
    let mut found: Vec<(Filling<'db>, Ranked<'db>)> = Vec::new();
    let ranked = |function: ItemId<'db>, module: ModuleId, params: &[SigParam<'db>]| Ranked {
        function,
        module,
        params: params.iter().map(|p| Some(p.ty)).collect(),
    };
    let functions = match lookup {
        Lookup::Own(slot, bound) => own_functions(db, program, bound, slot),
        _ => match module_scope(db, program, at.module).resolve(name) {
            Some(Resolution::Value { functions, .. }) => functions.clone(),
            _ => Vec::new(),
        },
    };
    // Whether the only function a type has for a slot gives what it should,
    // the declaration of the type answers (E0668). Asking here would make
    // the result of one that calls through the form depend on itself.
    let answered = matches!(lookup, Lookup::Own(..)) && functions.len() == 1;
    for f in functions {
        if *f.kind(db) != ItemKind::Function
            || matches!(lookup, Lookup::Part) && derived_op(db, program, f).is_some()
        {
            continue;
        }
        let inner = Within {
            depth: within.depth + 1,
            ..within
        };
        let sig = signature(db, program, f);
        if sig.params.len() != params.len() {
            continue;
        }
        // The parameters are checked first: the result of a function that
        // leaves its errors to inference is its body's, which may itself
        // look for a function of the name.
        if sig.type_params == 0 {
            if params.iter().zip(&sig.params).all(|(&p, q)| fits(p, q.ty))
                && (answered
                    || stated_in(db, program, at.solving, f)
                        .is_some_and(|given| fits(given, result)))
            {
                let instance = Instance {
                    function: f,
                    args: Vec::new(),
                    fillings: Vec::new(),
                    parts: Vec::new(),
                    at: None,
                };
                found.push((
                    Filling::Function(instance),
                    ranked(f, *f.module(db), &sig.params),
                ));
            }
            continue;
        }
        if within.depth >= MAX_DEPTH {
            continue;
        }
        let mut args = vec![None; sig.type_params];
        for (&p, q) in params.iter().zip(&sig.params) {
            bind(db, program, f, q.ty, p, &mut args);
        }
        let Some(args) = args.into_iter().collect::<Option<Vec<_>>>() else {
            continue;
        };
        let at_args = |t: Ty<'db>| subst(db, program, t, f, &args);
        let accepts = params
            .iter()
            .zip(&sig.params)
            .all(|(&p, q)| fits(p, at_args(q.ty)));
        if accepts
            && (answered
                || stated_in(db, program, at.solving, f).is_some_and(|given| {
                    fits(at_args(given), result)
                        && refused_by_result(db, program, f, &args, given).is_none()
                }))
            && let Ok(instance) = instantiate_at(db, program, f, &args, at, inner)
        {
            found.push((
                Filling::Function(instance),
                ranked(f, *f.module(db), &sig.params),
            ));
        }
    }
    if let Some(caller) = at.caller {
        let forms = &bounds(db, program, caller).forms;
        let candidate = |slot: &Slot<'db>| match lookup {
            Lookup::Own(asked, _) => slot.function == asked,
            _ => !within.dying || resource_form(db, program, forms[slot.bound as usize].form),
        };
        for (k, slot) in slots(db, program, caller).iter().enumerate() {
            if candidate(slot)
                && *slot.function.name(db) == name
                && slot.params.len() == params.len()
                && params.iter().zip(&slot.params).all(|(&p, q)| fits(p, q.ty))
                && fits(slot.result, result)
            {
                let rank = ranked(slot.function, at.module, &slot.params);
                found.push((Filling::Slot(k as u32), rank));
            }
        }
    }
    let ranks: Vec<Ranked<'db>> = found.iter().map(|(_, r)| r.clone()).collect();
    match most_specific(db, program, &ranks).as_slice() {
        [one] => Ok(found.swap_remove(*one).0),
        _ => Err(ranks.into_iter().map(|r| r.function).collect()),
    }
}

/// Whether `ty` names a type parameter of `owner` that `which` picks by
/// index.
pub(crate) fn mentions<'db>(
    db: &'db dyn Db,
    ty: Ty<'db>,
    owner: ItemId<'db>,
    which: &dyn Fn(u32) -> bool,
) -> bool {
    let go = |t: &Ty<'db>| mentions(db, *t, owner, which);
    match ty.kind(db) {
        TyKind::Param(Some(o), index, _) => *o == owner && which(*index),
        TyKind::Error | TyKind::Param(None, ..) => false,
        TyKind::Builtin(_, args) | TyKind::Named(_, args) => args.iter().any(go),
        TyKind::Record { fields, .. } => fields.iter().any(|(_, t)| go(t)),
        TyKind::Fn { params, result, .. } => params.iter().any(go) || go(result),
        TyKind::Union(members) => members.iter().any(go),
    }
}

/// Whether `ty` names any type parameter.
pub(crate) fn mentions_any<'db>(db: &'db dyn Db, ty: Ty<'db>) -> bool {
    match ty.kind(db) {
        TyKind::Param(..) => true,
        TyKind::Error => false,
        TyKind::Builtin(_, args) | TyKind::Named(_, args) => {
            args.iter().any(|&t| mentions_any(db, t))
        }
        TyKind::Record { fields, .. } => fields.iter().any(|&(_, t)| mentions_any(db, t)),
        TyKind::Fn { params, result, .. } => {
            params.iter().any(|&t| mentions_any(db, t)) || mentions_any(db, *result)
        }
        TyKind::Union(members) => members.iter().any(|&t| mentions_any(db, t)),
    }
}

/// Infers type arguments of `owner` by matching a type written with its
/// type parameters against a type found: each parameter takes what it
/// meets, or the union of what it meets. `Never`, which an argument that
/// does not finish has and a `_` of a partial application while its call
/// resolves (§6.6), tells nothing.
pub(crate) fn bind<'db>(
    db: &'db dyn Db,
    program: Program,
    owner: ItemId<'db>,
    pattern: Ty<'db>,
    found: Ty<'db>,
    args: &mut [Option<Ty<'db>>],
) {
    if found.is_error(db) || found.is_never(db) || !mentions(db, pattern, owner, &|_| true) {
        return;
    }
    let go =
        |p: Ty<'db>, f: Ty<'db>, args: &mut [Option<Ty<'db>>]| bind(db, program, owner, p, f, args);
    match (pattern.kind(db), found.kind(db)) {
        (TyKind::Param(Some(o), i, _), _) if *o == owner => {
            let Some(slot) = args.get_mut(*i as usize) else {
                return;
            };
            *slot = Some(match *slot {
                None => found,
                Some(prev) if is_subtype(db, program, found, prev) => prev,
                Some(prev) if is_subtype(db, program, prev, found) => found,
                Some(prev) => join(db, program, prev, found),
            });
        }
        (TyKind::Builtin(a, ps), TyKind::Builtin(b, fs)) if a == b && ps.len() == fs.len() => {
            for (&p, &f) in ps.iter().zip(fs) {
                go(p, f, args);
            }
        }
        // An `Expr[F]` passed where a function is expected is its `F`.
        (_, TyKind::Builtin(Builtin::Expr, fs)) => go(pattern, fs[0], args),
        (TyKind::Named(a, ps), TyKind::Named(b, fs)) => {
            if a == b && ps.len() == fs.len() {
                for (&p, &f) in ps.iter().zip(fs) {
                    go(p, f, args);
                }
            } else if let Some(p) = parent(db, program, found) {
                go(pattern, p, args);
            }
        }
        (TyKind::Record { fields: ps, .. }, TyKind::Record { fields: fs, .. }) => {
            for (name, p) in ps {
                if let Some((_, f)) = fs.iter().find(|(n, _)| n == name) {
                    go(*p, *f, args);
                }
            }
        }
        (
            TyKind::Fn {
                params: pp,
                result: pr,
                ..
            },
            TyKind::Fn {
                params: fp,
                result: fr,
                ..
            },
        ) if pp.len() == fp.len() => {
            for (&p, &f) in pp.iter().zip(fp) {
                go(p, f, args);
            }
            go(*pr, *fr, args);
        }
        // `T | Empty` against `Int | Empty`: the parameter takes what the
        // other members do not cover.
        (TyKind::Union(members), _) => {
            let (open, closed): (Vec<Ty<'db>>, Vec<Ty<'db>>) = members
                .iter()
                .partition(|&&m| mentions(db, m, owner, &|_| true));
            let mut rest: Vec<Ty<'db>> = found
                .members(db)
                .into_iter()
                .filter(|&m| !closed.iter().any(|&c| is_subtype(db, program, m, c)))
                .collect();
            if let [open] = open.as_slice() {
                if !rest.is_empty() {
                    go(*open, normalize(db, program, rest).0, args);
                }
                return;
            }
            // `T | Empty[T]` against `Int | Empty[Int]`: a member with a
            // head takes the members with the same head, and the one bare
            // parameter what is left.
            let mut bare = Vec::new();
            for &o in &open {
                let head = |t: Ty<'db>| match t.kind(db) {
                    TyKind::Named(item, _) => Some(Ok(*item)),
                    TyKind::Builtin(b, _) => Some(Err(*b)),
                    _ => None,
                };
                match head(o) {
                    Some(h) => rest.retain(|&m| {
                        let same = head(m) == Some(h);
                        if same {
                            go(o, m, args);
                        }
                        !same
                    }),
                    None => bare.push(o),
                }
            }
            if let [param] = bare.as_slice()
                && !rest.is_empty()
            {
                go(*param, normalize(db, program, rest).0, args);
            }
        }
        _ => {}
    }
}

/// A generic function's type parameters by name: the written ones, then
/// one per form typed parameter, named by its form.
pub fn type_param_names<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Vec<Name<'db>> {
    let body = hir_body(db, program, Owner::Item(function));
    let own = own_type_params(db, function);
    let mut names: Vec<Name<'db>> = body.type_params.iter().take(own).copied().collect();
    for ty in crate::def::implicit_params(db, body) {
        if let TypeRef::Named { name, .. } = body.type_ref(ty) {
            names.push(*name);
        }
    }
    names
}
