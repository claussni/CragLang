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

//! What a function gives and does beyond its signature: the errors and
//! effects of its body, and its success type where none is written
//! (Implementation Plan §11.5.2).
//!
//! A call gives the callee's success type and errors, and has its effects;
//! so has a call that the language makes through a form, by a slot, a
//! derived function or an interpolation. Whether a type is `Solid` depends on
//! the effects of its conditions (§3.11), so the body of a type gives and does
//! something too. Bodies whose inference may need each other form a group: a
//! strongly connected component of the graph `reaches`, found by Tarjan's
//! algorithm.
//!
//! A group is solved in rounds. Errors and effects start empty, a success
//! type that is not written starts unknown, and each round infers the bodies
//! with what the round before found, until nothing changes (§3.13.2). Every
//! member sees the same round, so the outcome is the same in whatever order
//! the program declares them and whoever asks first.
//!
//! The graph keeps groups small, and no answer depends on it being complete.
//! While bodies are solved, they ask for one another only through `Solving`.
//! It gives what is known of a member, and the solution of any other group.
//! If that group waits for this one, both stay open, and `open_solution`
//! solves them together: it starts with the open declarations of a module and
//! takes in each open one that they ask for, until none is missing. The
//! queries for final answers are for the checks that come after, which
//! `Stage` watches.
//!
//! What a body then really uses says whether it depends on itself, not the
//! graph: `recursive_group` for the rule on written success types (§3.13.1),
//! which counts every overload whose result a call compares, and `circle` for
//! module-level values.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use crag_db::Db;
use crag_hir::{
    BindingKind, Body, Expr, ExprId, ItemId, ItemKind, ModuleId, Name, Owner, Program, Resolution,
    Stmt, StrPart, TypeRef, TypeTarget, hir_body, item_tree, module_index, module_scope,
    type_identity,
};

use crate::def::{HeaderKind, prelude_item, signature, type_header, type_parent};
use crate::derive::derived_op;
use crate::effect::{EffectSet, intrinsic_effects};
use crate::escape::{EscapeLevel, intrinsic_escapes};
use crate::generic::{bounds, form_def};
use crate::infer::{Part, Use, infer_in_group};
use crate::relate::{is_subtype, join, normalize};
use crate::resource::resource_forms;
use crate::result::{Callee, ErrorKind, InferenceResult, Site, TypeError};
use crate::ty::{Ty, TyKind};

/// The functions an expression names.
fn named<'a, 'db>(expr: &'a Expr<'db>) -> &'a [ItemId<'db>] {
    match expr {
        Expr::Name {
            local: None,
            item: Some(Resolution::Value { functions, .. }),
            ..
        }
        | Expr::MethodCall { functions, .. }
        | Expr::TypedCall { functions, .. }
        | Expr::Field { functions, .. } => functions,
        _ => &[],
    }
}

/// The functions `convert` that an expression `T(x)` may call; none of
/// another expression, or where `T` is a conditioned alias, which checks `x`
/// itself (§3.10.1).
fn converts<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
    body: &Body<'db>,
    expr: &Expr<'db>,
) -> &'db [ItemId<'db>] {
    let Expr::Call {
        callee,
        args,
        fields: None,
    } = expr
    else {
        return &[];
    };
    let callee = match body.expr(*callee) {
        Expr::TypeArgs { base, .. } => body.expr(*base),
        callee => callee,
    };
    match callee {
        Expr::Name {
            local: None,
            item: Some(Resolution::Type(ty)),
            ..
        } if args.len() == 1 && type_header(db, program, *ty).kind != HeaderKind::Refined => {
            functions_named(db, program, module, Name::new(db, "convert".to_string()))
        }
        _ => &[],
    }
}

/// The body a function or a module-level value is inferred from: that of a
/// `let` belongs to the first value it binds.
fn body_owner<'db>(db: &'db dyn Db, item: ItemId<'db>) -> Owner<'db> {
    if !item.kind(db).is_value() {
        return Owner::Item(item);
    }
    let items = &item_tree(db, *item.module(db)).items;
    let decl = items.iter().find(|i| i.id == item).map(|i| i.decl);
    let first = items
        .iter()
        .find(|i| Some(i.decl) == decl && i.id.kind(db).is_value());
    Owner::Item(first.map_or(item, |i| i.id))
}

/// The expressions of a body that inference types: all but the functions that
/// the `on` clauses of a type name.
fn inferred<'a, 'db>(body: &'a Body<'db>) -> impl Iterator<Item = &'a Expr<'db>> {
    let clauses = body.type_decl.iter().flat_map(|d| &d.handlers);
    let named: Vec<ExprId> = clauses
        .map(|c| c.handler)
        .filter(|&h| !matches!(body.expr(h), Expr::Closure { .. }))
        .collect();
    let exprs = body.exprs.iter().zip(0..);
    exprs.filter_map(move |(e, i)| (!named.contains(&ExprId(i))).then_some(e))
}

