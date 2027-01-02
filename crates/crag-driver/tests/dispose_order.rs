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

//! When, and in what order, the bindings of a scope let go of values with dispose
//! handlers (Specification §13.1, §5.6.3, §8.3.1; rulings 35, 36 and 56 to 58): "Optimization never changes when a
//! dispose handler (§13.3) runs: a value that has one, or contains a value that has one,
//! is held until the end of its binding's scope, unless it is handed on. The old value of
//! a variable goes when it is assigned a new one. A call in tail position ends the scope
//! before it starts (§5.6.3). The bindings of a scope let go of their values in reverse order of creation, at the scope's normal end
//! as after a trap or a cancellation. A signal or trap handler of the scope ends at its
//! place in that order (§11.3)."
//!
//! A value tells by a signal that it is disposed of, and the handler that hears it shows
//! which of them were still there. The code tells by signals too how far it is, so an
//! `atomic` block, whose signals and dispose handlers wait for its end and then run "in
//! the order in which it happened inside" (§11.2), prints the same as any other.
//!
//! Every program runs in both tiers, each with torture and without. The specification
//! leaves open, so no test here looks at it:
//!
//! - when a value goes that no binding holds, such as an argument or what `_` ignores;
//! - the order of the parts of one value (§13.1), and that of two parameters;
//! - which handler hears a value that a `var` from before the handler is assigned after
//!   it;
//! - when the other values of a scope go whose last call reads one of them (§5.6.3 rule
//!   1), unless the function calls itself.

mod common;

use common::cases::{Case, assert_none, wrong_cases};
use common::modes::{ALL_MODES, Ended, child, run_to_end};

/// `Tells` tells by `Went` that it is disposed of. `Mark` tells how far the code is.
const SHARED: &str = r#"
type Refused(..Error)
type Gone(..Signal, name: Str)
type Went(..Gone)
type Mark(..Signal, name: Str)
type Other(..Signal)

pub opaque type Tells(name: Str) is Immediate on Dispose tells

fn tells(t: Tells) -> () { emit Went(name: t.name) }

type Held(t: Tells, n: Int)

fn refuses(by: Int) -> Int | Refused { if by > 0 { Refused } else { by } }

fn nothing() -> Option[Int] { Empty }

fn await(entered: Ref[Bool]) -> () {
  for i in 1..30000 { if not entered.use() { sleep(millis(1)) } }
}

fn takes(p: Tells) -> Int {
  emit Mark(name: "takes {p.name}")
  p.name.byteCount()
}

fn one(s: Str) -> Int { 1 }

fn says(name: Str) -> () { emit Mark(name: name) }

fn divides(by: Int) -> Int {
  emit Mark(name: "divides")
  100 / (by - 1)
}

fn takesDeep(p: Tells, n: Int) -> Int { if n > 0 { takesDeep(p, n - 1) + 0 } else { takes(p) } }
"#;

/// The handlers around a case.
const AROUND: &str = r#"on Went { s -> printLine("$C: around {s.name}") }
on Mark { s -> printLine("$C: {s.name}") }"#;

/// A handler in the scope of a case: it hears what was created after it.
const INSIDE: &str = r#"on Went { s -> printLine("$C: inside {s.name}") }"#;

/// Where a way out leaves the scope.
#[derive(Clone, Copy, PartialEq)]
enum Out {
    Normal,
    Trap,
    /// §9.5.1: the block "delivers its `emit fail` signals", so none of a plain `emit`.
    Abort,
}

/// A way out of a scope.
struct Way {
    name: &'static str,
    /// The body of a function that gets 1 in `by`; `@` stands for the scope's
    /// statements.
    body: &'static str,
    /// What the function gives.
    result: &'static str,
    /// A value of the type that the scope's block has, for a trap handler in it.
    value: &'static str,
    out: Out,
    /// The rounds that run, where the scope is the body of a loop.
    rounds: &'static [&'static str],
    /// What is printed after the scope.
    then: &'static [&'static str],
}

const WAY: Way = Way {
    name: "",
    body: "",
    result: "()",
    value: "()",
    out: Out::Normal,
    rounds: &[""],
    then: &["after"],
};

const UPDATE: &str = "update";

const WAYS: [Way; 14] = [
    Way {
        name: "end",
        body: "@\n()",
        ..WAY
    },
    Way {
        name: "returns",
        body: "@\nif by > 0 { return () }\nemit Mark(name: \"not reached\")",
        ..WAY
    },
    Way {
        name: "error",
        body: "@\nif by > 0 { return Refused }\nemit Mark(name: \"not reached\")",
        result: "() | Refused",
        ..WAY
    },
    // §8.2: "`pass` inside a `case` hands every unhandled alternative to the caller".
    Way {
        name: "passes",
        body: "@\ncase refuses(by) {\n  n: Int -> { emit Mark(name: \"not reached\") }\n  pass\n}",
        result: "() | Refused",
        ..WAY
    },
    Way {
        name: "block",
        body: "let r = {\n@\nby\n}\nemit Mark(name: \"gave {r}\")",
        value: "0",
        then: &["gave 1", "after"],
        ..WAY
    },
    Way {
        name: "branch",
        body: "if by > 0 {\n@\n}\nemit Mark(name: \"went on\")",
        then: &["went on", "after"],
        ..WAY
    },
    Way {
        name: "round",
        body: "for round in 1..2 {\n@\n}\nemit Mark(name: \"went on\")",
        rounds: &["1", "2"],
        then: &["went on", "after"],
        ..WAY
    },
    Way {
        name: "returnsInRound",
        body: "for round in 1..2 {\n@\nif by > 0 { return () }\n}\n\
               emit Mark(name: \"not reached\")",
        rounds: &["1"],
        ..WAY
    },
    // §9.5: "A value dropped inside is disposed of when the outermost block or closure
    // is over", in the order in which all that waits happened (§11.2).
    Way {
        name: "atomic",
        body: "atomic {\n@\n()\n}\nemit Mark(name: \"went on\")",
        then: &["went on", "after"],
        ..WAY
    },
    Way {
        name: "aborts",
        body: "let r = atomic {\n@\nRefused\n}\nemit Mark(name: \"went on\")",
        value: "Refused",
        out: Out::Abort,
        then: &["went on", "after"],
        ..WAY
    },
    Way {
        name: UPDATE,
        body: "ref sum = 0\nsum.update { old ->\n@\nold + by\n}\nemit Mark(name: \"went on {sum.use()}\")",
        value: "0",
        then: &["went on 1", "after"],
        ..WAY
    },
    Way {
        name: "task",
        body: "all { group ->\ngroup.start { ->\n@\n()\n}\n}\nemit Mark(name: \"went on\")",
        then: &["went on", "after"],
        ..WAY
    },
    // §8.3.1: "Dispose handlers run for the values created in it […]; then the handler
    // runs."
    Way {
        name: "traps",
        body: "@\nlet q = 100 / (by - 1)\nemit Mark(name: \"not reached {q}\")",
        out: Out::Trap,
        then: &["taken"],
        ..WAY
    },
    // §10.4: "Cancellation unwinds the task as a trap does, running dispose handlers".
    // The other task's value cancels this one once that has come to its `sleep`.
    Way {
        name: "cancelled",
        body: "ref entered: Bool = False\nlet won = firstResult[Int] { group ->\n\
               group.start { ->\n@\nentered.update { old -> True }\nsleep(seconds(60))\n\
               emit Mark(name: \"not reached\")\nEmpty\n}\n\
               group.start { ->\nawait(entered)\n7\n}\n}\nemit Mark(name: \"won {won is Int}\")",
        value: "nothing()",
        then: &["won True", "after"],
        ..WAY
    },
];

/// A line that the statements of a scope print by a signal of their own: `MARK` and the
/// text. The others are of dispose handlers.
const MARK: char = '!';

