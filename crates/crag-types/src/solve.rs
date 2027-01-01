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

//! How declarations that need each other are solved (Implementation Plan
//! §11.5.2, §11.5.7).
//!
//! The bodies say what they ask for: each is inferred once with nothing known
//! of the others, and again when more is. Of the graph this gives, a component
//! that asks for no other is solved first, and then what asks for it, which
//! reads only its solution. So nothing that a function seemed to have for a
//! while reaches another, and the answer for a declaration is the same
//! whichever others are solved beside it.
//!
//! A component is solved in rounds, each inferring the bodies with what the
//! round before found. Errors, effects and escapes start empty, and a success
//! type that is not written starts unknown (§3.13.2). What is unknown decides
//! nothing: a call with an argument whose type is not known is left open while
//! several functions may take it.
//!
//! An argument's errors may still grow, and a call then mean another function
//! than at first. What the first one gave must go, but every member of a circle
//! reads it back from the others. So the rounds begin again with nothing,
//! each call held to the functions it came to mean, until the bodies choose
//! those by themselves.
//!
//! The rounds end without a limit on their number. What the members are found
//! to have depends only on what the round before found, so the rounds settle,
//! or come back to where they were, or find new types for ever, which must be
//! nested ever deeper: there are finitely many declarations. The second happens
//! only where what a call means contradicts itself. From there on what is found
//! is kept, and a type that still changes depends on itself. So does one that
//! gets deeper more often than there are expressions and functions to make it so.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use crag_db::Db;
use crag_hir::{BindingKind, ExprId, ItemId, ItemKind, Program, hir_body};

use crate::def::signature;
use crate::effect::EffectSet;
use crate::escape::EscapeLevel;
use crate::generic::{bounds, slots};
use crate::group::{
    GroupMember, Stage, body_owner, circle, component, error_members, is_inferred, own_solution,
    reaches, success_members,
};
use crate::infer::{Part, infer_in_group};
use crate::relate::join;
use crate::result::{Callee, InferenceResult};
use crate::ty::{Ty, TyKind};

/// The functions that each call and each function used as a value means.
type Choices<'db> = HashMap<ExprId, Vec<ItemId<'db>>>;

/// Declarations while they are solved together: what the last round found, and
/// the one way for the inference of a body to ask for others.
pub struct Solving<'db> {
    db: &'db dyn Db,
    program: Program,
    members: Vec<GroupMember<'db>>,
    index: HashMap<ItemId<'db>, usize>,
    /// Whether a member's solution is final.
    done: Vec<bool>,
    asked: RefCell<Vec<usize>>,
    /// Whether a member was asked for a type that is not known yet.
    unknown: Cell<bool>,
    /// Those asked for that are no members, though their groups are open.
    outside: RefCell<Vec<ItemId<'db>>>,
    /// The functions and values whose types were asked for, each with the
    /// expression that needs it.
    results: RefCell<Vec<(ItemId<'db>, Option<ExprId>)>>,
    /// The expression being inferred.
    at: Cell<Option<ExprId>>,
    /// The functions that the calls of some members are held to.
    held: Option<HashMap<usize, Choices<'db>>>,
    /// The member being inferred.
    body: usize,
}

/// What a body uses, with the part of a type that runs, and where.
pub(crate) type AskedAt<'db> = (ItemId<'db>, Option<Part<'db>>, Option<ExprId>);

