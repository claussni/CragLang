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

use crag_db::AsId;
use crag_db::{RootDatabase, Setter};
use crag_hir::{ItemKind, ModuleId, Owner, Program, SourceFile, owners};
use crag_mir::{
    Block, Entry, InstanceKey, Intrinsic, Local, MirBody, Rvalue, Statement, Terminator, Tier,
    collect_instances, mir,
};

const PRELUDE: &str = r#"pub type Int
pub type Int8
pub type Float
pub type Fixed[S]
pub type Str
pub type CodePoint
pub type List[T]
pub type True
pub type False
pub type Bool = True | False
pub type Empty[T]
pub type Option[T] = T | Empty[T]
pub type Range[T](first: T, last: T)
pub fn add(a: Int, b: Int) -> Int
pub fn add(a: Float, b: Float) -> Float
pub fn subtract(a: Int, b: Int) -> Int
pub fn multiply(a: Int, b: Int) -> Int
pub fn multiply(a: Float, b: Float) -> Float
pub fn divide(a: Int, b: Int) -> Int
pub fn divide(a: Float, b: Float) -> Float
pub fn negate(a: Int8) -> Int8
pub fn equals(a: Int, b: Int) -> Bool
pub fn equals(a: Str, b: Str) -> Bool
pub fn lessThan(a: Int, b: Int) -> Bool
pub fn size(s: Str) -> Int
pub type Oks[X]
pub type Errs[X]
pub distinct type Signal
pub distinct type Trap
pub type Ref[T]
pub fn update[T, R](r: Ref[T], f: (T) -> R) -> () | Errs[R]
"#;

/// The type errors of the module, then the MIR of every function, test
/// and value of the module after a line with its name.
fn mir_of(text: &str, steps: bool) -> String {
    mir_in(text, steps, Tier::Baseline)
}

/// As `mir_of`, in a tier.
fn mir_in(text: &str, steps: bool, tier: Tier) -> String {
    mir_with(PRELUDE, text, steps, tier)
}

/// As `mir_in`, with this prelude.
fn mir_with(prelude: &str, text: &str, steps: bool, tier: Tier) -> String {
    let db = RootDatabase::new();
    let core = ModuleId::of(&db, "std.core", prelude);
    let module = ModuleId::of(&db, "app", text);
    let program = Program::new(&db, vec![core, module], Vec::new());
    let mut out = String::new();
    let mut printed = std::collections::HashSet::new();
    for (_, error) in crag_types::module_type_errors(&db, program, module) {
        out += &format!("error: {}\n", error.kind.message(&db));
    }
    for owner in owners(&db, module) {
        let name = match owner {
            Owner::Item(item) if *item.kind(&db) == ItemKind::Type => continue,
            Owner::Item(item) => item.name(&db).text(&db).clone(),
            Owner::Test(test) => format!("test {}", test.label(&db)),
        };
        for error in &crag_hir::lower_body(&db, program, owner).errors {
            out += &format!("error: {error:?}\n");
        }
        // The body, then the instances and closure code it reaches that
        // are not bodies of the module's functions, each once.
        for key in collect_instances(&db, program, &[InstanceKey::body(&db, owner)], tier) {
            let own = key.args(&db).is_empty() && *key.entry(&db) == Entry::Body;
            if (own && *key.owner(&db) != owner) || !printed.insert(key) {
                continue;
            }
            let label = match own {
                true => name.clone(),
                false => key_name(&db, key),
            };
            let body = mir(&db, program, key, tier).as_ref().unwrap();
            let pretty = body.pretty(&db);
            // The tests of other things leave the debugger's steps out.
            let pretty: String = pretty
                .lines()
                .filter(|line| steps || !line.trim_start().starts_with("step "))
                .map(|line| format!("{line}\n"))
                .collect();
            out += &format!("{label}\n{pretty}");
            for (_, what) in &body.unsupported {
                out += &format!("unsupported: {what}\n");
            }
        }
    }
    out
}

/// An instance as `name[args] {fillings}#expr`.
fn key_name(db: &RootDatabase, key: InstanceKey<'_>) -> String {
    let mut name = match key.owner(db) {
        Owner::Item(item) => item.name(db).text(db).clone(),
        Owner::Test(test) => format!("test {}", test.label(db)),
    };
    if !key.args(db).is_empty() {
        let args: Vec<String> = key.args(db).iter().map(|t| t.display(db)).collect();
        name += &format!("[{}]", args.join(", "));
    }
    if !key.fillings(db).is_empty() {
        let fillings: Vec<String> = key
            .fillings(db)
            .iter()
            .map(|f| f.function.name(db).text(db).clone())
            .collect();
        name += &format!(" {{{}}}", fillings.join(", "));
    }
    if let Entry::Closure(e) | Entry::Function(e) = key.entry(db) {
        name += &format!("#{}", e.index());
    }
    name
}

fn check(text: &str, expected: &str) {
    let found = mir_of(text, false);
    if found != expected {
        panic!("MIR differs; found:\n{found}");
    }
}

/// A tail call pops the caller's part of the side stack, so a closure it
/// passes or calls goes on the heap, with the side-stack closures that one
/// captures; one it does not take along stays on the side stack.
#[test]
fn tail_calls_take_closures_to_the_heap() {
    check(
        r#"fn apply(f: (Int) -> Int, x: Int) -> Int {
  f(x)
}

fn passed(k: Int) -> Int {
  apply({ n -> n + k }, 1)
}

fn kept(k: Int) -> Int {
  let r = apply({ n -> n + k }, 1)
  apply(negate, r)
}

fn called(k: Int) -> Int {
  fn go(m: Int) -> Int {
    m + k
  }
  go(1)
}

fn nested(k: Int) -> Int {
  let f: (Int) -> Int = { n -> n + k }
  apply({ n -> f(n) }, 2)
}

fn negate(n: Int) -> Int {
  0 - n
}
"#,
        r#"apply
param _0: (Int) -> Int (f)
param _1: Int (x)
bb0:
  tail call value _0(_1)
passed
param _0: Int (k)
let _1: (Int) -> Int is Pure
let _2: (Int) -> Int
bb0:
  _1 = closure passed#6 heap(_0)
  _2 = convert _1
  tail call apply(_2, 1)
passed#6
param _0: (0: Int)
param _1: Int (n)
let _2: Int (k)
let _3: Int
let _4: False | True
bb0:
  _2 = _0.0
  release _0
  _4 = overflows Int.add(_1, _2)
  branch _4 bb1 bb2
bb1:
  trap overflow
bb2:
  _3 = Int.add(_1, _2)
  return _3
kept
param _0: Int (k)
let _1: (Int) -> Int is Pure
let _2: (Int) -> Int
let _3: Int
let _4: Int (r)
let _5: (Int) -> Int is Pure
let _6: (Int) -> Int
bb0:
  _1 = closure kept#6 side(_0)
  _2 = convert _1
  _3 = call apply(_2, 1) -> bb1
bb1:
  _4 = _3
  _5 = closure kept#10 heap()
  _6 = convert _5
  tail call apply(_6, _4)
kept#6
param _0: (0: Int)
param _1: Int (n)
let _2: Int (k)
let _3: Int
let _4: False | True
bb0:
  _2 = _0.0
  release _0
  _4 = overflows Int.add(_1, _2)
  branch _4 bb1 bb2
bb1:
  trap overflow
bb2:
  _3 = Int.add(_1, _2)
  return _3
kept#10
param _0: ()
param _1: Int
bb0:
  tail call negate(_1)
called
param _0: Int (k)
let _1: (Int) -> Int (go)
let _2: (Int) -> Int
bb0:
  _2 = closure called#4 heap(_0)
  _1 = _2
  tail call value _1(1)
called#4
param _0: (0: Int)
param _1: Int (m)
let _2: Int (k)
let _3: (Int) -> Int (go)
let _4: Int
let _5: False | True
bb0:
  _2 = _0.0
  _3 = closure called#4 with _0
  release _3
  _5 = overflows Int.add(_1, _2)
  branch _5 bb1 bb2
bb1:
  trap overflow
bb2:
  _4 = Int.add(_1, _2)
  return _4
nested
param _0: Int (k)
let _1: (Int) -> Int is Pure
let _2: (Int) -> Int (f)
let _3: (Int) -> Int
bb0:
  _1 = closure nested#5 heap(_0)
  _2 = convert _1
  _3 = closure nested#11 heap(_2)
  tail call apply(_3, 2)
nested#5
param _0: (0: Int)
param _1: Int (n)
let _2: Int (k)
let _3: Int
let _4: False | True
bb0:
  _2 = _0.0
  release _0
  _4 = overflows Int.add(_1, _2)
  branch _4 bb1 bb2
bb1:
  trap overflow
bb2:
  _3 = Int.add(_1, _2)
  return _3
nested#11
param _0: (0: (Int) -> Int)
param _1: Int (n)
let _2: (Int) -> Int (f)
bb0:
  _2 = _0.0
  retain _2
  release _0
  tail call value _2(_1)
negate
param _0: Int (n)
let _1: Int
let _2: False | True
bb0:
  _2 = overflows Int.sub(0, _0)
  branch _2 bb1 bb2
bb1:
  trap overflow
bb2:
  _1 = Int.sub(0, _0)
  return _1
"#,
    );
}

