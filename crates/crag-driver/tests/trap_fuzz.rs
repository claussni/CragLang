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

//! Traps at every point of small random programs, in all four modes. Each
//! case is a function that makes records, lists and unions of values with a
//! dispose handler, reads their parts and builds others from them. Between
//! any two of its statements is a point where one of its runs leaves it: by
//! arithmetic, an index, a called function, a signal handler, a
//! cancellation, or a dispose handler that traps.
//!
//! However the case is left, two things hold:
//!
//! - Each value with a dispose handler is disposed of exactly once: "When the
//!   last reference to a value goes away, the runtime runs the type's
//!   `on Dispose` handler" (Specification §13.3), "Dispose handlers run for
//!   the values created in it" where a trap leaves a block (§8.3.1), and
//!   "Cancellation unwinds the task as a trap does, running dispose handlers"
//!   (§10.4).
//! - What the code around it holds stays as it was: "a binding holds its
//!   reference until the end of its scope" (§13.1).
//!
//! A program says itself what it sees, and what it should see follows from
//! the statements before the point, so no model of the language is needed.
//! The order of the disposals is not compared: that of bindings (ruling 36)
//! has tests in `concurrency.rs`. Nor is whether the code goes on after a
//! trap in a dispose handler at a normal drop, which is a known gap against
//! §13.3 rule 5. For the same reason a value whose handler traps is never a
//! part of another.
//!
//! `CRAG_FUZZ=100` makes more bodies, `CRAG_FUZZ_SEED=7` others. A failure
//! prints the seed and the smallest program found that still fails.

mod common;

use std::collections::HashMap;
use std::fs;
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// xorshift64*: small, seedable and good enough to mix programs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// What a variable of a case holds, down to the texts.
#[derive(Clone)]
enum Value {
    Loud(String),
    Text(String),
    /// The list of numbers that all cases share.
    Ints,
    /// A `Loud | Gone` that is a `Loud`.
    LoudOrGone(String),
    Two(Box<[Value; 2]>),
    /// A record with a `LoudOrGone` and a text.
    Half(Box<[Value; 2]>),
    Wide(Box<[Value; 3]>),
    /// An anonymous record of two `Two`.
    Pair(Box<[Value; 2]>),
    List(Box<[Value; 2]>),
    /// A `Two | Gone`.
    Maybe(Box<[Value; 2]>),
}

/// A statement of a case, which can be left out together with those that use
/// what it defines.
#[derive(Clone)]
struct Statement {
    code: String,
    defines: Option<String>,
    uses: Vec<String>,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Plain,
    /// Makes the value of this name, which has a dispose handler.
    Makes(String),
    /// Opens a block that goes on to the end of the case, with a trap handler
    /// or without. Behind a trap handler's these variables are shown.
    Opens(Option<Vec<(String, Value)>>),
    /// Where the run of this number leaves the case.
    Leaves(usize, Way),
    /// The last use of a value whose dispose handler traps in the run of this
    /// number.
    Drops(usize),
}

/// How a run leaves a case.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Arithmetic,
    Index,
    Call,
    Signal,
    Cancel,
}

const WAYS: [Way; 5] = [
    Way::Arithmetic,
    Way::Index,
    Way::Call,
    Way::Signal,
    Way::Cancel,
];

impl Way {
    /// As `code`, as an expression that gives a text in the other runs.
    fn expression(self, k: usize) -> String {
        match self {
            Way::Arithmetic => format!("number(100 / (by - {k}))"),
            Way::Index => format!("number(some(by - {k})[3])"),
            Way::Call => format!("number(check(by - {k}))"),
            Way::Signal => format!("rung(by - {k})"),
            Way::Cancel => format!("halted(by - {k})"),
        }
    }

    /// The code that leaves the case in run `k`.
    fn code(self, k: usize) -> String {
        match self {
            Way::Arithmetic => {
                format!(
                    "let gone{k} = 100 / (by - {k})\nif gone{k} == 777 {{ printLine(\"lost\") }}"
                )
            }
            Way::Index => format!("if some(by - {k})[3] == 777 {{ printLine(\"lost\") }}"),
            Way::Call => format!("if check(by - {k}) == 777 {{ printLine(\"lost\") }}"),
            Way::Signal => format!(
                "on Ping {{ s -> if check(by - {k}) == 777 {{ printLine(\"lost {{s.name}}\") }} }}\n\
                 emit Ping(name: \"ping {k} {{by}}\")"
            ),
            Way::Cancel => format!("if by == {k} {{\n  emit Reached\n  sleep(millis(60000))\n}}"),
        }
    }
}

/// A function, and the runs of it: its argument `by` is the number of the
/// point where it is left, or 0 for none.
#[derive(Clone)]
struct Case {
    id: usize,
    statements: Vec<Statement>,
    runs: Vec<usize>,
}

/// Stands in a statement for an expression that leaves the case, a text.
const HOLE: &str = "$hole";

/// Stands in a text for the number of the run.
const BY: &str = "$by";

/// How many cases a program has.
const BATCH: usize = 8;

/// The types and functions of every program.
const PRELUDE: &str = r#"import std.io
import std.task
import std.time