/// The case of a way out and the statements of a scope, which print `lines`.
///
/// In both, `$n` ends the names of the values: nothing, or the number of the round.
/// `$z` is a value of the scope's block.
fn left(way: &Way, scope: &str, statements: &str, lines: &[&str]) -> Case {
    let name = format!("{scope}_{}", way.name);
    let round = if way.rounds == [""] { "" } else { "{round}" };
    let statements = statements.replace("$n", round).replace("$z", way.value);
    let code = r#"
fn $CIn(by: Int) -> $result {
$body
}

fn $C() -> () {
$around
on Trap { t -> printLine("$C: taken") }
let r = $CIn(1)
printLine("$C: after")
}
"#
    .replace("$body", way.body)
    .replace("$result", way.result)
    .replace("$around", AROUND)
    .replace('@', &statements)
    .replace("$C", &name);
    let mut printed: Vec<String> = Vec::new();
    for round in way.rounds {
        for line in lines {
            let line = line.replace("$n", round);
            match line.strip_prefix(MARK) {
                Some(_) if way.out == Out::Abort => {}
                Some(mark) => printed.push(mark.into()),
                None => printed.push(line),
            }
        }
    }
    printed.extend(way.then.iter().map(|line| line.to_string()));
    Case {
        name,
        code,
        lines: printed,
        loose: Vec::new(),
    }
}

/// Runs the cases, some at a time: one program for all would take too long to compile.
fn assert_right(name: &str, cases: &[Case]) {
    let wrong: Vec<String> = cases
        .chunks(16)
        .flat_map(|cases| wrong_cases(name, SHARED, cases))
        .collect();
    assert_none(&wrong);
}

/// What holds a value, a closure by what it captured: its name, the statement that binds it, where `$v` is the name of
/// the binding and `$t` a new `Tells`, and a use of it that gives a number.
const HOLDERS: [(&str, &str, &str); 11] = [
    ("value", "let $v = $t", "$v.name.byteCount()"),
    (
        "record",
        "let $v = Held(t: $t, n: 1)",
        "$v.t.name.byteCount()",
    ),
    ("list", "let $v = [$t]", "$v[0].name.byteCount()"),
    (
        "option",
        "let $v: Option[Tells] = $t",
        "(if $v is Tells { $v.name.byteCount() } else { 0 })",
    ),
    (
        "closure",
        "let $v = {\nlet $vt = $t\n{ k: Int -> k + $vt.name.byteCount() }\n}",
        "$v(0)",
    ),
    ("map", "let $v = [\"k\": $t]", "$v.count()"),
    (
        "nested",
        "let $v = [Held(t: $t, n: 1)]",
        "$v[0].t.name.byteCount()",
    ),
    (
        "anonymous",
        "let $v = (t: $t, n: 1)",
        "$v.t.name.byteCount()",
    ),
    ("variable", "var $v = $t", "$v.name.byteCount()"),
    (
        "part",
        "let Held($v, $vn) = Held(t: $t, n: 1)",
        "($v.name.byteCount() + $vn)",
    ),
    ("ref", "ref $v = $t", "$v.use { x -> x.name.byteCount() }"),
];

/// The statement that makes the binding `v` for a value of this name.
fn made(holder: &str, v: &str, name: &str) -> String {
    let tells = format!("Tells(name: \"{name}\")");
    holder.replace("$v", v).replace("$t", &tells)
}

#[test]
fn a_value_is_held_to_the_end_of_its_scope_whatever_holds_it() {
    // §13.1: "a value that has one, or contains a value that has one, is held until the
    // end of its binding's scope", so past its last use, and also if it has none.
    let mut cases = Vec::new();
    for way in WAYS.iter().filter(|w| ["end", "block"].contains(&w.name)) {
        for (holder, code, read) in HOLDERS {
            let binding = made(code, "v", "v");
            let once = read.replace("$v", "v");
            let once = format!(
                "{binding}\nlet n = {once}\nemit Mark(name: \"used {{n > 0}}\")\n\
                 emit Mark(name: \"end\")"
            );
            let never = format!("{binding}\nemit Mark(name: \"end\")");
            let lines = ["!used True", "!end", "around v"];
            cases.push(left(way, &format!("{holder}Once"), &once, &lines));
            cases.push(left(way, &format!("{holder}Never"), &never, &lines[1..]));
        }
    }
    assert_right("holds", &cases);
}

#[test]
fn the_bindings_of_a_scope_go_in_reverse_order_however_it_is_left() {
    // §13.1: "The bindings of a scope let go of their values in reverse order of
    // creation, at the scope's normal end as after a trap or a cancellation." The
    // handler comes after `a`, which is heard further out for that (ruling 36), and
    // before all others. Every holder is one of the bindings.
    let mut cases = Vec::new();
    for way in &WAYS {
        // An update closure uses no second ref (§9.5).
        let holders: Vec<_> = HOLDERS
            .iter()
            .filter(|h| way.name != UPDATE || h.0 != "ref")
            .collect();
        let names: Vec<String> = ('b'..).take(holders.len()).map(String::from).collect();
        let mut binds = format!("{}\n{INSIDE}\n", made(HOLDERS[0].1, "a", "a$n"));
        let mut sum = String::from("a.name.byteCount()");
        // Nor does a transaction call the closure, whose type "admits every effect"
        // (§3.14).
        let transaction = ["atomic", "aborts", UPDATE].contains(&way.name);
        for (v, (holder, code, read)) in names.iter().zip(&holders) {
            binds += &made(code, v, &format!("{v}$n"));
            binds.push('\n');
            if *holder != "closure" || !transaction {
                sum += &format!(" + {}", read.replace("$v", v));
            }
        }
        let gone: Vec<String> = names
            .iter()
            .rev()
            .map(|v| format!("inside {v}$n"))
            .collect();
        let mut lines = vec!["!used True", "!end"];
        lines.extend(gone.iter().map(String::as_str));
        lines.push("around a$n");
        let once = format!(
            "{binds}let total = {sum}\nemit Mark(name: \"used {{total > 0}}\")\n\
             emit Mark(name: \"end\")"
        );
        let never = format!("{binds}emit Mark(name: \"end\")");
        cases.push(left(way, "once", &once, &lines));
        cases.push(left(way, "never", &never, &lines[1..]));
    }
    assert_right("reverse", &cases);
}

#[test]
fn a_handler_ends_at_its_place_whatever_captures_the_values() {
    // §13.1: "A signal or trap handler of the scope ends at its place in that order
    // (§11.3)", and the place of a handler is its `on` (ruling 36). So a value that was
    // created before the `on` is heard further out, and one after it by the handler,
    // whichever handler captures them, and also where a binding has the handler itself.
    let captures: [(&str, String, &[&str]); 7] = [
        (
            "signal",
            format!(
                "let v = Tells(name: \"v$n\")\n{INSIDE}\nlet w = Tells(name: \"w$n\")\n\
                 on Other {{ o -> printLine(\"$C: other {{v.name}} {{w.name}}\") }}\n\
                 emit Other\nemit Mark(name: \"end\")"
            ),
            &["!other v$n w$n", "!end", "inside w$n", "around v$n"],
        ),
        // It takes no trap, so it only ends. The program is the review's `K3`.
        (
            "trap",
            format!(
                "let v = Tells(name: \"v$n\")\n{INSIDE}\nlet w = Tells(name: \"w$n\")\n\
                 on Trap {{ t ->\nemit Mark(name: \"trap {{v.name}} {{w.name}}\")\n$z\n}}\n\
                 emit Mark(name: \"end\")"
            ),
            &["!end", "inside w$n", "around v$n"],
        ),
        (
            "both",
            format!(
                "let v = Tells(name: \"v$n\")\n{INSIDE}\nlet w = Tells(name: \"w$n\")\n\
                 on Other {{ o -> printLine(\"$C: other {{v.name}}\") }}\n\
                 let x = Tells(name: \"x$n\")\n\
                 on Trap {{ t ->\nemit Mark(name: \"trap {{w.name}} {{x.name}}\")\n$z\n}}\n\
                 emit Other\nemit Mark(name: \"end\")"
            ),
            &[
                "!other v$n",
                "!end",
                "inside x$n",
                "inside w$n",
                "around v$n",
            ],
        ),
        (
            "stored",
            format!(
                "let v = Tells(name: \"v$n\")\n{INSIDE}\nlet w = Tells(name: \"w$n\")\n\
                 let h = {{ o: Other -> printLine(\"$C: other {{v.name}} {{w.name}}\") }}\n\
                 on Other h\nemit Other\nemit Mark(name: \"end\")"
            ),
            &["!other v$n w$n", "!end", "inside w$n", "around v$n"],
        ),
        // The review's `K12`, first: the handler's closure is there before the value.
        (
            "storedFirst",
            "let h = { s: Went -> printLine(\"$C: inside {s.name}\") }\n\
             let v = Tells(name: \"v$n\")\non Went h\nlet w = Tells(name: \"w$n\")\n\
             on Other { o -> printLine(\"$C: other {v.name}\") }\n\
             emit Other\nemit Mark(name: \"end\")"
                .into(),
            &["!other v$n", "!end", "inside w$n", "around v$n"],
        ),
        // Its second: only the closure has the value, and it was bound before the `on`.
        (
            "owner",
            format!(
                "let h = {{\nlet v = Tells(name: \"v$n\")\n\
                 {{ o: Other -> printLine(\"$C: other {{v.name}}\") }}\n}}\n{INSIDE}\n\
                 let w = Tells(name: \"w$n\")\non Other h\nemit Other\nemit Mark(name: \"end\")"
            ),
            &["!other v$n", "!end", "inside w$n", "around v$n"],
        ),
        // §11.3: "A parent signal type catches its subtypes. When several handlers of
        // one block match, the most specific wins."
        (
            "several",
            "let a = Tells(name: \"a$n\")\n\
             on Gone { s -> printLine(\"$C: first {s.name}\") }\n\
             let b = Held(t: Tells(name: \"b$n\"), n: 1)\n\
             let h = { s: Went -> printLine(\"$C: second {s.name}\") }\n\
             let c = [Tells(name: \"c$n\")]\n\
             on Other { o -> printLine(\"$C: other {b.t.name}\") }\n\
             let d = Tells(name: \"d$n\")\non Went h\n\
             let e = Tells(name: \"e$n\")\nemit Other\nemit Mark(name: \"end\")"
                .into(),
            &[
                "!other b$n",
                "!end",
                "second e$n",
                "first d$n",
                "first c$n",
                "first b$n",
                "around a$n",
            ],
        ),
    ];
    let mut cases = Vec::new();
    for (scope, statements, lines) in &captures {
        // What a trap handler uses that takes the block's own trap goes after it:
        // `a_value_that_a_trap_handler_uses_stays_until_the_handler_is_done`.
        let takes = ["trap", "both"].contains(scope);
        let ways = WAYS.iter().filter(|w| !takes || w.out != Out::Trap);
        cases.extend(ways.map(|way| left(way, scope, statements, lines)));
    }
    assert_right("handlers", &cases);
}

