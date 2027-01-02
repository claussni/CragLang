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

//! Lazy values, cells, refs and exts: what a read of a lazy value does,
//! how a value's cell is reached, how a ref is read and updated, and
//! atomic blocks with their handlers.

use super::*;

impl<'a, 'db> MirBuilder<'a, 'db> {
    /// The value type of a read of a lazy value, if the call is the
    /// prelude's `value` (§6.10).
    pub(super) fn lazy_read(&self, instance: &Instance<'db>) -> Option<Ty<'db>> {
        let db = self.db;
        let function = instance.function;
        if function.module(db).path(db) != PRELUDE
            || function.name(db).text(db) != "value"
            || hir_body(db, self.program, Owner::Item(function))
                .root
                .is_some()
        {
            return None;
        }
        let sig = self.instance_signature(instance);
        match sig.params.first()?.ty.as_builtin(db) {
            Some((Builtin::Lazy, &[value])) => Some(value),
            _ => None,
        }
    }

    /// `.value` of a lazy value: the value there, or the one the reader
    /// computes and stores when it is the first, or a trap like the
    /// computation's.
    pub(super) fn lazy_value(
        &mut self,
        expr: ExprId,
        lazy: Operand<'db>,
        ty: Ty<'db>,
    ) -> Operand<'db> {
        let db = self.db;
        let int = self.int();
        let status = self.assign(
            int,
            Rvalue::Intrinsic(Intrinsic::LazyGet, vec![lazy.clone()]),
        );
        let value = self.temp(ty);
        let (done, other, run, trapped, join) = (
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
        );
        let there = self.is_zero(status.clone());
        self.terminate(Terminator::Branch {
            cond: there,
            then: done,
            otherwise: other,
        });
        self.switch_to(done);
        let read = self.assign(ty, Rvalue::Intrinsic(Intrinsic::LazyValue, Vec::new()));
        self.assign_to(value, read, ty);
        self.terminate(Terminator::Jump(join));
        self.switch_to(other);
        let compute = self.assign(
            self.bool_ty,
            Rvalue::Compare {
                op: CmpOp::Eq,
                ty: Builtin::Int,
                a: status,
                b: Operand::Const(Constant::Int(1)),
            },
        );
        self.terminate(Terminator::Branch {
            cond: compute,
            then: run,
            otherwise: trapped,
        });
        self.switch_to(run);
        let code_ty = Ty::new(
            db,
            TyKind::Fn {
                params: Vec::new(),
                result: ty,
                pure: false,
            },
        );
        let code = self.assign(
            code_ty,
            Rvalue::Intrinsic(Intrinsic::LazyCode, vec![lazy.clone()]),
        );
        let computed = self.temp(ty);
        let after = self.new_block();
        self.terminate(Terminator::CallValue {
            callee: code,
            args: Vec::new(),
            dst: computed,
            target: after,
            site: expr,
            unwind: None,
            catch: None,
        });
        self.switch_to(after);
        let unit = Ty::unit(db);
        self.assign(
            unit,
            Rvalue::Intrinsic(Intrinsic::LazySet, vec![lazy, Operand::Local(computed)]),
        );
        self.assign_to(value, Operand::Local(computed), ty);
        self.terminate(Terminator::Jump(join));
        self.switch_to(trapped);
        self.deliver(Intrinsic::LazyTrap, Vec::new());
        self.terminate(Terminator::Trap {
            kind: TrapKind::Error,
            site: Some(expr),
            detail: None,
            catch: None,
        });
        self.switch_to(join);
        Operand::Local(value)
    }

    /// The access function of a ref that a call of the prelude names, if
    /// it is one (Specification §9.3).
    pub(super) fn cell_access(&self, instance: &Instance<'db>) -> Option<Access> {
        let db = self.db;
        let function = instance.function;
        if function.module(db).path(db) != PRELUDE
            || hir_body(db, self.program, Owner::Item(function))
                .root
                .is_some()
        {
            return None;
        }
        let sig = self.instance_signature(instance);
        let first = sig.params.first()?.ty;
        if !matches!(
            first.as_builtin(db),
            Some((Builtin::Ref | Builtin::Ext | Builtin::Dur, _))
        ) {
            return None;
        }
        Some(
            match (function.name(db).text(db).as_str(), sig.params.len()) {
                ("use", 1) => Access::Get,
                ("use", 2) => Access::Use,
                ("update", 2) => Access::Update,
                ("swap", 2) => Access::Swap,
                ("empty", 1) => Access::Empty,
                _ => return None,
            },
        )
    }

