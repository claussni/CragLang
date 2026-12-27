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

//! Which signal handlers are registered where (Specification §11.3).
//!
//! The runtime calls a registered handler, and gives up what it captured
//! only after it, on its own account: no statement of the code shows it. So
//! this says where a handler's function value is needed, and `check_exits`
//! that the counts agree with it once all passes have run.

use std::collections::HashMap;

use crate::ir::{Intrinsic, Local, MirBody, Operand, Rvalue, Statement, Terminator};
use crate::liveness::{Leaving, LocalSet, holds};

/// The signal handlers registered at each point of a body, by the locals of
/// their function values: those of `SignalOn` until `SignalReset` or, where a
/// trap or a rerun landed, `Unwound` ends the handlers since a mark.
pub(crate) struct Handlers {
    /// At the start and at the end of each block.
    starts: Vec<LocalSet>,
    pub(crate) ends: Vec<LocalSet>,
    /// Those there were where each mark was taken.
    marks: HashMap<Local, LocalSet>,
}

impl Handlers {
    pub(crate) fn of(body: &MirBody<'_>) -> Handlers {
        let n = body.blocks.len();
        let mut handlers = Handlers {
            starts: vec![LocalSet::new(); n],
            ends: vec![LocalSet::new(); n],
            marks: HashMap::new(),
        };
        let mut statements = body.blocks.iter().flat_map(|block| &block.statements);
        if !statements.any(|s| registers(s).is_some()) {
            return handlers;
        }
        loop {
            let mut changed = false;
            for (b, block) in body.blocks.iter().enumerate() {
                let mut set = handlers.starts[b].clone();
                for statement in &block.statements {
                    if let Statement::Assign(mark, Rvalue::Intrinsic(Intrinsic::SignalMark, _)) =
                        statement
                    {
                        changed |= grow(handlers.marks.entry(*mark).or_default(), &set);
                    }
                    handlers.after(statement, &mut set);
                }
                for s in block.terminator.successors() {
                    changed |= grow(&mut handlers.starts[s.index()], &set);
                }
                handlers.ends[b] = set;
            }
            if !changed {
                return handlers;
            }
        }
    }

    /// Calls `f` with each handler where it is registered, and those there
    /// before it.
    pub(crate) fn each_registered(&self, body: &MirBody<'_>, mut f: impl FnMut(Local, &LocalSet)) {
        for (block, start) in body.blocks.iter().zip(&self.starts) {
            let mut set = start.clone();
            for statement in &block.statements {
                if let Some(handler) = registers(statement) {
                    f(handler, &set);
                }
                self.after(statement, &mut set);
            }
        }
    }

    /// Makes those registered before a statement those after it.
    fn after(&self, statement: &Statement<'_>, set: &mut LocalSet) {
        set.extend(registers(statement));
        if let Statement::Assign(
            _,
            Rvalue::Intrinsic(Intrinsic::SignalReset | Intrinsic::Unwound { .. }, args),
        ) = statement
            && let Some(Operand::Local(mark)) = args.first()
        {
            let left = self.marks.get(mark);
            set.retain(|l| left.is_some_and(|left| left.contains(l)));
        }
    }
}

/// Adds `more` to a set; whether it had not all of it.
fn grow(set: &mut LocalSet, more: &LocalSet) -> bool {
    let before = set.len();
    set.extend(more);
    set.len() != before
}

/// The function value a statement registers as a signal handler, if it
/// does.
pub(crate) fn registers(statement: &Statement<'_>) -> Option<Local> {
    match statement {
        Statement::Assign(_, Rvalue::Intrinsic(Intrinsic::SignalOn, args)) => match args.first() {
            Some(Operand::Local(l)) => Some(*l),
            _ => None,
        },
        _ => None,
    }
}

/// Checks a body with its reference counts for what the runtime relies on
/// where code is left (`crag_runtime`'s `leave`), whichever passes made it:
///
/// - Where a trap or a rerun lands, nothing that runs other code comes
///   before `Unwound`, which gives up what was left.
/// - What dies there, or right before a trap or a throw, is left
///   (`Statement::Leave`), not released, and nothing is left elsewhere.
/// - A registered signal handler and what it captured are not released, and
///   no handler is registered where the frame goes.
///
/// Gives what is wrong first.
pub(crate) fn check_exits(body: &MirBody<'_>) -> Result<(), String> {
    let leaving = Leaving::of(body);
    // Where the code would be about to leave if it released nothing.
    let quiet = Leaving::but_for_releases(body);
    let handlers = Handlers::of(body);
    let holds = holds(body);
    for (b, block) in body.blocks.iter().enumerate() {
        for landing in block.terminator.landings() {
            if !leaving.start[landing.index()] {
                let landing = landing.0;
                return Err(format!("bb{landing} runs code before it unwinds"));
            }
        }
        let frame_goes = matches!(
            block.terminator,
            Terminator::Return(_) | Terminator::TailCall { .. } | Terminator::TailCallValue { .. }
        );
        if frame_goes && !handlers.ends[b].is_empty() {
            return Err(format!("bb{b} returns with signal handlers registered"));
        }
        // Whether the code is about to leave after each statement.
        let mut after = vec![false; block.statements.len()];
        let mut at = quiet.end(&block.terminator);
        for (statement, after) in block.statements.iter().zip(&mut after).rev() {
            *after = at;
            at = quiet.before(statement, at);
        }
        let mut set = handlers.starts[b].clone();
        for (statement, after) in block.statements.iter().zip(after) {
            match statement {
                Statement::Release(l) | Statement::Reclaim { local: l, .. } => {
                    if after {
                        return Err(format!("bb{b} releases _{} where it leaves", l.0));
                    }
                    if set.iter().any(|h| h == l || holds[h.index()].contains(l)) {
                        return Err(format!("bb{b} releases _{} of a signal handler", l.0));
                    }
                }
                Statement::Leave(l) if !after => {
                    return Err(format!("bb{b} leaves _{} where it goes on", l.0));
                }
                _ => {}
            }
            handlers.after(statement, &mut set);
        }
    }
    Ok(())
}
