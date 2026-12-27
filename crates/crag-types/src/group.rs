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
//! algorithm. The graph counts everything that inference may ask for, so
//! nothing outside a group waits for it.
//!
//! A group is solved in rounds. Errors and effects start empty, a success
//! type that is not written starts unknown, and each round infers the bodies
//! with what the round before found, until nothing changes (§3.13.2). Every
//! member sees the same round, so the outcome is the same in whatever order
//! the program declares them and whoever asks first.
//!
//! What a body then really names and calls says whether it depends on itself:
//! `recursive_group` for the rule on written success types (§3.13.1), which
//! counts every overload of a call, because inference compares them all, and
//! `GroupMember::circular` for values.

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
use crate::infer::{Uses, infer_in_group};
use crate::relate::{is_subtype, join, normalize};
use crate::resource::resource_forms;
use crate::result::{Callee, ErrorKind, InferenceResult, Site, TypeError};
use crate::ty::{Ty, TyKind};

/// The functions a function's body names: in calls, as values and as the
/// candidates of method calls and fields. `T(x)` names those that `T.convert(x)`
/// would (§5.6).
#[crag_db::tracked(returns(ref))]
pub fn callees<'db>(db: &'db dyn Db, program: Program, function: ItemId<'db>) -> Vec<ItemId<'db>> {
    let mut callees = Vec::new();
    let body = hir_body(db, program, Owner::Item(function));
    for expr in &body.exprs {
        let converts = converts(db, program, *function.module(db), body, expr);
        for &f in named(expr).iter().chain(converts) {
            if *f.kind(db) == ItemKind::Function && !callees.contains(&f) {
                callees.push(f);
            }
        }
    }
    callees
}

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
/// types, which this can't.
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
    /// form, and the types it builds, each with where it does.
    pub uses: Uses<'db>,
    /// The functions that the body of a type calls, by the call.
    pub calls: Vec<(ExprId, ItemId<'db>)>,
}

/// A group while it is solved: what the last round found, and what the
/// inference of a body asks of it.
#[derive(Debug)]
pub struct Solving<'db> {
    members: Vec<GroupMember<'db>>,
    index: HashMap<ItemId<'db>, usize>,
    asked: RefCell<Vec<usize>>,
    /// The members asked for a type that is not known, each with the
    /// expression that needs it.
    unknown: RefCell<Uses<'db>>,
    /// The expression being inferred.
    at: Cell<Option<ExprId>>,
}