/// Whether a type has something to infer: conditions, defaults, or closures
/// as handlers.
pub(crate) fn is_inferred<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> bool {
    inferred(hir_body(db, program, Owner::Item(item)))
        .next()
        .is_some()
}

/// The types and forms that a body mentions.
fn mentions<'a, 'db>(body: &'a Body<'db>) -> impl Iterator<Item = ItemId<'db>> + 'a {
    let written = body.types.iter().filter_map(|t| match t {
        TypeRef::Named {
            target: TypeTarget::Item(item),
            ..
        } => Some(*item),
        _ => None,
    });
    written.chain(body.exprs.iter().filter_map(|e| match e {
        Expr::Name {
            item: Some(Resolution::Type(item) | Resolution::Form(item)),
            ..
        } => Some(*item),
        _ => None,
    }))
}

/// For each type and form, the types with something to infer among itself,
/// what its declaration mentions, their parts and their subtypes: those whose
/// effects may decide whether a value got through it is `Solid`. Few types
/// have any, so the walk goes back from each of them.
#[crag_db::tracked(returns(ref))]
fn bodies_in<'db>(db: &'db dyn Db, program: Program) -> HashMap<ItemId<'db>, Vec<ItemId<'db>>> {
    let mut inferred = Vec::new();
    let mut from: HashMap<ItemId<'db>, Vec<ItemId<'db>>> = HashMap::new();
    let modules = module_index(db, program).modules.values();
    for item in modules.flat_map(|&module| &item_tree(db, module).items) {
        let item = item.id;
        if !matches!(item.kind(db), ItemKind::Type | ItemKind::Form) {
            continue;
        }
        let body = hir_body(db, program, Owner::Item(item));
        for part in mentions(body) {
            from.entry(part).or_default().push(item);
        }
        let Some(decl) = &body.type_decl else {
            continue;
        };
        // A value of a type may be one of a type that spreads it, or of a
        // conditioned alias.
        if (decl.parent.is_some() || !decl.conditions.is_empty())
            && let Some(parent) = type_parent(db, program, item)
            && let TyKind::Named(parent, _) = parent.kind(db)
        {
            from.entry(item).or_default().push(*parent);
        }
        if !is_inferred(db, program, item) {
            continue;
        }
        // The first of several declarations of one type stands for all, which
        // are alike.
        let identity = type_identity(db, program, item);
        if identity == item {
            inferred.push(item);
        } else {
            from.entry(identity).or_default().push(item);
        }
    }
    let mut out: HashMap<ItemId<'db>, Vec<ItemId<'db>>> = HashMap::new();
    for ty in inferred {
        let mut seen = HashSet::new();
        let mut pending = vec![ty];
        while let Some(item) = pending.pop() {
            if seen.insert(item) {
                out.entry(item).or_default().push(ty);
                pending.extend(from.get(&item).into_iter().flatten());
            }
        }
    }
    out
}

/// The names of the functions that the bounds of a function or a type ask
/// for.
fn asked_names<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Vec<Name<'db>> {
    let b = bounds(db, program, item);
    let forms = b.forms.iter().chain(b.any_of.iter().flatten());
    let slots = forms.flat_map(|f| &form_def(db, program, f.form).slots);
    let mut names: Vec<Name<'db>> = slots.map(|slot| *slot.name(db)).collect();
    // A derived function asks for the parts' functions of its own name.
    if *item.kind(db) == ItemKind::Function && derived_op(db, program, item).is_some() {
        names.push(*item.name(db));
    }
    names
}

/// What the types of a program ask for wherever a value of them is built or
/// released, though the body there names none of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
struct TypeNeeds<'db> {
    /// The names of the functions that bounds of types ask for.
    names: Vec<Name<'db>>,
    /// The functions of resource forms that the modules of their types have.
    own: Vec<ItemId<'db>>,
    /// The functions that `on` clauses name.
    handlers: Vec<ItemId<'db>>,
}

#[crag_db::tracked(returns(ref))]
fn type_needs<'db>(db: &'db dyn Db, program: Program) -> TypeNeeds<'db> {
    let mut out = TypeNeeds::default();
    for &module in module_index(db, program).modules.values() {
        for item in &item_tree(db, module).items {
            let id = item.id;
            if *id.kind(db) != ItemKind::Type {
                continue;
            }
            if !type_header(db, program, id).params.is_empty() {
                out.names.extend(asked_names(db, program, id));
            }
            let body = hir_body(db, program, Owner::Item(id));
            let decl = &body.type_decl;
            for clause in decl.iter().flat_map(|d| &d.handlers) {
                out.handlers.extend(named(body.expr(clause.handler)));
            }
            if decl.as_ref().is_none_or(|d| d.markers.is_empty()) {
                continue;
            }
            for &form in resource_forms(db, program, id) {
                for slot in &form_def(db, program, form).slots {
                    let functions = functions_named(db, program, module, *slot.name(db));
                    out.own
                        .extend(functions.iter().filter(|f| *f.module(db) == module));
                }
            }
        }
    }
    out
}