type Ping(..Signal, name: Str)
type Reached(..Signal)

pub opaque type Loud(name: Str, traps: Bool) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  printLine("disposed {l.name}")
  if l.traps { printLine("lost {some(0)[3]}") }
}

type Gone
type Two(a: Loud, b: Str)
type Wide(a: Loud, b: Str, c: Loud, xs: List[Int])

type Half(l: Loud | Gone, b: Str)

fn some(n: Int) -> List[Int] { if n == 0 { [] } else { [n, n, n, n] } }

fn check(n: Int) -> Int { if n == 0 { ??? } else { n } }

fn maybe(t: Two, by: Int) -> Two | Gone { if by < 0 { Gone } else { t } }

fn orGone(l: Loud, by: Int) -> Loud | Gone { if by < 0 { Gone } else { l } }

fn joined(a: Loud | Gone, m: Str, b: Str) -> Str { "{nameOf(a)}{m}{b}" }

fn joined(a: Str, m: Str, b: Loud | Gone) -> Str { "{a}{m}{nameOf(b)}" }

fn joined(a: Loud, m: Str, b: Loud) -> Str { "{a.name}{m}{b.name}" }

fn joined(a: List[Int], m: Str, b: Str) -> Str { "{a[1]}{m}{b}" }

fn joined(a: Str, m: Str, b: List[Int]) -> Str { "{a}{m}{b[1]}" }

fn latter(a: Str, b: Str) -> Str { if a == "" { a } else { b } }

fn number(n: Int) -> Str { "{n}" }

fn rung(n: Int) -> Str {
  on Ping { s -> if check(n) == 777 { printLine("lost {s.name}") } }
  emit Ping(name: "ping {n}")
  "rung"
}

fn halted(n: Int) -> Str {
  if n == 0 {
    emit Reached
    sleep(millis(60000))
  }
  "halted"
}

fn nameOf(l: Loud | Gone) -> Str { if l is Gone { "gone" } else { l.name } }

fn same(l: Loud, by: Int) -> Loud { if by < 0 { same(l, by + 1) } else { l } }

fn run(id: Int, f: (Loud, Str, List[Int], Int) -> Int, by: Int) -> () {
  let p = Loud(name: "p of case {id}, shared in {by}", traps: by < 0)
  let t = "t of case {id}, shared in {by}"
  let xs = [by + id, by, by]
  printLine("case {id} in {by} gave {guarded(f, p, t, xs, by)}")
  after(id, p, t, xs, by)
}

fn guarded(
  f: (Loud, Str, List[Int], Int) -> Int,
  p: Loud,
  t: Str,
  xs: List[Int],
  by: Int,
) -> Int {
  on Trap { trap -> -1 }
  f(p, t, xs, by) + 0
}

fn runCancelled(id: Int, f: (Loud, Str, List[Int], Int) -> Int, by: Int) -> () {
  let p = Loud(name: "p of case {id}, shared in {by}", traps: by < 0)
  let t = "t of case {id}, shared in {by}"
  let xs = [by + id, by, by]
  ref at = 0
  on Reached { s -> at.update { n -> n + 1 } }
  // The second task's value cancels the first, once that is where it is left.
  let won = firstResult[Int] { g ->
    g.start { ->
      if f(p, t, xs, by) == 77 { printLine("lost") }
      Empty
    }
    g.start { ->
      for i in 1..3000 { if at.use() == 0 { sleep(millis(1)) } }
      7
    }
  }
  printLine("case {id} in {by} gave {if won is Int { won } else { 0 }}")
  after(id, p, t, xs, by)
}

// Uses the memory again that a case gave up wrongly, then shows what is not
// the case's to give up.
fn after(id: Int, p: Loud, t: Str, xs: List[Int], by: Int) -> () {
  let us = "- -- ---- --, ------ {by}"
  let ys = [by + 1001, by + 1002, by + 1003]
  let zs = [by + 1004, by + 1005, by + 1006]
  let sum = ys[0] + zs[0] + us.byteCount()
  printLine("case {id} in {by} has {p.name}{t} {xs[0]} {xs[1]} {xs[2]}{if sum == 0 { us } else { "" }}")
}
"#;

/// Makes the statements of a body.
struct Maker<'a> {
    rng: &'a mut Rng,
    id: usize,
    count: usize,
    statements: Vec<Statement>,
    vars: Vec<(String, Value)>,
}