impl<'db> Solving<'db> {
    /// What is known of a declaration: so far of a member, and all of
    /// another. None for one whose group is open, which must become a member.
    pub(crate) fn known(&self, item: ItemId<'db>) -> Option<&GroupMember<'db>> {
        if let Some(&i) = self.index.get(&item) {
            let mut asked = self.asked.borrow_mut();
            if !asked.contains(&i) {
                asked.push(i);
            }
            return Some(&self.members[i]);
        }
        let found = own_solution(self.db, self.program, item);
        let found = found.iter().find(|m| m.function == item);
        if found.is_none() {
            self.outside.borrow_mut().push(item);
        }
        found
    }

    /// The type of a function's success or of a value, if it is known.
    pub(crate) fn success(&self, item: ItemId<'db>) -> Option<Ty<'db>> {
        self.compares(item);
        let success = self.known(item)?.success;
        if success.is_none() && self.waits_for(item) {
            self.unknown.set(true);
        }
        success
    }

    /// Whether the type of a member may still be found.
    pub(crate) fn waits_for(&self, item: ItemId<'db>) -> bool {
        let at = self.index.get(&item);
        at.is_some_and(|&i| !self.done[i] && self.members[i].success.is_none())
    }

    /// The functions that `call` is held to, if its body is: none where no
    /// function was found for it, so that what it gives is not known.
    pub(crate) fn held(&self, call: ExprId) -> Option<&[ItemId<'db>]> {
        let held = self.held.as_ref()?.get(&self.body);
        let held = held.and_then(|h| h.get(&call));
        if held.is_none() {
            self.unknown.set(true);
        }
        Some(held.map_or(&[], Vec::as_slice))
    }

    /// Notes that inference needs the result of `item`, written or not.
    pub(crate) fn compares(&self, item: ItemId<'db>) {
        self.results.borrow_mut().push((item, self.at.get()));
    }

    /// What was asked for its result, for the uses of the body.
    pub(crate) fn asked_results(&self) -> Vec<AskedAt<'db>> {
        let results = self.results.borrow();
        results.iter().map(|&(item, at)| (item, None, at)).collect()
    }

    /// Says which expression what is asked from here on is for, and gives
    /// the one before.
    pub(crate) fn asks_for(&self, at: Option<ExprId>) -> Option<ExprId> {
        self.at.replace(at)
    }
}

/// Solves declarations together. The error is those they ask for whose groups
/// are open, which must be solved with them.
pub(crate) fn solve<'db>(
    db: &'db dyn Db,
    program: Program,
    group: &[ItemId<'db>],
) -> Result<Vec<GroupMember<'db>>, Vec<ItemId<'db>>> {
    Solver::new(db, program, group).run()
}

/// What the inference of one member's body found.
struct Found<'db> {
    member: GroupMember<'db>,
    asked: Vec<usize>,
    inferred: InferenceResult<'db>,
}

/// What a round leaves of a member for the next one.
type State<'db> = (Option<Ty<'db>>, Ty<'db>, EffectSet, Vec<EscapeLevel>);

fn state<'db>(member: &GroupMember<'db>) -> State<'db> {
    let escapes = member.escapes.clone();
    (member.success, member.errors, member.effects, escapes)
}

struct Solver<'db> {
    solving: Solving<'db>,
    /// What is known of each member before its body is inferred.
    start: Vec<GroupMember<'db>>,
    /// What each body gives when nothing is known of the members that are not
    /// done, until that is used.
    first: Vec<Option<Found<'db>>>,
    /// What each body asked for then, and in later rounds if it asked for more.
    asks: Vec<Vec<usize>>,
    /// Whether that is out of date, as more members are done.
    stale: Vec<bool>,
    depths: HashMap<Ty<'db>, usize>,
}

/// The rounds of one component: its members, and for each what its body gave
/// the last time.
struct Rounds<'db> {
    members: Vec<usize>,
    found: Vec<Found<'db>>,
    /// The states the members have been in since the rounds last began.
    seen: HashSet<Vec<State<'db>>>,
    /// Whether they came back to one, so that what is found is kept.
    keeps: bool,
    /// Whether a type of a member never stops changing.
    unsettled: Vec<bool>,
    /// How deep the types of each member have been, and how often that grew
    /// while the bodies used nothing that they had not used before.
    deepest: Vec<(usize, usize)>,
    /// What the bodies have used since the rounds last began: a member, the
    /// place in its body and the function.
    used: HashSet<(usize, Option<ExprId>, ItemId<'db>)>,
    /// How deep the types of the functions that the bodies may mean are.
    asked_depth: Option<usize>,
}

impl<'db> Rounds<'db> {
    /// The rounds begin again, with the unsettled types still without one.
    fn begin(&mut self) {
        self.seen.clear();
        self.used.clear();
        self.deepest.fill((0, 0));
    }
}

