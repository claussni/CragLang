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

//! Reference counts from liveness.
//!
//! What a scope holds until its end, a binding whose value may have a dispose
//! handler to run (Specification §13.1), is used there by a `Statement::End`,
//! so that every other use of it duplicates the reference. Any other value
//! goes with its last use:
//!
//! A counted local owns one reference while it is live. A use either
//! consumes that reference (an operand: the value moves into a call, a
//! record, another local, the result) or borrows it (a place, a test, an
//! operation on it). So the reference must be duplicated before every
//! consuming use but the last, given up after a last use that only
//! borrows, and given up where the value dies unused: after a definition
//! nothing reads, at the start of a function for an unused parameter, and
//! on the edges into blocks that no longer need it. A part read out of a
//! value is borrowed from it and gets a reference of its own when it lives
//! on. A closure whose environment is on the side stack borrows what it
//! captured, so a use of it, of a copy of it, or of a lazy value that it
//! computes, uses those locals too.
//! A call borrows the arguments of the parameters its callee borrows
//! (Implementation Plan §11.10.1), and a borrowed parameter is not counted.
//!
//! A signal handler is needed wherever it is registered: the runtime calls
//! it, and no statement shows that. So the function values of the handlers
//! registered at the end of a block count as borrowed by its terminator,
//! whatever that is (`registered`), and with them what they capture. No
//! pass has to keep them alive, and none can end them early.
//!
//! What dies on the way to a trap, or to where a trap or a rerun landed, is
//! not released but left (`Statement::Leave`): the runtime gives it up in
//! its turn, with what the other frames held (`Leaving`).

use std::collections::{BTreeSet, HashMap};

use crate::InstanceKey;
use crate::handlers::{Handlers, registers};
use crate::ir::{
    BlockId, ClosurePlacement, Intrinsic, Local, MirBody, Operand, Place, Rvalue, Statement,
    Terminator,
};

pub type LocalSet = BTreeSet<Local>;

/// Which parameters of each callee are borrowed, by `crate::borrows`.
pub type Lent<'db> = HashMap<InstanceKey<'db>, Vec<bool>>;

/// The counted locals live at the edges of each block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Liveness<'db> {
    /// Live on entry.
    pub live_in: Vec<LocalSet>,
    /// Live after the terminator has used its operands: what a successor
    /// needs. A call's result is not among them.
    pub live_out: Vec<LocalSet>,
    /// The locals each local's value borrows: the captures of a closure on
    /// the side stack, for it, its copies and the lazy value it computes. Those
    /// of a signal handler count too.
    pub holds: Vec<LocalSet>,
    /// The function values of the signal handlers registered at the end of
    /// each block, but for one that only leaves the code.
    pub registered: Vec<LocalSet>,
    /// The parameters the callees borrow.
    pub lent: Lent<'db>,
}

/// The locals each local borrows through the side-stack closures and the
/// signal handlers it may hold.
pub(crate) fn holds(body: &MirBody<'_>) -> Vec<LocalSet> {
    let statements = body.blocks.iter().flat_map(|block| &block.statements);
    let handlers: LocalSet = statements.filter_map(registers).collect();
    let mut holds = vec![LocalSet::new(); body.locals.len()];
    loop {
        let mut changed = false;
        for block in &body.blocks {
            for statement in &block.statements {
                let Statement::Assign(dst, rvalue) = statement else {
                    continue;
                };
                let mut add = LocalSet::new();
                match rvalue {
                    Rvalue::Closure {
                        captures,
                        placement,
                        ..
                    } if *placement == ClosurePlacement::SideStack || handlers.contains(dst) => {
                        for c in captures {
                            if let Operand::Local(l) = c {
                                add.insert(*l);
                                add.extend(holds[l.index()].iter().copied());
                            }
                        }
                    }
                    // A lazy value keeps the closure that computes it.
                    Rvalue::Intrinsic(Intrinsic::LazyNew | Intrinsic::LazyCode, args) => {
                        for o in args {
                            if let Operand::Local(src) = o {
                                add.extend(holds[src.index()].iter().copied());
                            }
                        }
                    }
                    Rvalue::Use(Operand::Local(src)) | Rvalue::Convert(Operand::Local(src)) => {
                        add.extend(holds[src.index()].iter().copied());
                    }
                    _ => {}
                }
                add.remove(dst);
                let before = holds[dst.index()].len();
                holds[dst.index()].extend(add);
                changed |= holds[dst.index()].len() != before;
            }
        }
        if !changed {
            break;
        }
    }
    holds
}