impl<'db> Solving<'db> {
    pub(crate) fn member(&self, item: ItemId<'db>) -> Option<&GroupMember<'db>> {
        let i = *self.index.get(&item)?;
        let mut asked = self.asked.borrow_mut();
        if !asked.contains(&i) {
            asked.push(i);
        }
        Some(&self.members[i])
    }

    /// The type of a member, if it is known.
    fn success(&self, member: &GroupMember<'db>) -> Option<Ty<'db>> {
        if member.success.is_none() {
            self.unknown
                .borrow_mut()
                .push((member.function, self.at.get()));
        }
        member.success
    }

    pub(crate) fn unknown(&self) -> Uses<'db> {
        self.unknown.borrow().clone()
    }

    /// Says which expression what is asked from here on is for, and gives
    /// the one before.
    pub(crate) fn asks_for(&self, at: Option<ExprId>) -> Option<ExprId> {
        self.at.replace(at)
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
/// first member is `root`, solved together (§11.5.2, §11.5.7).
#[crag_db::tracked(returns(ref), cycle_result = group_errors_cycle)]
pub fn group_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    root: ItemId<'db>,
) -> Vec<GroupMember<'db>> {
    let group = &group_of(db, program, root).members;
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
        index: group.iter().copied().zip(0..).collect(),
        members,
        asked: RefCell::default(),
        unknown: RefCell::default(),
        at: Cell::default(),
    };
    // What each body asked for the last time it was inferred.
    let mut asked: Vec<Vec<usize>> = vec![Vec::new(); group.len()];
    let mut changed = vec![true; group.len()];
    let patience = patience(group.len());
    for round in 0.. {
        let mut next = solving.members.clone();
        for (i, member) in next.iter_mut().enumerate() {
            if round > 0 && !asked[i].iter().any(|&j| changed[j]) {
                continue;
            }
            solving.asked.take();
            solving.unknown.take();
            solving.at.take();
            let owner = body_owner(db, member.function);
            let (inferred, uses) = infer_in_group(db, program, owner, &solving);
            let known = solving.unknown.borrow().is_empty();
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
                    member.success = None;
                }
            }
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
        .map(|&item| circle(db, program, &members, item))
        .collect();
    // What only waits for a type that depends on itself has one, an error.
    for (member, circular) in members.iter_mut().zip(circular) {
        if member.function.kind(db).is_value() && circular {
            member.success = None;
        } else if member.success.is_none() && !circular {
            member.success = Some(Ty::error(db));
        }
    }
    members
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

/// Whether what `item` uses leads back to it: for a value also through the
/// types that are built, whose conditions run then (§3.10.1), and for a
/// function also through those that a body only names. A type gives no
/// function its success type.
fn circle<'db>(
    db: &'db dyn Db,
    program: Program,
    members: &[GroupMember<'db>],
    item: ItemId<'db>,
) -> bool {
    let value = item.kind(db).is_value();
    let through = |kind: ItemKind| value || kind != ItemKind::Type;
    used_from(db, program, members, item, !value, &through).contains(&item)
}

/// The members of a group that `item` leads to, by what they use, of the
/// kinds it may go `through`: with `named`, also by the functions a body only
/// names.
fn used_from<'db>(
    db: &'db dyn Db,
    program: Program,
    members: &[GroupMember<'db>],
    item: ItemId<'db>,
    named: bool,
    through: &dyn Fn(ItemKind) -> bool,
) -> Vec<ItemId<'db>> {
    let mut found: Vec<ItemId<'db>> = Vec::new();
    let mut pending = vec![item];
    while let Some(from) = pending.pop() {
        let Some(member) = members.iter().find(|m| m.function == from) else {
            continue;
        };
        let names = match named && !from.kind(db).is_value() {
            true => callees(db, program, from).as_slice(),
            false => &[],
        };
        for &to in member.uses.iter().map(|(to, _)| to).chain(names) {
            if !found.contains(&to)
                && through(*to.kind(db))
                && members.iter().any(|m| m.function == to)
            {
                found.push(to);
                pending.push(to);
            }
        }
    }
    found
}

/// The solution of the group a function, a value or a type is in, empty if
/// it is `is_unresolved`.
fn solution<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> &'db [GroupMember<'db>] {
    let root = group_of(db, program, item).members[0];
    group_errors(db, program, root)
}

pub(crate) fn solved<'db>(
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
#[crag_db::tracked(returns(ref), cycle_result = recursive_group_cycle)]
pub fn recursive_group<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Vec<ItemId<'db>>> {
    let members = solution(db, program, function);
    let from = |item| {
        used_from(db, program, members, item, true, &|kind| {
            kind == ItemKind::Function
        })
    };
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
        let body = hir_body(db, program, Owner::Item(function));
        let through_form = || {
            let uses = &solved(db, program, function)?.uses;
            uses.iter()
                .find_map(|(f, at)| at.filter(|_| group.contains(f)))
        };
        let converts = |expr: &Expr<'db>| converts(db, program, module, body, expr);
        let link = linking_call(body, group, &converts).or_else(through_form);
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

/// The first call in a body of one of `members`, or the first use of one
/// as a value.
fn linking_call<'db>(
    body: &Body<'db>,
    members: &[ItemId<'db>],
    converts: &dyn Fn(&Expr<'db>) -> &'db [ItemId<'db>],
) -> Option<ExprId> {
    let member = |f: &ItemId<'db>| members.contains(f);
    let names = |expr: &Expr<'db>| named(expr).iter().any(member);
    let callees: Vec<ExprId> = body
        .exprs
        .iter()
        .filter_map(|e| match e {
            Expr::Call { callee, .. } => Some(*callee),
            _ => None,
        })
        .collect();
    body.exprs.iter().enumerate().find_map(|(i, expr)| {
        let id = ExprId(i as u32);
        let linked = match expr {
            Expr::Call { callee, .. } => {
                names(body.expr(*callee)) || converts(expr).iter().any(member)
            }
            Expr::Name { .. } => names(expr) && !callees.contains(&id),
            _ => names(expr),
        };
        linked.then_some(id)
    })
}

/// Whether the group of `item` waited for itself and so has no solution.
/// Nothing takes that for one: its functions have no type and any effect,
/// and `unresolved_errors` reports each member.
pub(crate) fn is_unresolved<'db>(db: &'db dyn Db, program: Program, item: ItemId<'db>) -> bool {
    solution(db, program, item).is_empty()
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

/// The functions and module-level values that some declaration may ask for.
#[crag_db::tracked(returns(ref))]
fn asked_for<'db>(db: &'db dyn Db, program: Program) -> HashSet<ItemId<'db>> {
    let modules = module_index(db, program).modules.values();
    let items = modules.flat_map(|&module| &item_tree(db, module).items);
    items
        .flat_map(|item| reaches(db, program, item.id))
        .copied()
        .collect()
}