/// Integer operations test for overflow before they run, division for a
/// zero divisor first; a run of `Float` operations shares one test, after
/// it. A negated literal is a constant.
#[test]
fn arithmetic_checks_are_explicit() {
    check(
        r#"fn inc(n: Int) -> Int {
  n + 1
}

fn area(r: Float) -> Float {
  3.14159 * r * r
}

fn half(n: Int, d: Int) -> Int {
  n / d
}

fn least() -> Int8 {
  -128
}
"#,
        r#"inc
param _0: Int (n)
let _1: Int
let _2: False | True
bb0:
  _2 = overflows Int.add(_0, 1)
  branch _2 bb1 bb2
bb1:
  trap overflow
bb2:
  _1 = Int.add(_0, 1)
  return _1
area
param _0: Float (r)
let _1: Float
let _2: Float
let _3: False | True
bb0:
  _1 = Float.mul(3.14159, _0)
  _2 = Float.mul(_1, _0)
  _3 = overflowed(_1, _2)
  branch _3 bb1 bb2
bb1:
  trap overflow
bb2:
  return _2
half
param _0: Int (n)
param _1: Int (d)
let _2: Int
let _3: False | True
let _4: False | True
bb0:
  _3 = Int.eq(_1, 0)
  branch _3 bb1 bb2
bb1:
  trap divide by zero
bb2:
  _4 = overflows Int.div(_0, _1)
  branch _4 bb3 bb4
bb3:
  trap overflow
bb4:
  _2 = Int.div(_0, _1)
  return _2
least
bb0:
  return -128
"#,
    );
}

#[test]
fn calls_in_tail_position_are_tail_calls() {
    check(
        r#"fn count(n: Int) -> Int {
  if n == 0 { 0 } else { count(n - 1) }
}

fn call() -> Int {
  count(3) + 1
}
"#,
        r#"count
param _0: Int (n)
let _1: False | True
let _2: Int
let _3: False | True
bb0:
  _1 = Int.eq(_0, 0)
  branch _1 bb1 bb2
bb1:
  return 0
bb2:
  _3 = overflows Int.sub(_0, 1)
  branch _3 bb3 bb4
bb3:
  trap overflow
bb4:
  _2 = Int.sub(_0, 1)
  tail call count(_2)
call
let _0: Int
let _1: Int
let _2: False | True
bb0:
  _0 = call count(3) -> bb1
bb1:
  _2 = overflows Int.add(_0, 1)
  branch _2 bb2 bb3
bb2:
  trap overflow
bb3:
  _1 = Int.add(_0, 1)
  return _1
"#,
    );
}

/// A value is retained for every use but the last, released after a last
/// use that only reads it, and released where it dies unused: an unused
/// parameter, and on the edges into blocks that no longer need it, split
/// when the block has other predecessors.
#[test]
fn reference_counts_follow_liveness() {
    check(
        r#"type Pair(a: Str, b: Str)

fn twice(s: Str) -> Pair {
  Pair(a: s, b: s)
}

fn ignore(s: Str) -> Int {
  1
}

fn first(p: Pair) -> Str {
  p.a
}

fn both(a: Str, c: Bool, d: Bool) -> Int {
  if c and d { size(a) } else { 0 }
}
"#,
        r#"twice
param _0: Str (s)
let _1: Pair
bb0:
  retain _0
  _1 = Pair(a: _0, b: _0)
  return _1
ignore
param _0: Str (s) borrowed
bb0:
  return 1
first
param _0: Pair (p)
let _1: Str
bb0:
  _1 = _0.a
  retain _1
  release _0
  return _1
both
param _0: Str (a)
param _1: False | True (c)
param _2: False | True (d)
bb0:
  branch _1 bb3 bb4
bb1:
  tail call size(_0)
bb2:
  return 0
bb3:
  branch _2 bb1 bb5
bb4:
  release _0
  jump bb2
bb5:
  release _0
  jump bb2
"#,
    );
}

/// A union is switched on its runtime type, a finer type first; literals
/// become comparisons, list patterns tests of the length.
#[test]
fn case_becomes_a_decision_tree() {
    check(
        r#"type Point(x: Int, y: Int)
type Point3(..Point, z: Int)

fn describe(v: Int | Str) -> Int {
  case v {
    0 -> 1
    1..9 -> 2
    Int -> 3
    "a" -> 4
    _ -> 5
  }
}

fn depth(p: Point) -> Int {
  case p {
    Point3(z:) -> z
    Point(x: 0, y:) -> y
    Point(x:) -> x
  }
}

fn last(xs: List[Str]) -> Str {
  case xs {
    [] -> "empty"
    [a] -> a
    [_, ..rest, b] -> b
  }
}
"#,
        r#"describe
param _0: Int | Str (v) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: False | True
let _5: Str
let _6: False | True
bb0:
  switch _0 [Int: bb1] else bb2
bb1:
  _1 = (_0 as Int)
  _2 = Int.eq(_1, 0)
  branch _2 bb4 bb3
bb2:
  _5 = (_0 as Str)
  retain _5
  _6 = Str.eq(_5, "a")
  release _5
  branch _6 bb8 bb9
bb3:
  _3 = Int.ge(_1, 1)
  branch _3 bb5 bb7
bb4:
  return 1
bb5:
  _4 = Int.le(_1, 9)
  branch _4 bb6 bb7
bb6:
  return 2
bb7:
  return 3
bb8:
  return 4
bb9:
  return 5
depth
param _0: Point (p)
let _1: Int (z)
let _2: Int
let _3: False | True
let _4: Int (y)
let _5: Int (x)
bb0:
  switch _0 [Point3: bb1] else bb2
bb1:
  _1 = (_0 as Point3).z
  release _0
  jump bb3
bb2:
  _2 = (_0 as Point).x
  _3 = Int.eq(_2, 0)
  branch _3 bb4 bb5
bb3:
  return _1
bb4:
  _4 = (_0 as Point).y
  release _0
  jump bb6
bb5:
  _5 = (_0 as Point).x
  release _0
  jump bb7
bb6:
  return _4
bb7:
  return _5
last
param _0: List[Str] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Str (a)
let _5: List[Str] (rest)
let _6: Str (b)
bb0:
  _1 = len _0
  _2 = Int.eq(_1, 0)
  branch _2 bb2 bb1
bb1:
  _3 = Int.eq(_1, 1)
  branch _3 bb3 bb4
bb2:
  return "empty"
bb3:
  _4 = _0[0]
  retain _4
  jump bb5
bb4:
  _5 = slice _0[1..-1]
  release _5
  _6 = _0[-1]
  retain _6
  jump bb6
bb5:
  return _4
bb6:
  return _6
"#,
    );
}