fn functions_named<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
    name: Name<'db>,
) -> &'db [ItemId<'db>] {
    match module_scope(db, program, module).resolve(name) {
        Some(Resolution::Value { functions, .. }) => functions,
        _ => &[],
    }
}

/// The functions, module-level values and types whose types, errors or
/// effects the inference of a body may ask for: those it names, every
/// function by a name that the language or a bound may look up there, and the
/// types that a value there may hold. Which of them it does ask for depends on
/// types, which this can't. One that is missing here costs time and nothing
/// else (`open_solution`).
#[crag_db::tracked(returns(ref))]
pub fn reaches<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Vec<ItemId<'db>> {
    let mut out: Vec<ItemId<'db>> = Vec::new();
    let mut names: Vec<Name<'db>> = Vec::new();
    let body = hir_body(db, program, body_owner(db, item));
    let looks_up = |names: &mut Vec<Name<'db>>, more: &[&str]| {
        names.extend(more.iter().map(|n| Name::new(db, n.to_string())));
    };
    let types = match item.kind(db) {
        ItemKind::Type => vec![item],
        _ => mentions(body).collect(),
    };
    let bodies = bodies_in(db, program);
    for ty in types {
        out.extend(bodies.get(&ty).into_iter().flatten());
    }
    let mut infers = false;
    for expr in inferred(body) {
        infers = true;
        out.extend(
            named(expr)
                .iter()
                .filter(|f| *f.kind(db) == ItemKind::Function),
        );
        match expr {
            Expr::Name {
                local: None,
                item: Some(Resolution::Value { value: Some(v), .. }),
                ..
            } => out.push(*v),
            Expr::Str(parts) if parts.iter().any(|p| matches!(p, StrPart::Expr(_))) => {
                looks_up(&mut names, &["show"]);
            }
            Expr::Call { .. } => out.extend(
                converts(db, program, *item.module(db), body, expr)
                    .iter()
                    .filter(|f| *f.kind(db) == ItemKind::Function),
            ),
            Expr::Range { .. } => looks_up(&mut names, &["next", "compare"]),
            Expr::Block { stmts, .. } if stmts.iter().any(|s| matches!(s, Stmt::For { .. })) => {
                looks_up(&mut names, &["next", "compare", "toList", "entries"]);
            }
            _ => {}
        }
    }
    let needs = type_needs(db, program);
    // An `embed` becomes a value by a handler (§18.4.1).
    if *item.kind(db) == ItemKind::Embed {
        out.extend(&needs.handlers);
    }
    if !infers {
        return out;
    }
    names.extend(&needs.names);
    let module = *item.module(db);
    // Each function that may fill a slot asks for those of its own bounds,
    // where the slot is filled, and one of a resource form in its module too.
    let mut scopes = vec![module];
    let mut looked_up = Vec::new();
    let mut asked = 0;
    let mut own = Some(&needs.own);
    loop {
        for f in &out[asked..] {
            if *f.kind(db) == ItemKind::Function {
                names.extend(asked_names(db, program, *f));
            }
        }
        asked = out.len();
        for &scope in &scopes {
            for &name in &names {
                if looked_up.contains(&(scope, name)) {
                    continue;
                }
                looked_up.push((scope, name));
                for &f in functions_named(db, program, scope, name) {
                    if *f.kind(db) == ItemKind::Function && !out.contains(&f) {
                        out.push(f);
                    }
                }
            }
        }
        let filled = own.take_if(|own| own.iter().any(|f| names.contains(f.name(db))));
        for &f in filled.into_iter().flatten() {
            out.push(f);
            if !scopes.contains(f.module(db)) {
                scopes.push(*f.module(db));
            }
        }
        if asked == out.len() {
            break;
        }
    }
    let mut seen = HashSet::new();
    out.retain(|f| seen.insert(*f));
    out
}

/// The group of a function, a value or a type: the strongly connected component of
/// `reaches` it is in, its members in the order of the program.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Group<'db> {
    pub members: Vec<ItemId<'db>>,
}