/// How a statement or terminator uses locals.
#[derive(Default)]
pub(crate) struct Uses {
    pub(crate) def: Option<Local>,
    /// One entry per consuming use.
    pub(crate) consumed: Vec<Local>,
    pub(crate) borrowed: Vec<Local>,
}

impl Uses {
    fn operand(&mut self, op: &Operand<'_>, consume: bool) {
        if let Operand::Local(l) = op {
            match consume {
                true => self.consumed.push(*l),
                false => self.borrowed.push(*l),
            }
        }
    }

    fn place(&mut self, place: &Place<'_>) {
        self.borrowed.push(place.local);
    }

    /// Only the counted locals, with those the used ones hold borrowed.
    fn counted(mut self, body: &MirBody<'_>, holds: &[LocalSet]) -> Uses {
        let held: Vec<Local> = self
            .all()
            .flat_map(|l| holds[l.index()].iter().copied())
            .collect();
        self.borrowed.extend(held);
        let counted = |l: &Local| body.locals[l.index()].counted;
        self.consumed.retain(counted);
        self.borrowed.retain(counted);
        self.def = self.def.filter(counted);
        self
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = Local> + '_ {
        self.consumed.iter().chain(&self.borrowed).copied()
    }
}

pub(crate) fn statement_uses(
    body: &MirBody<'_>,
    holds: &[LocalSet],
    statement: &Statement<'_>,
) -> Uses {
    let mut uses = Uses::default();
    match statement {
        Statement::Assign(dst, rvalue) => {
            uses.def = Some(*dst);
            match rvalue {
                Rvalue::Use(o) | Rvalue::Convert(o) | Rvalue::FnValue { env: o, .. } => {
                    uses.operand(o, true)
                }
                Rvalue::Read(p) | Rvalue::Len(p) | Rvalue::Slice { list: p, .. } => uses.place(p),
                Rvalue::Index { list: p, index: o } | Rvalue::MapGet { map: p, key: o, .. } => {
                    uses.place(p);
                    uses.operand(o, false);
                }
                Rvalue::Binary { a, b, .. }
                | Rvalue::Overflows { a, b, .. }
                | Rvalue::Compare { a, b, .. } => {
                    uses.operand(a, false);
                    uses.operand(b, false);
                }
                Rvalue::Cast { value, .. } => uses.operand(value, false),
                Rvalue::FloatOverflow(locals) => uses.borrowed.extend(locals),
                Rvalue::Record { fields, reuse, .. } => {
                    for (_, o) in fields {
                        uses.operand(o, true);
                    }
                    uses.consumed.extend(reuse);
                }
                Rvalue::List(items) => {
                    for o in items {
                        uses.operand(o, true);
                    }
                }
                Rvalue::Map(entries) => {
                    for (k, v) in entries {
                        uses.operand(k, true);
                        uses.operand(v, true);
                    }
                }
                Rvalue::Intrinsic(intrinsic, args) => {
                    for (k, o) in args.iter().enumerate() {
                        uses.operand(o, intrinsic.consumes(k));
                    }
                }
                Rvalue::Concat(parts) => {
                    for o in parts {
                        uses.operand(o, false);
                    }
                }
                Rvalue::Closure {
                    captures,
                    placement,
                    ..
                } => {
                    let consume = *placement == ClosurePlacement::Heap;
                    for o in captures {
                        uses.operand(o, consume);
                    }
                }
            }
        }
        Statement::Retain(l)
        | Statement::End(l)
        | Statement::Outlive(l)
        | Statement::Outlived(l) => uses.borrowed.push(*l),
        Statement::Release(l) | Statement::Leave(l) => uses.consumed.push(*l),
        // What it keeps already lives on with references of its own.
        Statement::Reclaim { local, token, .. } => {
            uses.consumed.push(*local);
            uses.def = *token;
        }
        Statement::Poll | Statement::Step { .. } => {}
    }
    uses.counted(body, holds)
}

