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

//! Calls on a resource binding (Specification §23.3.2, §23.3.3 rule 4,
//! §23.3.4): a consume call, which is resolved on the resource in the
//! cell, `use` with a closure, and the functions that take the binding
//! as `Ext[T]`. The binding offers nothing else, in whichever form the
//! call is written.

use super::*;
use crate::effect::ext_access;
use crate::generic::Instance;
use crate::relate::widened_resource;
use crate::resource::{
    ParamKind, consume_callee, consume_functions, may_hold_resource, outside_ext, param_kind,
    resource_cell, use_with_closure,
};

/// What a call of a candidate calls, as far as its consume function goes.
fn callee_of<'db>(candidate: &Candidate<'db>) -> Callee<'db> {
    match candidate.kind {
        CandidateKind::Slot(k) => Callee::Slot(k),
        _ => Callee::Function(candidate.function),
    }
}

impl<'a, 'db> Infer<'a, 'db> {
    /// Whether a call is refused because its first argument is a resource
    /// binding, or an `Ext[T]` parameter that borrows one (§23.3.2). The
    /// call may be written `use(r)` or `r.use()`.
    ///
    /// The function it resolves to decides: an access function of `ext`
    /// (§9.3) other than `use` with a closure is refused, since the
    /// closure-less `use` would hand the resource out, and `update`,
    /// `swap` and `empty` would move it. Any other function that takes
    /// the binding is called (§23.3.3 rule 4), whatever its name.
    ///
    /// When no candidate fits, the call is refused here if the binding
    /// could not offer it anyway: a candidate is such an access function,
    /// or takes the resource itself first and is no consume function, a
    /// borrowing call that goes through `use`. A function of the program
    /// that takes the binding and fails for another reason keeps its own
    /// error.
    pub(super) fn access_refused(
        &mut self,
        id: ExprId,
        name: Name<'db>,
        candidates: &[Candidate<'db>],
        selection: &Selection,
        positional: &[Arg<'db>],
    ) -> bool {
        let (db, program) = (self.db, self.program);
        let (cell, resource) = match positional.first() {
            Some(Arg::Typed(_, cell) | Arg::Receiver(_, cell)) => {
                match resource_cell(db, program, *cell) {
                    Some(resource) => (*cell, resource),
                    None => return false,
                }
            }
            _ => return false,
        };
        let access = |c: &Candidate<'db>| {
            ext_access(db, program, c.function) && !use_with_closure(db, program, c.function)
        };
        let first = |c: &Candidate<'db>| c.params.first().map(|p| p.ty);
        let consumes = consume_functions(db, program, resource);
        let refused = match selection {
            Selection::One(i) => access(&candidates[*i]),
            Selection::NoneViable => {
                let takes_binding = candidates.iter().any(|c| {
                    !ext_access(db, program, c.function)
                        && first(c).is_some_and(|p| self.fits(cell, p))
                });
                let borrows = candidates.iter().any(|c| {
                    !self.consumes(c, resource) && first(c).is_some_and(|p| self.fits(resource, p))
                });
                !takes_binding
                    && (candidates
                        .iter()
                        .any(|c| ext_access(db, program, c.function))
                        || borrows)
            }
            Selection::Several(_) => false,
        };
        if refused {
            let kind = ErrorKind::ResourceBindingCall {
                name,
                ty: resource,
                consumes,
            };
            self.error(Site::Expr(id), kind);
        }
        refused
    }

    /// Refuses a resource for a type parameter that stands for any type by
    /// the written signature, when the result left to inference names it
    /// other than as the `T` of `Ext[T]`: the errors of the function, or
    /// all of its result. Such a result is a part of the signature the
    /// writer left out (§23.1 item 2, §3.13.1), and could hand out a
    /// closure that takes the resource as a plain value.
    pub(super) fn inferred_result(&mut self, id: ExprId, instance: &Instance<'db>) {
        let (db, program, function) = (self.db, self.program, instance.function);
        let Some(result) = self.result_of(function) else {
            return;
        };
        for (i, &arg) in instance.args.iter().enumerate() {
            let index = i as u32;
            if param_kind(db, program, function, index) == ParamKind::Either
                && outside_ext(db, result, function, index)
                && may_hold_resource(db, program, arg)
                && let Some(&param) = type_param_names(db, program, function).get(i)
            {
                let kind = ErrorKind::ResourceTypeArgument {
                    function,
                    param,
                    arg,
                    other: None,
                };
                self.error(Site::Expr(id), kind);
            }
        }
    }

    /// Whether a candidate is a consume function: of a declared resource
    /// type, or the slot of one of a resource form that bounds a type
    /// parameter of the function being checked.
    fn consuming(&self, candidate: &Candidate<'db>) -> bool {
        consume_callee(self.db, self.program, self.generic, &callee_of(candidate)).is_some()
    }

    /// Whether a candidate is a consume function of `resource` itself:
    /// that of its parent would leave the rest unreleased (§23.2 rule 3).
    fn consumes(&self, candidate: &Candidate<'db>, resource: Ty<'db>) -> bool {
        self.ends(&callee_of(candidate), resource)
    }

    /// Whether a callee is a consume function of `resource` itself.
    fn ends(&self, callee: &Callee<'db>, resource: Ty<'db>) -> bool {
        let db = self.db;
        let consumed = consume_callee(db, self.program, self.generic, callee);
        consumed.is_some_and(|(_, of)| {
            resource
                .members(db)
                .into_iter()
                .any(|r| match (r.kind(db), of.kind(db)) {
                    (TyKind::Named(r, _), TyKind::Named(of, _)) => r == of,
                    _ => r == of,
                })
        })
    }

    /// Whether `r.name(args)` on a resource binding is to be resolved as
    /// a consume call, on the resource itself: the candidates that could
    /// take the resource and these arguments, typed or not yet, come
    /// down to consume functions. A function of the same name that takes
    /// the binding, or the resource with other parameters, is not one.
    fn consume_call(
        &self,
        call: &BindingCall<'_, 'db>,
        args: Option<(&[ExprId], Option<&[FieldArg<'db>]>)>,
        expected: Option<Ty<'db>>,
    ) -> bool {
        let candidates = self.candidates(call.functions);
        let own = |c: &Candidate<'db>| self.consumes(c, call.resource);
        if !candidates.iter().any(own) {
            return false;
        }
        let (args, fields) = args.unwrap_or_default();
        let fields = fields.unwrap_or_default();
        let mut positional = vec![Arg::Receiver(call.receiver, call.resource)];
        positional.extend(args.iter().map(|&arg| Arg::Pending(arg)));
        let named: Vec<(Name<'db>, Arg<'db>)> = fields
            .iter()
            .filter_map(|f| match f {
                FieldArg::Field { path, value } if path.len() == 1 => {
                    Some((path[0], Arg::Pending(*value)))
                }
                _ => None,
            })
            .collect();
        let builds_record = fields.len() != named.len();
        match self.select(
            &candidates,
            &positional,
            &named,
            builds_record,
            None,
            expected,
            None,
        ) {
            Selection::One(i) => own(&candidates[i]),
            Selection::Several(several) => several.iter().all(|&i| own(&candidates[i])),
            // Only consume functions have the name: the call is one
            // written wrongly, and says so.
            Selection::NoneViable => candidates.iter().all(|c| self.consuming(c)),
        }
    }

    /// The argument of a call that no candidate takes because it is a
    /// resource and the parameter a type it would fit only as a plain
    /// record (ruling 10 of 2026-12-23). That conversion is the one
    /// obstacle: with it, the candidate would take the call. A call with
    /// the wrong number of arguments, or with another argument that does
    /// not fit, keeps its own error.
    pub(super) fn widened_argument(
        &self,
        candidates: &[Candidate<'db>],
        positional: &[Arg<'db>],
        named: &[(Name<'db>, Arg<'db>)],
        builds_record: bool,
        targs: Option<&[Ty<'db>]>,
    ) -> Option<ErrorKind<'db>> {
        candidates.iter().find_map(|c| {
            let mut widened = None;
            // The arguments, with the widened ones taken as fitting.
            let relaxed: Vec<Arg<'db>> = positional
                .iter()
                .enumerate()
                .map(|(i, &arg)| {
                    let (Arg::Typed(e, found) | Arg::Receiver(e, found)) = arg else {
                        return arg;
                    };
                    let Some(expected) = c.params.get(i).map(|p| p.ty) else {
                        return arg;
                    };
                    match widened_resource(self.db, self.program, found, expected) {
                        Some(ty) => {
                            widened.get_or_insert(ErrorKind::ResourceWidened {
                                ty,
                                found,
                                expected,
                            });
                            match arg {
                                Arg::Receiver(..) => Arg::Receiver(e, self.err_ty()),
                                _ => Arg::Typed(e, self.err_ty()),
                            }
                        }
                        None => arg,
                    }
                })
                .collect();
            let widened = widened?;
            let plan = self.plan(&c.params, &relaxed, named, builds_record)?;
            let args = self.provisional_args(c, Some(&plan), targs, &relaxed);
            let params = self.at_args(c, &args);
            self.plan_fits(&params, &plan, &relaxed, named)
                .then_some(widened)
        })
    }

    /// `r.name(args)`, or `r.name` without arguments, on a resource
    /// binding `r`. A call that resolves to a consume function of the
    /// resource's form is made on the resource itself: it takes the lock,
    /// runs the function and ends the binding (§23.3.4). The function the
    /// call resolves to decides that, never its name. Any other call is
    /// resolved on the cell, as a call on any `ext` binding is: a
    /// function that takes the binding is called in method form (§23.3.3
    /// rule 4), and `access_refused` refuses the access functions but
    /// `use` with a closure, and a borrowing call, which goes through
    /// `use` (§23.3.2).
    pub(super) fn binding_call(
        &mut self,
        call: BindingCall<'_, 'db>,
        args: Option<(&[ExprId], Option<&[FieldArg<'db>]>)>,
        expected: Option<Ty<'db>>,
    ) -> Ty<'db> {
        let db = self.db;
        let consume = self.consume_call(&call, args, expected);
        let BindingCall {
            id,
            receiver,
            cell,
            resource,
            name,
            functions,
        } = call;
        let consumes = consume_functions(db, self.program, resource);
        let receiver_ty = if consume {
            resource
        } else if functions.is_empty() && self.field_ty(resource, name).is_some() {
            // A field of the resource, which the binding does not have.
            let kind = ErrorKind::ResourceBindingCall {
                name,
                ty: resource,
                consumes,
            };
            self.error(Site::Expr(id), kind);
            if let Some((args, fields)) = args {
                self.synth_args(args, fields);
            }
            return self.err_ty();
        } else {
            cell
        };
        let ty = match args {
            Some((args, fields)) => self.method_call(
                id,
                receiver,
                receiver_ty,
                name,
                functions,
                args,
                fields,
                expected,
            ),
            None => self.field(id, receiver, receiver_ty, name, functions, expected),
        };
        if !consume {
            return ty;
        }
        // The call was resolved on the resource: it is a release when
        // the function it came to, with its arguments typed, is a consume
        // function, and a borrowing call on the binding otherwise.
        let callee = self.callees.iter().rev().find(|(e, _)| *e == id);
        match callee.map(|(_, c)| self.ends(c, resource)) {
            Some(true) => self.consumes.push(id),
            Some(false) => {
                let kind = ErrorKind::ResourceBindingCall {
                    name,
                    ty: resource,
                    consumes,
                };
                self.error(Site::Expr(id), kind);
            }
            None => {}
        }
        ty
    }
}