/// A case with its declarations, in which `$around` and `$inside` stand for the
/// handlers, and `$C` for its name.
fn written(name: &str, code: &str, lines: &[&str]) -> Case {
    let code = code
        .replace("$around", AROUND)
        .replace("$inside", INSIDE)
        .replace("$C", name);
    common::cases::case(name, &code, lines, &[])
}

#[test]
fn a_value_that_is_handed_on_goes_with_what_has_it_then() {
    // §13.1: a value "is held until the end of its binding's scope, unless it is handed
    // on": as the result, or in one, or to a ref that outlives the scope. Then the
    // binding that has it lets go of it at the end of its own scope, and where only one
    // branch hands it on, the other holds it to the end.
    let cases = [
        written(
            "returned",
            r#"
fn $CIn() -> Tells {
$inside
let v = Tells(name: "v")
let w = Tells(name: "w")
emit Mark(name: "end")
v
}

fn $C() -> () {
$around
let got = $CIn()
emit Mark(name: "got {got.name}")
let z = Tells(name: "z")
emit Mark(name: "last")
}
"#,
            &["end", "inside w", "got v", "last", "around z", "around v"],
        ),
        written(
            "early",
            r#"
fn $CIn(by: Int) -> Option[Tells] {
$inside
let v = Tells(name: "v{by}")
let w = Tells(name: "w{by}")
if by > 0 { return v }
emit Mark(name: "kept")
Empty
}

fn $C() -> () {
$around
let none = $CIn(0)
emit Mark(name: "none {none is Empty}")
let got = $CIn(1)
emit Mark(name: "got {got is Tells}")
}
"#,
            &[
                "kept",
                "inside w0",
                "inside v0",
                "none True",
                "inside w1",
                "got True",
                "around v1",
            ],
        ),
        written(
            "record",
            r#"
fn $CIn() -> Held {
$inside
let v = Tells(name: "v")
let w = Tells(name: "w")
Held(t: v, n: 1)
}

fn $C() -> () {
$around
let got = $CIn()
emit Mark(name: "got {got.t.name}")
emit Mark(name: "last")
}
"#,
            &["inside w", "got v", "last", "around v"],
        ),
        written(
            "list",
            r#"
fn $CIn() -> List[Tells] {
$inside
let v = Tells(name: "v")
let w = Tells(name: "w")
[v]
}

fn $C() -> () {
$around
let got = $CIn()
emit Mark(name: "got {got[0].name}")
emit Mark(name: "last")
}
"#,
            &["inside w", "got v", "last", "around v"],
        ),
        written(
            "closure",
            r#"
fn $CIn() -> (Int) -> Int {
$inside
let v = Tells(name: "v")
let w = Tells(name: "w")
{ k -> k + v.name.byteCount() }
}

fn $C() -> () {
$around
let got = $CIn()
emit Mark(name: "got {got(1)}")
emit Mark(name: "last")
}
"#,
            &["inside w", "got 2", "last", "around v"],
        ),
        written(
            "blockGives",
            r#"
fn $C() -> () {
$around
let got = {
$inside
let v = Tells(name: "v")
let w = Tells(name: "w")
emit Mark(name: "end")
v
}
emit Mark(name: "got {got.name}")
emit Mark(name: "last")
}
"#,
            &["end", "inside w", "got v", "last", "around v"],
        ),
        // Only the second call keeps its value in the ref.
        written(
            "oneBranch",
            r#"
fn $CIn(kept: Ref[List[Tells]], by: Int) -> () {
$inside
let v = Tells(name: "v{by}")
let w = Tells(name: "w{by}")
if by > 0 { kept.update { l -> l.append(v) } }
emit Mark(name: "end")
}

fn $C() -> () {
$around
ref kept: List[Tells] = []
$CIn(kept, 0)
emit Mark(name: "first")
$CIn(kept, 1)
emit Mark(name: "kept {kept.use { l -> l.count() }}")
emit Mark(name: "last")
}
"#,
            &[
                "end",
                "inside w0",
                "inside v0",
                "first",
                "end",
                "inside w1",
                "kept 1",
                "last",
                "around v1",
            ],
        ),
    ];
    assert_right("handed", &cases);
}

#[test]
fn a_use_in_a_call_a_block_or_a_task_hands_nothing_on() {
    // §13.1, as above. The binding is still there after its last use, wherever that is,
    // so it holds the value: "never earlier because of the last use" (ruling 35).
    let cases = [
        written(
            "passed",
            r#"
fn $C() -> () {
$around
let v = Tells(name: "v")
let n = takes(v)
emit Mark(name: "back {n}")
}
"#,
            &["takes v", "back 1", "around v"],
        ),
        // This function isn't copied into its caller.
        written(
            "passedDeep",
            r#"
fn $C() -> () {
$around
let v = Tells(name: "v")
let n = takesDeep(v, 3)
emit Mark(name: "back {n}")
}
"#,
            &["takes v", "back 1", "around v"],
        ),
        // The last use gives the block its value. The call isn't in tail position, as the
        // handler is still there: it "covers the rest of its block, including everything
        // called from there", and ends "at its place in that order" (§11.3, §13.1). So
        // the scope ends after the call; without the handler, §5.6.3 ends it before
        // (`a_call_in_tail_position_ends_the_scope_before_it_starts`).
        written(
            "lastUnderHandler",
            r#"
fn $CIn() -> Int {
let v = Tells(name: "v")
$inside
let w = Tells(name: "w")
takes(v)
}

fn $C() -> () {
$around
let n = $CIn()
emit Mark(name: "back {n}")
}
"#,
            &["takes v", "inside w", "around v", "back 1"],
        ),
        // A small function, which may be copied into its caller: its scope is its own.
        written(
            "copied",
            r#"
fn $CIn() -> Int {
let v = Tells(name: "v")
let n = v.name.byteCount()
emit Mark(name: "end")
n
}

fn $C() -> () {
$around
let u = Tells(name: "u")
let n = $CIn() + u.name.byteCount()
emit Mark(name: "back {n}")
}
"#,
            &["end", "around v", "back 2", "around u"],
        ),
        written(
            "inBlock",
            r#"
fn $CIn(by: Int) -> () {
let a = Tells(name: "a")
if by > 0 {
let b = Tells(name: "b")
let n = takes(a)
emit Mark(name: "inner end")
}
emit Mark(name: "end")
}

fn $C() -> () {
$around
$CIn(1)
}
"#,
            &["takes a", "inner end", "around b", "end", "around a"],
        ),
        written(
            "inLoop",
            r#"
fn $C() -> () {
$around
let v = Tells(name: "v")
for i in 1..2 { let n = takes(v) }
emit Mark(name: "end")
}
"#,
            &["takes v", "takes v", "end", "around v"],
        ),
        written(
            "inTask",
            r#"
fn $C() -> () {
$around
let v = Tells(name: "v")
all { g -> g.start { -> let n = takes(v) } }
emit Mark(name: "end")
}
"#,
            &["takes v", "end", "around v"],
        ),
        written(
            "inTransaction",
            r#"
fn $C() -> () {
$around
ref x = 0
let v = Tells(name: "v")
atomic { x.update { n -> n + v.name.byteCount() } }
emit Mark(name: "end {x.use()}")
}
"#,
            &["end 1", "around v"],
        ),
        // Two bindings have the value, so it goes with the first of them.
        written(
            "twoNames",
            r#"
fn $C() -> () {
$around
let v = Tells(name: "v")
$inside
let u = v
let w = Tells(name: "w")
emit Mark(name: "end {u.name}")
}
"#,
            &["end v", "inside w", "around v"],
        ),
    ];
    assert_right("uses", &cases);
}