/// How the terminator of block `b` uses locals, by the parts of `Liveness`
/// that do not depend on it.
fn terminator_uses<'db>(
    body: &MirBody<'db>,
    holds: &[LocalSet],
    registered: &[LocalSet],
    lent: &Lent<'db>,
    b: usize,
) -> Uses {
    let mut uses = Uses::default();
    uses.borrowed.extend(&registered[b]);
    match &body.blocks[b].terminator {
        Terminator::Branch { cond, .. } => uses.operand(cond, false),
        Terminator::Switch { place, .. } => uses.place(place),
        Terminator::Call { func, args, .. } | Terminator::TailCall { func, args, .. } => {
            let borrowed = lent.get(func).map_or(&[][..], Vec::as_slice);
            for (k, o) in args.iter().enumerate() {
                uses.operand(o, !borrowed.get(k).copied().unwrap_or(false));
            }
        }
        Terminator::CallValue { callee, args, .. }
        | Terminator::TailCallValue { callee, args, .. } => {
            uses.operand(callee, true);
            for o in args {
                uses.operand(o, true);
            }
        }
        Terminator::Deliver { op, args, .. } => {
            for (k, o) in args.iter().enumerate() {
                uses.operand(o, op.consumes(k));
            }
        }
        Terminator::Return(o) => uses.operand(o, true),
        Terminator::Jump(_) | Terminator::Trap { .. } | Terminator::Guard { .. } => {}
    }
    uses.counted(body, holds)
}

/// Whether the rvalue's result is borrowed from what it reads.
pub(crate) fn borrows(rvalue: &Rvalue<'_>) -> bool {
    matches!(
        rvalue,
        Rvalue::Read(_)
            | Rvalue::Index { .. }
            | Rvalue::MapGet { boxed: false, .. }
            | Rvalue::Intrinsic(
                Intrinsic::RefValue | Intrinsic::ExtValue | Intrinsic::LazyCode,
                _
            )
    )
}

/// What a successor needs from a block.
fn needed(live_in: &[LocalSet], terminator: &Terminator<'_>, successor: BlockId) -> LocalSet {
    let mut set = live_in[successor.index()].clone();
    if let Terminator::Call { dst, .. } | Terminator::CallValue { dst, .. } = terminator {
        set.remove(dst);
    }
    set
}

impl<'db> Liveness<'db> {
    /// How the terminator of block `b` uses locals.
    pub(crate) fn terminator_uses(&self, body: &MirBody<'db>, b: usize) -> Uses {
        terminator_uses(body, &self.holds, &self.registered, &self.lent, b)
    }
}

pub fn compute_liveness<'db>(body: &MirBody<'db>, lent: Lent<'db>) -> Liveness<'db> {
    // Code that only leaves gives up the function values too: where a trap
    // landed, not every path there has registered them. Where one is registered
    // again and other code follows, its block only starts as such code.
    let mut registered = Handlers::of(body).ends;
    let leaving = Leaving::of(body);
    for (registered, block) in registered.iter_mut().zip(&body.blocks) {
        if leaving.end(&block.terminator) {
            registered.clear();
        }
    }
    solve(body, holds(body), registered, lent)
}

/// The liveness by the locals that the code names alone, as code generation
/// sees it: what a closure on the side stack or a registered handler needs is
/// not kept alive by that. For a body that has its reference counts, whose
/// releases name what they keep.
pub(crate) fn named_liveness<'db>(body: &MirBody<'db>, lent: Lent<'db>) -> Liveness<'db> {
    let holds = vec![LocalSet::new(); body.locals.len()];
    solve(body, holds, vec![LocalSet::new(); body.blocks.len()], lent)
}

fn solve<'db>(
    body: &MirBody<'db>,
    holds: Vec<LocalSet>,
    registered: Vec<LocalSet>,
    lent: Lent<'db>,
) -> Liveness<'db> {
    let n = body.blocks.len();
    let mut live = Liveness {
        live_in: vec![LocalSet::new(); n],
        live_out: vec![LocalSet::new(); n],
        holds,
        registered,
        lent,
    };
    let terminators: Vec<Uses> = (0..n).map(|b| live.terminator_uses(body, b)).collect();
    let holds = live.holds.clone();
    loop {
        let mut changed = false;
        for b in (0..n).rev() {
            let block = &body.blocks[b];
            let mut out = LocalSet::new();
            for s in block.terminator.successors() {
                out.extend(needed(&live.live_in, &block.terminator, s));
            }
            let mut set = out.clone();
            set.extend(terminators[b].all());
            for statement in block.statements.iter().rev() {
                let uses = statement_uses(body, &holds, statement);
                if let Some(def) = uses.def {
                    set.remove(&def);
                }
                set.extend(uses.all());
            }
            if set != live.live_in[b] || out != live.live_out[b] {
                live.live_in[b] = set;
                live.live_out[b] = out;
                changed = true;
            }
        }
        if !changed {
            return live;
        }
    }
}