impl Maker<'_> {
    fn name(&mut self) -> String {
        self.count += 1;
        format!("v{}", self.count)
    }

    fn push(&mut self, code: String, defines: Option<&str>, uses: &[&str], kind: Kind) {
        self.statements.push(Statement {
            code,
            defines: defines.map(String::from),
            uses: uses.iter().map(|u| u.to_string()).collect(),
            kind,
        });
    }

    /// Defines a variable of this value.
    fn define(&mut self, name: String, code: &str, uses: &[&str], value: Value) {
        let code = format!("let {name} = {code}");
        self.push(code, Some(&name), uses, Kind::Plain);
        self.vars.push((name, value));
    }

    /// A variable that `pick` takes.
    fn var(&mut self, pick: impl Fn(&Value) -> bool) -> Option<(String, Value)> {
        let fit: Vec<_> = self.vars.iter().filter(|(_, v)| pick(v)).collect();
        match fit.len() {
            0 => None,
            n => Some(fit[self.rng.below(n)].clone()),
        }
    }

    fn make(&mut self) -> (String, Value) {
        let name = self.name();
        let text = format!("{name} of case {}, a value made in", self.id);
        let code = format!("let {name} = Loud(name: \"{text} {{by}}\", traps: by < 0)");
        let text = format!("{text} {BY}");
        self.push(code, Some(&name), &[], Kind::Makes(text.clone()));
        let value = (name, Value::Loud(text));
        self.vars.push(value.clone());
        value
    }

    fn text(&mut self) -> (String, Value) {
        let name = self.name();
        let text = format!("{name} of case {}, a text made in", self.id);
        let value = Value::Text(format!("{text} {BY}"));
        self.define(
            name.clone(),
            &format!("\"{text} {{by}}\""),
            &[],
            value.clone(),
        );
        (name, value)
    }

    fn loud(&mut self) -> (String, Value) {
        match self.rng.below(4) {
            0 => self.make(),
            _ => self.var(|v| matches!(v, Value::Loud(_))).unwrap(),
        }
    }

    fn some_text(&mut self) -> (String, Value) {
        match self.rng.below(2) {
            0 => self.text(),
            _ => self.var(|v| matches!(v, Value::Text(_))).unwrap(),
        }
    }

    fn two(&mut self) -> (String, Value) {
        if self.rng.below(2) == 0
            && let Some(found) = self.var(|v| matches!(v, Value::Two(_)))
        {
            return found;
        }
        let ((a, av), (b, bv)) = (self.loud(), self.some_text());
        let name = self.name();
        let value = Value::Two(Box::new([av, bv]));
        self.define(
            name.clone(),
            &format!("Two(a: {a}, b: {b})"),
            &[&a, &b],
            value.clone(),
        );
        (name, value)
    }

    fn wide(&mut self) -> (String, Value) {
        let ((a, av), (b, bv), (c, cv)) = (self.loud(), self.some_text(), self.loud());
        let name = self.name();
        let value = Value::Wide(Box::new([av, bv, cv]));
        let code = format!("Wide(a: {a}, b: {b}, c: {c}, xs: xs)");
        self.define(name.clone(), &code, &[&a, &b, &c], value.clone());
        (name, value)
    }

    fn half(&mut self) -> (String, Value) {
        let ((l, lv), (b, bv)) = (self.loud(), self.some_text());
        let Value::Loud(text) = lv else {
            unreachable!("`loud` gives a `Loud`")
        };
        let name = self.name();
        let value = Value::Half(Box::new([Value::LoudOrGone(text), bv]));
        let code = format!("Half(l: orGone({l}, by), b: {b})");
        self.define(name.clone(), &code, &[&l, &b], value.clone());
        (name, value)
    }

    fn record(&mut self) -> (String, Value) {
        match self.rng.below(3) {
            0 => self.two(),
            1 => self.wide(),
            _ => self.half(),
        }
    }

    /// One statement, with those that make what it needs.
    fn statement(&mut self) {
        match self.rng.below(20) {
            0 => {
                self.make();
            }
            1 | 2 => {
                self.two();
            }
            3 => {
                self.wide();
            }
            4 => {
                let ((t, tv), (u, uv)) = (self.two(), self.two());
                let name = self.name();
                let pair = Value::Pair(Box::new([tv, uv]));
                self.define(name, &format!("(t: {t}, u: {u})"), &[&t, &u], pair);
            }
            5 => {
                let ((a, av), (b, bv)) = (self.loud(), self.loud());
                let name = self.name();
                let list = Value::List(Box::new([av, bv]));
                self.define(name, &format!("[{a}, {b}]"), &[&a, &b], list);
            }
            6 => {
                let (t, tv) = self.two();
                let Value::Two(parts) = tv else {
                    unreachable!("`two` gives a `Two`")
                };
                let name = self.name();
                let value = Value::Maybe(parts);
                self.define(name, &format!("maybe({t}, by)"), &[&t], value);
            }
            7 => {
                let (l, value) = self.loud();
                let name = self.name();
                self.define(name, &format!("same({l}, by)"), &[&l], value);
            }
            8 => {
                self.half();
            }
            9 => self.update(),
            10..=13 => self.read(),
            _ => self.expression(),
        }
    }

    /// Reads two parts of a value in one expression, with a point between them.
    fn expression(&mut self) {
        let found = match self.rng.below(3) {
            0 => self.var(|v| has_parts(v) && !matches!(v, Value::Maybe(_))),
            _ => None,
        };
        let (r, value) = found.unwrap_or_else(|| self.record());
        let ((mut a, av), (mut b, bv)) = match &value {
            Value::Two(parts) => (("a", &parts[0]), ("b", &parts[1])),
            Value::Half(parts) => (("l", &parts[0]), ("b", &parts[1])),
            Value::Wide(parts) => match self.rng.below(2) {
                0 => (("a", &parts[0]), ("b", &parts[1])),
                _ => (("xs", &Value::Ints), ("b", &parts[1])),
            },
            Value::Pair(parts) => {
                let (Value::Two(t), Value::Two(u)) = (&parts[0], &parts[1]) else {
                    unreachable!("a pair has two `Two`")
                };
                (("t.a", &t[0]), ("u.b", &u[1]))
            }
            Value::List(parts) => (("0", &parts[0]), ("1", &parts[1])),
            _ => unreachable!("only values with parts were asked for"),
        };
        let list = matches!(value, Value::List(_));
        let part = |field: &str| match list {
            true => format!("{r}[{field}]"),
            false => format!("{r}.{field}"),
        };
        let name = self.name();
        let (code, defined) = match (self.rng.below(3), av, &value) {
            (0, Value::Loud(text) | Value::LoudOrGone(text), _) if !list => {
                let half = Value::Half(Box::new([Value::LoudOrGone(text.clone()), bv.clone()]));
                let (a, b) = (part(a), part(b));
                let code = format!("let {name} = Half(l: {a}, b: latter({HOLE}, {b}))");
                (code, Some(half))
            }
            (1, _, Value::Two(_) | Value::Wide(_)) => {
                let ty = match value {
                    Value::Two(_) => "Two",
                    _ => "Wide",
                };
                let b = part(b);
                let code = format!("let {name} = {ty}(..{r}, b: latter({HOLE}, {b}))");
                (code, Some(value.clone()))
            }
            _ => {
                if self.rng.below(2) == 0 {
                    std::mem::swap(&mut a, &mut b);
                }
                let (a, b) = (part(a), part(b));
                let code = format!("if joined({a}, {HOLE}, {b}) == \"\" {{ return 0 }}");
                (code, None)
            }
        };
        match defined {
            Some(value) => {
                self.push(code, Some(&name), &[&r], Kind::Plain);
                self.vars.push((name, value));
            }
            None => self.push(code, None, &[&r], Kind::Plain),
        }
    }

    /// Builds a record from an older one (§13.4).
    fn update(&mut self) {
        let Some((r, value)) = self.var(|v| matches!(v, Value::Two(_) | Value::Wide(_))) else {
            return self.read();
        };
        let (b, text) = self.some_text();
        let name = self.name();
        let (ty, value) = match value {
            Value::Two(mut parts) => {
                parts[1] = text;
                ("Two", Value::Two(parts))
            }
            Value::Wide(mut parts) => {
                parts[1] = text;
                ("Wide", Value::Wide(parts))
            }
            _ => unreachable!("only those were asked for"),
        };
        self.define(name, &format!("{ty}(..{r}, b: {b})"), &[&r, &b], value);
    }

    /// Reads a part of a value.
    fn read(&mut self) {
        let Some((r, _)) = self.var(has_parts) else {
            self.two();
            return;
        };
        let k = self.rng.below(6);
        self.read_from(&r, k);
        // Another part right after it, so that the value often dies there.
        if self.rng.below(3) > 0 {
            self.read_from(&r, k + 1);
        }
    }

    fn read_from(&mut self, r: &str, k: usize) {
        let value = self.vars.iter().find(|(n, _)| n == r).unwrap().1.clone();
        let name = self.name();
        let both = |parts: &[Value; 2]| match parts {
            [Value::Loud(a), Value::Text(b)] => Value::Text(format!("{a}{b}")),
            _ => unreachable!("a `Two` has a value and a text"),
        };
        let (code, value) = match value {
            Value::Two(parts) | Value::Maybe(parts) if k == 0 => {
                let value = both(&parts);
                let rest = match &self.vars.iter().find(|(n, _)| n == r).unwrap().1 {
                    Value::Maybe(_) => "\n  Gone -> \"gone\"",
                    _ => "",
                };
                let arm = "Two(a:, b:) -> \"{a.name}{b}\"";
                (format!("case {r} {{\n  {arm}{rest}\n}}"), value)
            }
            Value::Two(parts) => match k % 2 {
                0 => (format!("{r}.a"), parts[0].clone()),
                _ => (format!("{r}.b"), parts[1].clone()),
            },
            Value::Maybe(parts) => {
                let code = format!("let {name}: Two = {r} else {{ return 0 }}");
                self.push(code, Some(&name), &[r], Kind::Plain);
                // It is one from here on.
                let known = self.vars.iter_mut().find(|(n, _)| n == r).unwrap();
                known.1 = Value::Two(parts.clone());
                self.vars.push((name, Value::Two(parts)));
                return;
            }
            Value::Half(parts) => match k % 2 {
                0 => (format!("{r}.l"), parts[0].clone()),
                _ => (format!("{r}.b"), parts[1].clone()),
            },
            Value::Wide(parts) => match k % 4 {
                0 => (format!("{r}.a"), parts[0].clone()),
                1 => (format!("{r}.b"), parts[1].clone()),
                2 => (format!("{r}.xs"), Value::Ints),
                _ => (format!("{r}.c"), parts[2].clone()),
            },
            Value::List(parts) => (format!("{r}[{}]", k % 2), parts[k % 2].clone()),
            Value::Pair(parts) => {
                let (field, part) = [("t", 0), ("u", 1)][k % 2];
                let Value::Two(inner) = &parts[part] else {
                    unreachable!("a pair has two `Two`")
                };
                match k / 2 % 3 {
                    0 => (format!("{r}.{field}"), parts[part].clone()),
                    1 => (format!("{r}.{field}.a"), inner[0].clone()),
                    _ => (format!("{r}.{field}.b"), inner[1].clone()),
                }
            }
            Value::Loud(_) | Value::Text(_) | Value::Ints | Value::LoudOrGone(_) => {
                unreachable!("they have no parts")
            }
        };
        self.define(name, &code, &[r], value);
    }

    /// Uses some of the variables, so that they live until here.
    fn use_some(&mut self) {
        let used = (0..1 + self.rng.below(2))
            .filter_map(|_| self.var(|v| matches!(v, Value::Loud(_) | Value::Text(_))))
            .collect();
        self.use_all(used);
    }

    /// Uses the texts and values that nothing uses yet.
    fn use_rest(&mut self) {
        let unused =
            |(n, _): &&(String, Value)| !self.statements.iter().any(|s| s.uses.contains(n));
        self.use_all(self.vars.iter().filter(unused).cloned().collect());
    }

    fn use_all(&mut self, vars: Vec<(String, Value)>) {
        if vars.is_empty() {
            return;
        }
        let parts: String = vars
            .iter()
            .filter_map(|(n, v)| shown(n, v))
            .map(|(code, _)| code)
            .collect();
        let uses: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
        let code = format!("if \"{parts}\" == \"\" {{ return 0 }}");
        self.push(code, None, &uses, Kind::Plain);
    }

    fn open(&mut self, trap_handler: bool) {
        let mut head = "if by >= 0 {".to_string();
        let mut behind = None;
        if trap_handler {
            head += "\n  on Trap { trap -> () }";
            behind = Some(self.vars.clone());
        }
        self.push(head, None, &[], Kind::Opens(behind));
    }
}