#[test]
fn parameters_and_the_bindings_of_patterns_hold_their_values_to_the_end() {
    // §13.1, as above. A parameter is there before the function's body, and a binding of
    // a `case` arm (§7.2) or a `for` (§7.3) before what the arm or the round makes.
    let cases = [
        written(
            "parameter",
            r#"
fn $CIn(p: Tells) -> () {
$inside
let w = Tells(name: "w")
let n = p.name.byteCount()
emit Mark(name: "end")
}

fn $C() -> () {
$around
$CIn(Tells(name: "p"))
emit Mark(name: "back")
}
"#,
            &["end", "inside w", "around p", "back"],
        ),
        written(
            "unusedParameter",
            r#"
fn $CIn(p: Held) -> () {
$inside
let w = Tells(name: "w")
emit Mark(name: "end")
}

fn $C() -> () {
$around
$CIn(Held(t: Tells(name: "p"), n: 1))
emit Mark(name: "back")
}
"#,
            &["end", "inside w", "around p", "back"],
        ),
        written(
            "closureParameter",
            r#"
fn $C() -> () {
$around
let f = { p: Tells ->
$inside
let w = Tells(name: "w")
let n = p.name.byteCount()
emit Mark(name: "end")
}
f(Tells(name: "p"))
emit Mark(name: "back")
}
"#,
            &["end", "inside w", "around p", "back"],
        ),
        written(
            "arm",
            r#"
fn $CMade(by: Int) -> Tells | Refused { if by > 0 { Tells(name: "t") } else { Refused } }

fn $C() -> () {
$around
case $CMade(1) {
t: Tells -> {
$inside
let w = Tells(name: "w")
let n = t.name.byteCount()
emit Mark(name: "end")
}
Refused -> { emit Mark(name: "refused") }
}
emit Mark(name: "went on")
}
"#,
            &["end", "inside w", "around t", "went on"],
        ),
        // The `let` has the value too, and it is the outer one.
        written(
            "armOfBinding",
            r#"
fn $CMade(by: Int) -> Held | Refused {
if by > 0 { Held(t: Tells(name: "t"), n: by) } else { Refused }
}

fn $C() -> () {
$around
let h = $CMade(1)
case h {
Held(t:, n:) -> { emit Mark(name: "arm {t.name} {n}") }
Refused -> { emit Mark(name: "refused") }
}
emit Mark(name: "went on")
}
"#,
            &["arm t 1", "went on", "around t"],
        ),
        written(
            "loop",
            r#"
fn $C() -> () {
$around
let l = [Tells(name: "t")]
for t in l {
$inside
let w = Tells(name: "w")
emit Mark(name: "round {t.name}")
}
emit Mark(name: "went on")
}
"#,
            &["round t", "inside w", "went on", "around t"],
        ),
    ];
    assert_right("parameters", &cases);
}

#[test]
fn the_old_value_of_a_variable_goes_at_the_assignment() {
    // §13.1: "The old value of a variable goes when it is assigned a new one" (ruling
    // 56), neither with its last use before nor at the end of the scope.
    let mut cases = Vec::new();
    let assigned = "var v = Tells(name: \"a$n\")\nemit Mark(name: \"before {v.name}\")\n\
                    v = Tells(name: \"b$n\")\nemit Mark(name: \"assigned {v.name}\")";
    let lines = ["!before a$n", "around a$n", "!assigned b$n", "around b$n"];
    cases.extend(
        WAYS.iter()
            .map(|way| left(way, "assigned", assigned, &lines)),
    );
    // The variable holds the value in something else, and nothing reads it.
    for way in WAYS.iter().filter(|w| ["end", "block"].contains(&w.name)) {
        for (holder, code, _) in HOLDERS {
            if ["part", "ref"].contains(&holder) {
                continue;
            }
            let first = made(code, "v", "a").replacen("let ", "var ", 1);
            let second = made(code, "v", "b");
            let (_, second) = second.split_once(" = ").unwrap();
            let statements = format!(
                "{first}\nemit Mark(name: \"before\")\nv = {second}\n\
                 emit Mark(name: \"assigned\")"
            );
            let lines = ["!before", "around a", "!assigned", "around b"];
            let scope = format!("{holder}Assigned");
            cases.push(left(way, &scope, &statements, &lines));
        }
    }
    cases.extend([
        written(
            "fromItself",
            r#"
fn $C() -> () {
$around
var v = Tells(name: "a")
v = Tells(name: "{v.name}+")
emit Mark(name: "assigned {v.name}")
}
"#,
            &["around a", "assigned a+", "around a+"],
        ),
        // The call has the old value as long as it runs, whether the variable still
        // holds it or, by §13.4, not.
        written(
            "byACall",
            r#"
fn $CNext(p: Tells) -> Tells {
let q = Tells(name: "{p.name}+")
emit Mark(name: "next {p.name}")
q
}

fn $C() -> () {
$around
var v = Tells(name: "a")
v = $CNext(v)
emit Mark(name: "assigned {v.name}")
}
"#,
            &["next a", "around a", "assigned a+", "around a+"],
        ),
        written(
            "inRounds",
            r#"
fn $C() -> () {
$around
var v = Tells(name: "v0")
for i in 1..3 {
v = Tells(name: "v{i}")
emit Mark(name: "round {i}")
}
emit Mark(name: "end")
}
"#,
            &[
                "around v0",
                "round 1",
                "around v1",
                "round 2",
                "around v2",
                "round 3",
                "end",
                "around v3",
            ],
        ),
        // The new value is of the variable's scope, not of the block that assigns it.
        written(
            "inOneBranch",
            r#"
fn $CIn(by: Int) -> () {
var v = Tells(name: "a{by}")
if by > 0 {
let w = Tells(name: "w")
v = Tells(name: "b")
emit Mark(name: "inner end")
}
emit Mark(name: "end")
}

fn $C() -> () {
$around
$CIn(0)
$CIn(1)
}
"#,
            &[
                "end",
                "around a0",
                "around a1",
                "inner end",
                "around w",
                "end",
                "around b",
            ],
        ),
        // Another binding still holds the old value.
        written(
            "alsoBound",
            r#"
fn $C() -> () {
$around
var v = Tells(name: "a")
let k = v
v = Tells(name: "b")
emit Mark(name: "assigned {k.name} {v.name}")
}
"#,
            &["assigned a b", "around a", "around b"],
        ),
        // The trap comes before the assignment, so the variable still has its value.
        written(
            "trapsBefore",
            r#"
fn $CIn(by: Int) -> () {
var v = Tells(name: "a")
emit Mark(name: "before")
v = Tells(name: "b{divides(by)}")
emit Mark(name: "not reached {v.name}")
}

fn $C() -> () {
$around
on Trap { t -> printLine("$C: taken") }
$CIn(1)
}
"#,
            &["before", "divides", "around a", "taken"],
        ),
        // A branch computes the new value and is over before the assignment. The one that
        // gives the value the variable has keeps it. The last call doesn't read `v`, so
        // the scope ends before it (§5.6.3 rule 1).
        written(
            "fromABranch",
            r#"
fn $CMakes() -> Tells {
emit Mark(name: "making")
Tells(name: "b")
}

fn $CIn(by: Int) -> () {
var v = Tells(name: "a")
v = if by > 0 { $CMakes() } else { v }
emit Mark(name: "assigned {v.name}")
says("end")
}

fn $C() -> () {
$around
$CIn(1)
$CIn(0)
}
"#,
            &[
                "making",
                "around a",
                "assigned b",
                "around b",
                "end",
                "assigned a",
                "around a",
                "end",
            ],
        ),
        written(
            "fromACase",
            r#"
fn $CMakes() -> Tells {
emit Mark(name: "making")
Tells(name: "b")
}

fn $CIn(by: Int) -> () {
var v = Tells(name: "a")
v = case by {
0 -> v
_ -> $CMakes()
}
emit Mark(name: "assigned {v.name}")
says("end")
}

fn $C() -> () {
$around
$CIn(0)
$CIn(1)
}
"#,
            &[
                "assigned a",
                "around a",
                "end",
                "making",
                "around a",
                "assigned b",
                "around b",
                "end",
            ],
        ),
        // The branch traps before it gives a value, so nothing was assigned.
        written(
            "trapsInABranch",
            r#"
fn $CIn(by: Int) -> () {
var v = Tells(name: "a")
v = if by > 0 { Tells(name: "b{divides(by)}") } else { v }
emit Mark(name: "assigned {v.name}")
says("end")
}

fn $C() -> () {
$around
on Trap { t -> printLine("$C: taken") }
$CIn(0)
$CIn(1)
}
"#,
            &[
                "assigned a",
                "around a",
                "end",
                "divides",
                "around a",
                "taken",
            ],
        ),
    ]);
    assert_right("assigned", &cases);
}

