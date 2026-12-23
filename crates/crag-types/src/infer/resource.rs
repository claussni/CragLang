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
use crate::resource::{consume_functions, resource_cell, use_with_closure};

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
    /// or takes the resource itself first, a borrowing call that goes
    /// through `use`. A function of the program that takes the binding
    /// and fails for another reason keeps its own error.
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
                let borrows = !consumes.contains(&name)
                    && candidates
                        .iter()
                        .any(|c| first(c).is_some_and(|p| self.fits(resource, p)));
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

    /// `r.name(args)`, or `r.name` without arguments, on a resource
    /// binding `r`. A consume function of the resource's form is called
    /// on the resource itself: the call takes the lock, runs the function
    /// and ends the binding (§23.3.4). Any other call is resolved on the
    /// cell, as a call on any `ext` binding is: a function that takes the
    /// binding is called in method form (§23.3.3 rule 4), and
    /// `access_refused` refuses the access functions but `use` with a
    /// closure, and a borrowing call, which goes through `use` (§23.3.2).
    pub(super) fn binding_call(
        &mut self,
        call: BindingCall<'_, 'db>,
        args: Option<(&[ExprId], Option<&[FieldArg<'db>]>)>,
        expected: Option<Ty<'db>>,
    ) -> Ty<'db> {
        let db = self.db;
        let BindingCall {
            id,
            receiver,
            cell,
            resource,
            name,
            functions,
        } = call;
        let consumes = consume_functions(db, self.program, resource);
        let receiver_ty = if consumes.contains(&name) {
            self.consumes.push(id);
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
        match args {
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
        }
    }
}