/// A `let` destructures with the tree of its one pattern; a typed `let …
/// else` tests the type first. A failed guard goes on to the next arm
/// that can match.
#[test]
fn lets_bind_and_test() {
    check(
        r#"type Point(x: Int, y: Int)

fn swap(p: Point) -> Point {
  let Point(x:, y:) = p
  Point(x: y, y: x)
}

fn known(o: Option[Point]) -> Int {
  let q: Point = o else { return 0 }
  q.y
}

fn second(xs: List[Int]) -> Int {
  case xs {
    [_, b, ..] where b == 0 -> b
    [a, ..] -> a
    [] -> 0
  }
}
"#,
        r#"swap
param _0: Point (p)
let _1: Int (x)
let _2: Int (y)
let _3: Point
bb0:
  _1 = _0.x
  _2 = _0.y
  release _0
  jump bb1
bb1:
  _3 = Point(x: _2, y: _1)
  return _3
known
param _0: Empty[Point] | Point (o)
let _1: Point
let _2: Point (q)
let _3: Int
bb0:
  switch _0 [Point: bb1] else bb2
bb1:
  _1 = convert _0
  _2 = _1
  jump bb3
bb2:
  release _0
  return 0
bb3:
  _3 = _2.y
  release _2
  return _3
second
param _0: List[Int] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Int (a)
let _5: Int (b)
let _6: False | True
bb0:
  _1 = len _0
  _2 = Int.eq(_1, 0)
  branch _2 bb2 bb1
bb1:
  _3 = Int.eq(_1, 1)
  branch _3 bb3 bb4
bb2:
  return 0
bb3:
  _4 = _0[0]
  jump bb5
bb4:
  _5 = _0[1]
  _6 = Int.eq(_5, 0)
  branch _6 bb6 bb7
bb5:
  return _4
bb6:
  return _5
bb7:
  _4 = _0[0]
  jump bb5
"#,
    );
}

#[test]
fn loops_poll_on_their_back_edges() {
    check(
        r#"fn sum(xs: List[Int]) -> Int {
  var total = 0
  for x in xs {
    total = total + x
  }
  total
}

fn last(r: Range[Int]) -> Int {
  var n = 0
  for i in r {
    n = i
  }
  n
}
"#,
        r#"sum
param _0: List[Int] (xs) borrowed
let _1: Int (total)
let _2: Int
let _3: Int
let _4: False | True
let _5: Int
let _6: Int (x)
let _7: Int
let _8: Int
let _9: False | True
bb0:
  _1 = 0
  _2 = len _0
  _3 = 0
  jump bb1
bb1:
  _4 = Int.lt(_3, _2)
  branch _4 bb2 bb3
bb2:
  _5 = _0[_3]
  _6 = _5
  _9 = overflows Int.add(_1, _6)
  branch _9 bb4 bb5
bb3:
  return _1
bb4:
  trap overflow
bb5:
  _7 = Int.add(_1, _6)
  _1 = _7
  _8 = Int.add(_3, 1)
  _3 = _8
  poll
  jump bb1
last
param _0: Range[Int] (r)
let _1: Int (n)
let _2: Int
let _3: Int
let _4: False | True
let _5: Int (i)
let _6: False | True
let _7: Int
bb0:
  _1 = 0
  _2 = _0.first
  _3 = _0.last
  release _0
  _4 = Int.le(_2, _3)
  branch _4 bb1 bb2
bb1:
  _5 = _2
  _1 = _5
  _6 = Int.eq(_2, _3)
  branch _6 bb2 bb3
bb2:
  return _1
bb3:
  _7 = Int.add(_2, 1)
  _2 = _7
  poll
  jump bb1
"#,
    );
}

/// A body with type errors traps where it starts; a construct the builder
/// does not lower yet traps where it is reached, and is listed.
#[test]
fn what_cannot_run_traps() {
    check(
        r#"fn wrong() -> Int {
  "no"
}

fn hole() -> Int {
  ???
}
"#,
        r#"error: expected Int, found Str
wrong
bb0:
  trap error
hole
bb0:
  trap hole
"#,
    );
}

/// A `var` a closure captures lives in a cell the frame and the closure
/// share, so the closure reads it as it is when it runs.
#[test]
fn a_captured_var_lives_in_a_cell() {
    check(
        r#"fn reads(n: Int) -> Int {
  var total = n
  let f = { -> total }
  total = total + 1
  f()
}
"#,
        r#"reads
param _0: Int (n)
let _1: Ref[Int] (total)
let _2: () -> Int is Pure
let _3: () -> Int is Pure (f)
let _4: Int
let _5: Int
let _6: False | True
let _7: ()
let _8: Int
let _9: ()
let _10: Int
let _11: Int
let _12: Int
let _13: False | True
let _14: ()
let _15: False | True
bb0:
  _1 = RefNew(_0)
  retain _1
  _2 = closure reads#3 heap(_1)
  _3 = _2
  _4 = RefRead(_1)
  _5 = TxConflicted()
  _6 = Int.eq(_5, 0)
  branch _6 bb1 bb2
bb1:
  _8 = RefValue()
  _9 = RefDone()
  _15 = overflows Int.add(_8, 1)
  branch _15 bb5 bb6
bb2:
  leave _1
  leave _3
  _7 = TxThrow()
  trap error
bb3:
  tail call value _3()
bb4:
  leave _3
  _14 = TxThrow()
  trap error
bb5:
  leave _1
  leave _3
  trap overflow
bb6:
  _10 = Int.add(_8, 1)
  _11 = RefSwap(_1, _10)
  release _1
  _12 = TxConflicted()
  _13 = Int.eq(_12, 0)
  branch _13 bb3 bb4
reads#3
param _0: (0: Ref[Int])
let _1: Ref[Int] (total)
let _2: Int
let _3: Int
let _4: False | True
let _5: ()
let _6: Int
let _7: ()
bb0:
  _1 = _0.0
  retain _1
  release _0
  _2 = RefRead(_1)
  release _1
  _3 = TxConflicted()
  _4 = Int.eq(_3, 0)
  branch _4 bb1 bb2
bb1:
  _6 = RefValue()
  _7 = RefDone()
  return _6
bb2:
  _5 = TxThrow()
  trap error
"#,
    );
}

/// A closure is a function value: the code of its body, which reads the
/// captured values out of its environment, and the environment. One that
/// does not outlive its frame borrows what it captures from the side
/// stack, so `xs` lives until `apply` returns; an escaping one takes its
/// captures to the heap. A local
/// function calls itself through its own environment, and a declared
/// function used as a value gets code that calls it.
#[test]
fn closures_capture_into_environments() {
    check(
        r#"fn apply(f: (Int) -> Int, x: Int) -> Int {
  f(x)
}

fn shift(xs: Str, k: Int) -> Int {
  let r = apply({ n -> n + k + size(xs) }, 1)
  r
}

fn twice(n: Int) -> Int {
  fn go(m: Int) -> Int {
    if m == 0 { 0 } else { go(m - 1) + n }
  }
  let r = go(2)
  r
}

fn named() -> Int {
  apply(negate, 3)
}

type Cell(n: Int)

fn adder(k: Int) -> (Int) -> Int {
  let c = Cell(n: k)
  { n -> n + c.n }
}

fn negate(n: Int) -> Int {
  0 - n
}
"#,
        r#"apply
param _0: (Int) -> Int (f)
param _1: Int (x)
bb0:
  tail call value _0(_1)
shift
param _0: Str (xs) borrowed
param _1: Int (k)
let _2: (Int) -> Int is Pure
let _3: (Int) -> Int
let _4: Int
let _5: Int (r)
bb0:
  _2 = closure shift#11 side(_0, _1)
  _3 = convert _2
  _4 = call apply(_3, 1) -> bb1
bb1:
  _5 = _4
  return _5
shift#11
param _0: (0: Str, 1: Int)
param _1: Int (n)
let _2: Str (xs)
let _3: Int (k)
let _4: Int
let _5: Int
let _6: Int
let _7: False | True
let _8: False | True
bb0:
  _2 = _0.0
  retain _2
  _3 = _0.1
  release _0
  _7 = overflows Int.add(_1, _3)
  branch _7 bb2 bb3
bb1:
  _8 = overflows Int.add(_4, _5)
  branch _8 bb4 bb5
bb2:
  leave _2
  trap overflow
bb3:
  _4 = Int.add(_1, _3)
  _5 = call size(_2) -> bb1
bb4:
  trap overflow
bb5:
  _6 = Int.add(_4, _5)
  return _6
twice
param _0: Int (n)
let _1: (Int) -> Int (go)
let _2: (Int) -> Int
let _3: Int
let _4: Int (r)
bb0:
  _2 = closure twice#17 side(_0)
  _1 = _2
  _3 = call value _1(2) -> bb1
bb1:
  _4 = _3
  return _4
twice#17
param _0: (0: Int)
param _1: Int (m)
let _2: Int (n)
let _3: (Int) -> Int (go)
let _4: False | True
let _5: Int
let _6: Int
let _7: Int
let _8: False | True
let _9: False | True
bb0:
  _2 = _0.0
  _3 = closure twice#17 with _0
  _4 = Int.eq(_1, 0)
  branch _4 bb1 bb2
bb1:
  release _3
  return 0
bb2:
  _8 = overflows Int.sub(_1, 1)
  branch _8 bb4 bb5
bb3:
  _9 = overflows Int.add(_6, _2)
  branch _9 bb6 bb7
bb4:
  leave _3
  trap overflow
bb5:
  _5 = Int.sub(_1, 1)
  _6 = call value _3(_5) -> bb3
bb6:
  trap overflow
bb7:
  _7 = Int.add(_6, _2)
  return _7
named
let _0: (Int) -> Int is Pure
let _1: (Int) -> Int
bb0:
  _0 = closure named#1 heap()
  _1 = convert _0
  tail call apply(_1, 3)
named#1
param _0: ()
param _1: Int
bb0:
  tail call negate(_1)
adder
param _0: Int (k)
let _1: Cell
let _2: Cell (c)
let _3: (Int) -> Int is Pure
let _4: (Int) -> Int
bb0:
  _1 = Cell(n: _0)
  _2 = _1
  _3 = closure adder#9 heap(_2)
  _4 = convert _3
  return _4
adder#9
param _0: (0: Cell)
param _1: Int (n)
let _2: Cell (c)
let _3: Int
let _4: Int
let _5: False | True
bb0:
  _2 = _0.0
  retain _2
  release _0
  _3 = _2.n
  release _2
  _5 = overflows Int.add(_1, _3)
  branch _5 bb1 bb2
bb1:
  trap overflow
bb2:
  _4 = Int.add(_1, _3)
  return _4
negate
param _0: Int (n)
let _1: Int
let _2: False | True
bb0:
  _2 = overflows Int.sub(0, _0)
  branch _2 bb1 bb2
bb1:
  trap overflow
bb2:
  _1 = Int.sub(0, _0)
  return _1
"#,
    );
}

