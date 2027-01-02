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

//! What a scope holds until its end (Specification §13.1): the bindings whose
//! value may have a dispose handler to run, and the signal handlers, each at
//! the place of its `on`. Every way out of the scope ends them in the reverse
//! order, by statements that no pass moves; a trap or a cancellation gives them
//! up in the same order, which the numbers of their locals say
//! (`Statement::Leave`). Any other binding goes after its last use.

use super::*;
use crate::liveness::LocalSet;

impl<'a, 'db> MirBuilder<'a, 'db> {
    /// Holds a binding that has its value until the scope around it ends.
    pub(super) fn hold(&mut self, binding: BindingId) {
        let local = self.binding(binding);
        self.hold_local(local);
    }

    pub(super) fn hold_local(&mut self, local: Local) {
        let decl = &self.locals[local.index()];
        if decl.counted && !self.harmless(local) {
            self.scope.push(Held::Binding(local));
        }
    }

    /// Whether giving up the value of a local runs no dispose handler, by its
    /// type or as a function value that is known to capture nothing that has
    /// one.
    fn harmless(&self, local: Local) -> bool {
        let (db, program) = (self.db, self.program);
        let ty = self.locals[local.index()].ty;
        if !crag_types::may_dispose(db, program, ty) {
            return true;
        }
        let variable = |(b, _): (BindingId, _)| self.body.binding(b).kind == BindingKind::Var;
        if !ty.is_fn(db) || self.locals[local.index()].binding.is_some_and(variable) {
            return false;
        }
        let harmless = |op: &Operand<'db>| match op {
            Operand::Local(l) => self.harmless(*l),
            Operand::Const(_) => true,
        };
        let statements = self.blocks.iter().flat_map(|block| &block.0);
        let mut made = statements.filter_map(|s| match s {
            Statement::Assign(dst, rvalue) if *dst == local => Some(rvalue),
            _ => None,
        });
        let from = match (made.next(), made.next()) {
            (
                Some(Rvalue::Use(op) | Rvalue::Convert(op) | Rvalue::FnValue { env: op, .. }),
                None,
            ) => std::slice::from_ref(op),
            (Some(Rvalue::Closure { captures, .. }), None) => captures,
            _ => return false,
        };
        from.iter().all(harmless)
    }

    /// Holds the bindings of a pattern that matched.
    pub(super) fn hold_pattern(&mut self, pat: PatId) {
        let mut bindings = Vec::new();
        self.body.pat_bindings(pat, &mut bindings);
        self.hold_all(bindings);
    }

    /// Holds bindings in the order in which they got their values.
    pub(super) fn hold_all(&mut self, bindings: Vec<BindingId>) {
        let mut locals: Vec<Local> = bindings.into_iter().map(|b| self.binding(b)).collect();
        locals.sort_unstable();
        locals.dedup();
        for local in locals {
            self.hold_local(local);
        }
    }

    /// Ends the scope that holds what `scope` has from `start` on. What went
    /// to `Dest::Return` ended it on its way out.
    pub(super) fn end_scope(&mut self, start: usize, dest: Dest) {
        if !matches!(dest, Dest::Return) {
            self.end_held(start);
        }
        self.scope.truncate(start);
    }

    /// The code of a way out that ends what `scope` has from `start` on, the
    /// last first. A signal handler goes with its function value.
    pub(super) fn end_held(&mut self, start: usize) {
        let unit = Ty::unit(self.db);
        for k in (start..self.scope.len()).rev() {
            match self.scope[k].clone() {
                Held::Binding(local) => self.push(Statement::End(local)),
                Held::Handler(handler) => {
                    let reset = Rvalue::Intrinsic(Intrinsic::SignalReset, handler.into());
                    self.assign(unit, reset);
                }
            }
        }
    }

    /// Keeps what the scopes hold until here, on a way that never gets to their
    /// ends: into a trap, which gives it up, or round an endless loop.
    pub(super) fn keep_held(&mut self) {
        for k in (0..self.scope.len()).rev() {
            if let Held::Binding(local) = self.scope[k] {
                self.push(Statement::End(local));
            }
        }
    }

    /// Where the code of an expression starts that is evaluated next.
    pub(super) fn code_start(&self) -> CodeStart {
        CodeStart {
            block: self.current,
            statement: self.blocks[self.current.index()].0.len(),
            new_blocks: self.blocks.len(),
        }
    }

    /// The statements built since.
    fn statements_since(&self, start: CodeStart) -> impl Iterator<Item = &Statement<'db>> {
        let first = &self.blocks[start.block.index()].0[start.statement..];
        let others = &self.blocks[start.new_blocks..];
        first.iter().chain(others.iter().flat_map(|b| &b.0))
    }

    /// The ends of blocks built since.
    fn terminators_since(&self, start: CodeStart) -> impl Iterator<Item = &Terminator<'db>> {
        let first = &self.blocks[start.block.index()];
        let others = &self.blocks[start.new_blocks..];
        let blocks = std::iter::once(first).chain(others);
        blocks.filter_map(|b| b.1.as_ref())
    }

    /// Whether the code built since uses a local. That a way out of the scope
    /// ends it is no use.
    fn used_since(&self, start: CodeStart, local: Local) -> bool {
        let mut statements = self.statements_since(start);
        let mut terminators = self.terminators_since(start);
        statements.any(|s| {
            !matches!(s, Statement::Step { .. } | Statement::End(_))
                && s.clone().locals_mut().iter().any(|l| **l == local)
        }) || terminators.any(|t| t.clone().locals_mut().iter().any(|l| **l == local))
    }

    /// The locals whose values go into the operands, as they are or as a part,
    /// by the code built since.
    fn given_since(&self, start: CodeStart, operands: &[Operand<'db>]) -> LocalSet {
        let mut given = LocalSet::new();
        let mut pending: Vec<&Operand<'db>> = operands.iter().collect();
        while let Some(op) = pending.pop() {
            let Operand::Local(local) = op else {
                continue;
            };
            if !given.insert(*local) {
                continue;
            }
            let mut statements = self.statements_since(start).peekable();
            while let Some(statement) = statements.next() {
                let Statement::Assign(dst, rvalue) = statement else {
                    continue;
                };
                if dst != local {
                    continue;
                }
                match rvalue {
                    Rvalue::Use(op) | Rvalue::Convert(op) | Rvalue::FnValue { env: op, .. } => {
                        pending.push(op)
                    }
                    Rvalue::Closure { captures: ops, .. } | Rvalue::List(ops) => {
                        pending.extend(ops)
                    }
                    Rvalue::Record { fields, .. } => {
                        pending.extend(fields.iter().map(|(_, op)| op))
                    }
                    Rvalue::Map(entries) => {
                        pending.extend(entries.iter().flat_map(|(k, v)| [k, v]))
                    }
                    // The value of a variable that lives in a cell (`ref_get`).
                    Rvalue::Intrinsic(Intrinsic::RefValue, _) => {
                        if let Some(Statement::Assign(_, Rvalue::Intrinsic(_, cell))) =
                            statements.peek()
                        {
                            pending.extend(cell.iter().filter(|cell| self.is_variable(cell)));
                        }
                    }
                    _ => {}
                }
            }
        }
        given
    }

    /// Whether an operand is the local of a `var`.
    fn is_variable(&self, op: &Operand<'db>) -> bool {
        let Operand::Local(local) = op else {
            return false;
        };
        let binding = self.locals[local.index()].binding;
        binding.is_some_and(|(b, _)| self.body.binding(b).kind == BindingKind::Var)
    }

    /// Lets the old value of a variable go where the value of `new` replaces it
    /// (§13.1): not with its last use in that code, so what the code does comes
    /// first. Only in `v = f(v, …)` does the variable let go of its value before
    /// the call, so that an update finds it held once (§13.4).
    pub(super) fn drop_replaced(&mut self, var: Local, binding: BindingId, new: ExprId) {
        let decl = &self.locals[var.index()];
        if !decl.counted || !crag_types::may_dispose(self.db, self.program, decl.ty) {
            return;
        }
        if !self.calls_with(new, binding) {
            self.push(Statement::End(var));
        }
    }

    /// Whether an expression is a call that a binding is itself an argument of:
    /// of a function, or the receiver of one (UFCS). The receiver is none where a
    /// field of it holds the function (§6.3), nor in an update, which reads at most
    /// some of its fields; there it doesn't matter either where nothing can tell
    /// (`updates_unseen`).
    fn calls_with(&self, expr: ExprId, binding: BindingId) -> bool {
        let passes_receiver = match self.types.callee(expr) {
            _ if self.is_optional(expr) => return false,
            Some(
                Callee::Function(_) | Callee::Instance(_) | Callee::Slot(_) | Callee::Dispatch(_),
            ) => true,
            Some(Callee::Value) => false,
            Some(Callee::Update(ty)) => return self.updates_unseen(expr, self.subst(*ty), binding),
            Some(Callee::Construct(_) | Callee::Refine(_)) | None => return false,
        };
        let is_it = |e: &ExprId| matches!(self.body.expr(*e), Expr::Name { local: Some(l), .. } if *l == binding);
        let (receiver, args, fields) = match self.body.expr(expr) {
            Expr::Call { args, fields, .. } | Expr::TypedCall { args, fields, .. } => {
                (None, args.as_slice(), fields.as_deref())
            }
            Expr::MethodCall {
                receiver,
                args,
                fields,
                ..
            } => (Some(receiver), args.as_slice(), fields.as_deref()),
            Expr::Field { receiver, .. } => (Some(receiver), &[][..], None),
            _ => return false,
        };
        let named = |f: &FieldArg<'db>| matches!(f, FieldArg::Field { value, .. } if is_it(value));
        let receiver = receiver.filter(|_| passes_receiver);
        receiver.into_iter().chain(args).any(is_it) || fields.into_iter().flatten().any(named)
    }

    /// Whether an expression updates the record of type `ty` in a binding where no
    /// dispose handler can tell when the old one goes: neither it nor a field that
    /// gets a new value may have one. Then it goes with its last use, so that a
    /// field's value that the update transforms is held once (§13.4).
    fn updates_unseen(&self, expr: ExprId, ty: Ty<'db>, binding: BindingId) -> bool {
        let (db, program) = (self.db, self.program);
        let Expr::MethodCall {
            receiver,
            fields: Some(fields),
            ..
        } = self.body.expr(expr)
        else {
            return false;
        };
        let all = fields_of(db, program, ty).unwrap_or_default();
        let quiet = |f: &FieldArg<'db>| match f {
            FieldArg::Field { path, .. } => all
                .iter()
                .any(|(n, t)| Some(n) == path.first() && !crag_types::may_dispose(db, program, *t)),
            FieldArg::Spread(_) => false,
        };
        matches!(self.body.expr(*receiver), Expr::Name { local: Some(l), .. } if *l == binding)
            && crag_types::dispose_handler(db, program, ty).is_none()
            && fields.iter().all(quiet)
    }

    /// Whether a call whose value the code gives ends its scopes before it
    /// starts (§5.6.3): not in an `atomic` block, nor where a trap handler or a
    /// signal handler of the code is active or something waits for a trap handler
    /// to be done. Nor in a closure written as the one of an update or an access
    /// (`is_access_closure`), where the specification doesn't say whether a call is
    /// in tail position: that is open, and decided only here. One that is passed by
    /// name ends its scopes first, as any closure.
    fn in_tail_position(&self) -> bool {
        let handler = |held: &Held<'db>| matches!(held, Held::Handler(_));
        self.atomic.is_empty()
            && self.catches.is_empty()
            && !self.access_closure
            && !self.trap_handler_holds
            && !self.scope.iter().any(handler)
    }

    /// Where the code starts of a call whose value this code gives, if it is in
    /// tail position.
    pub(super) fn tail_start(&self) -> Option<CodeStart> {
        self.in_tail_position().then(|| self.code_start())
    }

    /// A call whose arguments are there, made by `call`, which gives its value
    /// of type `ty`, or may leave by a tail call when told that the scopes ended.
    /// One in tail position, whose code starts at `start`, ends the scopes first,
    /// the last value before the others (§5.6.3 rule 1, §13.1). What it passes,
    /// `given`, goes along: the operands have references of their own.
    ///
    /// A call that only reads a value with a dispose handler is an ordinary one,
    /// as that value stays until it returns, unless the function calls itself
    /// (`recursive`). Then all others that the scopes hold stay too. Whether those
    /// that the call doesn't use should go before it is open in the specification,
    /// and decided only here, where `only_read` gives none. So is whether a value
    /// that an argument's own call takes, as `v` in `f(xs.append(v))`, is passed or
    /// only read: `given_since` doesn't look into calls, so it counts as read.
    pub(super) fn last_call(
        &mut self,
        start: Option<CodeStart>,
        given: &[Operand<'db>],
        recursive: bool,
        ty: Ty<'db>,
        call: impl Fn(&mut Self, bool) -> Operand<'db>,
    ) -> Operand<'db> {
        let Some(start) = start else {
            return call(self, false);
        };
        let asked = match recursive {
            true => Some(Vec::new()),
            false => self.only_read(start, given),
        };
        let Some(asked) = asked else {
            return call(self, false);
        };
        let stays = (!asked.is_empty()).then(|| self.new_block());
        let int = self.int();
        for local in asked {
            let asks = Rvalue::Intrinsic(Intrinsic::Disposes, vec![Operand::Local(local)]);
            let disposes = self.assign(int, asks);
            let quiet = self.is_zero(disposes);
            let next = self.new_block();
            self.terminate(Terminator::Branch {
                cond: quiet,
                then: next,
                otherwise: stays.expect("something is asked"),
            });
            self.switch_to(next);
        }
        self.end_held(0);
        let scope = std::mem::take(&mut self.scope);
        let op = call(self, true);
        self.finish_dest(op, ty, Dest::Return);
        self.scope = scope;
        match stays {
            Some(stays) => {
                self.switch_to(stays);
                call(self, false)
            }
            None => self.unit(),
        }
    }

    /// Of the values with a dispose handler that the scopes hold, those that the
    /// code since `start` uses, but doesn't pass: none where one has a handler for
    /// sure, or else the function values that may hold one, which say so
    /// themselves when the code runs.
    fn only_read(&self, start: CodeStart, given: &[Operand<'db>]) -> Option<Vec<Local>> {
        let given = self.given_since(start, given);
        let mut asked = Vec::new();
        for held in &self.scope {
            let Held::Binding(local) = held else {
                continue;
            };
            // The code of a closure uses its environment by what it read out of it
            // at its start, and a local function by its own name too.
            let env = self.env_parts.as_ref().filter(|(env, _)| env == local);
            let own = self.own.filter(|_| env.is_some());
            if own.is_some_and(|own| given.contains(&own)) {
                continue;
            }
            let parts = env.map_or(std::slice::from_ref(local), |(_, parts)| parts);
            for &part in parts.iter().chain(&own) {
                if given.contains(&part) || self.harmless(part) || !self.used_since(start, part) {
                    continue;
                }
                if !self.locals[part.index()].ty.is_fn(self.db) {
                    return None;
                }
                asked.push(part);
            }
        }
        Some(asked)
    }

    /// Whether the code calls itself directly: its function, or as a local
    /// function its own name.
    pub(super) fn calls_itself(&self, target: &CallTarget<'db>) -> bool {
        let (db, own) = (self.db, self.own);
        match target {
            CallTarget::Code(func) => {
                let body = |key: InstanceKey<'db>| (*key.owner(db), *key.entry(db));
                self.instance.entry(db) == &Entry::Body && body(*func) == body(self.instance)
            }
            CallTarget::Value(callee) => own.is_some_and(|own| *callee == Operand::Local(own)),
        }
    }

    /// A call with its arguments, whose result has the type `ty`: in tail
    /// position, where its code starts at `start`, a tail call, unless the value
    /// must be converted or stays until the call returns.
    pub(super) fn call_target(
        &mut self,
        target: CallTarget<'db>,
        args: Vec<Operand<'db>>,
        ty: Ty<'db>,
        site: ExprId,
        start: Option<CodeStart>,
    ) -> Operand<'db> {
        let recursive = self.calls_itself(&target);
        let mut given = args.clone();
        if let CallTarget::Value(callee) = &target {
            given.push(callee.clone());
        }
        let jumps = ty == self.result;
        if let Some((call, cell)) = &self.consuming
            && *call == site
        {
            let released = Rvalue::Intrinsic(Intrinsic::ExtReleased, vec![cell.clone()]);
            self.assign(Ty::unit(self.db), released);
        }
        self.last_call(start, &given, recursive, ty, |b, ended| {
            let args = args.clone();
            if jumps && ended {
                b.terminate(match target.clone() {
                    CallTarget::Code(func) => Terminator::TailCall { func, args, site },
                    CallTarget::Value(callee) => Terminator::TailCallValue { callee, args, site },
                });
                return b.unit();
            }
            let dst = b.temp(ty);
            let after = b.new_block();
            b.terminate(match target.clone() {
                CallTarget::Code(func) => Terminator::Call {
                    func,
                    args,
                    dst,
                    target: after,
                    site,
                    unwind: None,
                    catch: None,
                },
                CallTarget::Value(callee) => Terminator::CallValue {
                    callee,
                    args,
                    dst,
                    target: after,
                    site,
                    unwind: None,
                    catch: None,
                },
            });
            b.switch_to(after);
            Operand::Local(dst)
        })
    }
}