/// How a text shows the variable, and what is seen, if it is a text or a
/// value with one.
fn shown(name: &str, value: &Value) -> Option<(String, String)> {
    match value {
        Value::Loud(text) => Some((format!("{{{name}.name}}"), text.clone())),
        Value::Text(text) => Some((format!("{{{name}}}"), text.clone())),
        Value::Ints => Some((format!("{{{name}[1]}}"), BY.into())),
        Value::LoudOrGone(text) => Some((format!("{{nameOf({name})}}"), text.clone())),
        _ => None,
    }
}

fn has_parts(value: &Value) -> bool {
    shown("", value).is_none()
}

/// The two cases of one body: one that is left at each of its points, and one
/// with a value for each point whose dispose handler traps there.
fn cases_of_a_body(rng: &mut Rng, id: usize) -> [Case; 2] {
    // The texts name the case, so each case makes the body again.
    let seed = rng.next() | 1;
    [false, true].map(|by_dispose| {
        let id = id + by_dispose as usize;
        case_of(&mut Rng(seed), id, by_dispose)
    })
}

fn case_of(rng: &mut Rng, id: usize, by_dispose: bool) -> Case {
    let mut maker = Maker {
        rng,
        id,
        count: 0,
        statements: Vec::new(),
        vars: vec![
            (
                "p".into(),
                Value::Loud(format!("p of case {id}, shared in {BY}")),
            ),
            (
                "t".into(),
                Value::Text(format!("t of case {id}, shared in {BY}")),
            ),
        ],
    };
    let length = 3 + maker.rng.below(4);
    // Often all of the case is in the block of a trap handler: code that a trap
    // leaves is another than code that calls for it to land.
    let block = maker.rng.below(length) * maker.rng.below(2);
    let nested = maker.rng.below(4);
    for k in 0..length {
        if k == block && nested > 0 {
            maker.open(nested >= 2);
        }
        match maker.rng.below(6) {
            0 => maker.use_some(),
            _ => maker.statement(),
        }
    }
    // What was built is read.
    for _ in 0..2 {
        let unread = |(n, v): &&(String, Value)| {
            has_parts(v) && !maker.statements.iter().any(|s| s.uses.contains(n))
        };
        if let Some((r, _)) = maker.vars.iter().rev().find(unread).cloned() {
            let k = maker.rng.below(6);
            maker.read_from(&r, k);
            maker.read_from(&r, k + 1);
        }
    }
    maker.use_rest();
    let body = maker.statements;
    let first_way = rng.below(WAYS.len());
    let mut statements = Vec::new();
    let mut names = Vec::new();
    let mut points = 0;
    for next in body.into_iter().map(Some).chain([None]) {
        // A point before the statement, and one in it if it has a hole.
        let before = Statement {
            code: HOLE.into(),
            defines: None,
            uses: Vec::new(),
            kind: Kind::Plain,
        };
        for (inside, mut statement) in [(false, Some(before)), (true, next)]
            .into_iter()
            .filter_map(|(inside, s)| Some((inside, s?)))
        {
            if statement.code.contains(HOLE) {
                points += 1;
                let k = points;
                let way = WAYS[(first_way + k) % WAYS.len()];
                let hole = if by_dispose {
                    // The read is the last use of its value.
                    let (x, made) = trapping(id, k, &format!("by == {k}"));
                    statements.insert(rng.below(statements.len() + 1), made);
                    statement.kind = Kind::Drops(k);
                    statement.uses.push(x.clone());
                    if !inside {
                        statement.code = format!("let y{k} = {HOLE}");
                        statement.defines = Some(format!("y{k}"));
                        names.push(format!("y{k}"));
                    }
                    format!("{x}.name")
                } else {
                    statement.kind = Kind::Leaves(k, way);
                    match inside {
                        true => way.expression(k),
                        false => way.code(k),
                    }
                };
                statement.code = statement.code.replace(HOLE, &hole);
            }
            statements.push(statement);
        }
    }
    if !by_dispose && rng.below(3) == 0 {
        // Its dispose handler traps in what another trap leaves. It is used
        // after all points.
        let (x, made) = trapping(id, 0, "by > 0");
        statements.insert(rng.below(statements.len()), made);
        names.push(format!("{x}.name"));
    }
    if !names.is_empty() {
        let code = names.iter().map(|name| format!("{{{name}}}"));
        let used = names.iter().map(|name| name.split('.').next().unwrap());
        statements.push(Statement {
            code: format!("if \"{}\" == \"\" {{ return 0 }}", code.collect::<String>()),
            defines: None,
            uses: used.map(String::from).collect(),
            kind: Kind::Plain,
        });
    }
    Case {
        id,
        statements,
        runs: (0..=points).collect(),
    }
}