/// Tarjan's algorithm over what is reachable from `item`, stopping at its
/// component.
#[crag_db::tracked(returns(ref))]
pub fn group_of<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> Group<'db> {
    struct Node<'db> {
        item: ItemId<'db>,
        low: usize,
        on_stack: bool,
    }
    let mut nodes = vec![Node {
        item,
        low: 0,
        on_stack: true,
    }];
    let mut index = HashMap::from([(item, 0)]);
    let mut stack = vec![0];
    // The explicit call stack: a node and how many of its edges it has
    // followed.
    let mut work = vec![(0, 0)];
    while let Some(&mut (v, ref mut next)) = work.last_mut() {
        if let Some(&to) = reaches(db, program, nodes[v].item).get(*next) {
            *next += 1;
            match index.get(&to) {
                None => {
                    let w = nodes.len();
                    index.insert(to, w);
                    nodes.push(Node {
                        item: to,
                        low: w,
                        on_stack: true,
                    });
                    stack.push(w);
                    work.push((w, 0));
                }
                Some(&w) if nodes[w].on_stack => nodes[v].low = nodes[v].low.min(w),
                Some(_) => {}
            }
            continue;
        }
        work.pop();
        if let Some(&(parent, _)) = work.last() {
            nodes[parent].low = nodes[parent].low.min(nodes[v].low);
        }
        if nodes[v].low == v {
            let at = stack.iter().position(|&w| w == v).expect("v is on it");
            let component = stack.split_off(at);
            if v == 0 {
                let members = component.into_iter().map(|w| nodes[w].item).collect();
                return Group {
                    members: in_order(db, members),
                };
            }
            for w in component {
                nodes[w].on_stack = false;
            }
        }
    }
    unreachable!("the root closes its component")
}

/// Items by their modules' paths and their places there, which no query
/// order changes.
fn in_order<'db>(db: &'db dyn Db, mut items: Vec<ItemId<'db>>) -> Vec<ItemId<'db>> {
    if items.len() > 1 {
        items.sort_by_cached_key(|item| {
            let module = *item.module(db);
            let tree = &item_tree(db, module).items;
            let place = tree.iter().position(|i| i.id == *item);
            (module.path(db).clone(), place)
        });
    }
    items
}

/// What the solution of a group says of one member.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct GroupMember<'db> {
    /// The function, the module-level value, or the type.
    pub function: ItemId<'db>,
    /// What a call gives on success, or the value's type: written, or what
    /// the body gives without its errors. None while it is not known, and in
    /// the end if it depends on itself. Never of a type, which gives nothing.
    pub success: Option<Ty<'db>>,
    pub errors: Ty<'db>,
    pub effects: EffectSet,
    /// The level of each parameter (§11.5.8).
    pub escapes: Vec<EscapeLevel>,
    /// The functions and values that the body uses, itself or through a
    /// form, and what the types it builds run.
    pub uses: Vec<Use<'db>>,
    /// The functions that the body of a type calls, by the call.
    pub calls: Vec<(ExprId, ItemId<'db>)>,
}

/// Declarations while they are solved together: what the last round found, and
/// the one way for the inference of a body to ask for others.
pub struct Solving<'db> {
    db: &'db dyn Db,
    program: Program,
    members: Vec<GroupMember<'db>>,
    index: HashMap<ItemId<'db>, usize>,
    asked: RefCell<Vec<usize>>,
    /// Whether a member was asked for a type that is not known.
    unknown: Cell<bool>,
    /// Those asked for that are no members, though their groups are open.
    outside: RefCell<Vec<ItemId<'db>>>,
    /// The functions and values whose types were asked for, each with the
    /// expression that needs it.
    results: RefCell<Vec<(ItemId<'db>, Option<ExprId>)>>,
    /// The expression being inferred.
    at: Cell<Option<ExprId>>,
}

/// What a body uses, with the part of a type that runs, and where.
pub(crate) type AskedAt<'db> = (ItemId<'db>, Option<Part<'db>>, Option<ExprId>);

impl<'db> Solving<'db> {
    /// What is known of a declaration: so far of a member, and all of
    /// another. None for one whose group is open, which must become a member.
    fn known(&self, item: ItemId<'db>) -> Option<&GroupMember<'db>> {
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
    fn success(&self, item: ItemId<'db>) -> Option<Ty<'db>> {
        self.compares(item);
        let success = self.known(item)?.success;
        if success.is_none() && self.index.contains_key(&item) {
            self.unknown.set(true);
        }
        success
    }

    /// Notes that inference needs the result of `item`, written or not.
    fn compares(&self, item: ItemId<'db>) {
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

/// What this thread computes. While bodies are solved, a query for a final
/// answer would wait for the solution it is needed for, so in a debug build
/// it panics, whether or not the answer is there already.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    /// Anything may be asked.
    Free,
    /// The checks of a body, which use solutions. They may not ask for the
    /// checks of another body.
    Checking,
    /// The inference of a body whose group is solved, which asks through
    /// `Solving`.
    Solving,
}

thread_local! {
    static STAGE: Cell<Stage> = const { Cell::new(Stage::Free) };
}

/// Sets the stage until it is dropped.
pub(crate) struct Staged(Stage);

impl Stage {
    pub(crate) fn enter(self) -> Staged {
        Staged(STAGE.replace(self))
    }

    /// Says that `query` is asked, which no later stage may do.
    pub(crate) fn asserts(self, query: &str) {
        debug_assert!(
            STAGE.get() <= self,
            "`{query}` is asked where it may wait for itself"
        );
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        STAGE.set(self.0);
    }
}

/// How many rounds a group gets to settle by itself. Errors and effects
/// that only grow do in fewer; which function a call means may depend on the
/// errors of an argument, so in a program that contradicts itself they need
/// not. From then on they are kept, and a type that still changes is one
/// that depends on itself.
fn patience(members: usize) -> usize {
    4 * members + 16
}

/// The types, errors, effects and escapes of the members of the group whose
/// first member is `root`, solved together (§11.5.2, §11.5.7). Empty when the
/// group is open: it asks for one that waits for it, or that is open itself.
/// Salsa gives the empty result to every group of a circle, whatever it
/// computed, so who asks first makes no difference.
#[crag_db::tracked(returns(ref), cycle_result = group_errors_cycle)]
pub fn group_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    root: ItemId<'db>,
) -> Vec<GroupMember<'db>> {
    let group = &group_of(db, program, root).members;
    solve(db, program, group).unwrap_or_default()
}

fn group_errors_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _root: ItemId<'db>,
) -> Vec<GroupMember<'db>> {
    Vec::new()
}

