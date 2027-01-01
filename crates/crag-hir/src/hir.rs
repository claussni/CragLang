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

//! The HIR (Implementation Plan §11.4.6): bodies as resolved, desugared
//! trees.
//!
//! A body keeps its expressions, patterns, types and bindings in arenas
//! indexed by small integers. Names refer to bindings or to items;
//! operators and prefixes are calls; named arguments form a field list on
//! their call; `_` arguments have become closures. A body holds no
//! positions, so it stays equal when only the text around it moves; the
//! `BodySourceMap` beside it maps every node back to its range.

use crate::items::{ItemId, Name};
use crate::literal::Literal;
use crate::scope::Resolution;

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, crag_db::SalsaValue)]
        pub struct $name(pub u32);

        impl $name {
            pub fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

id!(ExprId);
id!(PatId);
id!(TypeRefId);
id!(BindingId);

/// A function's, a module-level value's or a test's body.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Body<'db> {
    pub exprs: Vec<Expr<'db>>,
    pub pats: Vec<Pat<'db>>,
    pub types: Vec<TypeRef<'db>>,
    pub bindings: Vec<Binding<'db>>,
    /// The type parameters of the function and of its local functions.
    pub type_params: Vec<Name<'db>>,
    /// A function's parameters.
    pub params: Vec<Param>,
    /// A function's written result type.
    pub result: Option<TypeRefId>,
    /// Whether a function is marked `is Pure` (§3.14).
    pub pure: bool,
    /// A module-level `let`: its pattern, whose bindings are the module's
    /// values, and its type.
    pub pattern: Option<(PatId, Option<TypeRefId>)>,
    /// The block of a function or test, the value of a `let`; none for a
    /// function without a body (§19.2).
    pub root: Option<ExprId>,
    /// A type declaration's fields, parent and alias target.
    pub type_decl: Option<TypeDecl<'db>>,
    /// The bounds in a function's or form's brackets and the entries of
    /// its `where` clause (§4.2, §4.4).
    pub requirements: Vec<Requirement>,
    /// A form declaration's functions or alias target (§4.1, §4.7).
    pub form: Option<FormDecl<'db>>,
    /// The literals written with their sign, `-5` (§6.2.1), in order.
    pub negative: Vec<ExprId>,
}

/// A requirement on type parameters: a bound `T: B` in brackets, of the
/// type parameter at `param`, an entry of a `where` clause, which names
/// its types itself, or a marker the type parameter at `param` must carry
/// or lack, `where T is M` (§4.2). Of a marker asked of a type that is no
/// type parameter, `ty` is that type.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Requirement {
    pub param: Option<u32>,
    pub ty: TypeRefId,
    /// For `T is M`: whether `T` must carry the marker `ty` or lack it.
    pub marker: Option<Polarity>,
}

/// Whether a requirement wants a marker carried, `T is M`, or lacked,
/// `T is not M` (§4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Polarity {
    Carries,
    Lacks,
}

/// A form: the functions it requires, or the union of forms it stands
/// for.
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct FormDecl<'db> {
    pub alias: Option<TypeRefId>,
    pub slots: Vec<SlotDecl<'db>>,
}

/// A function a form requires, by its signature.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct SlotDecl<'db> {
    pub name: Name<'db>,
    pub params: Vec<(Option<Name<'db>>, TypeRefId)>,
    pub result: TypeRefId,
    /// Whether it declares type parameters of its own.
    pub generic: bool,
    /// Whether it is marked `consume`: it ends the resource it takes, and
    /// makes its form a resource form (§23.2).
    pub consume: bool,
}