/// Where the code is about to leave: only statements that run no other code
/// and never trap come before the trap, the throw of a rerun, or the
/// `Unwound` where one landed.
pub(crate) struct Leaving {
    /// Whether it is at the start of each block.
    pub(crate) start: Vec<bool>,
    /// Whether releases count as code that runs nothing else, which they are
    /// not.
    releases: bool,
}

impl Leaving {
    pub(crate) fn of(body: &MirBody<'_>) -> Leaving {
        Leaving::solve(body, false)
    }

    /// Where the code would be about to leave if it released nothing.
    pub(crate) fn but_for_releases(body: &MirBody<'_>) -> Leaving {
        Leaving::solve(body, true)
    }

    fn solve(body: &MirBody<'_>, releases: bool) -> Leaving {
        let mut leaving = Leaving {
            start: vec![false; body.blocks.len()],
            releases,
        };
        loop {
            let mut changed = false;
            for (b, block) in body.blocks.iter().enumerate().rev() {
                let mut at = leaving.end(&block.terminator);
                for statement in block.statements.iter().rev() {
                    at = leaving.before(statement, at);
                }
                changed |= at != std::mem::replace(&mut leaving.start[b], at);
            }
            if !changed {
                return leaving;
            }
        }
    }

    /// Whether the code is about to leave right before a terminator.
    pub(crate) fn end(&self, terminator: &Terminator<'_>) -> bool {
        match terminator {
            Terminator::Trap { .. } => true,
            Terminator::Jump(_)
            | Terminator::Branch { .. }
            | Terminator::Switch { .. }
            | Terminator::Guard { .. } => {
                let next = terminator.successors();
                next.iter().all(|s| self.start[s.index()])
            }
            // Other code runs, or the code leaves with nothing to give up in
            // turn.
            Terminator::Call { .. }
            | Terminator::CallValue { .. }
            | Terminator::Deliver { .. }
            | Terminator::TailCall { .. }
            | Terminator::TailCallValue { .. }
            | Terminator::Return(_) => false,
        }
    }

    /// Whether the code is about to leave right before a statement, given
    /// whether it is right after.
    pub(crate) fn before(&self, statement: &Statement<'_>, after: bool) -> bool {
        match statement {
            Statement::Assign(_, Rvalue::Intrinsic(op, _)) => match op {
                Intrinsic::Unwound { .. } | Intrinsic::TxThrow => true,
                // The kind of a trap says which landing's code gives up what.
                Intrinsic::LeaveRegions | Intrinsic::TrapCaught(_) | Intrinsic::TrapGiven(_) => {
                    after
                }
                op => after && op.is_pure(),
            },
            Statement::Assign(..)
            | Statement::Retain(_)
            | Statement::Leave(_)
            | Statement::End(_)
            | Statement::Outlive(_)
            | Statement::Outlived(_)
            | Statement::Step { .. } => after,
            Statement::Release(_) | Statement::Reclaim { .. } => after && self.releases,
            Statement::Poll => false,
        }
    }
}

/// What gives up a local's last reference: `leaving` as `Leaving` says, and
/// `noted` when `Statement::Outlive` may have named the local.
fn give_up<'db>(l: Local, leaving: bool, noted: &LocalSet) -> Vec<Statement<'db>> {
    match leaving {
        true => vec![Statement::Leave(l)],
        false if noted.contains(&l) => vec![Statement::Outlived(l), Statement::Release(l)],
        false => vec![Statement::Release(l)],
    }
}

/// The signal handlers' function values, and of the locals that `disposes`
/// holds for those that live on where a handler is registered: what
/// `Statement::Outlive` names.
fn noted(body: &MirBody<'_>, live: &Liveness<'_>, disposes: &dyn Fn(Local) -> bool) -> LocalSet {
    let handlers: LocalSet = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(registers)
        .collect();
    let mut noted = LocalSet::new();
    for (b, block) in body.blocks.iter().enumerate() {
        if !block.statements.iter().any(|s| registers(s).is_some()) {
            continue;
        }
        let mut set = live.live_out[b].clone();
        set.extend(live.terminator_uses(body, b).all());
        for statement in block.statements.iter().rev() {
            if registers(statement).is_some() {
                noted.extend(
                    set.iter()
                        .filter(|&&l| !handlers.contains(&l) && disposes(l)),
                );
            }
            let uses = statement_uses(body, &live.holds, statement);
            if let Some(def) = uses.def {
                set.remove(&def);
            }
            set.extend(uses.all());
        }
    }
    noted
}