/// The open declarations of a module and those they ask for, solved together.
/// This asks only for solutions of closed groups, so nothing waits for it.
#[crag_db::tracked(returns(ref), cycle_result = open_solution_cycle)]
fn open_solution<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<GroupMember<'db>> {
    let items = item_tree(db, module).items.iter().map(|i| i.id);
    let solved = |item: &ItemId<'db>| match item.kind(db) {
        ItemKind::Function | ItemKind::Value | ItemKind::Embed => true,
        ItemKind::Type => {
            type_identity(db, program, *item) == *item && is_inferred(db, program, *item)
        }
        ItemKind::Form | ItemKind::Slot => false,
    };
    let open = |item: &ItemId<'db>| own_solution(db, program, *item).is_empty();
    let mut members: Vec<ItemId<'db>> = items.filter(solved).filter(open).collect();
    loop {
        match solve(db, program, &members) {
            Ok(solution) => return solution,
            Err(outside) => {
                for item in outside {
                    for &member in &group_of(db, program, item).members {
                        if !members.contains(&member) {
                            members.push(member);
                        }
                    }
                }
                members = in_order(db, members);
            }
        }
    }
}

fn open_solution_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _module: ModuleId,
) -> Vec<GroupMember<'db>> {
    Vec::new()
}

/// Solves declarations together. The error is those they ask for whose groups
/// are open, which must be solved with them.
fn solve<'db>(
    db: &'db dyn Db,
    program: Program,
    group: &[ItemId<'db>],
) -> Result<Vec<GroupMember<'db>>, Vec<ItemId<'db>>> {
    let never = Ty::never(db);
    let written = |item: ItemId<'db>| match item.kind(db).is_value() {
        true => None,
        false if *item.kind(db) == ItemKind::Type => Some(never),
        false => signature(db, program, item).result,
    };
    let members: Vec<GroupMember<'db>> = group
        .iter()
        .map(|&function| GroupMember {
            function,
            success: written(function),
            errors: never,
            effects: EffectSet::NONE,
            escapes: match function.kind(db) {
                ItemKind::Function => {
                    vec![EscapeLevel::Local; signature(db, program, function).params.len()]
                }
                _ => Vec::new(),
            },
            uses: Vec::new(),
            calls: Vec::new(),
        })
        .collect();
    let mut solving = Solving {
        db,
        program,
        index: group.iter().copied().zip(0..).collect(),
        members,
        asked: RefCell::default(),
        unknown: Cell::default(),
        outside: RefCell::default(),
        results: RefCell::default(),
        at: Cell::default(),
    };
    // What each body asked for the last time it was inferred.
    let mut asked: Vec<Vec<usize>> = vec![Vec::new(); group.len()];
    let mut changed = vec![true; group.len()];
    // Whose type never stops changing.
    let mut unsettled = vec![false; group.len()];
    let patience = patience(group.len());
    for round in 0.. {
        let mut next = solving.members.clone();
        for (i, member) in next.iter_mut().enumerate() {
            if round > 0 && !asked[i].iter().any(|&j| changed[j]) {
                continue;
            }
            solving.asked.take();
            solving.unknown.take();
            solving.results.take();
            solving.at.take();
            let owner = body_owner(db, member.function);
            let (inferred, uses) = {
                let _stage = Stage::Solving.enter();
                infer_in_group(db, program, owner, &solving)
            };
            // What only runs is asked for too, so that a circle through it is
            // solved as one.
            for used in &uses {
                if *used.item.kind(db) != ItemKind::Type || is_inferred(db, program, used.item) {
                    solving.known(used.item);
                }
            }
            let known = !solving.unknown.get();
            asked[i] = solving.asked.take();
            let old = member.clone();
            member.uses = uses;
            if *member.function.kind(db) == ItemKind::Type {
                let calls = inferred.callees.iter().filter_map(|(call, by)| match by {
                    Callee::Function(f) => Some((*call, *f)),
                    _ => None,
                });
                member.calls = calls.collect();
            }
            if member.function.kind(db).is_value() {
                member.success = known.then(|| bound_type(db, program, member.function, &inferred));
            } else {
                let given = inferred.result.unwrap_or(never);
                member.errors = error_members(db, program, given);
                member.effects = inferred.effects;
                let levels = inferred.escapes.params.iter().copied();
                let levels = levels.chain(std::iter::repeat(EscapeLevel::Local));
                member.escapes = levels.take(old.escapes.len()).collect();
                if written(member.function).is_none() {
                    member.success = known.then(|| success_members(db, program, given));
                }
            }
            if round > patience {
                member.errors = join(db, program, old.errors, member.errors);
                member.effects = old.effects.union(member.effects);
                let levels = member.escapes.iter_mut().zip(old.escapes);
                levels.for_each(|(level, old)| *level = old.max(*level));
                // Errors that never end growing are no type either.
                if old.success != member.success || round > 2 * patience {
                    unsettled[i] = member.success.is_some();
                    member.success = None;
                }
            }
        }
        let outside = solving.outside.take();
        if !outside.is_empty() {
            return Err(outside);
        }
        for (i, (new, old)) in next.iter().zip(&solving.members).enumerate() {
            changed[i] = (new.success, new.errors, new.effects, &new.escapes)
                != (old.success, old.errors, old.effects, &old.escapes);
        }
        solving.members = next;
        if !changed.contains(&true) || round > 3 * patience {
            break;
        }
    }
    let mut members = solving.members;
    let circular: Vec<bool> = group
        .iter()
        .map(|&item| circle(db, &members, item))
        .collect();
    // What only waits for a type that depends on itself has one, an error.
    for ((member, circular), unsettled) in members.iter_mut().zip(circular).zip(unsettled) {
        if member.function.kind(db).is_value() && circular {
            member.success = None;
        } else if member.success.is_none() && !circular && !unsettled {
            member.success = Some(Ty::error(db));
        }
    }
    Ok(members)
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

