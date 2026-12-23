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

//! Calls on a resource binding (Specification §23.3.2, §23.3.4): a
//! consume call, which is resolved on the resource in the cell, and `use`
//! with a closure. The binding offers nothing else, in whichever form the
//! call is written.

use super::*;
use crate::effect::ext_access;
use crate::resource::{consume_functions, resource_cell};

impl<'a, 'db> Infer<'a, 'db> {
    /// Whether a call is refused because its first argument is a resource
    /// binding, or an `Ext[T]` parameter that borrows one, and `offered`,
    /// the function it resolves to or, when none fits, its candidates,
    /// has an access function of `ext` (§9.3) other than `use` with a
    /// closure: the closure-less `use` would hand the resource out, and
    /// `update`, `swap` and `empty` would move it (§23.3.2). The call may
    /// be written `use(r)` or `r.use()`.
    pub(super) fn access_refused(
        &mut self,
        id: ExprId,
        name: Name<'db>,
        offered: &[Candidate<'db>],
        positional: &[Arg<'db>],
        named: bool,
    ) -> bool {
        let (db, program) = (self.db, self.program);
        let resource = match positional.first() {
            Some(Arg::Typed(_, cell) | Arg::Receiver(_, cell)) => resource_cell(db, program, *cell),
            _ => None,
        };
        let Some(ty) = resource else {
            return false;
        };
        let with_closure = name.text(db) == "use" && positional.len() == 2 && !named;
        if with_closure || !offered.iter().any(|c| ext_access(db, program, c.function)) {
            return false;
        }
        let consumes = consume_functions(db, program, ty);
        let kind = ErrorKind::ResourceBindingCall { name, ty, consumes };
        self.error(Site::Expr(id), kind);
        true
    }

    /// `r.name(args)`, or `r.name` without arguments, on a resource
    /// binding `r`. A consume function of the resource's form is called
    /// on the resource itself: the call takes the lock, runs the function
    /// and ends the binding (§23.3.4). An access function is resolved on
    /// the cell, where `access_refused` lets only `use` with a closure
    /// pass (§23.3.2). Anything else is an error: a borrowing call goes
    /// through `use`.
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
        } else if functions.iter().any(|&f| ext_access(db, self.program, f)) {
            cell
        } else {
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