/// Makes a value whose dispose handler traps when `traps` says so: its name
/// and the statement.
fn trapping(id: usize, k: usize, traps: &str) -> (String, Statement) {
    let x = format!("x{k}");
    let text = format!("{x} of case {id}, a value made in");
    let made = Statement {
        code: format!("let {x} = Loud(name: \"{text} {{by}}\", traps: {traps})"),
        defines: Some(x.clone()),
        uses: Vec::new(),
        kind: Kind::Makes(format!("{text} {BY}")),
    };
    (x, made)
}

/// How often a text may be seen.
enum Times {
    Exactly(usize),
    AtMostOnce,
}

impl Case {
    /// How run `k` leaves the case, unless a dispose handler's trap does.
    fn way(&self, k: usize) -> Option<Way> {
        self.statements.iter().find_map(|s| match s.kind {
            Kind::Leaves(at, way) if at == k => Some(way),
            _ => None,
        })
    }

    /// The case's function and the calls of it in `main`.
    fn code(&self) -> (String, String) {
        let id = self.id;
        let mut body = String::new();
        let mut closing = String::new();
        let mut depth = 1;
        let mut defined = vec!["p", "t"];
        for statement in &self.statements {
            for line in statement.code.lines() {
                body += &format!("{}{line}\n", "  ".repeat(depth));
            }
            if let Kind::Opens(behind) = &statement.kind {
                let mut end = format!("{}}}\n", "  ".repeat(depth));
                if let Some(vars) = behind {
                    let vars = vars.iter().filter(|(n, _)| defined.contains(&n.as_str()));
                    let seen: String = vars
                        .filter_map(|(n, v)| shown(n, v))
                        .map(|(code, _)| code)
                        .collect();
                    end += &format!(
                        "{}printLine(\"case {id} in {{by}} kept {seen}\")\n",
                        "  ".repeat(depth)
                    );
                }
                closing = end + &closing;
                depth += 1;
            }
            defined.extend(statement.defines.as_deref());
        }
        let function = format!(
            "\nfn body{id}(p: Loud, t: Str, xs: List[Int], by: Int) -> Int {{\n{body}{closing}  1\n}}\n"
        );
        let calls = self.runs.iter().map(|&k| {
            let run = match self.way(k) {
                Some(Way::Cancel) => "runCancelled",
                _ => "run",
            };
            format!("  {run}({id}, body{id}, {k})\n")
        });
        (function, calls.collect())
    }

