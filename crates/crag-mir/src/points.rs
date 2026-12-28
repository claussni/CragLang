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

//! Where code can be left, and what its frame owns there.
//!
//! A trap or a cancellation gives up one reference for each counted local that
//! is alive where the code is left (Specification §8.3.1, §10.4, §13.3). So
//! each such local must own exactly one there. `Points` says which statements
//! are such places, for the passes that move references between locals, and
//! `check_references` counts along all paths of a finished body.

use crag_db::Db;
use crag_hir::Program;

use crate::ir::{Block, Local, MirBody, Rvalue, Statement, Terminator};
use crate::liveness::{Lent, LocalSet, borrows, named_liveness, statement_uses};

/// Which statements of a body can leave it.
pub(crate) struct Points {
    /// The collections made by `Rvalue::updates` that may hold a value with a
    /// dispose handler.
    disposes: Vec<bool>,
}

impl Points {
    pub(crate) fn of(db: &dyn Db, program: Program, body: &MirBody<'_>) -> Points {
        let mut disposes = vec![false; body.locals.len()];
        for statement in body.blocks.iter().flat_map(|block| &block.statements) {
            if let Statement::Assign(dst, rvalue) = statement {
                let ty = body.locals[dst.index()].ty;
                disposes[dst.index()] |=
                    rvalue.updates(db, ty) && crag_types::may_dispose(db, program, ty);
            }
        }
        Points { disposes }
    }

    /// Whether the statement updates a collection in a way that may run the
    /// dispose handler of a value it held.
    pub(crate) fn drops(&self, statement: &Statement<'_>) -> bool {
        match statement {
            Statement::Assign(dst, rvalue) => {
                let collects = matches!(
                    rvalue,
                    Rvalue::List(_) | Rvalue::Map(_) | Rvalue::Intrinsic(..)
                );
                collects && self.disposes[dst.index()]
            }
            _ => false,
        }
    }

    /// Whether the code can be left in the statement. A drop does not trap,
    /// but a cancellation that waited for a dispose handler takes effect there
    /// (§10.4), and a transaction's rerun may start in one. Every release
    /// counts, whatever its local holds: it also runs the handlers of what the
    /// runtime freed on its own account before. So does every operation of
    /// the runtime that does more than compute, whether or not it waits.
    pub(crate) fn leaves(&self, statement: &Statement<'_>) -> bool {
        match statement {
            Statement::Release(_) | Statement::Reclaim { .. } | Statement::Poll => true,
            Statement::Assign(_, Rvalue::Intrinsic(op, _)) if !op.is_pure() => true,
            Statement::Assign(..) => self.drops(statement),
            Statement::Retain(_)
            | Statement::Leave(_)
            | Statement::End(_)
            | Statement::Outlive(_)
            | Statement::Outlived(_)
            | Statement::Step { .. } => false,
        }
    }
}

/// How many references each counted local owns; none where that depends on
/// the path taken.
type Counts = Vec<Option<i32>>;