/// A function type does not say what a closure captured, so the code of `added`
/// has to do for an `f` that holds a value with a dispose handler: "a value that has
/// one, or contains a value that has one, is held until the end of its binding's
/// scope" (§13.1), "at the scope's normal end as after a trap". So both calls of `f`
/// leave it alone, and it is given up as the last thing before the code leaves. Of a
/// function value that is known to hold no such value, §13.1 doesn't say when it goes,
/// so no test demands that.
#[test]
fn a_function_value_that_may_dispose_is_held_to_the_end_of_its_scope() {
    let text = r#"opaque type Loud(name: Str, n: Int) on Dispose loud
fn loud(l: Loud) -> () { () }

fn adder(k: Int) -> (Int) -> Int {
  let l = Loud(name: "l", n: k)
  { n -> n + l.n }
}

fn added(k: Int, x: Int) -> Int {
  let f = adder(k)
  f(x) + f(x)
}
"#;
    let found = mir_with(
        &format!("{PRELUDE}{LIFECYCLE}"),
        text,
        false,
        Tier::Baseline,
    );
    assert!(
        !found.contains("error: ") && !found.contains("unsupported: "),
        "{found}"
    );
    let (_, added) = found.split_once("\nadded\n").unwrap();
    let lines: Vec<&str> = added.lines().map(str::trim).collect();
    let declared = lines.iter().find(|line| line.ends_with(" (f)")).unwrap();
    let (f, _) = declared["let ".len()..].split_once(':').unwrap();
    let at = |what: &str| -> Vec<usize> {
        let found = lines.iter().enumerate().filter(|(_, l)| l.contains(what));
        found.map(|(i, _)| i).collect()
    };
    // Each call takes a reference of its own.
    let calls = at(&format!("call value {f}("));
    assert_eq!(calls.len(), 2, "{added}");
    assert_eq!(at(&format!("retain {f}")).len(), 2, "{added}");
    for call in calls {
        assert_eq!(lines[call - 1], format!("retain {f}"), "{added}");
    }
    // The sum can trap, and both ways out give `f` up at their end.
    let returns = at("return ");
    let traps = at("trap ");
    assert_eq!((returns.len(), traps.len()), (1, 1), "{added}");
    assert_eq!(at(&format!("release {f}")), [returns[0] - 1], "{added}");
    assert_eq!(at(&format!("leave {f}")), [traps[0] - 1], "{added}");
}

/// A generic function has code per instance: its type arguments replace
/// the type parameters in every type, and a call of a slot calls the
/// function that fills it, here through the caller's own slot.
#[test]
fn generic_functions_have_code_per_instance() {
    check(
        r#"form Sized[T] {
  measure(x: T) -> Int
}

fn measure(s: Str) -> Int {
  size(s)
}

fn first[T](xs: List[T]) -> T {
  xs[0]
}

fn larger[T: Sized](a: T, b: T) -> T {
  if measure(a) < measure(b) { b } else { a }
}

fn twice[T: Sized](a: T) -> Int {
  measure(larger(a, a)) * 2
}

fn use(xs: List[Str]) -> Int {
  size(first(xs)) + first([1, 2]) + twice("ab")
}
"#,
        r#"measure
param _0: Str (s)
bb0:
  tail call size(_0)
use
param _0: List[Str] (xs) borrowed
let _1: Str
let _2: Int
let _3: List[Int]
let _4: Int
let _5: Int
let _6: Int
let _7: Int
let _8: False | True
let _9: False | True
bb0:
  _1 = call first[Str](_0) -> bb1
bb1:
  _2 = call size(_1) -> bb2
bb2:
  _3 = [1, 2]
  _4 = call first[Int](_3) -> bb3
bb3:
  release _3
  _8 = overflows Int.add(_2, _4)
  branch _8 bb5 bb6
bb4:
  _9 = overflows Int.add(_5, _6)
  branch _9 bb7 bb8
bb5:
  trap overflow
bb6:
  _5 = Int.add(_2, _4)
  _6 = call twice[Str]("ab") -> bb4
bb7:
  trap overflow
bb8:
  _7 = Int.add(_5, _6)
  return _7
first[Str]
param _0: List[Str] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Str
bb0:
  _1 = len _0
  _2 = Int.lt(0, 0)
  branch _2 bb1 bb2
bb1:
  trap index
bb2:
  _3 = Int.ge(0, _1)
  branch _3 bb3 bb4
bb3:
  trap index
bb4:
  _4 = _0[0]
  retain _4
  return _4
first[Int]
param _0: List[Int] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Int
bb0:
  _1 = len _0
  _2 = Int.lt(0, 0)
  branch _2 bb1 bb2
bb1:
  trap index
bb2:
  _3 = Int.ge(0, _1)
  branch _3 bb3 bb4
bb3:
  trap index
bb4:
  _4 = _0[0]
  return _4
twice[Str] {measure}
param _0: Str (a)
let _1: Str
let _2: Int
let _3: Int
let _4: False | True
bb0:
  retain _0
  _1 = call larger[Str](_0, _0) -> bb1
bb1:
  _2 = call measure(_1) -> bb2
bb2:
  _4 = overflows Int.mul(_2, 2)
  branch _4 bb3 bb4
bb3:
  trap overflow
bb4:
  _3 = Int.mul(_2, 2)
  return _3
larger[Str] {measure}
param _0: Str (a)
param _1: Str (b)
let _2: Int
let _3: Int
let _4: False | True
bb0:
  retain _0
  _2 = call measure(_0) -> bb3
bb1:
  release _0
  return _1
bb2:
  release _1
  return _0
bb3:
  retain _1
  _3 = call measure(_1) -> bb4
bb4:
  _4 = Int.lt(_2, _3)
  branch _4 bb1 bb2
"#,
    );
}

#[test]
fn instance_and_type_ids_are_never_reused() {
    // A function's id in images is its instance key's index, and a slot's
    // signature a type's index, so neither may come back as another one
    // when old values go unread for revisions. Both are interned inside
    // queries, where salsa would otherwise reuse stale ones.
    let mut db = RootDatabase::new();
    let core = ModuleId::of(&db, "std.core", PRELUDE);
    let file = SourceFile::new(&db, String::new());
    let module = ModuleId::new(&db, "app".to_string(), file);
    let program = Program::new(&db, vec![core, module], Vec::new());
    let mut instances = std::collections::HashSet::new();
    let mut types = std::collections::HashSet::new();
    for i in 0..20 {
        file.set_text(&mut db).to(format!(
            "type T{i}(n: Int)\n\nfn g{i}(t: T{i}) -> Int {{\n  t.n\n}}\n\n\
             fn f{i}() -> Int {{\n  g{i}(T{i}(n: {i}))\n}}\n"
        ));
        let items = &crag_hir::item_tree(&db, module).items;
        let item = |name: &str| {
            let item = items
                .iter()
                .map(|i| i.id)
                .find(|id| id.name(&db).text(&db) == name);
            item.unwrap()
        };
        let root = InstanceKey::body(&db, Owner::Item(item(&format!("f{i}"))));
        let reached = collect_instances(&db, program, &[root], Tier::Baseline);
        let callees: Vec<_> = reached.iter().filter(|&&k| k != root).collect();
        assert_eq!(callees.len(), 1, "revision {i}");
        assert!(instances.insert(callees[0].as_id().index()), "revision {i}");
        let sig = crag_types::signature(&db, program, item(&format!("g{i}")));
        assert!(
            types.insert(sig.params[0].ty.as_id().index()),
            "revision {i}"
        );
    }
}