/// An error at each declaration of a module whose group has no solution, if
/// another declaration may have asked for one. A circle leads through several
/// groups, since each body is a member of its own. It closes by an edge that
/// `reaches` lacks, and its other edges say what was asked for.
pub(crate) fn unresolved_errors<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(ItemId<'db>, TypeError<'db>)> {
    let items = item_tree(db, module).items.iter().map(|i| i.id);
    let asked = asked_for(db, program);
    let waits = |item: &ItemId<'db>| match item.kind(db) {
        ItemKind::Function | ItemKind::Value | ItemKind::Embed => {
            asked.contains(item) && is_unresolved(db, program, *item)
        }
        ItemKind::Type => {
            type_identity(db, program, *item) == *item
                && is_inferred(db, program, *item)
                && is_unresolved(db, program, *item)
        }
        ItemKind::Form | ItemKind::Slot => false,
    };
    items
        .filter(waits)
        .map(|item| (item, unresolved()))
        .collect()
}

/// A group whose solution asks for itself: `reaches` lacks an edge then.
/// Salsa gives this to every query of the circle, the one asked first
/// included, whatever it computed. So do the other fallbacks here, whose
/// queries only read a solution, and whose circles all go through one.
fn group_errors_cycle<'db>(
    _db: &'db dyn Db,
    _id: crag_db::Id,
    _program: Program,
    _root: ItemId<'db>,
) -> Vec<GroupMember<'db>> {
    Vec::new()
}

/// The effects of a function: of its body and what it calls, with an
/// entry for each closure parameter it calls and each slot (§3.14).
#[crag_db::tracked(returns(copy), cycle_result = function_effects_cycle)]
pub fn function_effects<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> EffectSet {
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
#[crag_db::tracked(returns(ref), cycle_result = param_escapes_cycle)]
pub fn param_escapes<'db>(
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
    let member = solving.and_then(|s| s.member(ty));
    let member = member.or_else(|| solved(db, program, ty));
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
#[crag_db::tracked(returns(copy), cycle_result = result_cycle)]
pub fn result_type<'db>(
    db: &'db dyn Db,
    program: Program,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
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
#[crag_db::tracked(returns(copy), cycle_result = result_cycle)]
pub fn value_type<'db>(db: &'db dyn Db, program: Program, value: ItemId<'db>) -> Option<Ty<'db>> {
    solved(db, program, value)?.success
}

/// As `result_type`, from the solution so far while a group is solved.
pub(crate) fn result_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    function: ItemId<'db>,
) -> Option<Ty<'db>> {
    match solving.and_then(|s| Some((s, s.member(function)?))) {
        Some((s, m)) => Some(join(db, program, s.success(m)?, m.errors)),
        None => result_type(db, program, function),
    }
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
    let written = signature(db, program, function).result;
    written.or_else(
        || match solving.and_then(|s| Some((s, s.member(function)?))) {
            Some((s, m)) => s.success(m),
            None => success_type(db, program, function),
        },
    )
}

/// As `value_type`, from the solution so far while a group is solved.
pub(crate) fn value_in<'db>(
    db: &'db dyn Db,
    program: Program,
    solving: Option<&Solving<'db>>,
    value: ItemId<'db>,
) -> Option<Ty<'db>> {
    match solving.and_then(|s| Some((s, s.member(value)?))) {
        Some((s, m)) => s.success(m),
        None => value_type(db, program, value),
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