/// A type declaration (§3.2–3.9), with its lifecycle handlers and, for a
/// lifecycle kind, the form of their functions (§11.4), its markers
/// (§3.11) and its value conditions (§3.10.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct TypeDecl<'db> {
    /// Whether it has a field list; a tag has none (§3.2).
    pub record: bool,
    /// The spread parent (§3.8).
    pub parent: Option<TypeRefId>,
    pub fields: Vec<FieldDecl<'db>>,
    /// `type X = T` (§3.5).
    pub alias: Option<TypeRefId>,
    pub distinct: bool,
    pub opaque: bool,
    /// Its `on` clauses.
    pub handlers: Vec<HandlerClause>,
    /// A lifecycle kind's `where HandlerForm[…]`.
    pub form: Option<HandlerForm>,
    /// Its markers by name, each with whether it is negated: `is not F`
    /// forbids the form `F` (§3.11).
    pub markers: Vec<(Name<'db>, bool)>,
    /// Whether its `is` clause has a name that is not in scope, which is
    /// reported and may have been meant as a protocol.
    pub unknown_marker: bool,
    /// Its value conditions, checked in order (§3.10.1).
    pub conditions: Vec<Condition<'db>>,
    /// What the conditions see: `this`, the whole value, and each field
    /// the type declares, by name.
    pub this: Option<BindingId>,
    pub field_bindings: Vec<(Name<'db>, BindingId)>,
}

/// A value condition: its name, if it has one, and its source text, which
/// a failure reports, and the `Bool` that must hold (§3.10).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Condition<'db> {
    pub name: Option<Name<'db>>,
    pub text: String,
    pub value: ExprId,
}

impl Condition<'_> {
    /// What a failure names: the condition's name, or its text.
    pub fn label(&self, db: &dyn crag_db::Db) -> String {
        match self.name {
            Some(name) => name.text(db).clone(),
            None => self.text.clone(),
        }
    }
}

/// `on H f`: the lifecycle kind and the handler (§11.4).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct HandlerClause {
    pub kind: TypeRefId,
    pub handler: ExprId,
}

/// `HandlerForm[F, is Pure]` in a lifecycle kind's `where` clause: the
/// type its handlers fit, a function type or a union of them, and whether
/// they must be Pure (§11.4).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct HandlerForm {
    pub ty: TypeRefId,
    pub pure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct FieldDecl<'db> {
    pub name: Name<'db>,
    pub ty: TypeRefId,
    pub default: Option<ExprId>,
}

impl<'db> Body<'db> {
    /// Whether a literal is written with its sign.
    pub fn is_negative(&self, id: ExprId) -> bool {
        self.negative.binary_search(&id).is_ok()
    }

