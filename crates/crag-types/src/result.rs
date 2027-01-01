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

//! What inference reports: a type for every node of a body, the target of
//! every call, and the errors, each at the node it is about.

use crag_db::Db;
use crag_hir::{
    BindingId, BindingKind, BodySourceMap, ExprId, ItemId, Marker, Name, PatId, TypeRefId,
};

use crate::effect::{EffectSet, Restriction};
use crate::escape::{BindingsOnly, Escapes};
use crate::generic::{Filling, FitError, Instance};
use crate::marker::NotSolid;
use crate::transport::Untransported;
use crate::ty::Ty;

/// How a `for` walks what it iterates, where the compiler does not know
/// it: a function that lists a map's entries or a set's members, or the
/// `next` and `compare` of a range of another type (§7.3, §7.4).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum Iteration<'db> {
    Listed(Filling<'db>),
    Stepped {
        next: Filling<'db>,
        compare: Filling<'db>,
    },
}

impl<'db> Iteration<'db> {
    pub(crate) fn functions(&self) -> Vec<&Filling<'db>> {
        match self {
            Iteration::Listed(list) => vec![list],
            Iteration::Stepped { next, compare } => vec![next, compare],
        }
    }
}

/// A `?.` access on a value that can be `Empty` (§6.8).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Optional<'db> {
    /// The receiver's members that are not `Empty`, which the access sees.
    pub present: Ty<'db>,
    /// What the access gives.
    pub result: Ty<'db>,
    /// What the whole gives when the receiver is `Empty`.
    pub empty: Ty<'db>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, crag_db::SalsaValue)]