/// Whether what `item` uses leads back to it: for a value also through what
/// building a value of a type runs of its declaration (§3.10.1), and for a
/// function only through functions, since a type gives none its success type.
fn circle<'db>(db: &'db dyn Db, members: &[GroupMember<'db>], item: ItemId<'db>) -> bool {
    let through = |used: &Use<'db>| item.kind(db).is_value() || used.part.is_none();
    used_from(members, item, &through).contains(&item)
}

/// The members of a solution that `item` leads to, going `through` some of
/// what they use.
fn used_from<'db>(
    members: &[GroupMember<'db>],
    item: ItemId<'db>,
    through: &dyn Fn(&Use<'db>) -> bool,
) -> Vec<ItemId<'db>> {
    let index: HashMap<ItemId<'db>, &GroupMember<'db>> =
        members.iter().map(|m| (m.function, m)).collect();
    let mut found: Vec<(ItemId<'db>, Option<Part<'db>>)> = Vec::new();
    let mut pending = vec![(item, None)];
    while let Some((from, part)) = pending.pop() {
        let Some(member) = index.get(&from) else {
            continue;
        };
        // Of a type only the part that runs counts.
        let runs = |u: &&Use<'db>| u.within.is_none() || u.within == part;
        for used in member.uses.iter().filter(runs) {
            let to = (used.item, used.part);
            if through(used) && index.contains_key(&used.item) && !found.contains(&to) {
                found.push(to);
                pending.push(to);
            }
        }
    }
    found.into_iter().map(|(item, _)| item).collect()
}

/// The solution of the group that a function, a value or a type is in, empty
/// if that is open.
fn own_solution<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> &'db [GroupMember<'db>] {
    let root = group_of(db, program, item).members[0];
    group_errors(db, program, root)
}

/// The solution that a function, a value or a type is in, with its group or
/// with all that this one turned out to need.
fn solution<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> &'db [GroupMember<'db>] {
    Stage::Checking.asserts("solution");
    match own_solution(db, program, item) {
        [] => open_solution(db, program, *item.module(db)),
        own => own,
    }
}

fn solved<'db>(
    db: &'db dyn Db,
    program: Program,
    item: ItemId<'db>,
) -> Option<&'db GroupMember<'db>> {
    let members = solution(db, program, item).iter();
    let mut found = members.filter(|m| m.function == item);
    found.next()
}

/// The functions that a function calls, itself or through a form, and that
/// call it, itself among them if it does. None for one that is not recursive
/// (§3.13.1).
pub fn recursive_group<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> &'db Option<Vec<ItemId<'db>>> {
    Stage::Checking.asserts("recursive_group");
    recursive_members(db, program, function)
}

#[crag_db::tracked(returns(ref), cycle_result = recursive_group_cycle)]
fn recursive_members<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Vec<ItemId<'db>>> {
    let members = solution(db, program, function);
    let through =
        |used: &Use<'db>| used.part.is_none() && *used.item.kind(db) == ItemKind::Function;
    let from = |item| used_from(members, item, &through);
    let reached = from(function);
    if !reached.contains(&function) {
        return None;
    }
    let group = reached.into_iter().filter(|&f| from(f).contains(&function));
    Some(in_order(db, group.collect()))
}