/// Checks a body with its reference counts, whichever passes made it: where
/// the code can be left, each counted local that is alive after owns one
/// reference, and every other none. So no two of them share one, and none is
/// lost.
///
/// It follows the counts that MIR states, and so does not see
///
/// - what code generation makes of them: the words of a value, the references
///   that a lowered statement holds in between, and what the stack maps list.
///   `crag_backend` checks the entry of a function; the rest only tests do;
/// - locals that are not counted, because `elide_rc` or the caller lends them
///   their value, and those that a closure on the side stack or a signal
///   handler borrows: that the lender outlives them is not checked here;
/// - whether an operation of the runtime takes and gives the references that
///   `Intrinsic::consumes` and `borrows` say;
/// - a local whose count differs between the paths to a point.
///
/// Gives what is wrong first.
pub(crate) fn check_references<'db>(
    points: &Points,
    body: &MirBody<'db>,
    lent: &Lent<'db>,
) -> Result<(), String> {
    let live = named_liveness(body, lent.clone());
    let counted = |l: Local| body.locals[l.index()].counted;
    let mut starts: Vec<Option<Counts>> = vec![None; body.blocks.len()];
    let entry = |l: usize| i32::from(l < body.params && counted(Local(l as u32)));
    starts[0] = Some((0..body.locals.len()).map(|l| Some(entry(l))).collect());
    let mut open = vec![0];
    while let Some(b) = open.pop() {
        let block = &body.blocks[b];
        let mut counts = starts[b].clone().expect("a block that is reached");
        let after = alive_after(
            body,
            block,
            &live.live_out[b],
            |set| {
                set.extend(live.terminator_uses(body, b).all());
            },
            &live.holds,
        );
        for (k, statement) in block.statements.iter().enumerate() {
            let at = || format!("statement {k} of bb{b}");
            let uses = statement_uses(body, &live.holds, statement);
            take(&mut counts, &uses.consumed).map_err(|l| spent(l, &at()))?;
            match statement {
                Statement::Retain(l) if counted(*l) => add(&mut counts, *l),
                Statement::Reclaim { token, kept, .. } => {
                    kept.iter().for_each(|&(_, l)| add(&mut counts, l));
                    token.iter().for_each(|&l| add(&mut counts, l));
                }
                Statement::Assign(dst, rvalue) if counted(*dst) => {
                    if counts[dst.index()].is_some_and(|n| n != 0) {
                        return Err(format!("_{} is lost at {}", dst.0, at()));
                    }
                    counts[dst.index()] = Some(i32::from(!borrows(rvalue)));
                }
                _ => {}
            }
            if points.leaves(statement) {
                owned(&counts, &after[k], uses.def).map_err(|e| format!("{e} at {}", at()))?;
            }
        }
        let at = format!("the end of bb{b}");
        let uses = live.terminator_uses(body, b);
        take(&mut counts, &uses.consumed).map_err(|l| spent(l, &at))?;
        let result = match &block.terminator {
            Terminator::Call { dst, .. } | Terminator::CallValue { dst, .. } => Some(*dst),
            _ => None,
        };
        let successors = block.terminator.successors();
        if result.is_some()
            || successors.is_empty()
            || matches!(block.terminator, Terminator::Deliver { .. })
        {
            let mut alive = live.live_out[b].clone();
            alive.extend(&uses.borrowed);
            owned(&counts, &alive, result).map_err(|e| format!("{e} at {at}"))?;
        }
        for (k, next) in successors.into_iter().enumerate() {
            let mut counts = counts.clone();
            // The handlers of a call get no result.
            if let Some(dst) = result
                && k == 0
                && counted(dst)
            {
                counts[dst.index()] = Some(1);
            }
            let start = &mut starts[next.index()];
            let joined = match &*start {
                None => counts,
                Some(before) => {
                    let both = before.iter().zip(counts);
                    both.map(|(&a, b)| a.filter(|_| a == b)).collect()
                }
            };
            if start.as_ref() != Some(&joined) {
                *start = Some(joined);
                open.push(next.index());
            }
        }
    }
    Ok(())
}

/// The counted locals alive after each statement of a block.
fn alive_after(
    body: &MirBody<'_>,
    block: &Block<'_>,
    out: &LocalSet,
    end: impl FnOnce(&mut LocalSet),
    holds: &[LocalSet],
) -> Vec<LocalSet> {
    let mut set = out.clone();
    end(&mut set);
    let mut after = Vec::with_capacity(block.statements.len());
    for statement in block.statements.iter().rev() {
        after.push(set.clone());
        let uses = statement_uses(body, holds, statement);
        if let Some(def) = uses.def {
            set.remove(&def);
        }
        set.extend(uses.all());
    }
    after.reverse();
    after
}

fn add(counts: &mut Counts, local: Local) {
    let count = &mut counts[local.index()];
    *count = count.map(|n| n + 1);
}

/// Takes a reference from each of the locals; the first that has none.
fn take(counts: &mut Counts, locals: &[Local]) -> Result<(), Local> {
    for &local in locals {
        let count = &mut counts[local.index()];
        *count = count.map(|n| n - 1);
        if count.is_some_and(|n| n < 0) {
            return Err(local);
        }
    }
    Ok(())
}

fn spent(local: Local, at: &str) -> String {
    format!("_{} gives up a reference it does not own at {at}", local.0)
}

/// Whether each local owns a reference if it is alive, and none if not. The
/// `result` of what is left is not there yet.
fn owned(counts: &Counts, alive: &LocalSet, result: Option<Local>) -> Result<(), String> {
    for (l, count) in counts.iter().enumerate() {
        let local = Local(l as u32);
        let due = i32::from(alive.contains(&local));
        if let Some(n) = *count
            && n != due
            && Some(local) != result
        {
            return Err(format!("_{l} owns {n} references instead of {due}"));
        }
    }
    Ok(())
}