    /// What run `by` prints: the lines, each with how often.
    fn expected(&self, by: usize) -> HashMap<String, Times> {
        let id = self.id;
        let filled = |text: &str| text.replace(BY, &by.to_string());
        let find = |is: &dyn Fn(&Kind) -> bool| self.statements.iter().position(|s| is(&s.kind));
        let left = find(&|kind| matches!(kind, Kind::Leaves(k, _) if *k == by));
        let left = left.unwrap_or(usize::MAX);
        // From here on a dispose handler may have trapped.
        let drops = find(&|kind| matches!(kind, Kind::Drops(k) if *k == by));
        let certain = left.min(drops.unwrap_or(usize::MAX));
        let mut expected = HashMap::new();
        for (k, statement) in self.statements.iter().enumerate() {
            if let Kind::Makes(text) = &statement.kind {
                let times = match k {
                    k if k < certain => Times::Exactly(1),
                    k if k > left => Times::Exactly(0),
                    _ => Times::AtMostOnce,
                };
                expected.insert(format!("disposed {}", filled(text)), times);
            }
        }
        let shared = format!("p of case {id}, shared in {by}");
        expected.insert(format!("disposed {shared}"), Times::Exactly(1));
        let text = format!("t of case {id}, shared in {by}");
        let has = format!(
            "case {id} in {by} has {shared}{text} {} {} {}",
            by + id,
            by,
            by
        );
        expected.insert(has, Times::Exactly(1));
        // Where the code goes on after a trap in a dispose handler is left
        // open: that is so in runs with `drops`, and when the value `x0`
        // outlives the block whose trap handler took the run's trap.
        let mut statements = self.statements.iter().enumerate();
        let block = statements.find_map(|(k, s)| match &s.kind {
            Kind::Opens(Some(vars)) => Some((k, vars)),
            _ => None,
        });
        let cancelled = self.way(by) == Some(Way::Cancel);
        let traps = left != usize::MAX && !cancelled;
        let lands = traps && block.as_ref().is_some_and(|(k, _)| *k < left);
        let x0 = self
            .statements
            .iter()
            .position(|s| s.defines.as_deref() == Some("x0"));
        let outer = lands && x0.is_some_and(|x| block.as_ref().is_some_and(|(k, _)| x < *k));
        let known = drops.is_none() && !outer;
        let times = |is: bool| match known {
            true => Times::Exactly(is as usize),
            false => Times::AtMostOnce,
        };
        if let Some((k, vars)) = block {
            let defined: Vec<&str> = self.statements[..k]
                .iter()
                .filter_map(|s| s.defines.as_deref())
                .chain(["p", "t"])
                .collect();
            let seen: String = vars
                .iter()
                .filter(|(n, _)| defined.contains(&n.as_str()))
                .filter_map(|(n, v)| shown(n, v))
                .map(|(_, text)| filled(&text))
                .collect();
            let behind = lands || left == usize::MAX;
            expected.insert(format!("case {id} in {by} kept {seen}"), times(behind));
        }
        let right = match (cancelled, traps && !lands) {
            (true, _) => 7,
            (_, true) => -1,
            _ => 1,
        };
        for result in [-1, 1, 7] {
            let gave = format!("case {id} in {by} gave {result}");
            expected.insert(gave, times(result == right));
        }
        expected
    }