fn recursive_group_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _function: ItemId<'db>,
) -> Option<Vec<ItemId<'db>>> {
    None
}

/// The members of a recursive group that state no success type.
fn missing<'db>(db: &'db dyn Db, program: Program, group: &[ItemId<'db>]) -> Vec<ItemId<'db>> {
    let states = |f: ItemId<'db>| signature(db, program, f).result.is_some();
    group.iter().copied().filter(|&f| !states(f)).collect()
}

/// Whether the missing result of a function is reported for its recursive
/// group (`recursion_errors`).
pub(crate) fn reported_for_group<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> bool {
    let group = recursive_group(db, program, function);
    group
        .as_ref()
        .is_some_and(|g| !missing(db, program, g).is_empty())
}

/// The diagnostic of each recursive group whose first member without a
/// written success type is in `module` (§3.13.1). It names the group and
/// every member missing a success type, at a call in that member which
/// links it to the group.
#[crag_db::tracked(returns(ref))]
pub fn recursion_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(ItemId<'db>, TypeError<'db>)> {
    let mut errors = Vec::new();
    for item in &item_tree(db, module).items {
        let function = item.id;
        if *function.kind(db) != ItemKind::Function
            || signature(db, program, function).result.is_some()
        {
            continue;
        }
        let Some(group) = recursive_group(db, program, function) else {
            continue;
        };
        let missing = missing(db, program, group);
        if missing.first() != Some(&function) {
            continue;
        }
        let Some(member) = solved(db, program, function) else {
            continue;
        };
        let uses = member.uses.iter().filter(|u| group.contains(&u.item));
        let link = uses.filter_map(|u| u.at).min_by_key(|at| at.index());
        let body = hir_body(db, program, Owner::Item(function));
        let Some(call) = link.or(body.root) else {
            continue;
        };
        let kind = ErrorKind::RecursiveGroup {
            members: group.clone(),
            missing,
        };
        errors.push((
            function,
            TypeError {
                site: Site::Expr(call),
                kind,
            },
        ));
    }
    errors
}

/// Whether `item` has no solution, which `solution` leaves no way for. If it
/// happened, nothing would take that for one: a function would have no type
/// and any effect, and each use would get an error.
pub(crate) fn is_unresolved<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> bool {
    solved(db, program, item).is_none()
}

/// The error of a declaration, or of a use of one, that waits for itself in a way no group covers.
pub(crate) fn unresolved<'db>() -> TypeError<'db> {
    TypeError {
        site: Site::Name,
        kind: ErrorKind::Unsupported(
            "declarations that need each other's inferred types in this way",
        ),
    }
}

/// The effects of a function: of its body and what it calls, with an
/// entry for each closure parameter it calls and each slot (§3.14).
pub fn function_effects<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> EffectSet {
    Stage::Checking.asserts("function_effects");
    final_effects(db, program, function)
}

#[crag_db::tracked(returns(copy), cycle_result = function_effects_cycle)]
fn final_effects<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> EffectSet {
    intrinsic_effects(db, program, function)
        .unwrap_or_else(|| solved(db, program, function).map_or_else(EffectSet::all, |m| m.effects))
}

fn function_effects_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _function: ItemId<'db>,
) -> EffectSet {
    EffectSet::all()
}

/// The level of each parameter of a function: its escape summary
/// (§11.5.8).
pub fn param_escapes<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> &'db Vec<EscapeLevel> {
    Stage::Checking.asserts("param_escapes");
    final_escapes(db, program, function)
}

#[crag_db::tracked(returns(ref), cycle_result = param_escapes_cycle)]
fn final_escapes<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Vec<EscapeLevel> {
    if let Some(escapes) = intrinsic_escapes(db, program, function) {
        return escapes;
    }
    solved(db, program, function).map_or_else(
        || vec![EscapeLevel::Escaping; signature(db, program, function).params.len()],
        |m| m.escapes.clone(),
    )
}

fn param_escapes_cycle<'db>(
    db: &'db dyn Db,
    _id: crag_db::Id,
    program: Program,
    function: ItemId<'db>,
) -> Vec<EscapeLevel> {
    vec![EscapeLevel::Escaping; signature(db, program, function).params.len()]
}

/// The effects of the body of a type, from the solution so far while its
/// group is solved: those of its conditions, as its defaults must have none
/// (§3.10, §3.14).
pub(crate) fn type_effects<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    ty: ItemId<'db>,
) -> EffectSet {
    let member = member_in(db, program, solving, ty);
    member.map_or_else(EffectSet::all, |m| m.effects)
}

/// The functions that the conditions and defaults of a type call, by the
/// call.
pub(crate) fn type_calls<'db>(
    db: &'db dyn Db,
    program: Program,
    ty: ItemId<'db>,
) -> &'db [(ExprId, ItemId<'db>)] {
    solved(db, program, ty).map_or(&[], |m| &m.calls)
}