/// Whether a statement throws a rerun, which leaves the code.
fn throws(statement: &Statement<'_>) -> bool {
    matches!(
        statement,
        Statement::Assign(_, Rvalue::Intrinsic(Intrinsic::TxThrow, _))
    )
}

/// Places the reference counts. `disposes` says of a local whether giving up
/// its value may run a dispose handler.
pub fn insert_counts<'db>(
    body: &mut MirBody<'db>,
    live: &Liveness<'db>,
    disposes: &dyn Fn(Local) -> bool,
) {
    let leaving = Leaving::of(body);
    let noted = noted(body, live, disposes);
    insert_rc_ops(body, live, &leaving, &noted);
    insert_drops(body, live, &leaving, &noted);
}

/// Retains before every consuming use but the last, releases after a last
/// use that borrows, and retains a part read out of a value that lives on.
fn insert_rc_ops<'db>(
    body: &mut MirBody<'db>,
    live: &Liveness<'db>,
    leaving: &Leaving,
    noted: &LocalSet,
) {
    for b in 0..body.blocks.len() {
        let block = &body.blocks[b];
        let mut leaves = leaving.end(&block.terminator);
        let mut set = live.live_out[b].clone();
        let mut reversed = Vec::new();
        // A terminator consumes or borrows; those it borrows last die on
        // its edges, which `insert_drops` handles.
        let uses = live.terminator_uses(body, b);
        // What a successor needs after a call, the handler's path too.
        let kept = match &block.terminator {
            Terminator::Call { .. } | Terminator::CallValue { .. } => block
                .terminator
                .successors()
                .into_iter()
                .flat_map(|s| needed(&live.live_in, &block.terminator, s))
                .collect(),
            _ => set.clone(),
        };
        // A value the call also borrows lives through it, and dies after.
        let ends = block.terminator.successors().is_empty();
        for x in distinct(&uses.consumed) {
            let count = uses.consumed.iter().filter(|&&l| l == x).count();
            let retains = match kept.contains(&x) || uses.borrowed.contains(&x) {
                true => count,
                false => count - 1,
            };
            if retains < count && !ends && noted.contains(&x) {
                reversed.push(Statement::Outlived(x));
            }
            reversed.extend(std::iter::repeat_n(Statement::Retain(x), retains));
        }
        // Where the code ends, what the terminator only borrows, the signal
        // handlers that are still registered, dies before it, and before the
        // throw of a rerun, which does not return either.
        let mut last: Vec<Statement<'db>> = Vec::new();
        if ends {
            let mut dying = distinct(&uses.borrowed);
            dying.sort_unstable();
            dying.retain(|l| !uses.consumed.contains(l));
            last.extend(dying.into_iter().flat_map(|l| give_up(l, leaves, noted)));
        }
        if !block.statements.last().is_some_and(throws) {
            reversed.extend(last.drain(..).rev());
        }
        set.extend(uses.all());
        for statement in block.statements.iter().rev() {
            let uses = statement_uses(body, &live.holds, statement);
            let mut after = Vec::new();
            let mut before = Vec::new();
            if let (Statement::Assign(dst, rvalue), Some(def)) = (statement, uses.def)
                && borrows(rvalue)
                && set.contains(dst)
            {
                after.push(Statement::Retain(def));
            }
            // What was created after the handler is there already where it is
            // registered again once a trap landed.
            if let Some(handler) = registers(statement) {
                let lives_on = noted.intersection(&set).copied();
                let before = lives_on.filter(|&l| l <= handler);
                after.extend(before.map(Statement::Outlive));
            }
            // What dies here goes in the reverse order of creation (§13.1), so
            // a signal handler before what it holds.
            for x in uses.all().collect::<LocalSet>().into_iter().rev() {
                let count = uses.consumed.iter().filter(|&&l| l == x).count();
                let borrowed = uses.borrowed.contains(&x);
                let (retains, release) = if set.contains(&x) {
                    (count, false)
                } else if count > 0 && !borrowed {
                    (count - 1, false)
                } else {
                    (count, true)
                };
                before.extend(std::iter::repeat_n(Statement::Retain(x), retains));
                if release {
                    after.extend(give_up(x, leaves, noted));
                } else if retains < count && noted.contains(&x) {
                    before.push(Statement::Outlived(x));
                }
            }
            reversed.extend(after.into_iter().rev());
            match statement {
                // A step shows what holds a value: a counted local only
                // while it is live, since it may be released before.
                Statement::Step { at, locals } => reversed.push(Statement::Step {
                    at: *at,
                    locals: locals
                        .iter()
                        .copied()
                        .filter(|l| !body.locals[l.index()].counted || set.contains(l))
                        .collect(),
                }),
                Statement::End(_) => {}
                _ => reversed.push(statement.clone()),
            }
            if throws(statement) {
                reversed.extend(last.drain(..).rev());
            }
            reversed.extend(before.into_iter().rev());
            leaves = leaving.before(statement, leaves);
            if let Some(def) = uses.def {
                set.remove(&def);
            }
            set.extend(uses.all());
        }
        reversed.reverse();
        body.blocks[b].statements = reversed;
    }
}

