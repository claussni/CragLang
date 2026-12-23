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

//! Calls written on a resource binding (Specification §23.3.2, §23.3.4):
//! a consume call, which is resolved on the resource in the cell, and
//! `use` with a closure. The binding offers nothing else.

use super::*;
use crate::resource::{consume_functions, resource_members};

impl<'a, 'db> Infer<'a, 'db> {
    /// The resource an `ext` cell of this type holds, if it holds one.
    pub(super) fn resource_cell(&self, cell: Ty<'db>) -> Option<Ty<'db>> {
        match cell.as_builtin(self.db) {
            Some((Builtin::Ext, &[inner]))
                if !resource_members(self.db, self.program, inner).is_empty() =>
            {
                Some(inner)
            }
            _ => None,
        }
    }

    /// `r.name(args)`, or `r.name` without arguments, on a resource
    /// binding `r`. A consume function of the resource's form is called
    /// on the resource itself: the call takes the lock, runs the function
    /// and ends the binding (§23.3.4). `use` with a closure is the one
    /// access function (§23.3.2). Anything else is an error: a borrowing
    /// call goes through `use`, and `use()`, `update`, `swap` and `empty`
    /// would move the resource.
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
        } else if name.text(db) == "use" && matches!(args, Some(([_], None))) {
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