#[test]
fn the_old_value_goes_after_the_update_that_gives_the_new_one() {
    // §13.1: "The old value of a variable goes when it is assigned a new one", so after
    // what `update` is given for its fields was computed, and not before the statement.
    // Whether the variable lets go of it "before the call" (§13.4) makes no difference:
    // the arguments are computed first.
    let makes = "fn $CMakes() -> Tells {\nemit Mark(name: \"making\")\nTells(name: \"b\")\n}\n";
    let code = |types: &str, first: &str, second: &str, shown: &str| {
        format!(
            "{types}{makes}\nfn $C() -> () {{\n$around\nvar v = {first}\n\
             emit Mark(name: \"before\")\nv = {second}\n\
             emit Mark(name: \"assigned {shown}\")\n}}\n"
        )
    };
    let one = "type $COne(t: Tells)\n";
    let a = "Tells(name: \"a\")";
    let two = "type $CTwo(t: Tells, u: Tells)\n";
    let replaced = ["before", "making", "around a", "assigned b", "around b"];
    let mut cases = vec![
        // Every field is replaced, so nothing reads the old value.
        written(
            "updatesAll",
            &code(
                one,
                &format!("$COne(t: {a})"),
                "v.update(t: $CMakes())",
                "{v.t.name}",
            ),
            &replaced,
        ),
        written(
            "keepsANumber",
            &code(
                "",
                &format!("Held(t: {a}, n: 1)"),
                "v.update(t: $CMakes())",
                "{v.t.name}",
            ),
            &replaced,
        ),
        // §6.7: a field-update list "means the same wherever a record is rebuilt".
        written(
            "spreads",
            &code(
                "",
                &format!("Held(t: {a}, n: 1)"),
                "Held(..v, t: $CMakes())",
                "{v.t.name}",
            ),
            &replaced,
        ),
        // §6.7: "A function from the field's type to itself transforms the current field
        // value". It reads the old one, which goes after that.
        written(
            "transforms",
            &code(
                "fn $CNext(p: Tells) -> Tells {\nlet q = Tells(name: \"{p.name}+\")\n\
                 emit Mark(name: \"next {p.name}\")\nq\n}\n",
                &format!("Held(t: {a}, n: 1)"),
                "v.update(t: { t -> $CNext(t) })",
                "{v.t.name}",
            ),
            &["before", "next a", "around a", "assigned a+", "around a+"],
        ),
        // The new value has the only thing to dispose of from the old one.
        written(
            "transformsANumber",
            &code(
                "",
                &format!("Held(t: {a}, n: 1)"),
                "v.update(n: _ + 1)",
                "{v.t.name} {v.n}",
            ),
            &["before", "assigned a 2", "around a"],
        ),
    ];
    // In which order the two parts of the last value go "is not fixed" (§13.1), so `k`
    // may be anywhere, but the new value still has it after the assignment.
    let keeps = code(
        two,
        &format!("$CTwo(t: {a}, u: Tells(name: \"k\"))"),
        "v.update(t: $CMakes())",
        "{v.t.name} {v.u.name}",
    );
    let mut keeps = written(
        "keepsATells",
        &keeps,
        &["before", "making", "around a", "assigned b k", "around b"],
    );
    keeps.loose = vec!["around k".into()];
    cases.push(keeps);
    // §6.3: "If `x` has a field named `f`, the field wins", so `v.next()` passes no `v`,
    // and the variable doesn't let go of its value before the call (§13.4).
    cases.push(written(
        "callsAField",
        r#"
type $CStep(t: Tells, next: () -> $CStep)

fn $CMade(name: Str) -> $CStep {
emit Mark(name: "making {name}")
$CStep(t: Tells(name: name), next: { -> $CMade("b") })
}

fn $C() -> () {
$around
var v = $CMade("a")
v = v.next()
emit Mark(name: "assigned {v.t.name}")
}
"#,
        &["making a", "making b", "around a", "assigned b", "around b"],
    ));
    assert_right("updated", &cases);
}

/// Scopes that are left by a trap which a handler in them takes.
const TAKEN: [Way; 5] = [
    Way {
        name: "function",
        body: "@\nlet q = 100 / (by - 1)\nemit Mark(name: \"not reached {q}\")",
        ..WAY
    },
    Way {
        name: "called",
        body: "@\nlet q = divides(by)\nemit Mark(name: \"not reached {q}\")",
        ..WAY
    },
    Way {
        name: "block",
        body: "let r = {\n@\n100 / (by - 1)\n}\nemit Mark(name: \"gave {r}\")",
        value: "7",
        then: &["gave 7", "after"],
        ..WAY
    },
    Way {
        name: "round",
        body: "for round in 1..2 {\n@\nlet q = 100 / (by - 1)\n\
               emit Mark(name: \"not reached {q}\")\n}\nemit Mark(name: \"went on\")",
        rounds: &["1", "2"],
        then: &["went on", "after"],
        ..WAY
    },
    Way {
        name: "task",
        body: "all { group ->\ngroup.start { ->\n@\nlet q = 100 / (by - 1)\n\
               emit Mark(name: \"not reached {q}\")\n}\n}\nemit Mark(name: \"went on\")",
        then: &["went on", "after"],
        ..WAY
    },
];