/// Releases what dies unused: a definition no one reads, a parameter, and
/// what a block holds that a successor does not need, on that edge.
fn insert_drops<'db>(
    body: &mut MirBody<'db>,
    live: &Liveness<'db>,
    leaving: &Leaving,
    noted: &LocalSet,
) {
    let n = body.blocks.len();
    let mut incoming = vec![0usize; n];
    for block in &body.blocks {
        for s in block.terminator.successors() {
            incoming[s.index()] += 1;
        }
    }
    // Releases at the start of blocks, applied after the walk.
    let mut starts: Vec<Vec<Statement<'_>>> = vec![Vec::new(); n];
    for b in 0..n {
        let block = &body.blocks[b];
        let term_uses = live.terminator_uses(body, b);
        let mut set = live.live_out[b].clone();
        let held: LocalSet = set
            .iter()
            .copied()
            .chain(term_uses.borrowed.iter().copied())
            .collect();
        set.extend(term_uses.all());
        let mut statements = Vec::new();
        let mut leaves = leaving.end(&block.terminator);
        for statement in block.statements.iter().rev() {
            let uses = statement_uses(body, &live.holds, statement);
            if let (Statement::Assign(_, rvalue), Some(def)) = (statement, uses.def)
                && !borrows(rvalue)
                && !set.contains(&def)
            {
                statements.extend(give_up(def, leaves, &LocalSet::new()));
            }
            statements.push(statement.clone());
            leaves = leaving.before(statement, leaves);
            if let Some(def) = uses.def {
                set.remove(&def);
            }
            set.extend(uses.all());
        }
        statements.reverse();
        body.blocks[b].statements = statements;
        // The edges.
        let terminator = body.blocks[b].terminator.clone();
        let mut edges: Vec<(usize, Vec<Local>)> = Vec::new();
        for (k, s) in terminator.successors().into_iter().enumerate() {
            let dying: Vec<Local> = match &terminator {
                // What a call borrows dies after it returns, with a result
                // no one reads.
                // The handler's path, after the first, gets no result.
                Terminator::Call { dst, .. } | Terminator::CallValue { dst, .. } => {
                    let mut dying: Vec<Local> =
                        held.difference(&live.live_in[s.index()]).copied().collect();
                    let counted = body.locals[dst.index()].counted;
                    if counted && !live.live_in[s.index()].contains(dst) && k == 0 {
                        dying.push(*dst);
                    }
                    dying
                }
                _ => held.difference(&live.live_in[s.index()]).copied().collect(),
            };
            if !dying.is_empty() {
                edges.push((k, dying));
            }
        }
        for (k, dying) in edges {
            let s = body.blocks[b].terminator.successors()[k];
            let leaves = leaving.start[s.index()];
            let releases = dying.into_iter().flat_map(|l| give_up(l, leaves, noted));
            if incoming[s.index()] == 1 {
                starts[s.index()].extend(releases);
                continue;
            }
            body.blocks.push(crate::ir::Block {
                statements: releases.collect(),
                terminator: Terminator::Jump(s),
                catch: None,
                inlined: body.blocks[b].inlined,
            });
            let edge = BlockId(body.blocks.len() as u32 - 1);
            *body.blocks[b].terminator.successors_mut()[k] = edge;
        }
    }
    let unused: Vec<Statement<'_>> = (0..body.params)
        .map(|p| Local(p as u32))
        .filter(|p| body.locals[p.index()].counted && !live.live_in[0].contains(p))
        .flat_map(|p| give_up(p, leaving.start[0], noted))
        .collect();
    starts[0].splice(0..0, unused);
    for (b, start) in starts.into_iter().enumerate() {
        if !start.is_empty() {
            body.blocks[b].statements.splice(0..0, start);
        }
    }
}

fn distinct(locals: &[Local]) -> Vec<Local> {
    let mut out: Vec<Local> = Vec::new();
    for &l in locals {
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}