    /// The case without the statement at `k` and those that need it, and
    /// without the runs that would no longer be left; none if none stays.
    fn without(&self, k: usize) -> Option<Case> {
        let mut gone = vec![false; self.statements.len()];
        gone[k] = true;
        for i in k + 1..gone.len() {
            gone[i] = (0..i).any(|j| {
                let defined = &self.statements[j].defines;
                gone[j]
                    && defined
                        .as_ref()
                        .is_some_and(|d| self.statements[i].uses.contains(d))
            });
        }
        let mut gone = gone.into_iter();
        let mut case = self.clone();
        case.statements.retain(|_| !gone.next().unwrap());
        let kinds: Vec<&Kind> = case.statements.iter().map(|s| &s.kind).collect();
        case.runs.retain(|by| {
            kinds
                .iter()
                .any(|kind| matches!(kind, Kind::Leaves(k, _) | Kind::Drops(k) if k == by))
        });
        (!case.runs.is_empty()).then_some(case)
    }
}

/// How a child process runs a program.
#[derive(Clone, Copy, Debug)]
struct Mode {
    torture: bool,
    optimize: bool,
}

const MODES: [Mode; 4] = [
    Mode {
        torture: false,
        optimize: true,
    },
    Mode {
        torture: true,
        optimize: true,
    },
    Mode {
        torture: false,
        optimize: false,
    },
    Mode {
        torture: true,
        optimize: false,
    },
];

/// The program that runs the cases one after the other.
fn program(cases: &[Case]) -> String {
    let (functions, calls): (String, String) = cases.iter().map(Case::code).unzip();
    format!("{PRELUDE}{functions}\nfn main() {{\n{calls}}}\n")
}

/// What is wrong, with the case and the run that show it when that is known.
type Wrong = (Option<(usize, usize)>, String);

