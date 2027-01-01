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

//! The body queries (Implementation Plan §11.4.6).
//!
//! `lower_body` reads a body from the syntax tree, with its source map and
//! errors; it reruns on every edit of the file. `hir_body` is the body
//! alone, which holds no positions, so it stays equal, and stops
//! recomputation of what reads it, when an edit leaves the body as it was.

use crag_db::Db;
use crag_syntax::{LeafKind, SyntaxKind as S, SyntaxNode, TokenKind as T};

use crate::hir::Body;
use crate::input::{ModuleId, Program, parse};
use crate::items::{Import, ItemId, ItemKind, TestId, Threading, item_tree};
use crate::literal;
use crate::lower::{BodySourceMap, LowerError, Lowerer, let_parts};
use crate::scope::{Resolution, module_scope};

/// What is lowered as a body: a function, a module-level `let` (through any
/// of the values it binds), an `embed`, a test, or a declaration without a
/// body whose types are lowered like one: a type, with its defaults, a form,
/// or a C function, of which there is only the signature (§16.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Owner<'db> {
    Item(ItemId<'db>),
    Test(TestId<'db>),
}

impl<'db> Owner<'db> {
    pub fn module(self, db: &'db dyn Db) -> ModuleId {
        match self {
            Owner::Item(id) => *id.module(db),
            Owner::Test(id) => *id.module(db),
        }
    }
}

/// The owners of a module's bodies in source order, each `let` once. A C
/// function is one for its signature, whose errors are reported like those
/// of any other (§16.1).
pub fn owners<'db>(db: &'db dyn Db, module: ModuleId) -> Vec<Owner<'db>> {
    let tree = item_tree(db, module);
    let mut owners: Vec<(u32, Owner)> = Vec::new();
    for item in &tree.items {
        let kind = *item.id.kind(db);
        let first_of_let = kind == ItemKind::Value && owners.iter().all(|(d, _)| *d != item.decl);
        let owns = matches!(
            kind,
            ItemKind::Function | ItemKind::Type | ItemKind::Form | ItemKind::Embed
        );
        if owns || first_of_let {
            owners.push((item.decl, Owner::Item(item.id)));
        }
    }
    for import in &tree.imports {
        if let Import::C { functions, .. } = import {
            owners.extend(functions.iter().map(|f| (f.decl, Owner::Item(f.id))));
        }
    }
    owners.extend(tree.tests.iter().map(|t| (t.decl, Owner::Test(t.id))));
    owners.sort_by_key(|&(decl, _)| decl);
    owners.into_iter().map(|(_, owner)| owner).collect()
}

/// A body with where its nodes come from and what went wrong lowering it.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct LoweredBody<'db> {
    pub body: Body<'db>,
    pub source_map: BodySourceMap,
    pub errors: Vec<LowerError<'db>>,
}