#[test]
fn a_value_that_a_trap_handler_uses_stays_until_the_handler_is_done() {
    // §8.3.1: "Dispose handlers run for the values created in it […]; then the handler
    // runs. A value of the block that the handler uses stays until the handler is done,
    // so a handler never sees a value that is already disposed of" (ruling 57). Both
    // parts go in reverse order of creation (§13.1).
    let tells = |v: &str| format!("let {v} = Tells(name: \"{v}$n\")\n");
    let [a, b, c, d] = ["a", "b", "c", "d"].map(tells);
    let end = "emit Mark(name: \"end\")";
    let takes = |told: &str| format!("on Trap {{ t ->\nemit Mark(name: \"taken{told}\")\n$z\n}}\n");
    let scopes: [(&str, String, &[&str]); 7] = [
        (
            "usesNone",
            format!("{a}{b}{}{c}{end}", takes("")),
            &["!end", "around c$n", "around b$n", "around a$n", "!taken"],
        ),
        (
            "usesOne",
            format!("{a}{b}{c}{}{d}{end}", takes(" {b.name}")),
            &[
                "!end",
                "around d$n",
                "around c$n",
                "around a$n",
                "!taken b$n",
                "around b$n",
            ],
        ),
        (
            "usesTwo",
            format!("{a}{b}{c}{}{d}{end}", takes(" {a.name} {c.name}")),
            &[
                "!end",
                "around d$n",
                "around b$n",
                "!taken a$n c$n",
                "around c$n",
                "around a$n",
            ],
        ),
        // It uses what has the value: a record, and a closure that captured it.
        (
            "usesHolders",
            format!(
                "{a}let h = Held(t: Tells(name: \"h$n\"), n: 1)\nlet l = [Tells(name: \"l$n\")]\n\
                 let f = {{\nlet x = Tells(name: \"x$n\")\n\
                 {{ k: Int -> k + x.name.byteCount() }}\n}}\n{}{end}",
                takes(" {h.t.name} {f(1) > 1}")
            ),
            &[
                "!end",
                "around l$n",
                "around a$n",
                "!taken h$n True",
                "around x$n",
                "around h$n",
            ],
        ),
        // A value of the handler's own goes at the end of its scope, so before.
        (
            "hasItsOwn",
            format!(
                "{a}{b}on Trap {{ t ->\nlet k = Tells(name: \"k$n\")\n\
                 emit Mark(name: \"taken {{a.name}}\")\n$z\n}}\n{end}"
            ),
            &[
                "!end",
                "around b$n",
                "!taken a$n",
                "around k$n",
                "around a$n",
            ],
        ),
        // §11.3: a signal handler "stays active until every value created under it is
        // gone, however the block is left".
        (
            "underHandler",
            format!("{INSIDE}\n{b}{c}{}{d}{end}", takes(" {b.name}")),
            &[
                "!end",
                "inside d$n",
                "inside c$n",
                "!taken b$n",
                "inside b$n",
            ],
        ),
        (
            "beforeHandler",
            format!("{a}{INSIDE}\n{b}{}{c}{end}", takes(" {a.name}")),
            &[
                "!end",
                "inside c$n",
                "inside b$n",
                "!taken a$n",
                "around a$n",
            ],
        ),
    ];
    let mut cases = Vec::new();
    for (scope, statements, lines) in &scopes {
        for way in &TAKEN {
            let mut lines = lines.to_vec();
            if way.name == "called" {
                lines.insert(1, "!divides");
            }
            cases.push(left(way, scope, statements, &lines));
        }
    }
    // "Inside a handler, `emit t` passes the trap on to the next outer handler", whose
    // block has the inner one's values in it.
    cases.push(written(
        "passedOn",
        r#"
fn $CIn(by: Int) -> Int {
let a = Tells(name: "a")
let b = Tells(name: "b")
on Trap { t ->
emit Mark(name: "inner {a.name}")
emit t
}
100 / (by - 1)
}

fn $C() -> () {
$around
on Trap { t -> printLine("$C: outer") }
let u = Tells(name: "u")
let n = $CIn(1)
emit Mark(name: "not reached {n}")
}
"#,
        &["around b", "inner a", "around a", "around u", "outer"],
    ));
    assert_right("taken", &cases);
}