    pub fn expr(&self, id: ExprId) -> &Expr<'db> {
        &self.exprs[id.index()]
    }

    pub fn pat(&self, id: PatId) -> &Pat<'db> {
        &self.pats[id.index()]
    }

    pub fn type_ref(&self, id: TypeRefId) -> &TypeRef<'db> {
        &self.types[id.index()]
    }

    pub fn binding(&self, id: BindingId) -> &Binding<'db> {
        &self.bindings[id.index()]
    }

    /// The defaults of the parameters and of the fields the body declares,
    /// each code of its own that runs where a call or a construction
    /// leaves the parameter or field out.
    pub fn defaults(&self) -> Vec<ExprId> {
        let fields = self.type_decl.iter().flat_map(|d| &d.fields);
        self.params
            .iter()
            .filter_map(|p| p.default)
            .chain(fields.filter_map(|f| f.default))
            .collect()
    }

    /// The expressions directly inside `expr`, those of its statements,
    /// closures and local functions included.
    pub fn children(&self, expr: ExprId) -> Vec<ExprId> {
        let fields = |fields: Option<&[FieldArg<'db>]>| -> Vec<ExprId> {
            fields
                .unwrap_or_default()
                .iter()
                .map(|f| match f {
                    FieldArg::Field { value, .. } | FieldArg::Spread(value) => *value,
                })
                .collect()
        };
        match self.expr(expr) {
            Expr::Missing
            | Expr::Hole
            | Expr::Literal(_)
            | Expr::Embed
            | Expr::Name { .. }
            | Expr::Pass => Vec::new(),
            Expr::Str(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    StrPart::Expr(e) => Some(*e),
                    StrPart::Text(_) => None,
                })
                .collect(),
            Expr::Call {
                callee,
                args,
                fields: f,
            } => [*callee]
                .into_iter()
                .chain(args.iter().copied())
                .chain(fields(f.as_deref()))
                .collect(),
            Expr::MethodCall {
                receiver,
                args,
                fields: f,
                ..
            } => [*receiver]
                .into_iter()
                .chain(args.iter().copied())
                .chain(fields(f.as_deref()))
                .collect(),
            Expr::TypedCall {
                args, fields: f, ..
            } => args.iter().copied().chain(fields(f.as_deref())).collect(),
            Expr::Field { receiver, .. } => vec![*receiver],
            Expr::Index { base, args } => [*base].into_iter().chain(args.iter().copied()).collect(),
            Expr::TypeArgs { base, .. } => vec![*base],
            Expr::And(a, b) | Expr::Or(a, b) => vec![*a, *b],
            Expr::Not(a) | Expr::Atomic(a) | Expr::Lazy(a) => vec![*a],
            Expr::Range { start, end } => [*start].into_iter().chain(*end).collect(),
            Expr::Is { expr, .. } => vec![*expr],
            Expr::Record(f) => fields(Some(f)),
            Expr::List(items) => items.clone(),
            Expr::Map(entries) => entries.iter().flat_map(|&(k, v)| [k, v]).collect(),
            Expr::Grid(rows) => rows.iter().flatten().copied().collect(),
            Expr::Block { stmts, tail } => {
                stmts.iter().flat_map(Stmt::children).chain(*tail).collect()
            }
            Expr::Closure { body, .. } => vec![*body],
            Expr::If {
                condition,
                then,
                otherwise,
            } => [*condition, *then].into_iter().chain(*otherwise).collect(),
            Expr::Case { subject, arms } => [*subject]
                .into_iter()
                .chain(
                    arms.iter()
                        .flat_map(|a| a.guard.into_iter().chain([a.body])),
                )
                .collect(),
        }
    }

    /// The `var`s assigned anywhere inside `expr`.
    pub fn assigned_in(&self, expr: ExprId) -> Vec<BindingId> {
        let mut assigned = Vec::new();
        let mut pending = vec![expr];
        while let Some(e) = pending.pop() {
            if let Expr::Block { stmts, .. } = self.expr(e) {
                for stmt in stmts {
                    if let Stmt::Assign { binding, .. } = stmt
                        && !assigned.contains(binding)
                    {
                        assigned.push(*binding);
                    }
                }
            }
            pending.extend(self.children(e));
        }
        assigned
    }

    /// The bindings `expr` uses that it does not declare itself: what a
    /// closure or `lazy` expression captures, sorted.
    pub fn free_bindings(&self, expr: ExprId) -> Vec<BindingId> {
        let mut used = Vec::new();
        let mut declared = Vec::new();
        let mut pending = vec![expr];
        while let Some(e) = pending.pop() {
            match self.expr(e) {
                Expr::Name {
                    local: Some(binding),
                    ..
                } => used.push(*binding),
                Expr::Closure { params, .. } => {
                    for param in params {
                        self.pat_bindings(param.pat, &mut declared);
                    }
                }
                Expr::Case { arms, .. } => {
                    for arm in arms {
                        self.pat_bindings(arm.pat, &mut declared);
                    }
                }
                Expr::Block { stmts, .. } => {
                    for stmt in stmts {
                        match stmt {
                            Stmt::Let { pat, .. } | Stmt::For { pat, .. } => {
                                self.pat_bindings(*pat, &mut declared)
                            }
                            Stmt::LetElse { pat, rest, .. } => {
                                self.pat_bindings(*pat, &mut declared);
                                if let Some(rest) = rest {
                                    self.pat_bindings(*rest, &mut declared);
                                }
                            }
                            Stmt::Bind {
                                binding, otherwise, ..
                            } => {
                                declared.push(*binding);
                                if let Some((Some(rest), _)) = otherwise {
                                    self.pat_bindings(*rest, &mut declared);
                                }
                            }
                            Stmt::Assign { binding, .. } => used.push(*binding),
                            Stmt::Fn { binding, function } => {
                                declared.push(*binding);
                                declared.extend(function.params.iter().map(|p| p.binding));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            pending.extend(self.children(e));
        }
        used.retain(|b| !declared.contains(b));
        used.sort();
        used.dedup();
        used
    }

    /// The bindings a pattern introduces.
    pub fn pat_bindings(&self, pat: PatId, out: &mut Vec<BindingId>) {
        match self.pat(pat) {
            Pat::Bind { binding, sub } => {
                out.push(*binding);
                if let Some(sub) = sub {
                    self.pat_bindings(*sub, out);
                }
            }
            Pat::Record { fields, .. } => {
                for field in fields {
                    self.pat_bindings(field.pat, out);
                }
            }
            Pat::List {
                before,
                rest,
                after,
            } => {
                for &p in before.iter().chain(after) {
                    self.pat_bindings(p, out);
                }
                if let Some(Some(rest)) = rest {
                    out.push(*rest);
                }
            }
            Pat::Or(alternatives) => {
                for &p in alternatives {
                    self.pat_bindings(p, out);
                }
            }
            Pat::Missing | Pat::Wildcard | Pat::Type(_) | Pat::Literal(_) | Pat::Range { .. } => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Binding<'db> {
    /// None for the bindings lowering introduces itself.
    pub name: Option<Name<'db>>,
    pub kind: BindingKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum BindingKind {
    Let,
    Var,
    Ref,
    Ext,
    /// A durable binding over a slot of a store (§21.2).
    Dur,
    Param,
    /// A local function's name (§5.6.4).
    Fn,
    /// A name a module-level `let` binds: a value of the module.
    Module,
    /// A missing argument of a partial application (§6.6).
    Hole,
    /// A supplied argument of a partial application, evaluated once where
    /// the closure is made.
    Supplied,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Param {
    pub binding: BindingId,
    pub ty: TypeRefId,
    pub default: Option<ExprId>,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum Expr<'db> {
    /// Left by a syntax error or an unresolved name, which were reported.
    Missing,
    /// `???` (§6.11).
    Hole,
    Literal(Literal),
    /// The content of the resource an `embed` declaration names: the whole
    /// body of the declaration (§18.4.1).
    Embed,
    /// A string with interpolations.
    Str(Vec<StrPart>),
    /// A name: a local binding, items, or both, since a binding may share
    /// its name with functions (§5.4).
    Name {
        name: Name<'db>,
        local: Option<BindingId>,
        item: Option<Resolution<'db>>,
    },
    /// A call. A call of a type is a construction or a conversion (§5.6).
    /// Named arguments and spreads form one field list, which inference
    /// turns into the single record parameter or into defaulted parameters
    /// (§5.6.2).
    Call {
        callee: ExprId,
        args: Vec<ExprId>,
        fields: Option<Vec<FieldArg<'db>>>,
    },
    /// `x.f(args)`: a call of the field `f`, if `x` has one, or of one of
    /// `functions` with `x` as the first argument (§6.3).
    MethodCall {
        receiver: ExprId,
        name: Name<'db>,
        functions: Vec<ItemId<'db>>,
        optional: bool,
        args: Vec<ExprId>,
        fields: Option<Vec<FieldArg<'db>>>,
    },
    /// `T.f(args)`: a call of one of `functions` whose success type is `T`.
    TypedCall {
        ty: TypeRefId,
        name: Name<'db>,
        functions: Vec<ItemId<'db>>,
        args: Vec<ExprId>,
        fields: Option<Vec<FieldArg<'db>>>,
    },
    /// `x.f` or `x?.f`: the field, or a call of one of `functions` with `x`
    /// alone.
    Field {
        receiver: ExprId,
        name: Name<'db>,
        functions: Vec<ItemId<'db>>,
        optional: bool,
    },
    /// `e[i]` on a value (§6.5).
    Index {
        base: ExprId,
        args: Vec<ExprId>,
    },
    /// `e[T]` on a type or a function: type arguments.
    TypeArgs {
        base: ExprId,
        args: Vec<TypeArg>,
    },
    /// Short-circuiting `and`, `or` and `not` (§6.2).
    And(ExprId, ExprId),
    Or(ExprId, ExprId),
    Not(ExprId),
    /// `a..b`, or `a..` without an end (§7.4).
    Range {
        start: ExprId,
        end: Option<ExprId>,
    },
    Is {
        expr: ExprId,
        ty: TypeRefId,
    },
    /// A record literal; `()` is the empty one.
    Record(Vec<FieldArg<'db>>),
    List(Vec<ExprId>),
    Map(Vec<(ExprId, ExprId)>),
    Grid(Vec<Vec<ExprId>>),
    Block {
        stmts: Vec<Stmt>,
        /// The last statement, if it is an expression: the block's value.
        tail: Option<ExprId>,
    },
    Closure {
        params: Vec<ClosureParam>,
        body: ExprId,
    },
    If {
        condition: ExprId,
        then: ExprId,
        otherwise: Option<ExprId>,
    },
    /// `case`. A lone `pass` is the arm `_ -> pass`.
    Case {
        subject: ExprId,
        arms: Vec<Arm>,
    },
    /// `pass` in an arm (§8.2).
    Pass,
    Atomic(ExprId),
    Lazy(ExprId),
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum StrPart {
    Text(String),
    Expr(ExprId),
}

/// An entry of a field list: `name: value`, a dotted path into nested
/// records (§6.7), or a spread `..value`.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum FieldArg<'db> {
    Field { path: Vec<Name<'db>>, value: ExprId },
    Spread(ExprId),
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct ClosureParam {
    pub pat: PatId,
    pub ty: Option<TypeRefId>,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Arm {
    pub pat: PatId,
    pub guard: Option<ExprId>,
    pub body: ExprId,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum Stmt {
    Expr(ExprId),
    Let {
        pat: PatId,
        ty: Option<TypeRefId>,
        value: ExprId,
    },
    /// `let pat: T = value else …` (§7.1.1): binds when the value matches,
    /// with `T` as a type test, and otherwise runs `otherwise`, a block
    /// that must leave; `else rest { … }` names the unmatched value.
    LetElse {
        pat: PatId,
        ty: Option<TypeRefId>,
        value: ExprId,
        /// The name of `else rest { … }`, which receives the value the
        /// pattern does not match (§7.1.1).
        rest: Option<PatId>,
        otherwise: ExprId,
    },
    /// `var`, `ref`, `ext` and `dur`, told apart by the binding's kind.
    Bind {
        binding: BindingId,
        ty: Option<TypeRefId>,
        value: ExprId,
        /// The `else` part of a `dur` or an `ext` binding (§21.2,
        /// §23.3.1), as in `let … else` (§7.1.1): the name of
        /// `else rest { … }`, which receives the value that is not the
        /// `Slot[T]` member or the resource member, and the block, which
        /// must leave.
        otherwise: Option<(Option<PatId>, ExprId)>,
    },
    /// `name = value` on a `var` (§5.2).
    Assign {
        binding: BindingId,
        value: ExprId,
    },
    For {
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
    },
    Emit {
        kind: Option<EmitKind>,
        value: ExprId,
    },
    Return(Option<ExprId>),
    /// `on T handler` (§8.3.1, §11.3).
    On {
        ty: TypeRefId,
        handler: ExprId,
    },
    /// A local function (§5.6.4), visible from its declaration on.
    Fn {
        binding: BindingId,
        function: LocalFn,
    },
}

impl Stmt {
    /// The expressions directly inside the statement.
    pub fn children(&self) -> Vec<ExprId> {
        match self {
            Stmt::Expr(e)
            | Stmt::Let { value: e, .. }
            | Stmt::Assign { value: e, .. }
            | Stmt::Emit { value: e, .. }
            | Stmt::On { handler: e, .. } => vec![*e],
            Stmt::Bind {
                value, otherwise, ..
            } => std::iter::once(*value)
                .chain(otherwise.map(|(_, e)| e))
                .collect(),
            Stmt::LetElse {
                value, otherwise, ..
            } => vec![*value, *otherwise],
            Stmt::For { iterable, body, .. } => vec![*iterable, *body],
            Stmt::Return(e) => e.iter().copied().collect(),
            Stmt::Fn { function, .. } => function
                .params
                .iter()
                .filter_map(|p| p.default)
                .chain(function.body)
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum EmitKind {
    Ok,
    Fail,
    Retry,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct LocalFn {
    /// Whether it declares type parameters or requirements.
    pub generic: bool,
    pub params: Vec<Param>,
    pub result: Option<TypeRefId>,
    /// Whether it is marked `is Pure` (§3.14).
    pub pure: bool,
    pub body: Option<ExprId>,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum Pat<'db> {
    Missing,
    Wildcard,
    /// A new binding, or `name: pattern`, which binds and matches.
    Bind {
        binding: BindingId,
        sub: Option<PatId>,
    },
    /// A type or a tag, with type arguments if written.
    Type(TypeRefId),
    /// `T(fields)` or an anonymous `(fields)`.
    Record {
        ty: Option<TypeRefId>,
        fields: Vec<PatField<'db>>,
    },
    /// `[a, b, ..rest]`: the patterns before and after the rest, and the
    /// rest's binding.
    List {
        before: Vec<PatId>,
        rest: Option<Option<BindingId>>,
        after: Vec<PatId>,
    },
    Literal(PatLiteral),
    Range {
        start: PatLiteral,
        end: PatLiteral,
    },
    /// Alternatives, which bind the same names to the same bindings.
    Or(Vec<PatId>),
}

/// A literal of a pattern, which unlike one of an expression carries its
/// sign: `-1` is a literal pattern, not a call of `negate`.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct PatLiteral {
    pub negative: bool,
    pub literal: Literal,
}

/// A field of a record pattern: by name, or by position for a named type.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct PatField<'db> {
    pub name: Option<Name<'db>>,
    pub pat: PatId,
}

/// A written type, with its names resolved.
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum TypeRef<'db> {
    Missing,
    /// `_`.
    Infer,
    /// `()`.
    Unit,
    Named {
        name: Name<'db>,
        target: TypeTarget<'db>,
        args: Vec<TypeArg>,
    },
    Record {
        fields: Vec<TypeField<'db>>,
        /// A trailing `..`: extra fields are accepted (§3.8.1).
        open: bool,
    },
    Fn {
        params: Vec<TypeRefId>,
        result: TypeRefId,
        /// Marked `is Pure`: its functions have no effects (§3.14).
        pure: bool,
    },
    Union(Vec<TypeRefId>),
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum TypeTarget<'db> {
    /// A type or a form.
    Item(ItemId<'db>),
    /// A type parameter, by index into the body's type parameters.
    Param(u32),
    /// A marker the compiler owns, which only a requirement `T is M` may
    /// name (§4.2).
    Marker(Marker),
    /// Reported.
    Unresolved,
}

/// The markers that describe types, which a type parameter can be
/// required to carry or lack, `where T is Solid` (§3.11, §4.2). They are
/// owned by the compiler and declared nowhere (§19.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Marker {
    Solid,
    Pure,
    Secret,
    Storable,
    Immediate,
    Deferred,
    /// A resource type, or a union with one (Chapter 23). Inferred from
    /// the resource forms a type names, never what makes it one.
    Resource,
}

impl Marker {
    /// Every marker that describes types, in the order of §3.11.
    pub const ALL: [Marker; 7] = [
        Marker::Solid,
        Marker::Pure,
        Marker::Secret,
        Marker::Storable,
        Marker::Immediate,
        Marker::Deferred,
        Marker::Resource,
    ];

    pub fn from_name(name: &str) -> Option<Marker> {
        Marker::ALL.into_iter().find(|m| m.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Marker::Solid => "Solid",
            Marker::Pure => "Pure",
            Marker::Secret => "Secret",
            Marker::Storable => "Storable",
            Marker::Immediate => "Immediate",
            Marker::Deferred => "Deferred",
            Marker::Resource => "Resource",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum TypeArg {
    Type(TypeRefId),
    /// `Fixed[2]`.
    Int(u128),
    /// A trailing `is` clause (§11.4): markers, each possibly negated.
    Is(Vec<(bool, TypeRefId)>),
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum TypeField<'db> {
    Field { name: Name<'db>, ty: TypeRefId },
    Spread(TypeRefId),
}