/// Runs the cases in one process and compares what they print. Gives the
/// compiler's errors for a program that is none.
fn wrong(cases: &[Case], mode: Mode) -> Result<Vec<Wrong>, String> {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let root = common::project(
        &format!("trap-fuzz-{}", RUNS.fetch_add(1, Ordering::Relaxed)),
        &[
            (
                "package.crag",
                "package demo 0.1\nruntime 0.0\nmain demo.app\n",
            ),
            ("app.crag", &program(cases)),
        ],
    );
    let output = |name: &str| fs::File::create(root.join(name)).unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_crag"));
    for (name, on) in [("CRAG_TORTURE", mode.torture), ("CRAG_OPT", mode.optimize)] {
        command.env_remove(name);
        if on {
            command.env(name, "1");
        }
    }
    let mut child = command
        .arg("run")
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(output("out"))
        .stderr(output("err"))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let read = |name| String::from_utf8_lossy(&fs::read(root.join(name)).unwrap()).into_owned();
    let (out, err) = (read("out"), read("err"));
    let _ = fs::remove_dir_all(&root);
    // The compiler's errors, before anything ran.
    if status.is_some_and(|s| s.code() == Some(1)) {
        return Err(err);
    }
    if !status.is_some_and(|s| s.success()) {
        let status = status.map_or("no end within 30 seconds".into(), |s| s.to_string());
        // The last lines tell where it was.
        let last = out.lines().count().saturating_sub(12);
        let out: Vec<&str> = out.lines().skip(last).collect();
        return Ok(vec![(None, format!("{status}\n{}\n{err}", out.join("\n")))]);
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for line in out.lines() {
        *seen.entry(line).or_default() += 1;
    }
    let mut wrong = Vec::new();
    let runs = cases
        .iter()
        .flat_map(|case| case.runs.iter().map(move |&by| (case, by)));
    for (case, by) in runs {
        for (line, times) in case.expected(by) {
            let found = seen.remove(line.as_str()).unwrap_or(0);
            let times = match times {
                Times::Exactly(n) if n != found => format!("{n} times"),
                Times::AtMostOnce if found > 1 => "at most once".into(),
                _ => continue,
            };
            let what = format!("expected {times}, found {found} times: {line}");
            wrong.push((Some((case.id, by)), what));
        }
    }
    // A text that was overwritten is none of those the cases made.
    wrong.extend(
        seen.keys()
            .map(|line| (None, format!("not expected: {line}"))),
    );
    wrong.sort();
    Ok(wrong)
}

/// The smallest case found that is wrong alone, with what is wrong, or all
/// the cases when none is.
fn smallest(cases: &[Case], mode: Mode) -> (Vec<Case>, String) {
    let found = wrong(cases, mode).unwrap_or_default();
    let alone = |case: &Case| wrong(std::slice::from_ref(case), mode).unwrap_or_default();
    // Without a statement that narrows a union, others may be refused.
    let fails = |case: &Case| !alone(case).is_empty();
    let run_of = |&(id, by): &(usize, usize)| {
        let case = cases.iter().find(|c| c.id == id)?.clone();
        let runs = vec![by];
        Some(Case { runs, ..case })
    };
    let named = found.iter().find_map(|(run, _)| run.as_ref());
    let single = match named {
        Some(run) => run_of(run).filter(fails),
        // It crashed, or shows something no case has. Memory that one run gave
        // up wrongly may only crash another.
        None => cases.iter().find(|case| fails(case)).map(|case| {
            match case
                .runs
                .iter()
                .filter_map(|&by| run_of(&(case.id, by)))
                .find(fails)
            {
                Some(run) => run,
                None => case.clone(),
            }
        }),
    };
    let Some(mut case) = single else {
        return (cases.to_vec(), list(&found));
    };
    let mut k = case.statements.len();
    while k > 0 {
        k = (k - 1).min(case.statements.len() - 1);
        if let Some(less) = case.without(k).filter(fails) {
            case = less;
        }
    }
    let mut r = case.runs.len();
    while r > 0 && case.runs.len() > 1 {
        r = (r - 1).min(case.runs.len() - 1);
        let mut less = case.clone();
        less.runs.remove(r);
        if fails(&less) {
            case = less;
        }
    }
    let what = list(&alone(&case));
    (vec![case], what)
}

fn list(found: &[Wrong]) -> String {
    let lines: Vec<&str> = found.iter().map(|(_, what)| what.as_str()).collect();
    lines.join("\n")
}

/// The number in an environment variable, or `otherwise`.
fn number(name: &str, otherwise: u64) -> u64 {
    let value = std::env::var(name).ok();
    value.and_then(|v| v.parse().ok()).unwrap_or(otherwise)
}

#[test]
fn a_trap_at_any_point_disposes_of_each_value_once() {
    let bodies = number("CRAG_FUZZ", 20);
    let seed = number("CRAG_FUZZ_SEED", 0x00C1_7A9E);
    common::watchdog(240 + bodies * 10, "the trap fuzz run hung");
    let mut rng = Rng(seed | 1);
    let mut cases: Vec<Case> = Vec::new();
    for _ in 0..bodies {
        let id = cases.len();
        cases.extend(cases_of_a_body(&mut rng, id));
    }
    let runs: Vec<(&[Case], Mode)> = MODES
        .iter()
        .flat_map(|&mode| cases.chunks(BATCH).map(move |batch| (batch, mode)))
        .collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(&(batch, mode)) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let found = wrong(batch, mode);
                    let found = found.unwrap_or_else(|e| panic!("{e}\n{}", program(batch)));
                    if !found.is_empty() {
                        failures.lock().unwrap().push((batch, mode));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    let shown: Vec<String> = std::thread::scope(|scope| {
        let some = failures.iter().take(number("CRAG_FUZZ_SHOW", 2) as usize);
        let shrinking: Vec<_> = some
            .map(|&(batch, mode)| scope.spawn(move || (smallest(batch, mode), mode)))
            .collect();
        let found = shrinking.into_iter().map(|s| s.join().unwrap());
        found
            .map(|((cases, what), mode)| format!("{mode:?}:\n{what}\n\n{}", program(&cases)))
            .collect()
    });
    assert!(
        failures.is_empty(),
        "seed {seed}: {} of {} runs of {} cases are wrong\n\n{}",
        failures.len(),
        runs.len(),
        cases.len(),
        shown.join("\n")
    );
}