/// What a call of `function` gives: its success type and its errors. None
/// for a function whose success type depends on itself (§3.13.1).
pub fn result_type<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    Stage::Checking.asserts("result_type");
    final_result(db, program, function)
}

#[crag_db::tracked(returns(copy), cycle_result = result_cycle)]
fn final_result<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> Option<Ty<'db>> {
    let member = solved(db, program, function)?;
    Some(join(db, program, member.success?, member.errors))
}

fn result_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _function: ItemId<'db>,
) -> Option<Ty<'db>> {
    None
}

/// A function's success type: written, or inferred from its body. None
/// when it is inferred and depends on itself (§3.13.1).
pub fn success_type<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    let written = signature(db, program, function).result;
    written.or_else(|| {
        Some(success_members(
            db,
            program,
            result_type(db, program, function)?,
        ))
    })
}

/// The type of a value a module-level `let` binds. None when it depends
/// on itself.
pub fn value_type<'db>(db: &'db dyn Db, program: Program, value: ItemId<'db>) -> Option<Ty<'db>> {
    Stage::Checking.asserts("value_type");
    solved(db, program, value)?.success
}

/// As `result_type`, from the solution so far while a group is solved.
pub(crate) fn result_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    let Some(solving) = solving else {
        return result_type(db, program, function);
    };
    let success = solving.success(function)?;
    Some(join(db, program, success, solving.known(function)?.errors))
}

/// What a function's signature says it gives: the written result, or where
/// none is written what its body gives without the errors. By this a function
/// is chosen, for a form as for a call (§4 item 3, §5.6.1).
pub(crate) fn stated_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    let Some(solving) = solving else {
        return success_type(db, program, function);
    };
    solving.compares(function);
    let written = signature(db, program, function).result;
    written.or_else(|| solving.success(function))
}

/// As `value_type`, from the solution so far while a group is solved.
pub(crate) fn value_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    value: ItemId<'db>,
) -> Option<Ty<'db>> {
    match solving {
        Some(solving) => solving.success(value),
        None => value_type(db, program, value),
    }
}

/// As `function_effects`, from the solution so far while a group is solved.
pub(crate) fn effects_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    function: ItemId<'db>,
) -> EffectSet {
    let Some(solving) = solving else {
        return function_effects(db, program, function);
    };
    intrinsic_effects(db, program, function).unwrap_or_else(|| {
        let member = solving.known(function);
        member.map_or_else(EffectSet::all, |m| m.effects)
    })
}

/// As `param_escapes`, from the solution so far while a group is solved.
pub(crate) fn escapes_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    function: ItemId<'db>,
) -> Vec<EscapeLevel> {
    let Some(solving) = solving else {
        return param_escapes(db, program, function).clone();
    };
    intrinsic_escapes(db, program, function).unwrap_or_else(|| {
        let member = solving.known(function);
        member.map_or_else(
            || vec![EscapeLevel::Escaping; signature(db, program, function).params.len()],
            |m| m.escapes.clone(),
        )
    })
}

fn member_in<'a, 'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&'a Solving<'db>>,
    item: ItemId<'db>,
) -> Option<&'a GroupMember<'db>> {
    match solving {
        Some(solving) => solving.known(item),
        None => solved(db, program, item),
    }
}

/// The errors that a function can give and its signature does not state.
pub(crate) fn unstated_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Ty<'db> {
    let given = result_type(db, program, function).unwrap_or(Ty::never(db));
    let stated = signature(db, program, function).result;
    let errors = error_members(db, program, given).members(db).into_iter();
    let unstated = errors.filter(|&e| stated.is_none_or(|s| !is_subtype(db, program, e, s)));
    normalize(db, program, unstated.collect()).0
}

/// The prelude's `Error`, the parent of every error type (§8.1).
pub fn error_type<'db>(db: &'db dyn Db, program: Program) -> Option<Ty<'db>> {
    let item = prelude_item(db, program, "Error")?;
    let identity = type_identity(db, program, item);
    Some(Ty::new(db, TyKind::Named(identity, Vec::new())))
}

/// The members of `ty` that are errors.
pub fn error_members<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Ty<'db> {
    let Some(error) = error_type(db, program) else {
        return Ty::never(db);
    };
    let members = ty
        .members(db)
        .into_iter()
        .filter(|&m| !m.is_error(db) && is_subtype(db, program, m, error))
        .collect();
    normalize(db, program, members).0
}

/// The members of `ty` that are not errors.
pub fn success_members<'db>(db: &'db dyn Db, program: Program, ty: Ty<'db>) -> Ty<'db> {
    let Some(error) = error_type(db, program) else {
        return ty;
    };
    let members = ty
        .members(db)
        .into_iter()
        .filter(|&m| m.is_error(db) || !is_subtype(db, program, m, error))
        .collect();
    normalize(db, program, members).0
}