#[test]
fn commutative_updates_apply_in_the_cell() {
    let out = mir_of(
        r#"fn counts(k: Int) -> () {
  ref n = 0
  n.update { v -> v + k }
  n.update { v -> 1 + v }
  n.update { v -> v - 1 }
}

fn reruns(k: Int) -> () {
  ref n = 0
  n.update { v -> k - v }
}
"#,
        false,
    );
    let (counts, reruns) = out.split_once("reruns").unwrap();
    assert_eq!(counts.matches("RefApply").count(), 3, "{out}");
    assert!(!counts.contains("RefCommit"), "{out}");
    assert!(!reruns.contains("RefApply"), "{out}");
    assert!(reruns.contains("RefCommit"), "{out}");
}

#[test]
fn steps_show_the_named_locals_that_hold_values() {
    // A step starts each statement, with the named locals made so far
    // that hold values. `s`, a string, is counted: the call takes it, so
    // the steps after it leave it out.
    let found = mir_of(
        "fn f(n: Int) -> Int {\n  let s = \"x\"\n  let k = s.width()\n  let m = n + k\n  m\n}\n\nfn width(s: Str) -> Int { 1 }\n",
        true,
    );
    let steps: Vec<&str> = found
        .lines()
        .take_while(|l| *l != "width")
        .map(str::trim)
        .filter(|l| l.starts_with("step "))
        .collect();
    assert_eq!(
        steps,
        [
            "step e0 [_0]",
            "step e2 [_0, _1]",
            "step e6 [_0, _3]",
            "step e7 [_0, _3, _5]"
        ],
        "{found}"
    );
}

/// In the optimizing tier, a call of a small function becomes a copy of
/// its code, whose blocks name the call; their reference counts follow
/// the values through the copy. A guard falls back to the call once the
/// function's slot holds other code. A recursive call stays a call.
#[test]
fn small_calls_are_inlined() {
    let text = r#"fn inc(n: Int) -> Int {
  n + 1
}

fn twice(n: Int) -> Int {
  inc(inc(n))
}

fn keep(s: Str) -> Str {
  s
}

fn shown(s: Str) -> Int {
  size(keep(s)) + 1
}

fn count(n: Int) -> Int {
  if n == 0 { 0 } else { 1 + count(n - 1) }
}
"#;
    let found = mir_in(text, true, Tier::Optimizing);
    let expected = r#"inc
param _0: Int (n)
let _1: Int
let _2: False | True
bb0:
  step e3 [_0]
  _2 = overflows Int.add(_0, 1)
  branch _2 bb1 bb2
bb1:
  trap overflow
bb2:
  _1 = Int.add(_0, 1)
  return _1
twice
param _0: Int (n)
let _1: Int
let _2: Int
let _3: False | True
let _4: Int
let _5: False | True
inlined i0: inc at e3
inlined i1: inc at e4
bb0:
  step e4 [_0]
  guard inc bb3 else bb2
bb1:
  guard inc bb7 else bb6
bb2:
  _1 = call inc(_0) -> bb1
bb3 (i0):
  step e3 [_0]
  _3 = overflows Int.add(_0, 1)
  branch _3 bb4 bb5
bb4 (i0):
  trap overflow
bb5 (i0):
  _2 = Int.add(_0, 1)
  _1 = _2
  jump bb1
bb6:
  tail call inc(_1)
bb7 (i1):
  step e3 [_1]
  _5 = overflows Int.add(_1, 1)
  branch _5 bb8 bb9
bb8 (i1):
  trap overflow
bb9 (i1):
  _4 = Int.add(_1, 1)
  return _4
keep
param _0: Str (s)
bb0:
  step e0 [_0]
  return _0
shown
param _0: Str (s)
let _1: Str
let _2: Int
let _3: Int
let _4: False | True
inlined i0: keep at e3
bb0:
  step e7 [_0]
  guard keep bb6 else bb5
bb1:
  _2 = call size(_1) -> bb2
bb2:
  _4 = overflows Int.add(_2, 1)
  branch _4 bb3 bb4
bb3:
  trap overflow
bb4:
  _3 = Int.add(_2, 1)
  return _3
bb5:
  _1 = call keep(_0) -> bb1
bb6 (i0):
  step e0 [_0]
  _1 = _0
  jump bb1
count
param _0: Int (n)
let _1: False | True
let _2: Int
let _3: Int
let _4: Int
let _5: False | True
let _6: False | True
bb0:
  step e16 [_0]
  _1 = Int.eq(_0, 0)
  branch _1 bb1 bb2
bb1:
  step e4 [_0]
  return 0
bb2:
  step e14 [_0]
  _5 = overflows Int.sub(_0, 1)
  branch _5 bb4 bb5
bb3:
  _6 = overflows Int.add(1, _3)
  branch _6 bb6 bb7
bb4:
  trap overflow
bb5:
  _2 = Int.sub(_0, 1)
  _3 = call count(_2) -> bb3
bb6:
  trap overflow
bb7:
  _4 = Int.add(1, _3)
  return _4
"#;
    if found != expected {
        panic!("MIR differs; found:\n{found}");
    }
}