#[test]
fn a_call_in_tail_position_ends_the_scope_before_it_starts() {
    // §5.6.3 rule 1: "The caller's bindings are released before the jump, in reverse
    // order of creation, so `Immediate` handlers of its values run before the callee
    // starts. A value passed to the call goes along with it." (§13.1, ruling 58)
    let cases = [
        written(
            "printed",
            r#"
fn $CIn() -> () {
let v = Tells(name: "v")
printLine("$C: working")
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["around v", "working", "back"],
        ),
        written(
            "severalUnused",
            r#"
fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}

fn $CIn() -> () {
let u = [Tells(name: "u")]
let v = Held(t: Tells(name: "v"), n: 1)
let w = Tells(name: "w")
says("working")
}
"#,
            &["around w", "around v", "around u", "working", "back"],
        ),
        // A parameter is a binding too.
        written(
            "unusedParameter",
            r#"
fn $CIn(p: Tells) -> () {
let v = Tells(name: "v")
says("working")
}

fn $C() -> () {
$around
$CIn(Tells(name: "p"))
emit Mark(name: "back")
}
"#,
            &["around v", "around p", "working", "back"],
        ),
        // The scopes around the call end with it, the inner one first.
        written(
            "inBranch",
            r#"
fn $CIn(by: Int) -> () {
let v = Tells(name: "v{by}")
if by > 0 {
let w = Tells(name: "w")
says("working")
} else {
says("idle")
}
}

fn $C() -> () {
$around
$CIn(1)
$CIn(0)
emit Mark(name: "back")
}
"#,
            &[
                "around w",
                "around v1",
                "working",
                "around v0",
                "idle",
                "back",
            ],
        ),
        written(
            "returnedFromRound",
            r#"
fn $CIn(by: Int) -> () {
let v = Tells(name: "v")
for i in 1..3 {
let w = Tells(name: "w{i}")
if i > by { return says("working") }
}
emit Mark(name: "not reached")
}

fn $C() -> () {
$around
$CIn(1)
emit Mark(name: "back")
}
"#,
            &["around w1", "around w2", "around v", "working", "back"],
        ),
        // This one holds `v` to its own end, as a parameter.
        written(
            "passedAlong",
            r#"
fn $CIn() -> Int {
let u = Tells(name: "u")
let v = Tells(name: "v")
let w = Tells(name: "w")
takes(v)
}

fn $C() -> () {
$around
let n = $CIn()
emit Mark(name: "back {n}")
}
"#,
            &["around w", "around u", "takes v", "around v", "back 1"],
        ),
        written(
            "passedInRecord",
            r#"
fn $CTakes(h: Held) -> () { emit Mark(name: "takes {h.t.name}") }

fn $CIn() -> () {
let v = Tells(name: "v")
let w = Tells(name: "w")
$CTakes(Held(t: v, n: 1))
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["around w", "takes v", "around v", "back"],
        ),
        // Rule 2: a closure that a tail call passes "is moved out of the caller's frame
        // first", with what it captured.
        written(
            "passedInClosure",
            r#"
fn $CRuns(f: () -> Int) -> () {
let n = f()
emit Mark(name: "ran {n}")
}

fn $CIn() -> () {
let v = Tells(name: "v")
let w = Tells(name: "w")
$CRuns({ -> v.name.byteCount() })
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["around w", "ran 1", "around v", "back"],
        ),
        // A ref is a binding (§9.2), and its value goes with it: here the one that the
        // update put there, as the old one went at the update.
        written(
            "heldByARef",
            r#"
fn $CIn() -> () {
let u = Tells(name: "u")
ref r = Tells(name: "old")
let w = Tells(name: "w")
r.update { old -> Tells(name: "new") }
emit Mark(name: "updated")
says("working")
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &[
                "around old",
                "updated",
                "around w",
                "around new",
                "around u",
                "working",
                "back",
            ],
        ),
    ];
    assert_right("last", &cases);
}

#[test]
fn an_update_in_tail_position_ends_the_scope_before_it_starts() {
    // §5.6.3 rule 1: "The caller's bindings are released before the jump", so a parameter
    // that the update doesn't use goes before its closure runs, whatever type it has. The
    // signal of the closure is heard when that is over (§11.2).
    let parameters = [
        ("value", "Tells", "$CMade()"),
        ("list", "List[Tells]", "[$CMade()]"),
        ("map", "Map[Str, Tells]", "[\"k\": $CMade()]"),
        ("function", "() -> Int", "$CGives()"),
    ];
    let cases = parameters.map(|(name, kind, given)| {
        let code = r#"
fn $CMade() -> Tells { Tells(name: "v") }

fn $CGives() -> () -> Int {
let v = $CMade()
{ -> v.name.byteCount() }
}

fn $CIn(p: $kind, r: Ref[Int]) -> () {
r.update { n ->
emit Mark(name: "updating")
n * 2 + 1
}
}

fn $C() -> () {
$around
ref r = 1
$CIn($given, r)
emit Mark(name: "back {r.use()}")
}
"#;
        let code = code.replace("$kind", kind).replace("$given", given);
        let lines = ["around v", "updating", "back 3"];
        written(&format!("{name}BeforeUpdate"), &code, &lines)
    });
    assert_right("updates", &cases);
}

#[test]
fn a_lazy_value_that_is_read_last_goes_in_the_same_order_in_every_mode() {
    // §13.1: "Optimization never changes when a dispose handler (§13.3) runs". Whether
    // the read is a call in tail position is open, so only the modes are compared, and
    // that each line is there once.
    let app = r#"
pub opaque type Shows(name: Str) is Immediate on Dispose shows

fn shows(s: Shows) -> () { printLine("{s.name} disposed") }

fn parameter(xs: List[Shows], l: Lazy[Int]) -> Int { l.value }

fn binding(l: Lazy[Int]) -> Int {
  let v = Shows(name: "v")
  l.value
}

fn main() {
  let l = lazy {
    printLine("computing for p")
    7
  }
  let n = parameter([Shows(name: "p")], l)
  printLine("back {n}")
  let k = lazy {
    printLine("computing for v")
    8
  }
  let m = binding(k)
  printLine("back {m}")
}
"#;
    common::watchdog(900, "the program hung");
    let outs = ALL_MODES.map(|mode| child("lazy-last", app, mode).unwrap().0);
    let mut lines: Vec<&str> = outs[0].lines().collect();
    lines.sort_unstable();
    let each = [
        "back 7",
        "back 8",
        "computing for p",
        "computing for v",
        "p disposed",
        "v disposed",
    ];
    assert_eq!(lines, each);
    for (mode, out) in ALL_MODES.iter().zip(&outs) {
        assert_eq!(out, &outs[0], "{mode:?} against {:?}", ALL_MODES[0]);
    }
}

/// A kind of parameter that has something to dispose of: its name, its type, an argument
/// for it with a `Tells` called `$v`, and a use of `$p` that gives 1.
const KINDS: [(&str, &str, &str, &str); 5] = [
    ("Value", "Tells", "Tells(name: \"$v\")", "one($p.name)"),
    (
        "Record",
        "Held",
        "Held(t: Tells(name: \"$v\"), n: 1)",
        "$p.n",
    ),
    ("List", "List[Tells]", "[Tells(name: \"$v\")]", "$p.count()"),
    (
        "Map",
        "Map[Str, Tells]",
        "[\"k\": Tells(name: \"$v\")]",
        "$p.count()",
    ),
    ("Function", "() -> Int", "gives(\"$v\")", "$p()"),
];

/// Ways a function ends that has used its parameters for `n`: the name, the parameter
/// that it has besides, the argument for it, the end, and what is printed on the way.
const ENDS: [(&str, &str, &str, &str, &str); 4] = [
    ("ordinary", "k: Int", "1", "n * k", ""),
    ("lastCall", "k: Int", "1", "last(\"$C\", k)", "working"),
    (
        "update",
        "r: Ref[Int]",
        "r",
        "r.update { old ->\nemit Mark(name: \"$C: updating\")\nold + 1\n}",
        "updating",
    ),
    (
        "lazyRead",
        "l: Lazy[Int]",
        "lazy {\nprintLine(\"$C: computing\")\n7\n}",
        "l.value",
        "computing",
    ),
];

#[test]
fn two_parameters_go_in_the_same_order_in_every_mode() {
    // §13.1: "Optimization never changes when a dispose handler (§13.3) runs". In which
    // order two parameters go is open, so only the modes are compared, and that each
    // line is there once, and the last one when the function is over.
    let shared = r#"
fn gives(name: Str) -> () -> Int {
let v = Tells(name: name)
{ -> one(v.name) }
}

fn last(name: Str, k: Int) -> Int {
emit Mark(name: "{name}: working")
k
}
"#;
    common::watchdog(900, "the programs hung");
    let mut wrong = Vec::new();
    for (end, parameter, argument, last, between) in ENDS {
        let (mut names, mut codes, mut calls) = (Vec::new(), String::new(), String::new());
        for (first, kind, given, used) in KINDS {
            for (second, other_kind, other_given, other_used) in KINDS {
                let name = format!("{end}{first}{second}");
                let result = if end == "update" { "()" } else { "Int" };
                let code = format!(
                    "\nfn $CIn(p: {kind}, q: {other_kind}, {parameter}) -> {result} {{\n\
                     let n = {} + {}\nif n != 2 {{ printLine(\"$C: {{n}}\") }}\n{last}\n}}\n\n\
                     fn $C() -> () {{\nref r = 1\nlet got = $CIn({}, {}, {argument})\n\
                     printLine(\"$C: back\")\n}}\n",
                    used.replace("$p", "p"),
                    other_used.replace("$p", "q"),
                    given.replace("$v", "$C: p"),
                    other_given.replace("$v", "$C: q"),
                );
                codes += &code.replace("$C", &name);
                calls += &format!("{name}()\n");
                names.push(name);
            }
        }
        let app = format!(
            "{SHARED}{shared}{codes}\nfn main() {{\non Went {{ s -> printLine(s.name) }}\n\
             on Mark {{ s -> printLine(s.name) }}\n{calls}}}\n"
        );
        let outs = ALL_MODES.map(|mode| child(&format!("pairs-{end}"), &app, mode));
        let outs: Vec<String> = match outs.into_iter().collect::<Result<Vec<_>, _>>() {
            Ok(outs) => outs.into_iter().map(|(out, _)| out).collect(),
            Err(why) => {
                wrong.push(why.lines().take(12).collect::<Vec<_>>().join("\n"));
                continue;
            }
        };
        for name in &names {
            let start = format!("{name}: ");
            let [first, others @ ..] = &outs
                .iter()
                .map(|out| out.lines().filter_map(|l| l.strip_prefix(&start)).collect())
                .collect::<Vec<Vec<&str>>>()[..]
            else {
                unreachable!("there are modes")
            };
            let mut once = first.clone();
            once.sort_unstable();
            let mut expected: Vec<&str> = ["back", "p", "q", between]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect();
            expected.sort_unstable();
            if once != expected || first.last() != Some(&"back") {
                wrong.push(format!(
                    "{name}: expected each of {expected:?}, found {first:?}"
                ));
            }
            for (mode, other) in ALL_MODES[1..].iter().zip(others) {
                if other != first {
                    wrong.push(format!(
                        "{name}: {first:?} in {:?}, {other:?} in {mode:?}",
                        ALL_MODES[0]
                    ));
                }
            }
        }
    }
    assert_none(&wrong);
}

#[test]
fn a_value_that_the_last_call_only_reads_stays_until_it_returns() {
    // §5.6.3 rule 1: "A value that has or contains a dispose handler and that the call
    // only reads to compute what it passes stays until the call returns, and such a call
    // is an ordinary one."
    let cases = [
        written(
            "printed",
            r#"
fn $CIn() -> () {
let v = Tells(name: "v")
printLine("$C: had {v.name}")
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["had v", "around v", "back"],
        ),
        written(
            "contained",
            r#"
fn $CIn(p: Held) -> () { says("had {p.t.name}") }

fn $C() -> () {
$around
$CIn(Held(t: Tells(name: "p"), n: 1))
emit Mark(name: "back")
}
"#,
            &["had p", "around p", "back"],
        ),
        // `v` goes along or at the end of the scope: before `u` in both.
        written(
            "besidesPassed",
            r#"
fn $CTakes(p: Tells, with: Str) -> () { emit Mark(name: "takes {p.name} with {with}") }

fn $CIn() -> () {
let u = Tells(name: "u")
let v = Tells(name: "v")
$CTakes(v, u.name)
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["takes v with u", "around v", "around u", "back"],
        ),
        // "a tail recursion, where a function calls itself directly", is something else:
        // here two call each other, so each of their values stays.
        written(
            "inACircle",
            r#"
fn $COne(n: Int, last: Str) -> () {
let v = Tells(name: "v{n}")
emit Mark(name: "one {n} {last}")
if n > 0 { $CTwo(n - 1, v.name) } else { () }
}

fn $CTwo(n: Int, last: Str) -> () {
let v = Tells(name: "v{n}")
emit Mark(name: "two {n} {last}")
if n > 0 { $COne(n - 1, v.name) } else { () }
}

fn $C() -> () {
$around
$COne(2, "-")
emit Mark(name: "back")
}
"#,
            &[
                "one 2 -",
                "two 1 v2",
                "one 0 v1",
                "around v0",
                "around v1",
                "around v2",
                "back",
            ],
        ),
    ];
    assert_right("reads", &cases);
}

#[test]
fn a_tail_recursion_ends_the_scope_before_each_call() {
    // §5.6.3 rule 1: "In a tail recursion, where a function calls itself directly, the
    // frame is reused all the same, and such a value is released once the arguments are
    // computed." So here a value that is only read goes as one that isn't used.
    let rounds = [
        "at 2",
        "around v2",
        "at 1",
        "around v1",
        "at 0",
        "around v0",
        "back",
    ];
    let cases = [
        written(
            "unused",
            r#"
fn $CIn(n: Int) -> () {
let v = Tells(name: "v{n}")
emit Mark(name: "at {n}")
if n > 0 { $CIn(n - 1) } else { () }
}

fn $C() -> () {
$around
$CIn(2)
emit Mark(name: "back")
}
"#,
            &rounds,
        ),
        written(
            "read",
            r#"
fn $CIn(n: Int, last: Str) -> () {
let v = Tells(name: "v{n}")
emit Mark(name: "at {n} {last}")
if n > 0 { $CIn(n - 1, v.name) } else { () }
}

fn $C() -> () {
$around
$CIn(2, "-")
emit Mark(name: "back")
}
"#,
            &[
                "at 2 -",
                "around v2",
                "at 1 v2",
                "around v1",
                "at 0 v1",
                "around v0",
                "back",
            ],
        ),
        // §5.6.4: "Unlike a closure, it can call itself".
        written(
            "localFunction",
            r#"
fn $C() -> () {
$around
fn go(n: Int) -> () {
let v = Tells(name: "v{n}")
emit Mark(name: "at {n}")
if n > 0 { go(n - one(v.name)) } else { () }
}
go(2)
emit Mark(name: "back")
}
"#,
            &rounds,
        ),
        // One value goes along through all rounds.
        written(
            "passed",
            r#"
fn $CIn(p: Tells, n: Int) -> () {
emit Mark(name: "at {n} {p.name}")
if n > 0 { $CIn(p, n - 1) } else { () }
}

fn $C() -> () {
$around
$CIn(Tells(name: "p"), 2)
emit Mark(name: "back")
}
"#,
            &["at 2 p", "at 1 p", "at 0 p", "around p", "back"],
        ),
        // `v` goes along and takes the place of `p`, which goes with the others.
        written(
            "allOfThem",
            r#"
fn $CIn(p: Tells, n: Int, last: Str) -> () {
let u = Tells(name: "u{n}")
let v = Tells(name: "v{n}")
let w = Tells(name: "w{n}")
emit Mark(name: "at {n} {p.name} {last}")
if n > 0 { $CIn(v, n - 1, u.name) } else { () }
}

fn $C() -> () {
$around
$CIn(Tells(name: "p"), 1, "-")
emit Mark(name: "back")
}
"#,
            &[
                "at 1 p -",
                "around w1",
                "around u1",
                "around p",
                "at 0 v1 u1",
                "around w0",
                "around v0",
                "around u0",
                "around v1",
                "back",
            ],
        ),
    ];
    assert_right("recursion", &cases);
}

#[test]
fn a_call_that_is_not_in_tail_position_ends_no_scope() {
    // §13.1: a value "is held until the end of its binding's scope", and only "a call in
    // tail position ends the scope before it starts". Something of the function comes
    // after each of these calls.
    let cases = [
        written(
            "givesAPart",
            r#"
fn $CIn() -> Int {
let v = Tells(name: "v")
divides(3) + 1
}

fn $C() -> () {
$around
let n = $CIn()
emit Mark(name: "back {n}")
}
"#,
            &["divides", "around v", "back 51"],
        ),
        written(
            "bound",
            r#"
fn $CIn() -> Int {
let v = Tells(name: "v")
let n = divides(3)
n
}

fn $C() -> () {
$around
let n = $CIn()
emit Mark(name: "back {n}")
}
"#,
            &["divides", "around v", "back 50"],
        ),
        // The last call of a block, but not of the function.
        written(
            "inBlock",
            r#"
fn $C() -> () {
$around
let n = {
let v = Tells(name: "v")
divides(3)
}
emit Mark(name: "back {n}")
}
"#,
            &["divides", "around v", "back 50"],
        ),
        written(
            "inRound",
            r#"
fn $C() -> () {
$around
for i in 1..2 {
let v = Tells(name: "v{i}")
says("working {i}")
}
}
"#,
            &["working 1", "around v1", "working 2", "around v2"],
        ),
        // §8.3.1: a trap handler "covers the rest of its block, including everything
        // called from there".
        written(
            "underTrapHandler",
            r#"
fn $CIn(by: Int) -> Int {
let v = Tells(name: "v{by}")
on Trap { t ->
emit Mark(name: "taken")
7
}
let w = Tells(name: "w{by}")
divides(by)
}

fn $C() -> () {
$around
emit Mark(name: "back {$CIn(3)}")
emit Mark(name: "back {$CIn(1)}")
}
"#,
            &[
                "divides",
                "around w3",
                "around v3",
                "back 50",
                "divides",
                "around w1",
                "around v1",
                "taken",
                "back 7",
            ],
        ),
        // The block commits after the call (§9.5), and what waited runs "in the order in
        // which it happened inside" (§11.2).
        written(
            "inTransaction",
            r#"
fn $CIn() -> () {
atomic {
let v = Tells(name: "v")
says("working")
}
}

fn $C() -> () {
$around
$CIn()
emit Mark(name: "back")
}
"#,
            &["working", "around v", "back"],
        ),
    ];
    assert_right("ordinary", &cases);
}

#[test]
fn a_call_in_tail_position_does_not_grow_the_stack_whatever_the_scope_holds() {
    // §5.6.3: "Every call in tail position is guaranteed not to grow the stack, including
    // calls between different functions, with the one exception of rule 1", a value that
    // the call only reads, and that only where the function doesn't call itself. A trap
    // at the end tells which frames there are: none of the 10,000 calls before has one.
    const DEEP: &str = r#"import std.io

pub opaque type Silent(name: Str) is Immediate on Dispose silent
fn silent(s: Silent) -> () { () }
fn ends(n: Int) -> Int { 100 / n }
"#;
    common::watchdog(900, "the cases hung");
    let made = "let v = Silent(name: \"v\")";
    let programs = [
        (
            "unused",
            "0",
            format!(
                "fn f(x: Int, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f(x, n - 1) }}\n}}"
            ),
        ),
        (
            "read",
            "0",
            format!(
                "fn f(x: Int, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f(x, n - v.name.byteCount()) }}\n}}"
            ),
        ),
        (
            "passed",
            "Silent(name: \"p\")",
            "fn f(p: Silent, n: Int) -> Int { if n == 0 { ends(n) } else { f(p, n - 1) } }".into(),
        ),
        (
            "replaced",
            "Silent(name: \"p\")",
            format!(
                "fn f(p: Silent, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f(v, n - 1) }}\n}}"
            ),
        ),
        (
            "in a closure",
            "{ -> 1 }",
            format!(
                "fn f(p: () -> Int, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f({{ -> v.name.byteCount() }}, n - 1) }}\n}}"
            ),
        ),
        (
            "unused, of two functions",
            "0",
            format!(
                "fn f(x: Int, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ g(x, n - 1) }}\n}}\n\
                 fn g(x: Int, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f(x, n - 1) }}\n}}"
            ),
        ),
        (
            "replaced, of two functions",
            "Silent(name: \"p\")",
            format!(
                "fn f(p: Silent, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ g(v, n - 1) }}\n}}\n\
                 fn g(p: Silent, n: Int) -> Int {{\n{made}\nif n == 0 {{ ends(n) }} else {{ f(v, n - 1) }}\n}}"
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, first, functions) in &programs {
        let main = format!("fn main() -> () {{ printLine(\"{{f({first}, 10000)}}\") }}\n");
        let root = common::project(
            "deep-tail",
            &[
                (
                    "package.crag",
                    "package demo 0.1\nruntime 0.0\nmain demo.app\n",
                ),
                ("app.crag", &format!("{DEEP}\n{functions}\n\n{main}")),
            ],
        );
        for mode in ALL_MODES {
            let ran = run_to_end(mode.command(), &root);
            let frames = ran.err.lines().filter(|l| l.starts_with("  in "));
            // A copy of a function in its caller is a line of its own, so there are some.
            let few = frames.clone().count() <= 16 && !frames.clone().any(|l| l.contains("frames"));
            let trapped = matches!(ran.ended, Ended::Exited(_))
                && ran.err.contains("trap: division by zero")
                && ran.err.contains("  in main");
            if !trapped || !few {
                let start: Vec<&str> = ran.err.lines().take(16).collect();
                wrong.push(format!(
                    "{name} ({mode:?}), {:?}:\n{}",
                    ran.ended,
                    start.join("\n")
                ));
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
    assert_none(&wrong);
}