    /// Whether a closure is written as the one that an update or an access to an
    /// `ext` runs (§9.3, §9.6).
    pub(super) fn is_access_closure(&self, closure: ExprId) -> bool {
        let calls = (0..self.body.exprs.len()).map(|i| ExprId(i as u32));
        let mut around = calls.filter(|&call| {
            let (args, fields) = match self.body.expr(call) {
                Expr::Call { args, fields, .. }
                | Expr::TypedCall { args, fields, .. }
                | Expr::MethodCall { args, fields, .. } => (args, fields),
                _ => return false,
            };
            let named =
                |f: &FieldArg<'db>| matches!(f, FieldArg::Field { value, .. } if *value == closure);
            args.contains(&closure) || fields.iter().flatten().any(named)
        });
        let Some(callee) = around.next().and_then(|call| self.types.callee(call)) else {
            return false;
        };
        let (Callee::Function(_) | Callee::Instance(_)) = callee else {
            return false;
        };
        self.callee_instance(callee).is_some_and(|instance| {
            let on_ext = || {
                let params = self.instance_signature(&instance).params;
                let cell = params.first().and_then(|p| p.ty.as_builtin(self.db));
                matches!(cell, Some((Builtin::Ext, _)))
            };
            match self.cell_access(&instance) {
                Some(Access::Update) => true,
                Some(Access::Use) => on_ext(),
                _ => false,
            }
        })
    }

    /// The arguments of a call of an access function in the order of its
    /// parameters: the positional ones, then those passed by name, as
    /// `r.use(f: { h -> … })` (§5.6.2). None when a named argument names
    /// no parameter or a parameter is left without one.
    pub(super) fn access_args(
        &self,
        instance: &Instance<'db>,
        positional: &[ExprId],
        fields: Option<&[FieldArg<'db>]>,
    ) -> Option<Vec<ExprId>> {
        let Some(fields) = fields else {
            return Some(positional.to_vec());
        };
        let sig = self.instance_signature(instance);
        let mut ordered = positional.to_vec();
        for param in sig.params.get(positional.len()..)? {
            let value = fields.iter().find_map(|f| match f {
                FieldArg::Field { path, value }
                    if Some(path[0]) == param.name && path.len() == 1 =>
                {
                    Some(*value)
                }
                _ => None,
            })?;
            ordered.push(value);
        }
        (ordered.len() == positional.len() + fields.len()).then_some(ordered)
    }

    /// A call of an access function of a ref: the read, the update or the
    /// swap of its cell.
    pub(super) fn ref_access(
        &mut self,
        expr: ExprId,
        access: Access,
        instance: &Instance<'db>,
        positional: &[ExprId],
        tail: Option<CodeStart>,
    ) -> Operand<'db> {
        let db = self.db;
        let sig = self.instance_signature(instance);
        let cell_ty = sig.params[0].ty;
        let Some((builtin @ (Builtin::Ref | Builtin::Ext | Builtin::Dur), &[ty])) =
            cell_ty.as_builtin(db)
        else {
            return self.trap(TrapKind::Error, Some(expr));
        };
        // A `dur` access goes through the store (§21.6) once the slot
        // table of the Implementation Plan §11.11.7 wires the
        // `rt_store_*` entry points; until then it traps.
        if builtin == Builtin::Dur {
            return self.trap(TrapKind::Error, Some(expr));
        }
        if positional.len() != sig.params.len() {
            return self.trap(TrapKind::Error, Some(expr));
        }
        let cell = self.expr(positional[0]);
        let cell = Operand::Local(self.materialize(cell, cell_ty));
        if builtin == Builtin::Ext {
            return self.ext_access(expr, access, cell, ty, positional, tail);
        }
        let result = self.ty(expr);
        match access {
            Access::Get => {
                self.last_call(tail, std::slice::from_ref(&cell), false, result, |b, _| {
                    b.ref_get(cell.clone(), ty)
                })
            }
            Access::Use => {
                let f = self.expr(positional[1]);
                let f_ty = self.ty(positional[1]);
                let f = self.typed(f, f_ty);
                let Some((_, result, _)) = f_ty.as_fn(db) else {
                    return self.trap(TrapKind::Error, Some(expr));
                };
                let given = [cell.clone(), f.clone()];
                self.last_call(tail, &given, false, result, |b, _| {
                    let value = b.ref_get(cell.clone(), ty);
                    b.call_target(
                        CallTarget::Value(f.clone()),
                        vec![value],
                        result,
                        expr,
                        None,
                    )
                })
            }
            Access::Swap | Access::Empty => {
                let Some(new) = self.swapped_in(access, ty, positional) else {
                    return self.trap(TrapKind::Error, Some(expr));
                };
                let given = [cell.clone(), new.clone()];
                self.last_call(tail, &given, false, result, |b, _| {
                    let swap = Rvalue::Intrinsic(Intrinsic::RefSwap, given.to_vec());
                    let old = b.assign(ty, swap);
                    b.leave_on_conflict();
                    old
                })
            }
            Access::Update => self.ref_update(expr, cell, ty, positional[1], tail),
        }
    }