/// In the optimizing tier, a record that dies gives the record built from
/// it its box, and the locals that read its fields their references: the
/// reads move up with the release to before what uses them, past a call
/// to the block before it too, and the box goes on past a branch (Plan
/// §11.10.1, Specification §13.4).
#[test]
fn dying_records_give_their_boxes_and_fields() {
    let text = r#"type Account(name: Str, tags: Str, balance: Int)
type Nil
type Cons(head: Str, tail: Cons | Nil)

fn deposit(a: Account, k: Int) -> Account {
  Account(..a, balance: a.balance + k)
}

fn renamed(a: Account, n: Str) -> Account {
  Account(..a, name: "{a.name} {n}")
}

fn grow(s: Str) -> Str {
  if size(s) == 0 { "x" } else { grow("{s}") }
}

fn regrow(a: Account) -> Account {
  Account(..a, name: grow(a.name))
}

fn bump(a: Account) -> Account {
  Account(name: a.name, tags: a.tags, balance: a.balance + 1)
}

fn tag(xs: Cons | Nil) -> Cons | Nil {
  case xs {
    Nil -> Nil
    c: Cons -> Cons(head: c.head, tail: tag(c.tail))
  }
}
"#;
    let found = mir_in(text, false, Tier::Optimizing);
    let expected = r#"deposit
param _0: Account (a)
param _1: Int (k)
let _2: Int
let _3: Int
let _4: Str
let _5: Str
let _6: Account
let _7: False | True
let _8: Account
bb0:
  _2 = _0.balance
  _7 = overflows Int.add(_2, _1)
  branch _7 bb1 bb2
bb1:
  leave _0
  trap overflow
bb2:
  _3 = Int.add(_2, _1)
  _4 = _0.name
  _5 = _0.tags
  reclaim _0 into _8 keeping name: _4, tags: _5
  _6 = Account(name: _4, tags: _5, balance: _3) in _8
  return _6
renamed
param _0: Account (a)
param _1: Str (n) borrowed
let _2: Str
let _3: Str
let _4: Str
let _5: Int
let _6: Account
let _7: Account
bb0:
  _2 = _0.name
  _4 = _0.tags
  _5 = _0.balance
  reclaim _0 into _7 keeping name: _2, tags: _4
  _3 = concat(_2, " ", _1)
  release _2
  _6 = Account(name: _3, tags: _4, balance: _5) in _7
  return _6
grow
param _0: Str (s)
let _1: Int
let _2: False | True
let _3: Str
bb0:
  retain _0
  _1 = call size(_0) -> bb3
bb1:
  release _0
  return "x"
bb2:
  _3 = concat(_0)
  release _0
  tail call grow(_3)
bb3:
  _2 = Int.eq(_1, 0)
  branch _2 bb1 bb2
regrow
param _0: Account (a)
let _1: Str
let _2: Str
let _3: Str
let _4: Int
let _5: Account
let _6: Int
let _7: False | True
let _8: Str
let _9: Account
inlined i0: grow at e5
bb0:
  _1 = _0.name
  _3 = _0.tags
  _4 = _0.balance
  reclaim _0 into _9 keeping name: _1, tags: _3
  guard grow bb3 else bb2
bb1:
  _5 = Account(name: _2, tags: _3, balance: _4) in _9
  return _5
bb2:
  _2 = call grow(_1) -> bb1
bb3 (i0):
  retain _1
  _6 = call size(_1) -> bb6
bb4 (i0):
  release _1
  _2 = "x"
  jump bb1
bb5 (i0):
  _8 = concat(_1)
  release _1
  _2 = call grow(_8) -> bb1
bb6 (i0):
  _7 = Int.eq(_6, 0)
  branch _7 bb4 bb5
bump
param _0: Account (a)
let _1: Str
let _2: Str
let _3: Int
let _4: Int
let _5: Account
let _6: False | True
let _7: Account
bb0:
  _1 = _0.name
  _2 = _0.tags
  _3 = _0.balance
  reclaim _0 into _7 keeping name: _1, tags: _2
  _6 = overflows Int.add(_3, 1)
  branch _6 bb1 bb2
bb1:
  leave _7
  leave _1
  leave _2
  trap overflow
bb2:
  _4 = Int.add(_3, 1)
  _5 = Account(name: _1, tags: _2, balance: _4) in _7
  return _5
tag
param _0: Cons | Nil (xs)
let _1: Cons (c)
let _2: Cons | Nil
let _3: Str
let _4: Cons | Nil
let _5: Cons | Nil
let _6: Cons
let _7: Cons | Nil
let _8: Cons
bb0:
  switch _0 [Cons: bb1] else bb3
bb1:
  _1 = convert _0
  jump bb2
bb2:
  _3 = _1.head
  _4 = _1.tail
  reclaim _1 into _8 keeping head: _3, tail: _4
  _5 = call tag(_4) -> bb4
bb3:
  release _0
  _2 = convert Nil
  return _2
bb4:
  _6 = Cons(head: _3, tail: _5) in _8
  _7 = convert _6
  return _7
"#;
    if found != expected {
        panic!("MIR differs; found:\n{found}");
    }
}

/// In the optimizing tier, a call of a function value known to be a small
/// closure runs a copy of its code, which reads the captured values; the
/// guard's fallback makes the closure, which is otherwise not made.
#[test]
fn known_closures_are_called_as_copies() {
    let text = r#"fn scaled(n: Int, k: Int) -> Int {
  let f = { x: Int -> x * k }
  f(n) + f(1)
}
"#;
    let found = mir_in(text, false, Tier::Optimizing);
    let expected = r#"scaled
param _0: Int (n)
param _1: Int (k)
let _2: (Int) -> Int is Pure
let _3: (Int) -> Int is Pure (f)
let _4: Int
let _5: Int
let _6: Int
let _7: False | True
let _8: (Int) -> Int is Pure
let _9: Int (k)
let _10: Int
let _11: False | True
let _12: (Int) -> Int is Pure
let _13: Int (x)
let _14: Int (k)
let _15: Int
let _16: False | True
inlined i0: scaled#5 at e8
inlined i1: scaled#5 at e11
bb0:
  guard scaled#5 bb6 else bb5
bb1:
  guard scaled#5 bb10 else bb9
bb2:
  _7 = overflows Int.add(_4, _5)
  branch _7 bb3 bb4
bb3:
  trap overflow
bb4:
  _6 = Int.add(_4, _5)
  return _6
bb5:
  _8 = closure scaled#5 heap(_1)
  _4 = call value _8(_0) -> bb1
bb6 (i0):
  _9 = _1
  _11 = overflows Int.mul(_0, _9)
  branch _11 bb7 bb8
bb7 (i0):
  trap overflow
bb8 (i0):
  _10 = Int.mul(_0, _9)
  _4 = _10
  jump bb1
bb9:
  _12 = closure scaled#5 heap(_1)
  _5 = call value _12(1) -> bb2
bb10 (i1):
  _13 = 1
  _14 = _1
  _16 = overflows Int.mul(_13, _14)
  branch _16 bb11 bb12
bb11 (i1):
  trap overflow
bb12 (i1):
  _15 = Int.mul(_13, _14)
  _5 = _15
  jump bb2
scaled#5
param _0: (0: Int)
param _1: Int (x)
let _2: Int (k)
let _3: Int
let _4: False | True
bb0:
  _2 = _0.0
  release _0
  _4 = overflows Int.mul(_1, _2)
  branch _4 bb1 bb2
bb1:
  trap overflow
bb2:
  _3 = Int.mul(_1, _2)
  return _3
"#;
    if found != expected {
        panic!("MIR differs; found:\n{found}");
    }
}

/// In the optimizing tier, a part read out of a value that keeps its own
/// reference all the while is borrowed from it: its retain and release
/// cancel, and the blocks left empty on edges are skipped. A part that
/// outlives the value, or is given away, stays counted.
#[test]
fn parts_of_values_that_outlive_them_are_borrowed() {
    let text = r#"fn describe(v: Int | Str) -> Int {
  case v {
    "a" -> 4
    _ -> 5
  }
}

fn isA(s: Str) -> Bool {
  s == "a"
}

fn both(xs: List[Str]) -> Bool {
  let a = xs[0]
  isA(a) and isA(xs[1]) and a == "b"
}

fn first(xs: List[Str]) -> Str {
  let a = xs[0]
  isA(a)
  a
}
"#;
    let found = mir_in(text, false, Tier::Optimizing);
    let expected = r#"describe
param _0: Int | Str (v) borrowed
let _1: Str borrowed
let _2: False | True
bb0:
  switch _0 [Str: bb1] else bb3
bb1:
  _1 = (_0 as Str)
  _2 = Str.eq(_1, "a")
  branch _2 bb2 bb3
bb2:
  return 4
bb3:
  return 5
isA
param _0: Str (s) borrowed
let _1: False | True
bb0:
  _1 = Str.eq(_0, "a")
  return _1
both
param _0: List[Str] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Str borrowed
let _5: Str (a) borrowed
let _6: False | True
let _7: False | True
let _8: Int
let _9: False | True
let _10: False | True
let _11: Str borrowed
let _12: False | True
let _13: False | True
let _14: False | True
let _15: False | True
inlined i0: isA at e5
inlined i1: isA at e10
bb0:
  _1 = len _0
  _2 = Int.lt(0, 0)
  branch _2 bb1 bb2
bb1:
  trap index
bb2:
  _3 = Int.ge(0, _1)
  branch _3 bb3 bb4
bb3:
  trap index
bb4:
  _4 = _0[0]
  _5 = _4
  guard isA bb17 else bb16
bb5:
  _6 = convert True
  jump bb7
bb6:
  _6 = convert False
  jump bb7
bb7:
  return _6
bb8:
  _13 = Str.eq(_5, "b")
  branch _13 bb5 bb6
bb9:
  _8 = len _0
  _9 = Int.lt(1, 0)
  branch _9 bb11 bb12
bb10:
  branch _7 bb9 bb6
bb11:
  trap index
bb12:
  _10 = Int.ge(1, _8)
  branch _10 bb13 bb14
bb13:
  trap index
bb14:
  _11 = _0[1]
  guard isA bb19 else bb18
bb15:
  branch _12 bb8 bb6
bb16:
  _7 = call isA(_5) -> bb10
bb17 (i0):
  _14 = Str.eq(_5, "a")
  _7 = _14
  jump bb10
bb18:
  _12 = call isA(_11) -> bb15
bb19 (i1):
  _15 = Str.eq(_11, "a")
  _12 = _15
  jump bb15
first
param _0: List[Str] (xs) borrowed
let _1: Int
let _2: False | True
let _3: False | True
let _4: Str
let _5: Str (a)
let _6: False | True
let _7: False | True
inlined i0: isA at e5
bb0:
  _1 = len _0
  _2 = Int.lt(0, 0)
  branch _2 bb1 bb2
bb1:
  trap index
