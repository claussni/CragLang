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

//! What a body's calls and interpolations call once the errors that
//! functions leave to inference are known. While bodies are inferred, a
//! function that fills a slot or writes a part counts by its written type,
//! because its errors may depend on the body. Here each instance is asked
//! for again: a function that may give more than the form says does not
//! fit (§4), so another one may serve, or none.

use super::*;
use crate::generic::{Instance, Written, written_show};

/// A call's name, the functions it refers to and its arguments.
type Called<'db> = (Name<'db>, Vec<ItemId<'db>>, Vec<Arg<'db>>);

impl<'a, 'db> Infer<'a, 'db> {
    pub(super) fn settle(&mut self) {
        self.settled = true;
        for i in 0..self.callees.len() {
            let (id, callee) = self.callees[i].clone();
            match callee {
                Callee::Instance(instance) => match self.settled_instance(&instance) {
                    Ok(settled) => self.callees[i].1 = Callee::Instance(settled),
                    Err(fit) => self.unsettled(i, fit),
                },
                Callee::Dispatch(mut dispatch) => {
                    let mut failed = None;
                    for arm in &mut dispatch.arms {
                        if let Callee::Instance(instance) = &arm.callee {
                            match self.settled_instance(instance) {
                                Ok(settled) => arm.callee = Callee::Instance(settled),
                                Err(fit) => failed = Some(fit),
                            }
                        }
                    }
                    match failed {
                        None => self.callees[i].1 = Callee::Dispatch(dispatch),
                        Some(fit) => self.unsettled(i, fit),
                    }
                }
                Callee::Construct(ty) if !self.has_error(id) => {
                    self.fit_built(id, ty, false);
                }
                _ => {}
            }
        }
        // A closure may be typed twice, the second time with its parameters.
        let mut interpolated = std::mem::take(&mut self.interpolated);
        while let Some((id, ty)) = interpolated.pop() {
            interpolated.retain(|(e, _)| *e != id);
            self.write(id, ty);
        }
    }

    fn settled_instance(&self, instance: &Instance<'db>) -> Result<Instance<'db>, FitError<'db>> {
        let (function, args) = (instance.function, &instance.args);
        instantiate(self.db, self.program, function, args, self.call_site())
    }

    fn has_error(&self, id: ExprId) -> bool {
        self.lower.errors.iter().any(|e| e.site == Site::Expr(id))
    }

    /// An interpolation is a call of `show` on the value (§19.11).
    fn write(&mut self, id: ExprId, ty: Ty<'db>) {
        let (db, program) = (self.db, self.program);
        if ty.is_error(db) {
            return;
        }
        match written_show(db, program, ty, self.call_site()) {
            Written::By(show) => self.shows.push((id, show)),
            Written::Walked => {}
            Written::Unfit => {
                let name = Name::new(db, "show".to_string());
                let functions = match module_scope(db, program, self.module).resolve(name) {
                    Some(Resolution::Value { functions, .. }) => functions.clone(),
                    _ => Vec::new(),
                };
                let text = self.builtin(Builtin::Str);
                let before = self.lower.errors.len();
                self.call_again(id, name, &functions, &[Arg::Receiver(id, ty)], text);
                if self.lower.errors.len() == before {
                    let args = vec![ty];
                    self.error(Site::Expr(id), ErrorKind::NoMatch { name, args });
                }
            }
        }
    }

    /// The callee at `i` does not fit after all. A call is resolved again
    /// with the types its arguments have, and what it gives must be what
    /// the body took it to give.
    fn unsettled(&mut self, i: usize, fit: FitError<'db>) {
        let id = self.callees[i].0;
        let (Some((name, functions, args)), Some(given)) =
            (self.called(id), self.exprs[id.index()])
        else {
            self.error(Site::Expr(id), ErrorKind::Unfit(fit));
            return;
        };
        if self.candidates(&functions).len() == 1 {
            self.error(Site::Expr(id), ErrorKind::Unfit(fit));
        } else if let Some(callee) = self.call_again(id, name, &functions, &args, given) {
            self.callees[i].1 = callee;
        }
    }

    /// The name, the functions and the typed arguments of a call whose
    /// arguments are all positional.
    fn called(&self, id: ExprId) -> Option<Called<'db>> {
        let typed = |e: &ExprId| Some(Arg::Typed(*e, self.exprs[e.index()]?));
        let (name, functions, args) = match self.body.expr(id) {
            Expr::Call {
                callee,
                args,
                fields: None,
            } => match self.body.expr(*callee) {
                Expr::Name {
                    name,
                    local: None,
                    item: Some(Resolution::Value { functions, .. }),
                } => (name, functions, args.clone()),
                _ => return None,
            },
            Expr::MethodCall {
                receiver,
                name,
                functions,
                args,
                fields: None,
                optional: false,
            } => {
                let args = std::iter::once(receiver).chain(args).copied().collect();
                (name, functions, args)
            }
            Expr::Field {
                receiver,
                name,
                functions,
                optional: false,
            } => (name, functions, vec![*receiver]),
            _ => return None,
        };
        let args = args.iter().map(typed).collect::<Option<Vec<_>>>()?;
        Some((*name, functions.clone(), args))
    }

    /// Resolves a call among `functions`, which must give what `given`
    /// takes. None when it doesn't, which is reported.
    fn call_again(
        &mut self,
        id: ExprId,
        name: Name<'db>,
        functions: &[ItemId<'db>],
        args: &[Arg<'db>],
        given: Ty<'db>,
    ) -> Option<Callee<'db>> {
        let candidates = self.candidates(functions);
        let selection = self.select(&candidates, args, &[], false, None, Some(given), None);
        let (callee, found) = match selection {
            Selection::One(k) => {
                let (callee, _, found) = self.arm(id, &candidates[k], args, &[], false, None)?;
                (callee, found)
            }
            Selection::Several(several) => {
                let candidates = several.iter().map(|&k| candidates[k].function).collect();
                self.error(Site::Expr(id), ErrorKind::Ambiguous { name, candidates });
                return None;
            }
            Selection::NoneViable => {
                let calls = self.callees.len();
                let lifted = self.lift(
                    id,
                    None,
                    name,
                    &candidates,
                    args,
                    None,
                    &[],
                    false,
                    None,
                    Some(given),
                    None,
                );
                let callee = self.callees.drain(calls..).next();
                match (lifted, callee.map(|(_, c)| c)) {
                    (Some(found), Some(callee)) => (callee, found),
                    (Some(_), None) => return None,
                    (None, _) => {
                        let args = args
                            .iter()
                            .filter_map(|a| match *a {
                                Arg::Typed(_, t) | Arg::Receiver(_, t) => Some(t),
                                Arg::Pending(_) => None,
                            })
                            .collect();
                        self.error(Site::Expr(id), ErrorKind::NoMatch { name, args });
                        return None;
                    }
                }
            }
        };
        if found.is_error(self.db) {
            return None;
        }
        self.expect(Site::Expr(id), found, given);
        self.fits(found, given).then_some(callee)
    }
}