pub struct InferenceResult<'db> {
    /// By `ExprId`, `PatId`, `BindingId` and `TypeRefId`. What failed to
    /// type has the error type.
    pub exprs: Vec<Option<Ty<'db>>>,
    pub pats: Vec<Option<Ty<'db>>>,
    pub bindings: Vec<Option<Ty<'db>>>,
    pub types: Vec<Option<Ty<'db>>>,
    /// What each call, method call, field access and operator calls, by
    /// the `ExprId` of the call.
    pub callees: Vec<(ExprId, Callee<'db>)>,
    /// The type of a function's result, or of a module-level `let`'s
    /// value.
    pub result: Option<Ty<'db>>,
    /// Every `???` with the type it must have (§6.11).
    pub holes: Vec<(ExprId, Ty<'db>)>,
    /// What a `for` calls to walk what it iterates, by the iterable.
    pub iterations: Vec<(ExprId, Iteration<'db>)>,
    /// The `show` of its own that an interpolated value's type has, by the
    /// value (§19.11).
    pub shows: Vec<(ExprId, crate::generic::Filling<'db>)>,
    /// The trap handlers, by their `{ t -> … }`, with the trap type each
    /// takes; their bodies run in the function's frame (§8.3.1).
    pub trap_handlers: Vec<(ExprId, Ty<'db>)>,
    /// Every `?.` access on a value that can be `Empty` (§6.8).
    pub optional: Vec<(ExprId, Optional<'db>)>,
    /// The closure literals and named functions that become `Expr`
    /// values, whose code travels as trees (§18.6).
    pub sent: Vec<ExprId>,
    /// The consume calls made on a resource binding, which take its lock
    /// and end it (§23.3.4).
    pub consumes: Vec<ExprId>,
    /// What the body does beyond computing (§3.14).
    pub effects: EffectSet,
    /// Where its parameters and closures go (§11.5.8).
    pub escapes: Escapes,
    pub errors: Vec<TypeError<'db>>,
}

impl<'db> InferenceResult<'db> {
    pub fn expr(&self, id: ExprId) -> Option<Ty<'db>> {
        self.exprs.get(id.index()).copied().flatten()
    }

    pub fn pat(&self, id: PatId) -> Option<Ty<'db>> {
        self.pats.get(id.index()).copied().flatten()
    }

    pub fn binding(&self, id: BindingId) -> Option<Ty<'db>> {
        self.bindings.get(id.index()).copied().flatten()
    }

    /// The trap type a handler takes, if `id` is a trap handler's
    /// `{ t -> … }`.
    pub fn trap_handler(&self, id: ExprId) -> Option<Ty<'db>> {
        self.trap_handlers
            .iter()
            .find(|(e, _)| *e == id)
            .map(|(_, t)| *t)
    }

    pub fn iteration(&self, id: ExprId) -> Option<&Iteration<'db>> {
        self.iterations
            .iter()
            .find(|(e, _)| *e == id)
            .map(|(_, i)| i)
    }

    pub fn show(&self, id: ExprId) -> Option<&crate::generic::Filling<'db>> {
        self.shows.iter().find(|(e, _)| *e == id).map(|(_, f)| f)
    }

    pub fn optional(&self, id: ExprId) -> Option<&Optional<'db>> {
        self.optional.iter().find(|(e, _)| *e == id).map(|(_, o)| o)
    }

    /// Whether a call is a consume call on a resource binding.
    pub fn consumes(&self, id: ExprId) -> bool {
        self.consumes.contains(&id)
    }

    pub fn callee(&self, id: ExprId) -> Option<&Callee<'db>> {
        self.callees.iter().find(|(e, _)| *e == id).map(|(_, c)| c)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum Callee<'db> {
    /// A declared function.
    Function(ItemId<'db>),
    /// A generic function with its type arguments and slot fillings
    /// (§11.5.3).
    Instance(Instance<'db>),
    /// A slot of the generic function being checked, by its index.
    Slot(u32),
    /// A function value: a local function, a closure or a field.
    Value,
    /// The construction of a record or collection type (§6.7).
    Construct(Ty<'db>),
    /// `v.update(list)`: the receiver rebuilt as its own type with a
    /// field-update list (§6.7.1).
    Update(Ty<'db>),
    /// `A(x)` for a conditioned alias `A`: `x` checked against its
    /// conditions, giving an `A` or `Invalid` (§3.10.1).
    Refine(Ty<'db>),
    /// A call split by the members of its union arguments, or a function
    /// value that splits its parameters so (§4.6.1).
    Dispatch(Dispatch<'db>),
}

/// A lifted call: the arguments it splits and one call per combination
/// of their members (§11.5.5).
#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct Dispatch<'db> {
    /// The positional arguments split, the receiver first, or the
    /// parameters of a function value.
    pub args: Vec<usize>,
    /// The members of each, in the order of the union.
    pub members: Vec<Vec<Ty<'db>>>,
    /// One per combination of members, the last argument's member
    /// varying fastest.
    pub arms: Vec<DispatchArm<'db>>,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct DispatchArm<'db> {
    /// A declared function, an instance or a slot.
    pub callee: Callee<'db>,
    pub result: Ty<'db>,
}

impl<'db> Dispatch<'db> {
    /// The arm for the members at these indices, one per split argument.
    pub fn arm(&self, indices: &[usize]) -> &DispatchArm<'db> {
        let index = indices
            .iter()
            .zip(&self.members)
            .fold(0, |n, (&i, members)| n * members.len() + i);
        &self.arms[index]
    }
}

/// A node of a body, where an error is reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Site {
    Expr(ExprId),
    Pat(PatId),
    Type(TypeRefId),
    Binding(BindingId),
    /// The name of the declaration.
    Name,
}

impl Site {
    pub fn range(self, map: &BodySourceMap) -> Option<std::ops::Range<u32>> {
        match self {
            Site::Expr(id) => map.exprs.get(id.index()),
            Site::Pat(id) => map.pats.get(id.index()),
            Site::Type(id) => map.types.get(id.index()),
            Site::Binding(id) => map.bindings.get(id.index()),
            Site::Name => Some(&map.name),
        }
        .cloned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub struct TypeError<'db> {
    pub site: Site,
    pub kind: ErrorKind<'db>,
}

#[derive(Clone, Debug, PartialEq, Eq, crag_db::SalsaValue)]
pub enum ErrorKind<'db> {
    Mismatch {
        expected: Ty<'db>,
        found: Ty<'db>,
    },
    /// A literal that does not fit its type, or no type of the context.
    Literal {
        ty: Ty<'db>,
    },
    /// No function of this name accepts the arguments.
    NoMatch {
        name: Name<'db>,
        args: Vec<Ty<'db>>,
    },
    /// A lifted call whose members have no function that takes them
    /// (§4.6.1).
    NoLift {
        name: Name<'db>,
        members: Vec<Ty<'db>>,
    },
    /// Several do (§5.6.1).
    Ambiguous {
        name: Name<'db>,
        candidates: Vec<ItemId<'db>>,
    },
    ArgCount {
        expected: usize,
        found: usize,
    },
    /// A named argument that names no parameter.
    UnknownParam {
        name: Name<'db>,
    },
    /// A parameter without a default that no argument gives.
    MissingArg {
        name: Name<'db>,
    },
    NotCallable {
        ty: Ty<'db>,
    },
    NoField {
        ty: Ty<'db>,
        name: Name<'db>,
    },
    MissingField {
        name: Name<'db>,
    },
    UnknownField {
        name: Name<'db>,
    },
    /// `T(x)` where no `convert` makes a `T` of nothing (§5.6).
    NoConversion {
        from: Ty<'db>,
        to: Ty<'db>,
    },
    /// A literal where a conditioned alias is expected, or a record built
    /// of literals, that fails a condition of its type; or a literal whose
    /// condition the compiler cannot decide (§3.10.1).
    ConditionNotMet {
        alias: Ty<'db>,
        condition: String,
    },
    ConditionUndecided {
        alias: Ty<'db>,
        condition: String,
    },
    /// A grid literal whose rows differ in width (§12.3).
    RaggedGrid {
        row: usize,
        width: usize,
        found: usize,
    },
    /// A function that would make a type fit a form it forbids (§3.11).
    FitsBanned {
        ty: Ty<'db>,
        form: String,
    },
    /// A local function with type parameters (§5.6.4).
    GenericLocalFn,
    /// A form's function with type parameters of its own (§4.1).
    GenericSlot,
    /// `?.` on a value that cannot be `Empty` (§6.8).
    NeverEmpty {
        ty: Ty<'db>,
    },
    /// A spread in `v.update(list)`, whose list only changes fields
    /// (§6.7.1).
    SpreadInUpdate,
    /// A transform, or a path into the field, where no spread gives the
    /// field's current value (§6.7).
    NoCurrentValue {
        name: Name<'db>,
    },
    DuplicateField {
        name: Name<'db>,
    },
    NotIndexable {
        ty: Ty<'db>,
    },
    NotIterable {
        ty: Ty<'db>,
    },
    /// Nothing in the context fixes the type: an empty list, or a closure
    /// parameter without a type.
    CannotInfer,
    /// A pattern that no value of the subject's type can match.
    NeverMatches {
        pattern: Ty<'db>,
        subject: Ty<'db>,
    },
    TypeArgCount {
        expected: usize,
        found: usize,
    },
    /// `Fixed` without a scale, or a scale where a type is expected.
    TypeArgKind,
    /// A union written with a member another member contains (§3.6.1).
    Overlap {
        member: Ty<'db>,
        container: Ty<'db>,
    },
    /// An alias that refers to itself (§3.5).
    AliasCycle,
    /// A function whose success type depends on itself and is not written
    /// (§3.13.1), or, if it is `stated`, whose errors nest in each other
    /// without end (§3.13.2).
    RecursiveSuccess {
        function: ItemId<'db>,
        stated: bool,
    },
    /// A recursive group with members that state no success type, at the
    /// call that links them (§3.13.1).
    RecursiveGroup {
        members: Vec<ItemId<'db>>,
        missing: Vec<ItemId<'db>>,
    },
    /// A module-level value whose type depends on itself.
    ValueCycle {
        value: ItemId<'db>,
    },
    /// The `else` of a `let … else` that can finish normally (§7.1.1).
    MustLeave,
    /// A `dur` binding without its type annotation, the schema of the
    /// slot (§21.2).
    DurNeedsType,
    /// An `atomic` block whose `dur` bindings visibly come from two
    /// different store bindings (§21.6).
    MixedStores {
        first: Option<Name<'db>>,
        second: Option<Name<'db>>,
    },
    /// A record type or a form where a value is expected.
    NotAValue {
        name: Name<'db>,
    },
    /// A range over a type that does not fit `Discrete` (§7.4).
    NotDiscrete {
        ty: Ty<'db>,
    },
    /// A range whose constant ends decrease (§7.4).
    Decreasing,
    /// An arm, or an alternative of one, that earlier arms cover (§7.2).
    Unreachable,
    /// A `case` that misses a value, shown as a pattern.
    NotExhaustive {
        missing: String,
    },
    /// The pattern of a `let` or a `for` that misses a value.
    Refutable {
        missing: String,
    },
    /// `pass` anywhere but as the body of a `case` arm (§8.2).
    PassOutsideCase,
    /// A type parameter of a called generic function that neither the
    /// arguments nor the context fix.
    UninferredTypeArg {
        function: ItemId<'db>,
        name: Name<'db>,
    },
    /// Type arguments that do not fit the bounds of a generic function.
    Unfit(FitError<'db>),
    /// A `where` clause asks a form or a marker of a type that is no type
    /// parameter of the declaration (§4.4).
    SpecificRequirement {
        ty: Ty<'db>,
    },
    /// A use of a form whose function can also give an error that
    /// neither its signature states nor the form allows (§4 item 3).
    Unstated(crate::generic::Unstated<'db>),
    /// A `where` entry that names no form (§4.4).
    NotAForm {
        ty: Ty<'db>,
    },
    /// A bound that unites forms with types (§4.7).
    MixedBound,
    /// `check` or `expect` of a value without errors (§8.4).
    NoErrors {
        function: ItemId<'db>,
    },
    /// Two overloads of one module with the same parameter shape and
    /// incomparable bounds, without their combined overload (§5.6.1).
    MissingCombined {
        other: ItemId<'db>,
        signature: String,
    },
    /// An overload more specific than a `final` function (§5.6.1), each
    /// as its signature and module; `imported` when an import brings one.
    /// A parameter or result of a C function whose type C has no value
    /// of (§16.1); `out` for what an out parameter points to.
    NotCType {
        ty: Ty<'db>,
        out: bool,
    },
    /// Imports of one C library with different thread-safety markers
    /// (§16.4): this one's, and the other's with its module.
    ThreadingMismatch {
        library: String,
        here: &'static str,
        there: &'static str,
        module: String,
    },
    /// A `cLib` name that the package's manifest declares no `native`
    /// library for (§14.5.1).
    UndeclaredLibrary {
        library: String,
        package: String,
    },
    OutranksFinal {
        other: String,
        final_fn: String,
        imported: bool,
    },
    /// `check` of a value whose successes contain `Empty`, which its
    /// failure would merge with (§8.4).
    EmptyMerges,
    /// Effects a restricted context does not allow (§3.14): an `ext`
    /// access is told apart from other `io`.
    Effect {
        effects: EffectSet,
        ext: bool,
        restriction: Restriction,
    },
    /// A call of an `is Pure` function that passes it a function with
    /// effects.
    PureCall {
        function: ItemId<'db>,
    },
    /// A bindings-only value that is returned, stored, emitted or passed
    /// to an unknown function (§3.12, §9.2).
    BindingsOnly {
        what: BindingsOnly,
    },
    /// An escaping closure that captures a `var` (§6.4.1).
    EscapingVar {
        name: Name<'db>,
    },
    /// A ref resolved in another ref's `update` closure (§9.5).
    SecondRef,
    /// An `ext` accessed in an `ext` closure (§9.6).
    NestedExt,
    /// An `on` clause on a structural type (§11.4).
    HandlerOnStructural,
    /// An `on` clause whose kind is no type spreading `LifecycleHandler`
    /// with a handler form.
    NotALifecycleKind,
    /// A second handler of a kind.
    SecondHandler {
        kind: Name<'db>,
    },
    /// No function of the name fits a member of the kind's form.
    HandlerDoesNotFit {
        kind: Name<'db>,
        name: Name<'db>,
        form: Ty<'db>,
    },
    /// `on Dispose` on a type whose values are no boxes.
    DisposeOfNoBox,
    /// A closure written as a handler whose type fits no member of its
    /// kind's form, or several.
    ClosureDoesNotFit {
        kind: Name<'db>,
        form: Ty<'db>,
    },
    /// The form is `is Pure` and the handler has effects.
    HandlerNotPure {
        kind: Name<'db>,
        name: Name<'db>,
    },
    /// A `Str` resource that is not UTF-8 from this byte on (§18.4.1).
    NotUtf8 {
        ty: Ty<'db>,
        at: usize,
    },
    /// An `embed` of a type other than `Bytes` and `Str`, which needs an
    /// `on Embed` handler (§18.4.1).
    EmbedHandler {
        ty: Ty<'db>,
    },
    /// A type marked `is Solid` that is not (§3.11).
    NotSolid {
        ty: Ty<'db>,
        why: NotSolid<'db>,
    },
    /// A capture of an `is Pure` closure that is not `Solid` (§3.11).
    PureCapture {
        name: Name<'db>,
        ty: Ty<'db>,
        why: NotSolid<'db>,
    },
    /// `Expr[F]` of a type other than an `is Pure` function type (§18.6).
    ExprNotPure {
        ty: Ty<'db>,
    },
    /// A form that code sent as an `Expr` may not hold (§18.6).
    NotTransportable {
        form: Untransported,
    },
    /// A capture of a closure sent as an `Expr` that is a `ref`, an `ext`
    /// or a `dur`, which are bindings and never values (§18.6).
    CellCapture {
        name: Name<'db>,
        kind: BindingKind,
    },
    /// A local function from outside a closure sent as an `Expr`, which
    /// its tree cannot carry yet (§18.6).
    OuterFunction {
        name: Name<'db>,
    },
    /// A capture of a closure sent as an `Expr` that holds a `Secret`, at
    /// the path of fields given (§18.6).
    SecretCapture {
        name: Name<'db>,
        ty: Ty<'db>,
        path: Vec<Name<'db>>,
    },
    /// A function passed as an `Expr` that is not `pub`, so no receiver
    /// could resolve it (§18.6).
    PrivateExpr {
        function: ItemId<'db>,
    },
    /// A private `distinct` or `opaque` type that the tree of a closure
    /// sent as an `Expr` would name, itself or through the `helper` it
    /// bundles, so no receiver could resolve it (§18.6).
    PrivateTypeSent {
        ty: ItemId<'db>,
        opaque: bool,
        helper: Option<ItemId<'db>>,
    },
    /// A module-level `let` or `embed` whose value is not `Solid` (§5.5).
    ValueNotSolid {
        ty: Ty<'db>,
        why: NotSolid<'db>,
    },
    /// A signal type that is not `Solid` (§11.1).
    SignalNotSolid {
        ty: Ty<'db>,
        why: NotSolid<'db>,
    },
    /// A signal type that holds a `Secret`, at the path of fields given
    /// (§11.1).
    SecretInSignal {
        ty: Ty<'db>,
        path: Vec<Name<'db>>,
    },
    /// A marker where a type belongs: only a requirement may name one
    /// (§4.2).
    MarkerNotAType {
        marker: Marker,
    },
    /// A marker as a bound in brackets, `[T: Solid]`, which a `where`
    /// clause writes `T is Solid` (§4.2).
    MarkerBound {
        param: Name<'db>,
        marker: Marker,
    },
    /// `T is X` where `X` is not a marker that describes types (§4.2).
    NotAMarker,
    /// A `let`, `var` or `ref` binding of a resource type (§23.1).
    ResourceBinding {
        name: Option<Name<'db>>,
        ty: Ty<'db>,
        kind: BindingKind,
    },
    /// A borrowed resource stored in a data structure or a ref, returned,
    /// or captured by a closure that escapes (§23.3.3).
    ResourceEscape {
        ty: Ty<'db>,
        how: Escape,
    },
    /// An acquirer call or the constructor of a resource type that is
    /// neither the initializer of an `ext` binding nor the result of an
    /// acquirer (§23.3.1).
    AcquirerPosition {
        ty: Ty<'db>,
    },
    /// A resource not released on a path out of its owner's scope, with
    /// the consume functions that would end it (§23.3.4 rule 1).
    ResourceNotReleased {
        name: Name<'db>,
        exit: Exit,
        consumes: Vec<Name<'db>>,
    },
    /// A resource used after the consume call `consume`, or released a
    /// second time (§23.3.4 rule 2).
    ResourceUsedAfterRelease {
        name: Name<'db>,
        consume: Name<'db>,
        again: bool,
        /// The closure that captured the resource and is used in its
        /// place, by its binding.
        through: Option<Name<'db>>,
    },
    /// A consume call on a binding inside what an `on` handler covers that
    /// names the binding: the handler may run afterwards (ruling 15 of
    /// 2026-12-24; §11.3, §8.3.1, §23.3.4 rule 2).
    ReleaseUnderHandler {
        name: Name<'db>,
        consume: Name<'db>,
    },
    /// A consume call where the owner's scope is not: in a closure, a
    /// combinator branch, a group task, an `atomic` block or an update
    /// closure (§23.3.4 rule 4).
    ReleaseOutsideOwner {
        name: Name<'db>,
        atomic: bool,
    },
    /// A consume call on a borrow (§23.3.3 rules 2 and 4).
    ReleaseOfBorrow {
        consume: Name<'db>,
        ty: Ty<'db>,
    },
    /// Paths that join with a resource released on some and not on the
    /// others, each named as the message says it (§23.3.4 rule 3).
    ResourceStatesDiffer {
        name: Name<'db>,
        released: Vec<String>,
        live: Vec<String>,
    },
    /// A type that declares a resource form and does not define these
    /// functions of it in its own module (§23.2 rule 3).
    ResourceFormFunctions {
        ty: Ty<'db>,
        form: Name<'db>,
        missing: Vec<Name<'db>>,
    },
    /// A type that declares a resource form and is neither `opaque` nor
    /// `distinct` (§23.2 rule 3).
    ResourceTypeNotNominal {
        ty: Ty<'db>,
        form: Name<'db>,
    },
    /// A consume call inside a loop, on a binding declared outside it
    /// (§23.3.4 rule 2).
    ReleaseInLoop {
        name: Name<'db>,
    },
    /// A resource form without exactly one type parameter (§23.2 rule 4).
    ResourceFormParameters {
        found: usize,
    },
    /// A consume function whose result contains a resource type (§23.2
    /// rule 6).
    ConsumeResult {
        function: Name<'db>,
        result: Ty<'db>,
    },
    /// An `ext` initializer with other members than the resource and no
    /// `else` part (§23.3.1).
    ExtInitializerElse {
        resource: Ty<'db>,
        others: Ty<'db>,
    },
    /// A direct call of the function a resource type names in
    /// `on Dispose` (§23.2 rule 3).
    DisposeHandlerCall {
        function: ItemId<'db>,
        ty: Ty<'db>,
    },
    /// A call on a resource binding that is neither `use` with a closure
    /// nor a consume call (§23.3.2).
    ResourceBindingCall {
        name: Name<'db>,
        ty: Ty<'db>,
        consumes: Vec<Name<'db>>,
    },
    /// An `ext` initializer whose type has more than one resource member
    /// (ruling 5 of 2026-12-23; §23.3.1).
    ExtInitializerResources {
        resources: Vec<Ty<'db>>,
    },
    /// A value of the resource type `ty`, alone or inside `found`, where
    /// a type is expected that it fits only as a plain record: the value
    /// would leave the resource types (ruling 10 of 2026-12-23; §23.3.3
    /// rule 1).
    ResourceWidened {
        ty: Ty<'db>,
        found: Ty<'db>,
        expected: Ty<'db>,
    },
    /// A type that holds a resource, as its parent or in a field, and
    /// names no resource form (§23.1 item 2, §23.5.4).
    ResourceInValueType {
        ty: Ty<'db>,
        /// The field, or none for the parent.
        field: Option<Name<'db>>,
        resource: Ty<'db>,
        /// Whether the type is `opaque` or `distinct`, as it must be too.
        nominal: bool,
    },
    /// `is Resource` on a type that names no resource form, or `is not
    /// Resource` on one that does (§3.11; ruling 32 of 2026-12-25).
    FalseResourceMarker {
        ty: Ty<'db>,
        negated: bool,
    },
    /// A resource type declared with a parent that is no resource type
    /// (ruling 10 of 2026-12-23).
    ResourceParent {
        ty: Ty<'db>,
        parent: Ty<'db>,
    },
    /// Something core inference does not handle yet; later milestones of
    /// the Implementation Plan add it.
    Unsupported(&'static str),
}

/// How a borrowed resource would outlive its call (§23.3.3 rule 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Escape {
    Stored,
    Returned,
    Captured,
}

/// A way out of the scope that owns a resource (§23.3.4 rule 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crag_db::SalsaValue)]
pub enum Exit {
    Return,
    /// A `pass` arm, which hands an error value to the caller (§8.2).
    Pass,
    End,
}

impl<'db> ErrorKind<'db> {
    /// The code of the error (Implementation Plan §11.12.2).
    pub fn code(&self) -> crag_diag::DiagCode {
        match self {
            ErrorKind::Unfit(fit) => fit.code(),
            ErrorKind::Mismatch { .. } => crag_diag::MISMATCH,
            ErrorKind::Literal { .. } => crag_diag::LITERAL_DOES_NOT_FIT,
            ErrorKind::NoMatch { .. } => crag_diag::NO_MATCH,
            ErrorKind::NoLift { .. } => crag_diag::NO_LIFT,
            ErrorKind::Ambiguous { .. } => crag_diag::AMBIGUOUS,
            ErrorKind::ArgCount { .. } => crag_diag::ARG_COUNT,
            ErrorKind::UnknownParam { .. } => crag_diag::UNKNOWN_PARAM,
            ErrorKind::MissingArg { .. } => crag_diag::MISSING_ARG,
            ErrorKind::NotCallable { .. } => crag_diag::NOT_CALLABLE,
            ErrorKind::NoField { .. } => crag_diag::NO_FIELD,
            ErrorKind::MissingField { .. } => crag_diag::MISSING_FIELD,
            ErrorKind::UnknownField { .. } => crag_diag::UNKNOWN_FIELD,
            ErrorKind::NoConversion { .. } => crag_diag::NO_CONVERSION,
            ErrorKind::ConditionNotMet { .. } => crag_diag::CONDITION_NOT_MET,
            ErrorKind::ConditionUndecided { .. } => crag_diag::CONDITION_UNDECIDED,
            ErrorKind::RaggedGrid { .. } => crag_diag::RAGGED_GRID,
            ErrorKind::FitsBanned { .. } => crag_diag::FITS_BANNED,
            ErrorKind::GenericLocalFn { .. } => crag_diag::GENERIC_LOCAL_FN,
            ErrorKind::GenericSlot { .. } => crag_diag::GENERIC_SLOT,
            ErrorKind::NeverEmpty { .. } => crag_diag::NEVER_EMPTY,
            ErrorKind::SpreadInUpdate { .. } => crag_diag::SPREAD_IN_UPDATE,
            ErrorKind::NoCurrentValue { .. } => crag_diag::NO_CURRENT_VALUE,
            ErrorKind::DuplicateField { .. } => crag_diag::DUPLICATE_FIELD,
            ErrorKind::NotIndexable { .. } => crag_diag::NOT_INDEXABLE,
            ErrorKind::NotIterable { .. } => crag_diag::NOT_ITERABLE,
            ErrorKind::CannotInfer { .. } => crag_diag::CANNOT_INFER,
            ErrorKind::NeverMatches { .. } => crag_diag::NEVER_MATCHES,
            ErrorKind::TypeArgCount { .. } => crag_diag::TYPE_ARG_COUNT,
            ErrorKind::TypeArgKind { .. } => crag_diag::TYPE_ARG_KIND,
            ErrorKind::Overlap { .. } => crag_diag::OVERLAP,
            ErrorKind::AliasCycle { .. } => crag_diag::ALIAS_CYCLE,
            ErrorKind::RecursiveSuccess { .. } => crag_diag::RECURSIVE_SUCCESS,
            ErrorKind::RecursiveGroup { .. } => crag_diag::RECURSIVE_GROUP,
            ErrorKind::ValueCycle { .. } => crag_diag::VALUE_CYCLE,
            ErrorKind::MustLeave { .. } => crag_diag::MUST_LEAVE,
            ErrorKind::DurNeedsType => crag_diag::DUR_NEEDS_TYPE,
            ErrorKind::MixedStores { .. } => crag_diag::MIXED_STORES,
            ErrorKind::NotAValue { .. } => crag_diag::NOT_A_VALUE,
            ErrorKind::NotDiscrete { .. } => crag_diag::NOT_DISCRETE,
            ErrorKind::Decreasing { .. } => crag_diag::DECREASING,
            ErrorKind::Unreachable { .. } => crag_diag::UNREACHABLE,
            ErrorKind::NotExhaustive { .. } => crag_diag::NOT_EXHAUSTIVE,
            ErrorKind::Refutable { .. } => crag_diag::REFUTABLE,
            ErrorKind::PassOutsideCase { .. } => crag_diag::PASS_OUTSIDE_CASE,
            ErrorKind::UninferredTypeArg { .. } => crag_diag::UNINFERRED_TYPE_ARG,
            ErrorKind::NotAForm { .. } => crag_diag::NOT_A_FORM,
            ErrorKind::SpecificRequirement { .. } => crag_diag::SPECIFIC_REQUIREMENT,
            ErrorKind::Unstated(..) => crag_diag::UNSTATED_ERROR,
            ErrorKind::MixedBound { .. } => crag_diag::MIXED_BOUND,
            ErrorKind::NoErrors { .. } => crag_diag::NO_ERRORS,
            ErrorKind::MissingCombined { .. } => crag_diag::MISSING_COMBINED,
            ErrorKind::NotCType { .. } => crag_diag::NOT_C_TYPE,
            ErrorKind::ThreadingMismatch { .. } => crag_diag::THREADING_MISMATCH,
            ErrorKind::UndeclaredLibrary { .. } => crag_diag::UNDECLARED_LIBRARY,
            ErrorKind::OutranksFinal { .. } => crag_diag::OUTRANKS_FINAL,
            ErrorKind::EmptyMerges { .. } => crag_diag::EMPTY_MERGES,
            ErrorKind::Effect { .. } => crag_diag::EFFECT,
            ErrorKind::PureCall { .. } => crag_diag::PURE_CALL,
            ErrorKind::BindingsOnly { .. } => crag_diag::BINDINGS_ONLY,
            ErrorKind::EscapingVar { .. } => crag_diag::ESCAPING_VAR,
            ErrorKind::SecondRef { .. } => crag_diag::SECOND_REF,
            ErrorKind::NestedExt { .. } => crag_diag::NESTED_EXT,
            ErrorKind::HandlerOnStructural { .. } => crag_diag::HANDLER_ON_STRUCTURAL,
            ErrorKind::NotALifecycleKind { .. } => crag_diag::NOT_A_LIFECYCLE_KIND,
            ErrorKind::SecondHandler { .. } => crag_diag::SECOND_HANDLER,
            ErrorKind::HandlerDoesNotFit { .. } => crag_diag::HANDLER_DOES_NOT_FIT,
            ErrorKind::DisposeOfNoBox { .. } => crag_diag::DISPOSE_OF_NO_BOX,
            ErrorKind::ClosureDoesNotFit { .. } => crag_diag::CLOSURE_DOES_NOT_FIT,
            ErrorKind::HandlerNotPure { .. } => crag_diag::HANDLER_NOT_PURE,
            ErrorKind::NotUtf8 { .. } => crag_diag::NOT_UTF8,
            ErrorKind::EmbedHandler { .. } => crag_diag::EMBED_HANDLER,
            ErrorKind::NotSolid { .. } => crag_diag::NOT_SOLID,
            ErrorKind::PureCapture { .. } => crag_diag::PURE_CAPTURE,
            ErrorKind::ExprNotPure { .. } => crag_diag::EXPR_NOT_PURE,
            ErrorKind::NotTransportable { .. } => crag_diag::NOT_TRANSPORTABLE,
            ErrorKind::CellCapture { .. } => crag_diag::CELL_CAPTURE,
            ErrorKind::OuterFunction { .. } => crag_diag::OUTER_FUNCTION,
            ErrorKind::SecretCapture { .. } => crag_diag::SECRET_CAPTURE,
            ErrorKind::PrivateExpr { .. } => crag_diag::PRIVATE_EXPR,
            ErrorKind::PrivateTypeSent { .. } => crag_diag::PRIVATE_TYPE_SENT,
            ErrorKind::ValueNotSolid { .. } => crag_diag::VALUE_NOT_SOLID,
            ErrorKind::SignalNotSolid { .. } => crag_diag::SIGNAL_NOT_SOLID,
            ErrorKind::SecretInSignal { .. } => crag_diag::SECRET_IN_SIGNAL,
            ErrorKind::MarkerNotAType { .. } => crag_diag::MARKER_NOT_A_TYPE,
            ErrorKind::MarkerBound { .. } => crag_diag::MARKER_BOUND,
            ErrorKind::NotAMarker { .. } => crag_diag::NOT_A_MARKER,
            ErrorKind::ResourceBinding { .. } => crag_diag::RESOURCE_BINDING,
            ErrorKind::ResourceEscape { .. } => crag_diag::RESOURCE_ESCAPE,
            ErrorKind::AcquirerPosition { .. } => crag_diag::ACQUIRER_POSITION,
            ErrorKind::ResourceNotReleased { .. } => crag_diag::RESOURCE_NOT_RELEASED,
            ErrorKind::ResourceUsedAfterRelease { .. } => crag_diag::RESOURCE_USED_AFTER_RELEASE,
            ErrorKind::ReleaseUnderHandler { .. } => crag_diag::RESOURCE_USED_AFTER_RELEASE,
            ErrorKind::ReleaseOutsideOwner { .. } => crag_diag::RELEASE_OUTSIDE_OWNER,
            ErrorKind::ReleaseOfBorrow { .. } => crag_diag::RELEASE_OF_BORROW,
            ErrorKind::ResourceStatesDiffer { .. } => crag_diag::RESOURCE_STATES_DIFFER,
            ErrorKind::ResourceFormFunctions { .. } => crag_diag::RESOURCE_FORM_FUNCTIONS,
            ErrorKind::ResourceTypeNotNominal { .. } => crag_diag::RESOURCE_TYPE_NOT_NOMINAL,
            ErrorKind::ReleaseInLoop { .. } => crag_diag::RELEASE_IN_LOOP,
            ErrorKind::ResourceFormParameters { .. } => crag_diag::RESOURCE_FORM_PARAMETERS,
            ErrorKind::ConsumeResult { .. } => crag_diag::CONSUME_RESULT,
            ErrorKind::ExtInitializerElse { .. } => crag_diag::EXT_INITIALIZER_ELSE,
            ErrorKind::DisposeHandlerCall { .. } => crag_diag::DISPOSE_HANDLER_CALL,
            ErrorKind::ResourceBindingCall { .. } => crag_diag::RESOURCE_BINDING_CALL,
            ErrorKind::ExtInitializerResources { .. } => crag_diag::EXT_INITIALIZER_RESOURCES,
            ErrorKind::ResourceWidened { .. } => crag_diag::RESOURCE_ESCAPE,
            ErrorKind::ResourceParent { .. } => crag_diag::RESOURCE_PARENT,
            ErrorKind::ResourceInValueType { .. } => crag_diag::RESOURCE_IN_VALUE_TYPE,
            ErrorKind::FalseResourceMarker { .. } => crag_diag::FALSE_RESOURCE_MARKER,
            ErrorKind::Unsupported { .. } => crag_diag::UNSUPPORTED,
        }
    }
    pub fn message(&self, db: &'db dyn Db) -> String {
        let name = |n: &Name<'db>| n.text(db).clone();
        let item = |i: &ItemId<'db>| i.name(db).text(db).clone();
        match self {
            ErrorKind::Mismatch { expected, found } => format!(
                "expected {}, found {}",
                expected.display(db),
                found.display(db)
            ),
            ErrorKind::Literal { ty } => format!("the literal does not fit {}", ty.display(db)),
            ErrorKind::NoMatch { name: n, args } => format!(
                "no function `{}` takes ({})",
                name(n),
                args.iter()
                    .map(|t| t.display(db))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ErrorKind::NoLift { name: n, members } => format!(
                "no function `{}` takes ({}), which union lifting needs for each member",
                name(n),
                members
                    .iter()
                    .map(|t| t.display(db))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ErrorKind::Ambiguous {
                name: n,
                candidates,
            } => format!(
                "the call of `{}` fits {} functions",
                name(n),
                candidates.len()
            ),
            ErrorKind::ArgCount { expected, found } => {
                format!("expected {expected} arguments, found {found}")
            }
            ErrorKind::UnknownParam { name: n } => format!("there is no parameter `{}`", name(n)),
            ErrorKind::MissingArg { name: n } => format!("the argument `{}` is missing", name(n)),
            ErrorKind::NotCallable { ty } => format!("{} cannot be called", ty.display(db)),
            ErrorKind::NoField { ty, name: n } => {
                format!("{} has no field `{}`", ty.display(db), name(n))
            }
            ErrorKind::MissingField { name: n } => format!("the field `{}` is missing", name(n)),
            ErrorKind::UnknownField { name: n } => format!("there is no field `{}`", name(n)),
            ErrorKind::NoConversion { from, to } => format!(
                "no `convert` turns {} into {}",
                from.display(db),
                to.display(db)
            ),
            ErrorKind::ConditionNotMet { alias, condition } => format!(
                "the value fails the condition `{condition}` of {}",
                alias.display(db)
            ),
            ErrorKind::ConditionUndecided { alias, condition } => format!(
                "the condition `{condition}` of {} cannot be decided here; convert with `{}(…)`",
                alias.display(db),
                alias.display(db)
            ),
            ErrorKind::RaggedGrid { row, width, found } => format!(
                "row {row} of the grid has {found} cells, the first {width}; a grid's rows are of one width"
            ),
            ErrorKind::FitsBanned { ty, form } => format!(
                "{} is `not {form}`, so no function may make it fit `{form}`",
                ty.display(db)
            ),
            ErrorKind::GenericLocalFn => {
                "a local function has no type parameters; a generic helper belongs at module level"
                    .into()
            }
            ErrorKind::GenericSlot => {
                "a form's function has no type parameters of its own; make them the form's".into()
            }
            ErrorKind::NeverEmpty { ty } => format!(
                "{} cannot be `Empty`, so `?.` would never stop; write `.`",
                ty.display(db)
            ),
            ErrorKind::SpreadInUpdate => {
                "`update` changes the value's fields; a spread has no place in its list".into()
            }
            ErrorKind::NoCurrentValue { name: n } => format!(
                "`{}` has no current value to change; spread a value that has the field",
                name(n)
            ),
            ErrorKind::DuplicateField { name: n } => {
                format!("the field `{}` is given twice", name(n))
            }
            ErrorKind::NotIndexable { ty } => format!("{} cannot be indexed", ty.display(db)),
            ErrorKind::NotIterable { ty } => format!("{} cannot be iterated", ty.display(db)),
            ErrorKind::CannotInfer => "the type cannot be inferred here; write it".into(),
            ErrorKind::NeverMatches { pattern, subject } => format!(
                "a {} pattern never matches a {}",
                pattern.display(db),
                subject.display(db)
            ),
            ErrorKind::TypeArgCount { expected, found } => {
                format!("expected {expected} type arguments, found {found}")
            }
            ErrorKind::TypeArgKind => "`Fixed` takes a number of digits, other types a type".into(),
            ErrorKind::Overlap { member, container } => format!(
                "{} is already part of {}",
                member.display(db),
                container.display(db)
            ),
            ErrorKind::AliasCycle => "the alias refers to itself".into(),
            ErrorKind::RecursiveSuccess {
                function,
                stated: true,
            } => format!(
                "the errors of `{}` nest in each other without end, so no type holds them",
                item(function)
            ),
            ErrorKind::RecursiveSuccess { function, .. } => format!(
                "`{}` is recursive, so it must state its success type",
                item(function)
            ),
            ErrorKind::RecursiveGroup { members, missing } => {
                let list = |items: &[ItemId<'db>]| {
                    let names: Vec<String> =
                        items.iter().map(|i| format!("`{}`", item(i))).collect();
                    match names.split_last() {
                        Some((last, [])) => last.clone(),
                        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
                        None => String::new(),
                    }
                };
                let (verb, what) = match missing.len() {
                    1 => ("its", "success type"),
                    _ => ("their", "success types"),
                };
                format!(
                    "this call makes {} recursive, so {} must state {verb} {what}",
                    list(members),
                    list(missing)
                )
            }
            ErrorKind::ValueCycle { value } => {
                format!("the value `{}` depends on itself", item(value))
            }
            ErrorKind::MustLeave => "the `else` of a `let … else` must leave".into(),
            ErrorKind::DurNeedsType => {
                "a `dur` binding needs its type annotation, the schema of the slot".into()
            }
            ErrorKind::MixedStores { first, second } => {
                let of = |n: &Option<Name<'db>>| match n {
                    Some(n) => format!("`{}`", name(n)),
                    None => "another binding".into(),
                };
                format!(
                    "this `atomic` block touches `dur` bindings of two stores, {} and {}; \
                     a storage transaction never spans two stores",
                    of(first),
                    of(second)
                )
            }
            ErrorKind::NotAValue { name: n } => format!("`{}` is not a value", name(n)),
            ErrorKind::NotDiscrete { ty } => {
                format!("{} is not Discrete, so it forms no range", ty.display(db))
            }
            ErrorKind::Decreasing => {
                "the range decreases; its first end must not exceed its last".into()
            }
            ErrorKind::Unreachable => "the pattern is unreachable; earlier arms cover it".into(),
            ErrorKind::NotExhaustive { missing } => {
                format!("the `case` does not cover `{missing}`")
            }
            ErrorKind::Refutable { missing } => {
                format!("the pattern does not cover `{missing}`")
            }
            ErrorKind::PassOutsideCase => "`pass` stands only as the body of a `case` arm".into(),
            ErrorKind::UninferredTypeArg { function, name: n } => format!(
                "the type parameter `{}` of `{}` cannot be inferred",
                name(n),
                item(function)
            ),
            ErrorKind::Unfit(fit) => fit.message(db),
            ErrorKind::NotAForm { ty } => format!("{} is not a form", ty.display(db)),
            ErrorKind::SpecificRequirement { ty } => format!(
                "a `where` clause requires something of a type parameter of the declaration, \
                 and {} is none: call its functions without a requirement",
                ty.display(db)
            ),
            ErrorKind::Unstated(u) => format!(
                "`{}` fills a form here with the type {}, but it can also give {}, which neither \
                 its signature states nor the form allows",
                u.function.name(db).text(db),
                u.ty.display(db),
                u.errors.display(db)
            ),
            ErrorKind::NotSolid { ty, why } => why.message(db, *ty),
            ErrorKind::PureCapture { name, ty, why } => format!(
                "an `is Pure` closure captures only Solid values, and `{}` is not: {}",
                name.text(db),
                why.message(db, *ty)
            ),
            ErrorKind::ExprNotPure { ty } => format!(
                "`Expr` takes an `is Pure` function type, and {} is not one",
                ty.display(db)
            ),
            ErrorKind::NotTransportable { form } => {
                format!("code sent as an `Expr` cannot hold {}", form.text())
            }
            ErrorKind::CellCapture { name, kind } => format!(
                "code sent as an `Expr` cannot capture the {} `{}`, which is a binding and not a value",
                match kind {
                    BindingKind::Ext => "`ext`",
                    BindingKind::Dur => "`dur`",
                    _ => "`ref`",
                },
                name.text(db)
            ),
            ErrorKind::OuterFunction { name } => format!(
                "code sent as an `Expr` cannot call the local function `{}` from outside it yet",
                name.text(db)
            ),
            ErrorKind::SecretCapture { name, ty, path } => match path.is_empty() {
                true => format!(
                    "code sent as an `Expr` captures no secrets, and `{}` is a {}",
                    name.text(db),
                    ty.display(db)
                ),
                false => {
                    let path: Vec<&str> = path.iter().map(|n| n.text(db).as_str()).collect();
                    format!(
                        "code sent as an `Expr` captures no secrets, and the field `{}` of `{}` holds one",
                        path.join("."),
                        name.text(db)
                    )
                }
            },
            ErrorKind::PrivateExpr { function } => format!(
                "only a `pub` function can be passed as an `Expr`, and `{}` is not `pub`",
                item(function)
            ),
            ErrorKind::PrivateTypeSent { ty, opaque, helper } => {
                let kind = if *opaque { "opaque" } else { "distinct" };
                match helper {
                    None => format!(
                        "code sent as an `Expr` names only types a receiver can resolve, and the \
                         {kind} type `{}` is not `pub`",
                        item(ty)
                    ),
                    Some(helper) => format!(
                        "code sent as an `Expr` names only types a receiver can resolve, and \
                         `{}`, which it bundles, names the {kind} type `{}`, which is not `pub`",
                        item(helper),
                        item(ty)
                    ),
                }
            }
            ErrorKind::ValueNotSolid { ty, why } => format!(
                "a module-level binding holds only Solid values, and this is not: {}",
                why.message(db, *ty)
            ),
            ErrorKind::SignalNotSolid { ty, why } => {
                format!("a signal type must be Solid: {}", why.message(db, *ty))
            }
            ErrorKind::SecretInSignal { ty, path } => match path.is_empty() {
                true => format!("{} is a signal type and is `Secret`", ty.display(db)),
                false => {
                    let path: Vec<&str> = path.iter().map(|n| n.text(db).as_str()).collect();
                    format!(
                        "a signal holds no secrets, but the field `{}` of {} holds one",
                        path.join("."),
                        ty.display(db)
                    )
                }
            },
            ErrorKind::MarkerNotAType { marker } => format!(
                "`{}` is a marker, which only a requirement may name, as in `where T is {}`",
                marker.name(),
                marker.name()
            ),
            ErrorKind::MarkerBound { param, marker } => format!(
                "a marker is required in a `where` clause: `where {} is {}`",
                param.text(db),
                marker.name()
            ),
            ErrorKind::NotAMarker => "only a marker that describes types can be required of a type parameter: `Solid`, `Pure`, `Secret`, `Storable`, `Immediate`, `Deferred` or `Resource`".into(),
            ErrorKind::MixedBound => "a bound unites forms or types, not both".into(),
            ErrorKind::NoErrors { function } => {
                format!("`{}` of a value that has no errors", item(function))
            }
            ErrorKind::MissingCombined { other, signature } => format!(
                "this overload and an earlier `{}` take the same parameters with incomparable bounds; add `{signature}`",
                item(other)
            ),
            ErrorKind::NotCType { ty, out: false } => format!(
                "{} is no C type here; a C function takes sized integers, `Float`, `CF32`, `CPtr[T]`, `CStr` and `Option[CStr]`, and `Float` with any of `NaN`, `PosInfinity` and `NegInfinity`; a result may also be `Str`, `Option[Str]` or `()`",
                ty.display(db)
            ),
            ErrorKind::NotCType { ty, out: true } => format!(
                "an out parameter cannot point to {}; it takes a sized integer, `Float`, `CF32` or `CPtr[T]`",
                ty.display(db)
            ),
            ErrorKind::ThreadingMismatch {
                library,
                here,
                there,
                module,
            } => format!(
                "`cLib(\"{library}\")` is imported as {here} here but as {there} in `{module}`; every import of a library states the same marker"
            ),
            ErrorKind::UndeclaredLibrary { library, package } => format!(
                "package {package} declares no native library `{library}`; add `native {library} \"<file>\"` to its manifest"
            ),
            ErrorKind::OutranksFinal {
                other,
                final_fn,
                imported,
            } => format!(
                "{other} is more specific than the final {final_fn}, which no overload may outrank; {}",
                if *imported {
                    "import one of them selectively or rename one with `as`"
                } else {
                    "rename one"
                }
            ),
            ErrorKind::EmptyMerges => {
                "`check` of a value that can be `Empty` would merge success and failure".into()
            }
            ErrorKind::Effect {
                effects,
                ext,
                restriction,
            } => {
                let context = match restriction {
                    Restriction::Pure => "an `is Pure` function",
                    Restriction::Atomic => "an `atomic` block",
                    Restriction::Update => "an `update` closure",
                    Restriction::Default => "a field default",
                };
                if *ext {
                    format!("this accesses an `ext`, which {context} does not allow")
                } else {
                    let names: Vec<String> =
                        effects.names().iter().map(|n| format!("`{n}`")).collect();
                    let s = if names.len() == 1 { "" } else { "s" };
                    format!(
                        "this has the effect{s} {}, which {context} does not allow",
                        names.join(", ")
                    )
                }
            }
            ErrorKind::PureCall { function } => format!(
                "`{}` is Pure, so the functions passed to it must have no effects",
                item(function)
            ),
            ErrorKind::BindingsOnly { what } => {
                let what = match what {
                    BindingsOnly::Ref => "a ref",
                    BindingsOnly::Ext => "an `ext` cell",
                    BindingsOnly::Dur => "a `dur` cell",
                    BindingsOnly::Slot => "a slot",
                    BindingsOnly::Closure => "a closure that carries a ref",
                    BindingsOnly::Lazy => "a `lazy` value that carries a ref",
                };
                format!(
                    "{what} is bindings-only: it cannot be returned, stored, emitted or passed to an unknown function"
                )
            }
            ErrorKind::EscapingVar { name: n } => format!(
                "this closure escapes, so it cannot capture the `var` `{}`",
                name(n)
            ),
            ErrorKind::SecondRef => {
                "an `update` closure resolves only its own ref; update several in an `atomic` block"
                    .into()
            }
            ErrorKind::NestedExt => {
                "an `ext` closure accesses no other `ext`, so that locks never nest".into()
            }
            ErrorKind::HandlerOnStructural => {
                "a lifecycle handler needs a nominal type: declare it `distinct` or `opaque`".into()
            }
            ErrorKind::NotALifecycleKind => {
                "this is no lifecycle kind: a type spreading `LifecycleHandler` with a handler form"
                    .into()
            }
            ErrorKind::SecondHandler { kind } => {
                format!("the type already declares a handler of `{}`", name(kind))
            }
            ErrorKind::DisposeOfNoBox => {
                "only a record type has values whose lives end, so only it takes an `on Dispose` handler".into()
            }
            ErrorKind::ClosureDoesNotFit { kind, form } => format!(
                "this closure must fit exactly one member of the form of `{}`: {}",
                name(kind),
                form.display(db)
            ),
            ErrorKind::HandlerDoesNotFit {
                kind,
                name: n,
                form,
            } => format!(
                "no function `{}` fits the form of `{}`: {}",
                name(n),
                name(kind),
                form.display(db)
            ),
            ErrorKind::HandlerNotPure { kind, name: n } => format!(
                "a handler of `{}` is Pure, and `{}` has effects",
                name(kind),
                name(n)
            ),
            ErrorKind::NotUtf8 { ty, at } => format!(
                "an `embed` of `{}` needs UTF-8, which the resource is not at byte {at}",
                ty.display(db)
            ),
            ErrorKind::EmbedHandler { ty } => format!(
                "an `embed` of `{}` needs an `on Embed` handler, which `{}` does not declare; an \
                 `embed` of `Bytes` or `Str` needs none",
                ty.display(db),
                ty.display(db)
            ),
            ErrorKind::ResourceBinding { name: n, ty, kind } => {
                let keyword = match kind {
                    BindingKind::Var => "var",
                    BindingKind::Ref => "ref",
                    _ => "let",
                };
                let fix = match n {
                    Some(n) => format!("`ext {} = …`", name(n)),
                    None => "an `ext` binding in the function that uses it".into(),
                };
                format!(
                    "{} is a resource type, which a `{keyword}` cannot bind: only an `ext` binding \
                     names a resource; write {fix}",
                    ty.display(db)
                )
            }
            ErrorKind::ResourceEscape { ty, how } => {
                let how = match how {
                    Escape::Stored => "cannot be stored in a data structure or a ref",
                    Escape::Returned => {
                        "cannot be returned; only its owner, an `ext` binding, ends it"
                    }
                    Escape::Captured => "cannot be captured by a closure that escapes",
                };
                format!(
                    "this {} is a borrowed resource, the value for one call: it {how}",
                    ty.display(db)
                )
            }
            ErrorKind::AcquirerPosition { ty } => format!(
                "this makes a resource, a {}, which only the initializer of an `ext` binding or \
                 the result of an acquirer may take",
                ty.display(db)
            ),
            ErrorKind::ResourceNotReleased {
                name: n,
                exit,
                consumes,
            } => {
                let exit = match exit {
                    Exit::Return => "at this `return`",
                    Exit::Pass => "where this `pass` hands a value on",
                    Exit::End => "at the end of its scope",
                };
                if consumes.is_empty() {
                    return format!(
                        "the resource `{}` is not released {exit}, and nothing says what ends \
                         it: its type is only known to be a resource; bound the type parameter \
                         by a resource form, as `T: Closable`, and call its consume function",
                        name(n)
                    );
                }
                format!(
                    "the resource `{}` is not released {exit}; call {} on it on every path",
                    name(n),
                    calls(db, consumes)
                )
            }
            ErrorKind::ResourceUsedAfterRelease {
                name: n,
                consume,
                again,
                through,
            } => {
                let what = match again {
                    true => "released a second time",
                    false => "used",
                };
                match through {
                    Some(holder) => format!(
                        "`{2}` holds the resource `{0}` and is used after `{0}.{1}()` released \
                         it",
                        name(n),
                        name(consume),
                        name(holder)
                    ),
                    None => format!(
                        "the resource `{0}` is {what} after `{0}.{1}()` released it",
                        name(n),
                        name(consume)
                    ),
                }
            }
            ErrorKind::ReleaseUnderHandler { name: n, consume } => format!(
                "the resource `{0}` is released where an `on` handler that names it still \
                 covers the code: the handler may run after `{0}.{1}()` and would use the \
                 released resource; release it after the block of the handler has ended",
                name(n),
                name(consume)
            ),
            ErrorKind::ReleaseOutsideOwner { name: n, atomic } => {
                let place = match atomic {
                    true => "an `atomic` block, which may run again",
                    false => "a closure, which may run zero times, several times or after the owner",
                };
                format!(
                    "the resource `{}` is released only in its owner's own scope, not in {place}",
                    name(n)
                )
            }
            ErrorKind::ReleaseOfBorrow { consume, ty } => format!(
                "`{}` would release a borrowed {}; only the scope of the `ext` binding that owns \
                 the resource releases it",
                name(consume),
                ty.display(db)
            ),
            ErrorKind::ResourceStatesDiffer {
                name: n,
                released,
                live,
            } => format!(
                "the resource `{}` is released in {} and not in {}; release it on every path or \
                 on none",
                name(n),
                released.join(" and "),
                live.join(" and ")
            ),
            ErrorKind::ResourceFormFunctions { ty, form, missing } => format!(
                "{} declares the resource form `{}`, so its module must define {} for it; a \
                 function that gives another result, or that requires the form itself, is none",
                ty.display(db),
                name(form),
                calls(db, missing)
            ),
            ErrorKind::ResourceTypeNotNominal { ty, form } => format!(
                "{} declares the resource form `{}`, so it must be `opaque` or `distinct`",
                ty.display(db),
                name(form)
            ),
            ErrorKind::ReleaseInLoop { name: n } => format!(
                "the resource `{}` is declared outside this loop, so the loop cannot release it: \
                 the call would run once per pass",
                name(n)
            ),
            ErrorKind::ResourceFormParameters { found } => format!(
                "a resource form has exactly one type parameter, the resource type; this one has \
                 {found}"
            ),
            ErrorKind::ConsumeResult {
                function,
                result,
            } => format!(
                "the consume function `{}` ends its resource, so its result, {}, cannot contain \
                 a resource type",
                name(function),
                result.display(db)
            ),
            ErrorKind::ExtInitializerElse { resource, others } => format!(
                "this gives a {} or {}; add an `else` part that receives what is not the \
                 resource and leaves: `else e {{ return e }}`",
                resource.display(db),
                others.display(db)
            ),
            ErrorKind::DisposeHandlerCall { function, ty } => format!(
                "`{}` is the `on Dispose` handler of {}, which the runtime alone calls",
                item(function),
                ty.display(db)
            ),
            ErrorKind::ResourceBindingCall {
                name: n,
                ty,
                consumes,
            } => {
                let consumes = match consumes.as_slice() {
                    [] => String::new(),
                    [one] => format!(" and its consume function `{}`", name(one)),
                    several => format!(" and its consume functions {}", calls(db, several)),
                };
                format!(
                    "a resource binding offers only `use` with a closure{consumes}, not `{}`; \
                     reach the {} through `use {{ h -> … }}`",
                    name(n),
                    ty.display(db)
                )
            }
            ErrorKind::ExtInitializerResources { resources } => {
                let resources: Vec<String> = resources.iter().map(|t| t.display(db)).collect();
                format!(
                    "this gives {}; an `ext` binding holds the one resource member of its \
                     initializer's type",
                    resources.join(" or ")
                )
            }
            ErrorKind::ResourceWidened {
                ty,
                found,
                expected,
            } => {
                let inside = if found == ty {
                    String::new()
                } else {
                    format!(", in {}", found.display(db))
                };
                format!(
                    "this {}{inside} is a resource and does not become {}, which is no \
                     resource type: as a plain value it would outlive its call",
                    ty.display(db),
                    expected.display(db)
                )
            }
            ErrorKind::ResourceInValueType {
                ty,
                field,
                resource,
                nominal,
            } => {
                let holds = match field {
                    Some(field) => format!("the field `{}`, which holds", name(field)),
                    None => "as its parent".into(),
                };
                let must = match nominal {
                    true => "name",
                    false => "be `opaque` or `distinct` and name",
                };
                format!(
                    "{} has {holds} the resource type {}, so it is a resource type itself and \
                     must {must} a resource form, as `is Closable`",
                    ty.display(db),
                    resource.display(db)
                )
            }
            ErrorKind::FalseResourceMarker { ty, negated: false } => format!(
                "{} says `is Resource`, but names no resource form, which alone makes a type a \
                 resource type; name one, as `is Closable`, or leave the marker out",
                ty.display(db)
            ),
            ErrorKind::FalseResourceMarker { ty, negated: true } => format!(
                "{} says `is not Resource`, but names a resource form or has a resource type as \
                 a member, so it is a resource type",
                ty.display(db)
            ),
            ErrorKind::ResourceParent { ty, parent } => format!(
                "the resource type {} has the parent {}, which is no resource type; a \
                 resource type spreads only resource types",
                ty.display(db),
                parent.display(db)
            ),
            ErrorKind::Unsupported(what) => format!("{what} are not supported yet"),
        }
    }
}

/// Function names as a message lists them: `close`, or `commit` or
/// `abort`.
fn calls(db: &dyn Db, names: &[Name<'_>]) -> String {
    let names: Vec<String> = names.iter().map(|n| format!("`{}`", n.text(db))).collect();
    names.join(" or ")
}