bb2:
  _3 = Int.ge(0, _1)
  branch _3 bb3 bb4
bb3:
  trap index
bb4:
  _4 = _0[0]
  retain _4
  _5 = _4
  guard isA bb7 else bb6
bb5:
  return _5
bb6:
  _6 = call isA(_5) -> bb5
bb7 (i0):
  _7 = Str.eq(_5, "a")
  _6 = _7
  jump bb5
"#;
    if found != expected {
        panic!("MIR differs; found:\n{found}");
    }
}

/// The blocks from which every way ends in a trap, whether or not a
/// handler of the same function takes it.
fn on_the_way_to_a_trap(body: &MirBody<'_>) -> Vec<bool> {
    let mut found = vec![false; body.blocks.len()];
    loop {
        let before = found.clone();
        for (b, block) in body.blocks.iter().enumerate() {
            let next = block.terminator.successors();
            found[b] = matches!(block.terminator, Terminator::Trap { .. })
                || !next.is_empty() && next.iter().all(|s| before[s.index()]);
        }
        if found == before {
            return found;
        }
    }
}

/// "A trap unwinding to its handler (§8.3.1) still runs the `Immediate`
/// handlers of the values it drops" (§13.3 rule 4), and a signal handler
/// "stays active until every value created under it is gone, however the
/// block is left" (§11.3). So where every way ends in a trap, a value that
/// was there before is not released, which could run its dispose handler or
/// free what a signal handler needs, but left to the trap. That holds for
/// the code of an inlined call as for the function's own.
///
/// Each value of these functions was there before the way to the trap
/// begins, except the signal, which `emit` takes, and either a signal
/// handler still needs it there or nothing but the trap follows. MIR does
/// not ask whether a value has a dispose handler, so strings stand for all.
#[test]
fn what_a_trap_drops_is_left_to_it() {
    let text = r#"type Ping(..Signal, name: Str)
type Two(a: Str, b: Str)

fn check(n: Int) -> Int {
  if n == 0 {
    emit Ping(name: "ping {n}")
    ???
  }
  n
}

fn heard(n: Int) -> Int {
  let text = "heard {n}"
  on Ping { s -> if size(text) == 0 { ??? } }
  check(n) + 1
}

fn both(n: Int) -> Int {
  let first = "first {n}"
  let second = "second {n}"
  on Ping { s -> if size(first) == 0 { ??? } }
  if n < 9 {
    on Ping { s -> if size(second) == 0 { ??? } }
    if check(n) == 7 { ??? }
  }
  size(first) + size(second)
}

fn closure(n: Int) -> Int {
  let text = "closure {n}"
  on Ping { s -> if size(text) == 0 { ??? } }
  let f: (Int) -> Int = { k ->
    if k == 0 {
      emit Ping(name: "ping {k}")
      ???
    }
    k
  }
  f(n) + 1
}

fn fail(t: Two, n: Int) -> Int {
  let a = t.a
  if n == 0 { ??? }
  size(a) + size(t.b)
}

fn around(s: Str, n: Int) -> Int {
  let t = Two(a: "{s} {n}", b: s)
  fail(t, n) + size(s)
}

fn caught(s: Str, n: Int) -> Int {
  on Trap { t -> 0 }
  let t = Two(a: "{s} {n}", b: s)
  fail(t, n) + size(s)
}
"#;
    let mut wrong = String::new();
    for tier in [Tier::Baseline, Tier::Optimizing] {
        let db = RootDatabase::new();
        let core = ModuleId::of(&db, "std.core", PRELUDE);
        let module = ModuleId::of(&db, "app", text);
        let program = Program::new(&db, vec![core, module], Vec::new());
        for (_, error) in crag_types::module_type_errors(&db, program, module) {
            wrong += &format!("error: {}\n", error.kind.message(&db));
        }
        // How many references are left, in own code and in inlined code.
        let mut left = [0, 0];
        for owner in owners(&db, module) {
            if matches!(owner, Owner::Item(item) if *item.kind(&db) == ItemKind::Type) {
                continue;
            }
            for key in collect_instances(&db, program, &[InstanceKey::body(&db, owner)], tier) {
                let body = mir(&db, program, key, tier).as_ref().unwrap();
                for (_, what) in &body.unsupported {
                    wrong += &format!("unsupported: {what}\n");
                }
                let on_the_way = on_the_way_to_a_trap(body);
                for (b, block) in body
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(b, _)| on_the_way[*b])
                {
                    for statement in &block.statements {
                        match statement {
                            Statement::Leave(_) => left[block.inlined.is_some() as usize] += 1,
                            Statement::Release(l) => {
                                let name = key_name(&db, key);
                                wrong += &format!("{tier:?}: {name} releases _{} in bb{b}\n", l.0);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        assert!(left[0] > 0, "{tier:?}: no way out leaves anything");
        assert_eq!(left[1] > 0, tier == Tier::Optimizing, "{tier:?}: {left:?}");
    }
    assert!(wrong.is_empty(), "{wrong}");
}

type Locals = std::collections::BTreeSet<Local>;

/// The locals a statement leaves with a reference of their own (`true`) or
/// without one (`false`): what a local reads out of another value belongs to
/// that value until it is retained, or until the value's box is taken apart.
fn gives(statement: &Statement<'_>) -> Vec<(Local, bool)> {
    match statement {
        Statement::Assign(dst, rvalue) => {
            let borrows = matches!(
                rvalue,
                Rvalue::Read(_) | Rvalue::Index { .. } | Rvalue::MapGet { boxed: false, .. }
            );
            vec![(*dst, !borrows)]
        }
        Statement::Retain(l) => vec![(*l, true)],
        Statement::Reclaim { token, kept, .. } => {
            let kept = kept.iter().map(|(_, l)| (*l, true));
            kept.chain(token.map(|t| (t, true))).collect()
        }
        _ => Vec::new(),
    }
}

/// The locals each block needs from the ones before it.
fn needed(body: &MirBody<'_>) -> Vec<Locals> {
    let mut needed = vec![Locals::new(); body.blocks.len()];
    loop {
        let before = needed.clone();
        for (b, block) in body.blocks.iter().enumerate() {
            let mut set = before_end(block, &needed);
            for statement in block.statements.iter().rev() {
                step_back(statement, &mut set);
            }
            needed[b] = set;
        }
        if needed == before {
            return needed;
        }
    }
}

/// The local that a block's terminator gives a value.
fn result(block: &Block<'_>) -> Option<Local> {
    match &block.terminator {
        Terminator::Call { dst, .. } | Terminator::CallValue { dst, .. } => Some(*dst),
        _ => None,
    }
}

/// The locals needed after a block's terminator, but for its result.
fn after(block: &Block<'_>, needed: &[Locals]) -> Locals {
    let next = block.terminator.successors();
    let all = next.iter().flat_map(|s| needed[s.index()].clone());
    all.filter(|l| Some(*l) != result(block)).collect()
}

/// The locals needed before a block's terminator.
fn before_end(block: &Block<'_>, needed: &[Locals]) -> Locals {
    let mut set = after(block, needed);
    let mut terminator = block.terminator.clone();
    let used = terminator.locals_mut().into_iter().map(|l| *l);
    set.extend(used.filter(|l| Some(*l) != result(block)));
    set
}

/// Makes the locals needed after a statement those needed before it.
fn step_back(statement: &Statement<'_>, set: &mut Locals) {
    let defined = match statement {
        Statement::Assign(dst, _) => Some(*dst),
        Statement::Reclaim { token, .. } => *token,
        // It uses none of the locals it names.
        Statement::Step { .. } => return,
        _ => None,
    };
    if let Some(l) = defined {
        set.remove(&l);
    }
    let mut statement = statement.clone();
    let used = statement.locals_mut().into_iter().map(|l| *l);
    set.extend(used.filter(|l| Some(*l) != defined));
}

/// How many points a body has where it can be left, and where two of its
/// locals that are given up there share one reference. `runs` says of a local
/// whether its release can run a dispose handler. No trap leaves the code
/// there (§13.3 rule 5), but a cancellation that waited for the handler
/// "takes effect when that finishes" (§10.4).
fn shared_references(body: &MirBody<'_>, runs: &dyn Fn(Local) -> bool) -> (usize, Vec<String>) {
    let needed = needed(body);
    let counted = |l: &Local| body.locals[l.0 as usize].counted;
    // The locals without a reference of their own at the start of each block.
    let mut without: Vec<Option<Locals>> = vec![None; body.blocks.len()];
    without[0] = Some(Locals::new());
    let mut points = 0;
    let mut wrong = Vec::new();
    let mut open = vec![0];
    while let Some(b) = open.pop() {
        let block = &body.blocks[b];
        let mut set = without[b].clone().unwrap();
        // What is needed after each statement.
        let mut later = vec![Locals::new(); block.statements.len()];
        let mut at = before_end(block, &needed);
        for (statement, later) in block.statements.iter().zip(&mut later).rev() {
            *later = at.clone();
            step_back(statement, &mut at);
        }
        for (k, statement) in block.statements.iter().enumerate() {
            for (l, own) in gives(statement) {
                match own {
                    true => set.remove(&l),
                    false => counted(&l) && set.insert(l),
                };
            }
            let stops = match statement {
                Statement::Release(l) | Statement::Reclaim { local: l, .. } => runs(*l),
                Statement::Assign(_, Rvalue::Intrinsic(Intrinsic::Sleep, _)) => true,
                Statement::Poll => true,
                _ => false,
            };
            if stops {
                points += 1;
                for l in set.intersection(&later[k]) {
                    wrong.push(format!("_{} at statement {k} of bb{b}", l.0));
                }
            }
        }
        if matches!(
            block.terminator,
            Terminator::Call { .. } | Terminator::CallValue { .. } | Terminator::Deliver { .. }
        ) {
            points += 1;
            for l in set.intersection(&after(block, &needed)) {
                wrong.push(format!("_{} at the end of bb{b}", l.0));
            }
        }
        set.retain(|l| Some(*l) != result(block));
        for s in block.terminator.successors() {
            let seen = without[s.index()].clone();
            let mut more = seen.clone().unwrap_or_default();
            more.extend(set.iter().copied());
            if seen.as_ref() != Some(&more) {
                without[s.index()] = Some(more);
                open.push(s.index());
            }
        }
    }
    wrong.sort();
    wrong.dedup();
    (points, wrong)
}

/// What `on Dispose` needs of the prelude.
const LIFECYCLE: &str = r#"pub distinct type LifecycleHandler
pub distinct type Dispose[T](..LifecycleHandler) where HandlerForm[(T) -> ()]
"#;

/// "When the last reference to a value goes away, the runtime runs the type's
/// `on Dispose` handler" (§13.3), also of the values that a trap drops (rule
/// 4). A trap gives up one reference for each counted local that is alive
/// where the code is left, so there each has one of its own. An optimizer may
/// let a part that was read out of a value take over the reference the value
/// holds (§13.4), but only where nothing comes between that can leave the
/// code: a called function, a signal handler, or a release that runs a dispose
/// handler. A cancellation waits for that one and "takes effect when that
/// finishes" (§10.4), and it gives up the same references: it "unwinds the task
/// as a trap does".
#[test]
fn locals_that_a_trap_gives_up_share_no_reference() {
    let text = r#"type Ping(..Signal, name: Str)
type Gone
opaque type Loud(name: Str, n: Int) on Dispose loud
fn loud(l: Loud) -> () { if l.n == 0 { ??? } }

type Two(a: Loud, b: Str)
type Wide(a: Loud, b: Str, c: Loud, d: Str)
type Half(l: Loud | Gone, n: Int)
type Parts(items: List[Int] | Gone, n: Int)

fn joined(a: Loud, m: Str, b: Str) -> Int { a.n + size(m) + size(b) }
fn known(l: Loud | Gone, m: Str, n: Int) -> Int { if l is Gone { n } else { l.n + size(m) } }
fn tally(l: List[Int] | Gone, m: Str, n: Int) -> Int { if l is Gone { n } else { size(m) } }
fn latter(a: Str, b: Str) -> Str { if size(a) == 0 { a } else { b } }

// It calls itself, so it stays a call that may trap in both tiers.
fn check(s: Str, n: Int) -> Str { if n == 0 { ??? } else { check(s, n - 1) } }

fn split(p: Loud, t: Str, n: Int) -> Int {
  let v = Two(a: p, b: "{t} {n}")
  let x = Loud(name: "x {n}", n: n)
  joined(v.a, check(x.name, n), v.b)
}

fn boxed(p: Loud, t: Str, n: Int) -> Int {
  let v = Wide(a: p, b: "{t} {n}", c: p, d: t)
  let x = Loud(name: "x {n}", n: n)
  joined(v.a, check(x.name, n), v.b)
}

fn nested(p: Loud, t: Str, n: Int) -> Int {
  let v = (t: Two(a: p, b: t), u: Two(a: p, b: "{t} {n}"))
  let x = Loud(name: "x {n}", n: n)
  joined(v.t.a, check(x.name, n), v.u.b)
}

fn half(p: Loud, n: Int) -> Int {
  let v = Half(l: p, n: n)
  let x = Loud(name: "x {n}", n: n)
  known(v.l, check(x.name, n), v.n)
}

fn parts(xs: List[Int], n: Int) -> Int {
  let v = Parts(items: xs, n: n)
  let x = Loud(name: "x {n}", n: n)
  tally(v.items, check(x.name, n), v.n)
}

fn updated(p: Loud, t: Str, n: Int) -> Wide {
  let v = Wide(a: p, b: "{t} {n}", c: p, d: t)
  let x = Loud(name: "x {n}", n: n)
  Wide(..v, b: latter(check(x.name, n), v.b))
}

// Parts of split records with nothing but calls between their reads, one after
// the other, and a value that dies in a block between them.
fn steps(p: Loud, t: Str, n: Int) -> Int {
  let v = (t: Two(a: p, b: t), u: Two(a: p, b: "{t} {n}"))
  let a = v.t.a
  let m = check(t, n)
  let b = v.u.b
  let o = check(b, n)
  joined(a, "{m}{o}", v.t.b) + v.u.a.n
}

fn block(p: Loud, t: Str, n: Int) -> Int {
  let v = Two(a: p, b: "{t} {n}")
  let a = v.a
  if n > 0 {
    let x = Loud(name: "x {n}", n: n)
    if size(x.name) == 0 { return check(t, n).size() }
  }
  let m = check(t, n)
  joined(a, m, v.b)
}

// Nothing but the end of `x` between the reads.
fn drops(p: Loud, t: Str, n: Int) -> Int {
  let v = Two(a: p, b: "{t} {n}")
  let a = v.a
  if n > 0 {
    let x = Loud(name: "x {n}", n: n)
    if size(x.name) == 0 { return 0 }
  }
  let b = v.b
  joined(a, t, b)
}

fn told(p: Loud, t: Str, n: Int) -> Int {
  on Ping { s -> if size(s.name) == n { ??? } }
  let v = Wide(a: p, b: "{t} {n}", c: p, d: t)
  let a = v.a
  emit Ping(name: v.d)
  joined(a, v.d, v.b)
}
"#;
    let prelude = format!("{PRELUDE}{LIFECYCLE}");
    let mut wrong = String::new();
    for tier in [Tier::Baseline, Tier::Optimizing] {
        let db = RootDatabase::new();
        let core = ModuleId::of(&db, "std.core", &prelude);
        let module = ModuleId::of(&db, "app", text);
        let program = Program::new(&db, vec![core, module], Vec::new());
        for (_, error) in crag_types::module_type_errors(&db, program, module) {
            wrong += &format!("error: {}\n", error.kind.message(&db));
        }
        let mut points = 0;
        for owner in owners(&db, module) {
            if matches!(owner, Owner::Item(item) if *item.kind(&db) == ItemKind::Type) {
                continue;
            }
            for key in collect_instances(&db, program, &[InstanceKey::body(&db, owner)], tier) {
                let body = mir(&db, program, key, tier).as_ref().unwrap();
                for (_, what) in &body.unsupported {
                    wrong += &format!("unsupported: {what}\n");
                }
                let runs =
                    |l: Local| crag_types::may_dispose(&db, program, body.locals[l.0 as usize].ty);
                let (more, found) = shared_references(body, &runs);
                points += more;
                for at in found {
                    let name = key_name(&db, key);
                    let line = format!("{tier:?}: {name} holds no reference of {at}\n");
                    if !wrong.contains(&line) {
                        wrong += &line;
                    }
                }
            }
        }
        assert!(
            points > 20,
            "{tier:?}: only {points} points that can leave the code"
        );
    }
    assert!(wrong.is_empty(), "{wrong}");
}