#[crag_db::tracked(returns(ref))]
pub fn lower_body<'db>(db: &'db dyn Db, program: Program, owner: Owner<'db>) -> LoweredBody<'db> {
    let module = owner.module(db);
    let tree = item_tree(db, module);
    let root = SyntaxNode::new_root(parse(db, *module.file(db)).green.clone());
    let decl = match owner {
        Owner::Item(id) => tree.items.iter().find(|i| i.id == id).map(|i| i.decl),
        Owner::Test(id) => tree.tests.iter().find(|t| t.id == id).map(|t| t.decl),
    };
    // A C function's signature is inside its import (§16.1).
    let c = match owner {
        Owner::Item(id) if decl.is_none() => crate::items::c_function(db, id),
        _ => None,
    };
    let node = match c {
        Some((decl, index)) => root.children().nth(decl as usize).and_then(|import| {
            import
                .children()
                .filter(|n| n.kind() == S::CSig && crate::lower::ident(n).is_some())
                .nth(index)
        }),
        None => decl.and_then(|d| root.children().nth(d as usize)),
    };
    let Some(node) = node else {
        return LoweredBody::default();
    };
    let scope = module_scope(db, program, module);
    let prefixes = prefixes(db, program, module);
    let mut lower = Lowerer::new(db, program, scope, prefixes);
    if let Some(name) = crate::lower::ident(&node) {
        lower.map.name = name.range();
    }
    match node.kind() {
        S::FnDecl => {
            let (params, result, root) = lower.function(&node);
            lower.body.pure = lower.pure_marker(&node);
            lower.body.params = params;
            lower.body.result = result;
            lower.body.root = root;
        }
        S::CSig => {
            let (params, _, _) = lower.function(&node);
            lower.body.params = params;
            lower.body.result = node
                .children()
                .skip_while(|n| n.kind() != S::ParamList)
                .nth(1)
                .map(|t| lower.type_node(&t));
            lower.c_markers(&node, &["Errno"], "only `Errno` marks a C function");
            // The library's marker is reported once, with the first
            // function of its import.
            let first = c.is_some_and(|(_, index)| index == 0);
            if let Some(import) = node.parent().filter(|_| first) {
                lower.c_markers(
                    &import,
                    &[Threading::Safe, Threading::Unsafe, Threading::Bound].map(Threading::name),
                    "only `ThreadSafe`, `ThreadUnsafe` or `ThreadBound` marks a C library",
                );
            }
        }
        S::LetDecl => {
            let parts = let_parts(&node);
            lower.body.root = parts.value.map(|v| lower.boundary(&v));
            let ty = parts.ty.map(|t| lower.type_node(&t));
            if let Some(pattern) = parts.pattern {
                lower.body.pattern = Some((lower.module_pattern(&pattern), ty));
            }
        }
        S::EmbedDecl => {
            let read =
                |source: &str| crate::embed::content(db, program, module, source).map(|_| ());
            lower.embed_decl(&node, read);
        }
        S::TypeDecl => {
            lower.body.type_decl = Some(lower.type_decl(&node));
        }
        S::FormDecl => {
            lower.body.form = Some(lower.form_decl(&node));
        }
        S::TestDecl => {
            lower.body.root = node
                .children()
                .find(|n| n.kind() == S::Block)
                .map(|b| lower.expr(&b));
        }
        _ => {}
    }
    LoweredBody {
        body: lower.body,
        source_map: lower.map,
        errors: lower.errors,
    }
}

/// A body without positions: the firewall in front of inference.
#[crag_db::tracked(returns(ref))]
pub fn hir_body<'db>(db: &'db dyn Db, program: Program, owner: Owner<'db>) -> Body<'db> {
    lower_body(db, program, owner).body.clone()
}

/// Whether a form is a resource form: one of its functions is marked
/// `consume` (§23.2).
pub fn is_resource_form<'db>(db: &'db dyn Db, program: Program, form: ItemId<'db>) -> bool {
    hir_body(db, program, Owner::Item(form))
        .form
        .as_ref()
        .is_some_and(|f| f.slots.iter().any(|s| s.consume))
}

/// The prefixes declared by the functions in a module's scope (§8.5),
/// longest first.
#[crag_db::tracked(returns(ref))]
pub fn prefixes<'db>(
    db: &'db dyn Db,
    program: Program,
    module: ModuleId,
) -> Vec<(String, ItemId<'db>)> {
    let mut prefixes = Vec::new();
    for resolution in module_scope(db, program, module).names.values() {
        let Resolution::Value { functions, .. } = resolution else {
            continue;
        };
        for &id in functions {
            let tree = item_tree(db, *id.module(db));
            let Some(item) = tree.items.iter().find(|i| i.id == id) else {
                continue;
            };
            let signature = SyntaxNode::new_root(item.signature.clone());
            let Some(clause) = signature.children().find(|n| n.kind() == S::PrefixClause) else {
                continue;
            };
            let text = clause
                .tokens()
                .find(|t| t.kind() == LeafKind::Token(T::Str))
                .and_then(|t| literal::string(&[t.text()]).ok());
            if let Some([literal::Piece::Text(prefix)]) = text.as_deref() {
                prefixes.push((prefix.clone(), id));
            }
        }
    }
    prefixes.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then(a.cmp(b)));
    prefixes
}
