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

    /// What the scopes hold that a tail call does not take along, if it may end
    /// the frame before its callee's (§5.6.3): nothing with a dispose handler
    /// may go before the callee is through. What goes along, the callee's
    /// parameters hold as long, and must give up in the order the scopes would:
    /// the callee ends its first parameter last, the function value called
    /// before that. The order among this code's own parameters is not fixed.
    /// Of the rest, all are function values or the environment, which say
    /// themselves whether they hold such a value.
    pub(super) fn held_on(
        &self,
        callee: Option<&Operand<'db>>,
        args: &[Operand<'db>],
    ) -> Option<Vec<Local>> {
        let given: Vec<Option<Local>> = callee
            .into_iter()
            .chain(args)
            .map(|op| self.given_binding(op))
            .collect();
        let at = |local: Local| given.iter().position(|g| *g == Some(local));
        let mut rest = Vec::new();
        let mut params = None;
        let mut last = None;
        for held in &self.scope {
            let Held::Binding(local) = held else {
                return None;
            };
            let env = self.env_parts.as_ref().filter(|(env, _)| env == local);
            let own = self.own.filter(|_| env.is_some()).and_then(at);
            let place = match (at(*local).or(own), env) {
                (Some(at), _) => at,
                // It goes along when all goes that it was made of.
                (None, Some((_, parts))) => {
                    let mut parts = parts.iter().filter(|&&l| !self.harmless(l));
                    if !parts.all(|&l| at(l).is_some()) {
                        rest.push(*local);
                    }
                    continue;
                }
                (None, None) if self.locals[local.index()].ty.is_fn(self.db) => {
                    rest.push(*local);
                    continue;
                }
                (None, None) => return None,
            };
            if local.index() < self.params {
                params = params.max(Some(place));
            } else if Some(place) <= last.max(params) {
                return None;
            } else {
                last = Some(place);
            }
        }
        Some(rest)
    }

    /// Ends the code with a tail call where none of `held` may run a dispose
    /// handler as it goes: always, or the code goes on where one may.
    pub(super) fn leave_by(&mut self, tail_call: Terminator<'db>, held: Vec<Local>) -> bool {
        let always = held.is_empty();
        let stays = self.new_block();
        let int = self.int();
        for local in held {
            let asks = Rvalue::Intrinsic(Intrinsic::Disposes, vec![Operand::Local(local)]);
            let disposes = self.assign(int, asks);
            let quiet = self.is_zero(disposes);
            let next = self.new_block();
            self.terminate(Terminator::Branch {
                cond: quiet,
                then: next,
                otherwise: stays,
            });
            self.switch_to(next);
        }
        self.terminate(tail_call);
        if !always {
            self.switch_to(stays);
        }
        always
    }

    /// The local whose value an operand has, through the conversions right
    /// before.
    fn given_binding(&self, op: &Operand<'db>) -> Option<Local> {
        let Operand::Local(mut local) = *op else {
            return None;
        };
        for statement in self.blocks[self.current.index()].0.iter().rev() {
            if let Statement::Assign(
                dst,
                Rvalue::Use(Operand::Local(from)) | Rvalue::Convert(Operand::Local(from)),
            ) = statement
                && *dst == local
            {
                local = *from;
            }
        }
        Some(local)
    }
}