impl<'db> Solver<'db> {
    fn new(db: &'db dyn Db, program: Program, group: &[ItemId<'db>]) -> Solver<'db> {
        let start = group.iter().map(|&function| GroupMember {
            function,
            success: written(db, program, function),
            errors: Ty::never(db),
            effects: EffectSet::NONE,
            escapes: match function.kind(db) {
                ItemKind::Function => {
                    vec![EscapeLevel::Local; signature(db, program, function).params.len()]
                }
                _ => Vec::new(),
            },
            uses: Vec::new(),
            calls: Vec::new(),
        });
        let start: Vec<GroupMember<'db>> = start.collect();
        Solver {
            solving: Solving {
                db,
                program,
                members: start.clone(),
                index: group.iter().copied().zip(0..).collect(),
                done: vec![false; group.len()],
                asked: RefCell::default(),
                unknown: Cell::default(),
                outside: RefCell::default(),
                results: RefCell::default(),
                at: Cell::default(),
                held: None,
                body: 0,
            },
            first: group.iter().map(|_| None).collect(),
            asks: vec![Vec::new(); group.len()],
            stale: vec![true; group.len()],
            depths: HashMap::new(),
            start,
        }
    }

    fn run(mut self) -> Result<Vec<GroupMember<'db>>, Vec<ItemId<'db>>> {
        let all: Vec<usize> = (0..self.start.len()).collect();
        self.ask(&all)?;
        while let Some(root) = self.solving.done.iter().position(|done| !done) {
            let waiting = |i: usize| {
                let asked = self.asks[i].iter().copied();
                asked.filter(|&j| !self.solving.done[j])
            };
            let mut members = component(root, true, waiting);
            members.sort_unstable();
            let recursive = members.iter().any(|&i| waiting(i).next().is_some());
            let stale: Vec<usize> = members.iter().copied().filter(|&i| self.stale[i]).collect();
            if !stale.is_empty() {
                self.ask(&stale)?;
                continue;
            }
            let found = self.found(&members)?;
            let solved = match recursive {
                true => self.rounds(&members, found)?,
                false => Some(found.into_iter().map(|f| f.member).collect()),
            };
            let Some(solved) = solved else { continue };
            for (&i, member) in members.iter().zip(solved) {
                self.solving.members[i] = member;
                self.solving.done[i] = true;
            }
            for (asked, stale) in self.asks.iter().zip(&mut self.stale) {
                *stale |= asked.iter().any(|j| members.contains(j));
            }
        }
        Ok(self.solving.members)
    }

    /// Infers the bodies of some members anew, for what they ask for.
    fn ask(&mut self, members: &[usize]) -> Result<(), Vec<ItemId<'db>>> {
        for (&i, found) in members.iter().zip(self.infer(members)?) {
            self.asks[i].clone_from(&found.asked);
            self.stale[i] = false;
            self.first[i] = Some(found);
        }
        Ok(())
    }

    /// What `ask` found for some members.
    fn found(&mut self, members: &[usize]) -> Result<Vec<Found<'db>>, Vec<ItemId<'db>>> {
        let found: Option<Vec<Found<'db>>> =
            members.iter().map(|&i| self.first[i].take()).collect();
        match found {
            Some(found) => Ok(found),
            None => self.infer(members),
        }
    }

    /// Infers the bodies of some members with what is known. The error is what
    /// they ask for whose groups are open.
    fn infer(&mut self, members: &[usize]) -> Result<Vec<Found<'db>>, Vec<ItemId<'db>>> {
        let found = members.iter().map(|&i| self.infer_one(i)).collect();
        let outside = self.solving.outside.take();
        match outside.is_empty() {
            true => Ok(found),
            false => Err(outside),
        }
    }

    fn infer_one(&mut self, i: usize) -> Found<'db> {
        let solving = &mut self.solving;
        let (db, program) = (solving.db, solving.program);
        solving.asked.take();
        solving.unknown.take();
        solving.results.take();
        solving.at.take();
        solving.body = i;
        let solving = &*solving;
        let mut member = self.start[i].clone();
        let owner = body_owner(db, member.function);
        let (inferred, uses) = {
            let _stage = Stage::Solving.enter();
            infer_in_group(db, program, owner, solving)
        };
        // What only runs is asked for too, so that a circle through it is
        // solved as one.
        for used in &uses {
            if *used.item.kind(db) != ItemKind::Type || is_inferred(db, program, used.item) {
                solving.known(used.item);
            }
        }
        member.uses = uses;
        // A type is known once nothing in it waits for another.
        let known = |ty: &Ty<'db>| !(solving.unknown.get() && ty.has_error(db));
        if *member.function.kind(db) == ItemKind::Type {
            let calls = inferred.callees.iter().filter_map(|(call, by)| match by {
                Callee::Function(f) => Some((*call, *f)),
                _ => None,
            });
            member.calls = calls.collect();
        }
        if member.function.kind(db).is_value() {
            member.success = Some(bound_type(db, program, member.function, &inferred));
        } else {
            let given = inferred.result.unwrap_or(Ty::never(db));
            let errors = error_members(db, program, given).members(db).into_iter();
            let errors = errors.filter(known);
            member.errors = errors.fold(Ty::never(db), |a, e| join(db, program, a, e));
            member.effects = inferred.effects;
            let levels = inferred.escapes.params.iter().copied();
            let levels = levels.chain(std::iter::repeat(EscapeLevel::Local));
            member.escapes = levels.take(member.escapes.len()).collect();
            if member.success.is_none() {
                member.success = Some(success_members(db, program, given));
            }
        }
        member.success = member.success.filter(known);
        Found {
            member,
            asked: solving.asked.take(),
            inferred,
        }
    }

    /// Solves a component whose members ask for each other, or for themselves.
    /// None if they came to ask for others that are not done, which `asks` then
    /// has too.
    fn rounds(
        &mut self,
        members: &[usize],
        found: Vec<Found<'db>>,
    ) -> Result<Option<Vec<GroupMember<'db>>>, Vec<ItemId<'db>>> {
        let mut rounds = Rounds {
            members: members.to_vec(),
            found,
            seen: HashSet::new(),
            keeps: false,
            unsettled: vec![false; members.len()],
            deepest: vec![(0, 0); members.len()],
            used: HashSet::new(),
            asked_depth: None,
        };
        // The choices the rounds began again with, and whether the effects did
        // too since.
        let mut tried: Vec<HashMap<usize, Choices<'db>>> = Vec::new();
        let mut of_effects = true;
        // Whether a call came to mean another function since.
        let mut turned = false;
        loop {
            if self.leaves(&rounds) {
                self.solving.held = None;
                for &i in members {
                    self.solving.members[i] = self.start[i].clone();
                }
                return Ok(None);
            }
            let changed = self.take(&mut rounds);
            let again: Vec<usize> = if !changed.is_empty() {
                let asks = |k: &usize| rounds.found[*k].asked.iter().any(|j| changed.contains(j));
                (0..members.len()).filter(asks).collect()
            } else if self.solving.held.take().is_some() {
                // Whether the bodies choose the same by themselves.
                rounds.begin();
                (0..members.len()).collect()
            } else if rounds.keeps {
                break;
            } else {
                let choices = std::mem::take(&mut turned).then(|| self.choices(&rounds));
                match choices.filter(|c| !tried.contains(c)) {
                    Some(choices) => {
                        tried.push(choices.clone());
                        self.solving.held = Some(choices);
                        of_effects = false;
                        for &i in members {
                            self.solving.members[i] = self.start[i].clone();
                        }
                    }
                    // A function of a form is no choice that can be held. With
                    // the types known, its effects are found anew.
                    None if !of_effects => {
                        of_effects = true;
                        for &i in members {
                            let member = &mut self.solving.members[i];
                            member.effects = EffectSet::NONE;
                            member.escapes.clone_from(&self.start[i].escapes);
                        }
                    }
                    None => break,
                }
                rounds.begin();
                (0..members.len()).collect()
            };
            let of: Vec<usize> = again.iter().map(|&k| members[k]).collect();
            for (k, found) in again.into_iter().zip(self.infer(&of)?) {
                turned |= turns(self.solving.db, &rounds.found[k].member, &found.member);
                rounds.found[k] = found;
            }
        }
        Ok(Some(self.solution(&rounds)))
    }

    /// Whether the members of a component ask for others that are not done,
    /// which is noted for the next component.
    fn leaves(&mut self, rounds: &Rounds<'db>) -> bool {
        let mut leaves = false;
        for (&i, found) in rounds.members.iter().zip(&rounds.found) {
            let others = found.asked.iter().copied();
            let others = others.filter(|j| !self.solving.done[*j] && !rounds.members.contains(j));
            let others: Vec<usize> = others.collect();
            leaves |= !others.is_empty();
            self.asks[i].extend(others);
        }
        leaves
    }

    /// Takes over what a round found, and gives the members it changed.
    fn take(&mut self, rounds: &mut Rounds<'db>) -> Vec<usize> {
        let (db, program) = (self.solving.db, self.solving.program);
        // What a function used for the first time gives is no growth by itself.
        let places = rounds.members.iter().zip(&rounds.found);
        let places =
            places.flat_map(|(&i, f)| f.member.uses.iter().map(move |u| (i, u.at, u.item)));
        let before = rounds.used.len();
        rounds.used.extend(places);
        if rounds.used.len() > before {
            rounds.deepest.iter_mut().for_each(|(_, times)| *times = 0);
        }
        let mut allowed = None;
        let mut changed = Vec::new();
        for k in 0..rounds.members.len() {
            let i = rounds.members[k];
            let old = self.solving.members[i].clone();
            let mut new = rounds.found[k].member.clone();
            if rounds.keeps {
                new.errors = join(db, program, old.errors, new.errors);
                new.effects = old.effects.union(new.effects);
                let levels = new.escapes.iter_mut().zip(&old.escapes);
                levels.for_each(|(level, old)| *level = (*old).max(*level));
                rounds.unsettled[k] |= old.success != new.success && new.success.is_some();
            }
            let times = match rounds.unsettled[k] {
                true => 0,
                false => self.deepens(rounds, k, &new),
            };
            // The least that is allowed is two.
            if times > 2 && times > *allowed.get_or_insert_with(|| self.allowed(rounds)) {
                rounds.unsettled[k] = true;
                rounds.seen.clear();
            }
            if rounds.unsettled[k] {
                new.success = None;
            }
            if state(&new) != state(&old) {
                changed.push(i);
            }
            self.solving.members[i] = new;
        }
        let states = rounds.members.iter();
        let states = states.map(|&i| state(&self.solving.members[i])).collect();
        if !changed.is_empty() && !rounds.seen.insert(states) {
            rounds.keeps = true;
        }
        changed
    }

    /// How often the types of a member got deeper, if this is such a time, and
    /// zero if not. What a function gives that was not used before counts anew.
    fn deepens(&mut self, rounds: &mut Rounds<'db>, k: usize, member: &GroupMember<'db>) -> usize {
        let success = member.success.map_or(0, |ty| self.depth(ty));
        let depth = success.max(self.depth(member.errors));
        let (deepest, times) = &mut rounds.deepest[k];
        if depth <= *deepest {
            return 0;
        }
        *deepest = depth;
        *times += 1;
        *times
    }

    /// How often the types of a member may get deeper before they are taken for
    /// ones without end.
    ///
    /// A written type without an open place (a type parameter, a parent such as
    /// `Error`, or the `..` of a record) takes only types that are no deeper than
    /// itself. Once they are deeper than each that the bodies write, or the
    /// functions these may mean, each expression can add to them once: if one
    /// does so again, nothing is left that would stop it.
    ///
    /// That does not hold where functions tell the outermost parts of a deep type
    /// apart, as `f[T](x: E[F[T]])` or `f(x: E[F[Error]])` do, and the order of
    /// those parts ends the growth, or where functions take parts off again. A
    /// program that settles so only after more steps than this is refused.
    fn allowed(&mut self, rounds: &mut Rounds<'db>) -> usize {
        let in_bodies = rounds.found.iter().flat_map(|f| &f.inferred.types);
        let in_bodies = in_bodies.flatten().map(|&ty| self.depth(ty)).max();
        let written = in_bodies.unwrap_or(0).max(self.asked_depth(rounds));
        let mut adding = 0;
        for (&i, found) in rounds.members.iter().zip(&rounds.found) {
            let owner = body_owner(self.solving.db, self.start[i].function);
            let body = hir_body(self.solving.db, self.solving.program, owner);
            for (at, ty) in (0..).map(ExprId).zip(&found.inferred.exprs) {
                let depth = ty.map_or(0, |ty| self.depth(ty));
                if depth <= written {
                    continue;
                }
                let parts = body.children(at).into_iter();
                let parts = parts.filter_map(|part| found.inferred.expr(part));
                adding += usize::from(parts.map(|ty| self.depth(ty)).max() < Some(depth));
            }
        }
        2 * written + 2 + adding
    }

    /// How deep the types are that the functions which the bodies may mean ask
    /// for: those of their parameters, results and bounds.
    fn asked_depth(&mut self, rounds: &mut Rounds<'db>) -> usize {
        if let Some(depth) = rounds.asked_depth {
            return depth;
        }
        let (db, program) = (self.solving.db, self.solving.program);
        let members = rounds.members.iter().map(|&i| self.start[i].function);
        let reached = members.flat_map(|member| reaches(db, program, member));
        let functions: HashSet<ItemId<'db>> = reached
            .copied()
            .filter(|item| *item.kind(db) == ItemKind::Function)
            .collect();
        let mut depth = 0;
        for function in functions {
            let signature = signature(db, program, function);
            let bounds = bounds(db, program, function);
            let params = signature.params.iter().map(|p| p.ty);
            let forms = bounds.forms.iter().chain(bounds.any_of.iter().flatten());
            let types = params
                .chain(signature.result)
                .chain(bounds.types.iter().map(|(_, ty)| *ty))
                .chain(forms.flat_map(|form| form.args.iter().copied()));
            depth = types.fold(depth, |depth, ty| depth.max(self.depth(ty)));
        }
        rounds.asked_depth = Some(depth);
        depth
    }

    /// How deep types are nested in `ty`.
    fn depth(&mut self, ty: Ty<'db>) -> usize {
        if let Some(&depth) = self.depths.get(&ty) {
            return depth;
        }
        let parts = ty.parts(self.solving.db).into_iter();
        let below = parts.map(|part| self.depth(part)).max().unwrap_or(0);
        let union = matches!(ty.kind(self.solving.db), TyKind::Union(_));
        let depth = below + usize::from(!union);
        self.depths.insert(ty, depth);
        depth
    }

    /// The functions that the calls of the members mean.
    fn choices(&self, rounds: &Rounds<'db>) -> HashMap<usize, Choices<'db>> {
        let (db, program) = (self.solving.db, self.solving.program);
        let choices = rounds.members.iter().zip(&rounds.found).map(|(&i, found)| {
            let mut choices: Choices<'db> = HashMap::new();
            for (call, callee) in &found.inferred.callees {
                let meant = choices.entry(*call).or_default();
                meant_by(callee, &mut |callee| match callee {
                    Callee::Function(f) => meant.push(*f),
                    Callee::Instance(instance) => meant.push(instance.function),
                    Callee::Slot(k) => {
                        let slots = slots(db, program, found.member.function);
                        meant.push(slots[*k as usize].function);
                    }
                    _ => {}
                });
            }
            (i, choices)
        });
        choices.collect()
    }

    /// The solution of a component whose rounds are over.
    fn solution(&self, rounds: &Rounds<'db>) -> Vec<GroupMember<'db>> {
        let db = self.solving.db;
        let members = rounds.members.iter();
        let members: Vec<GroupMember<'db>> =
            members.map(|&i| self.solving.members[i].clone()).collect();
        let solved = members.iter().zip(&rounds.unsettled);
        let solved = solved.map(|(member, unsettled)| {
            let mut member = member.clone();
            let circular = circle(db, &members, member.function);
            if member.function.kind(db).is_value() && circular {
                member.success = None;
            } else if member.success.is_none() && !circular && !unsettled {
                // What only waits for a type that depends on itself has one, an
                // error.
                member.success = Some(Ty::error(db));
            }
            member
        });
        solved.collect()
    }
}

/// Whether a call means another function than before: one that the body used
/// at some place is not used there any more.
fn turns<'db>(db: &'db dyn Db, old: &GroupMember<'db>, new: &GroupMember<'db>) -> bool {
    let used: HashSet<_> = new.uses.iter().map(|u| (u.item, u.at)).collect();
    let functions = old
        .uses
        .iter()
        .filter(|u| *u.item.kind(db) == ItemKind::Function);
    functions
        .into_iter()
        .any(|u| !used.contains(&(u.item, u.at)))
}

/// Gives `each` the callees that a call dispatches to, or its own.
fn meant_by<'db>(callee: &Callee<'db>, each: &mut impl FnMut(&Callee<'db>)) {
    match callee {
        Callee::Dispatch(dispatch) => {
            for arm in &dispatch.arms {
                meant_by(&arm.callee, each);
            }
        }
        callee => each(callee),
    }
}

/// The success type that a declaration states. That of a type is never known,
/// as it gives nothing.
fn written<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Option<Ty<'db>> {
    match item.kind(db) {
        ItemKind::Type => Some(Ty::never(db)),
        kind if kind.is_value() => None,
        _ => signature(db, program, item).result,
    }
}

/// The type a module-level value has in the inferred body of its `let`.
fn bound_type<'db>(
    db: &'db dyn Db,
    program: Program,
    value: ItemId<'db>,
    inferred: &InferenceResult<'db>,
) -> Ty<'db> {
    let body = hir_body(db, program, body_owner(db, value));
    let mut bindings = body.bindings.iter().zip(&inferred.bindings);
    let found =
        bindings.find(|(b, _)| b.name == Some(*value.name(db)) && b.kind == BindingKind::Module);
    found.and_then(|(_, ty)| *ty).unwrap_or(Ty::error(db))
}