    /// What a `swap` or an `empty` places in a cell of type `ty` (§9.3).
    fn swapped_in(
        &mut self,
        access: Access,
        ty: Ty<'db>,
        positional: &[ExprId],
    ) -> Option<Operand<'db>> {
        let db = self.db;
        if access == Access::Swap {
            let new = self.expr(positional[1]);
            return Some(self.coerce(new, self.ty(positional[1]), ty));
        }
        let empty_item = prelude_item(db, self.program, "Empty");
        let empty = ty
            .members(db)
            .into_iter()
            .find(|m| matches!(m.kind(db), TyKind::Named(item, _) if Some(*item) == empty_item))?;
        Some(self.coerce(Operand::Const(Constant::Tag(empty)), empty, ty))
    }

    /// An `atomic` block (§9.5): its body runs between `TxBegin` and the
    /// commit, or the abort when its value is an error. A conflict, found
    /// by a ref operation in the body, by code the body calls or by the
    /// commit, goes to the handler: it frees what the attempt pushed on the
    /// side stack, then passes the conflict to the block around this one,
    /// or reruns the body if this is the outermost of the transaction, or
    /// else leaves this function's frame for the block of a caller.
    pub(super) fn atomic_block(&mut self, expr: ExprId, inner: ExprId) -> Operand<'db> {
        let (db, program) = (self.db, self.program);
        let ty = self.ty(expr);
        let (int, unit) = (self.int(), Ty::unit(db));
        let outer = self.atomic.last().map(|f| f.handler);
        let side_ptr = self.assign(int, Rvalue::Intrinsic(Intrinsic::SidePtr, Vec::new()));
        let side_end = self.assign(int, Rvalue::Intrinsic(Intrinsic::SideEnd, Vec::new()));
        let signal_mark = self.assign(int, Rvalue::Intrinsic(Intrinsic::SignalMark, Vec::new()));
        let depth = self.assign(int, Rvalue::Intrinsic(Intrinsic::TxBegin, Vec::new()));
        let (head, outcome, handler, join) = (
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
        );
        let value = self.temp(ty);
        self.terminate(Terminator::Jump(head));
        self.switch_to(head);
        self.atomic.push(AtomicFrame {
            handler,
            outcome,
            value,
            scope: self.scope.len(),
        });
        self.eval(inner, Dest::Value(value));
        self.terminate(Terminator::Jump(outcome));
        self.atomic.pop();

        self.switch_to(outcome);
        let errors = crag_types::error_members(db, program, ty);
        if !errors.is_never(db) {
            let (abort, commit) = (self.new_block(), self.new_block());
            let cases = errors.members(db).into_iter().map(|m| (m, abort)).collect();
            self.terminate(Terminator::Switch {
                place: Place::local(value),
                cases,
                otherwise: commit,
            });
            self.switch_to(abort);
            self.assign(unit, Rvalue::Intrinsic(Intrinsic::TxAbort, Vec::new()));
            self.drain_signals();
            self.terminate(Terminator::Jump(join));
            self.switch_to(commit);
        }
        let status = self.assign(int, Rvalue::Intrinsic(Intrinsic::TxCommit, Vec::new()));
        let committed = self.is_zero(status);
        let delivered = self.new_block();
        self.terminate(Terminator::Branch {
            cond: committed,
            then: delivered,
            otherwise: handler,
        });
        self.switch_to(delivered);
        self.drain_signals();
        self.terminate(Terminator::Jump(join));

        self.switch_to(handler);
        self.assign(
            unit,
            Rvalue::Intrinsic(Intrinsic::Unwound { trapped: false }, vec![signal_mark]),
        );
        self.assign(
            unit,
            Rvalue::Intrinsic(Intrinsic::SideReset, vec![side_ptr, side_end]),
        );
        match outer {
            Some(outer) => self.terminate(Terminator::Jump(outer)),
            None => {
                let outermost = self.assign(
                    self.bool_ty,
                    Rvalue::Compare {
                        op: CmpOp::Eq,
                        ty: Builtin::Int,
                        a: depth,
                        b: Operand::Const(Constant::Int(1)),
                    },
                );
                let (retry, throw) = (self.new_block(), self.new_block());
                self.terminate(Terminator::Branch {
                    cond: outermost,
                    then: retry,
                    otherwise: throw,
                });
                self.switch_to(retry);
                self.assign(unit, Rvalue::Intrinsic(Intrinsic::TxDiscard, Vec::new()));
                self.drain_signals();
                self.push(Statement::Poll);
                self.assign(unit, Rvalue::Intrinsic(Intrinsic::TxRetry, Vec::new()));
                self.terminate(Terminator::Jump(head));
                self.switch_to(throw);
                self.throw();
            }
        }
        self.switch_to(join);
        Operand::Local(value)
    }

    /// Emits a signal of type `ty`.
    pub(super) fn emit(&mut self, qualifier: u8, signal: Operand<'db>, ty: Ty<'db>) {
        let db = self.db;
        // Its code is the same wherever it is emitted.
        let owner = prelude_item(db, self.program, "Signal").map_or(self.owner, Owner::Item);
        let deliver = InstanceKey::new(db, owner, vec![ty], Vec::new(), Vec::new(), Entry::Deliver);
        self.deliver(Intrinsic::SignalEmit { qualifier, deliver }, vec![signal]);
    }

    /// Delivers the signals of a block and runs the dispose handlers of what
    /// it dropped, if it was the outermost.
    fn drain_signals(&mut self) {
        self.deliver(Intrinsic::SignalDrain, Vec::new());
    }

    /// An operation that may run signal handlers or trap.
    pub(super) fn deliver(&mut self, op: Intrinsic<'db>, args: Vec<Operand<'db>>) {
        let target = self.new_block();
        self.terminate(Terminator::Deliver {
            op,
            args,
            target,
            unwind: None,
            catch: None,
        });
        self.switch_to(target);
    }

    /// Leaves the attempt of the transaction for an `atomic` block of a
    /// caller.
    fn throw(&mut self) {
        let unit = Ty::unit(self.db);
        self.assign(unit, Rvalue::Intrinsic(Intrinsic::TxThrow, Vec::new()));
        self.terminate(Terminator::Trap {
            kind: TrapKind::Error,
            site: None,
            detail: None,
            catch: None,
        });
    }

    /// After a ref operation that reads a cell: when the attempt of the
    /// transaction the task runs must rerun, goes to the handler of the
    /// `atomic` block around, or leaves the frame for a caller's.
    pub(super) fn leave_on_conflict(&mut self) {
        let int = self.int();
        let flag = self.assign(int, Rvalue::Intrinsic(Intrinsic::TxConflicted, Vec::new()));
        let clear = self.is_zero(flag);
        let (go_on, conflict) = (self.new_block(), self.new_block());
        self.terminate(Terminator::Branch {
            cond: clear,
            then: go_on,
            otherwise: conflict,
        });
        self.switch_to(conflict);
        match self.atomic.last() {
            Some(frame) => {
                let handler = frame.handler;
                self.terminate(Terminator::Jump(handler));
            }
            None => self.throw(),
        }
        self.switch_to(go_on);
    }

    /// Whether an `Int` is zero, a `Bool`.
    pub(super) fn is_zero(&mut self, value: Operand<'db>) -> Operand<'db> {
        self.assign(
            self.bool_ty,
            Rvalue::Compare {
                op: CmpOp::Eq,
                ty: Builtin::Int,
                a: value,
                b: Operand::Const(Constant::Int(0)),
            },
        )
    }

    /// A call of an access function of an `ext`: its arguments are there before
    /// the task takes the lock.
    fn ext_access(
        &mut self,
        expr: ExprId,
        access: Access,
        cell: Operand<'db>,
        ty: Ty<'db>,
        positional: &[ExprId],
        tail: Option<CodeStart>,
    ) -> Operand<'db> {
        let arg = match access {
            Access::Get => None,
            Access::Use | Access::Update => {
                let f = self.expr(positional[1]);
                let f_ty = self.ty(positional[1]);
                let f = self.typed(f, f_ty);
                f_ty.as_fn(self.db).map(|(_, result, _)| (f, result))
            }
            Access::Swap | Access::Empty => {
                let new = self.swapped_in(access, ty, positional);
                new.map(|new| (new, ty))
            }
        };
        if arg.is_none() && access != Access::Get {
            return self.trap(TrapKind::Error, Some(expr));
        }
        let given: Vec<_> = std::iter::once(cell.clone())
            .chain(arg.iter().map(|(op, _)| op.clone()))
            .collect();
        self.last_call(tail, &given, false, self.ty(expr), |b, _| {
            b.ext_locked(expr, access, cell.clone(), ty, arg.clone())
        })
    }

    /// An access to an `ext` with its argument, which is the new value and its
    /// type, or a closure and its result's: that runs once, while the task holds
    /// the lock (§9.6).
    fn ext_locked(
        &mut self,
        expr: ExprId,
        access: Access,
        cell: Operand<'db>,
        ty: Ty<'db>,
        arg: Option<(Operand<'db>, Ty<'db>)>,
    ) -> Operand<'db> {
        let (db, program) = (self.db, self.program);
        let unit = Ty::unit(db);
        let call = |b: &mut Self, f: Operand<'db>, result: Ty<'db>, arg: Operand<'db>| {
            b.call_target(CallTarget::Value(f), vec![arg], result, expr, None)
        };
        self.ext_lock(&cell);
        let value = |b: &mut Self| b.ext_value(&cell, ty);
        let result = match access {
            Access::Get => value(self),
            Access::Use => {
                let (f, result) = arg.expect("a use with a closure");
                let v = value(self);
                call(self, f, result, v)
            }
            Access::Swap | Access::Empty => {
                let (new, _) = arg.expect("the value to place");
                let old = value(self);
                self.assign(
                    unit,
                    Rvalue::Intrinsic(Intrinsic::ExtStore, vec![cell.clone(), new]),
                );
                old
            }
            Access::Update => {
                let (f, result_ty) = arg.expect("an update with a closure");
                let out = self.temp(self.ty(expr));
                let v = value(self);
                let new = call(self, f, result_ty, v);
                let new = self.materialize(new, result_ty);
                let join = self.new_block();
                let errors = crag_types::error_members(db, program, result_ty);
                if !errors.is_never(db) {
                    let (failed, fits) = (self.new_block(), self.new_block());
                    let cases = errors
                        .members(db)
                        .into_iter()
                        .map(|m| (m, failed))
                        .collect();
                    self.terminate(Terminator::Switch {
                        place: Place::local(new),
                        cases,
                        otherwise: fits,
                    });
                    self.switch_to(failed);
                    self.assign_to(out, Operand::Local(new), result_ty);
                    self.terminate(Terminator::Jump(join));
                    self.switch_to(fits);
                }
                let new = self.coerce(Operand::Local(new), result_ty, ty);
                self.assign(
                    unit,
                    Rvalue::Intrinsic(Intrinsic::ExtStore, vec![cell.clone(), new]),
                );
                self.assign_to(out, self.unit(), unit);
                self.terminate(Terminator::Jump(join));
                self.switch_to(join);
                Operand::Local(out)
            }
        };
        self.ext_unlock(cell);
        result
    }

    /// Takes the lock of an `ext` cell: what follows, up to `ext_unlock`,
    /// runs once while the task holds it (§9.6).
    fn ext_lock(&mut self, cell: &Operand<'db>) {
        let unit = Ty::unit(self.db);
        self.assign(
            unit,
            Rvalue::Intrinsic(Intrinsic::ExtLock, vec![cell.clone()]),
        );
    }

    /// The value in an `ext` cell whose lock is held.
    fn ext_value(&mut self, cell: &Operand<'db>, ty: Ty<'db>) -> Operand<'db> {
        self.assign(
            ty,
            Rvalue::Intrinsic(Intrinsic::ExtValue, vec![cell.clone()]),
        )
    }

    fn ext_unlock(&mut self, cell: Operand<'db>) {
        let unit = Ty::unit(self.db);
        self.assign(unit, Rvalue::Intrinsic(Intrinsic::ExtUnlock, vec![cell]));
    }

    /// A consume call on a resource binding (§23.3.4): it takes the
    /// binding's lock, marks the resource released, so that `Dispose`
    /// never runs for it, also when the function traps (§23.2 rule 5),
    /// and calls the function on the resource. The cell is freed with its
    /// binding. The `others`, the further arguments, are computed first: a trap in
    /// one leaves the resource live, and so does one in the default of a parameter
    /// that is left out. In tail position the scopes end first, as with any call.
    pub(super) fn release(
        &mut self,
        expr: ExprId,
        binding: ExprId,
        others: &[ExprId],
        tail: Option<CodeStart>,
    ) -> Operand<'db> {
        let db = self.db;
        let cell_ty = self.ty(binding);
        let Some((Builtin::Ext, &[ty])) = cell_ty.as_builtin(db) else {
            return self.trap(TrapKind::Error, Some(expr));
        };
        let cell = self.expr(binding);
        let cell = Operand::Local(self.materialize(cell, cell_ty));
        let mut given = vec![cell.clone()];
        for &other in others {
            let other_ty = self.ty(other);
            let op = self.expr(other);
            let local = self.materialize(op, other_ty);
            self.given.insert(other, (Some(local), other_ty));
            given.push(Operand::Local(local));
        }
        let result = self.last_call(tail, &given, false, self.ty(expr), |b, _| {
            b.consume(expr, binding, cell.clone(), ty)
        });
        for other in others {
            self.given.remove(other);
        }
        result
    }

    /// The consume call itself, on what the cell holds.
    fn consume(
        &mut self,
        expr: ExprId,
        binding: ExprId,
        cell: Operand<'db>,
        ty: Ty<'db>,
    ) -> Operand<'db> {
        self.ext_lock(&cell);
        let value = self.ext_value(&cell, ty);
        let value = self.materialize(value, ty);
        let disposes = crag_types::dispose_handler(self.db, self.program, ty).is_some();
        let around = std::mem::replace(&mut self.consuming, disposes.then(|| (expr, cell.clone())));
        // The call sees the resource where the binding is written.
        self.given.insert(binding, (Some(value), ty));
        let result = self.call(expr, None);
        self.given.remove(&binding);
        self.consuming = around;
        let result_ty = self.ty(expr);
        let result = Operand::Local(self.materialize(result, result_ty));
        self.ext_unlock(cell);
        result
    }

    /// The current value of a ref cell, with a reference of its own. It is
    /// borrowed from the cell until it has one, so the cell, whose last use
    /// this may be, lives until the read ends. A value that is not counted
    /// is a copy.
    pub(super) fn ref_get(&mut self, cell: Operand<'db>, ty: Ty<'db>) -> Operand<'db> {
        let int = self.int();
        let lender = match counted(self.db, self.program, ty) {
            true => vec![cell.clone()],
            false => Vec::new(),
        };
        self.assign(int, Rvalue::Intrinsic(Intrinsic::RefRead, vec![cell]));
        self.leave_on_conflict();
        let value = self.assign(ty, Rvalue::Intrinsic(Intrinsic::RefValue, Vec::new()));
        let unit = Ty::unit(self.db);
        self.assign(unit, Rvalue::Intrinsic(Intrinsic::RefDone, lender));
        value
    }

    /// `update`: the closure runs on the value read, and its result is
    /// committed if the cell still holds that version, else it runs again.
    /// An error result ends the update and is its value (§9.3).
    fn ref_update(
        &mut self,
        expr: ExprId,
        cell: Operand<'db>,
        ty: Ty<'db>,
        closure: ExprId,
        tail: Option<CodeStart>,
    ) -> Operand<'db> {
        let db = self.db;
        if let Some((op, k)) = self.commutative(closure, ty) {
            let Some((builtin, _)) = ty.as_builtin(db) else {
                return self.trap(TrapKind::Error, Some(expr));
            };
            let given = [cell, self.expr(k)];
            return self.last_call(tail, &given, false, self.ty(expr), |b, _| {
                let apply = Intrinsic::RefApply { op, ty: builtin };
                let status = b.assign(b.int(), Rvalue::Intrinsic(apply, given.to_vec()));
                b.leave_on_conflict();
                let fits = b.is_zero(status);
                let (done, overflow) = (b.new_block(), b.new_block());
                b.terminate(Terminator::Branch {
                    cond: fits,
                    then: done,
                    otherwise: overflow,
                });
                b.switch_to(overflow);
                b.trap(TrapKind::Overflow, Some(expr));
                b.switch_to(done);
                b.unit()
            });
        }
        let f = self.expr(closure);
        let f_ty = self.ty(closure);
        let f = Operand::Local(self.materialize(f, f_ty));
        let Some((_, result_ty, _)) = f_ty.as_fn(db) else {
            return self.trap(TrapKind::Error, Some(expr));
        };
        let given = [cell.clone(), f.clone()];
        self.last_call(tail, &given, false, self.ty(expr), |b, _| {
            b.ref_rounds(expr, cell.clone(), ty, f.clone(), result_ty)
        })
    }

    /// The rounds of an update whose closure `f` gives a `result_ty`.
    fn ref_rounds(
        &mut self,
        expr: ExprId,
        cell: Operand<'db>,
        ty: Ty<'db>,
        f: Operand<'db>,
        result_ty: Ty<'db>,
    ) -> Operand<'db> {
        let (db, program) = (self.db, self.program);
        let value = self.temp(self.ty(expr));
        let (head, join) = (self.new_block(), self.new_block());
        self.terminate(Terminator::Jump(head));
        self.switch_to(head);
        let int = self.int();
        let version = self.assign(
            int,
            Rvalue::Intrinsic(Intrinsic::RefRead, vec![cell.clone()]),
        );
        self.leave_on_conflict();
        let old = self.assign(ty, Rvalue::Intrinsic(Intrinsic::RefValue, Vec::new()));
        let new = self.temp(result_ty);
        let ran = self.new_block();
        self.terminate(Terminator::CallValue {
            callee: f,
            args: vec![old],
            dst: new,
            target: ran,
            site: expr,
            unwind: None,
            catch: None,
        });
        self.switch_to(ran);
        let errors = crag_types::error_members(db, program, result_ty);
        if !errors.is_never(db) {
            let (failed, fits) = (self.new_block(), self.new_block());
            let cases = errors
                .members(db)
                .into_iter()
                .map(|m| (m, failed))
                .collect();
            self.terminate(Terminator::Switch {
                place: Place::local(new),
                cases,
                otherwise: fits,
            });
            self.switch_to(failed);
            let unit = Ty::unit(db);
            self.assign(unit, Rvalue::Intrinsic(Intrinsic::RefDone, Vec::new()));
            self.drain_signals();
            self.assign_to(value, Operand::Local(new), result_ty);
            self.terminate(Terminator::Jump(join));
            self.switch_to(fits);
        }
        let new = self.coerce(Operand::Local(new), result_ty, ty);
        let status = self.assign(
            int,
            Rvalue::Intrinsic(Intrinsic::RefCommit, vec![cell, version, new]),
        );
        self.drain_signals();
        let committed = self.assign(
            self.bool_ty,
            Rvalue::Compare {
                op: CmpOp::Eq,
                ty: Builtin::Int,
                a: status,
                b: Operand::Const(Constant::Int(0)),
            },
        );
        let (done, again) = (self.new_block(), self.new_block());
        self.terminate(Terminator::Branch {
            cond: committed,
            then: done,
            otherwise: again,
        });
        self.switch_to(again);
        self.push(Statement::Poll);
        self.terminate(Terminator::Jump(head));
        self.switch_to(done);
        self.assign_to(value, self.unit(), Ty::unit(db));
        self.terminate(Terminator::Jump(join));
        self.switch_to(join);
        Operand::Local(value)
    }
}
