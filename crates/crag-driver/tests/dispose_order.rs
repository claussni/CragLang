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
//! handlers (Specification §13.1; rulings 35 and 36): "Optimization never changes when a
//! dispose handler (§13.3) runs: a value that has one, or contains a value that has one,
//! is held until the end of its binding's scope, unless it is handed on. The bindings of
//! a scope let go of their values in reverse order of creation, at the scope's normal end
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
//! - when the old value of a `var` goes that is assigned a new one;
//! - the order of the parts of one value (§13.1), and that of two parameters;
//! - when a value goes that the handler of a trap captures, where that handler takes a
//!   trap of the block the value is in: "Dispose handlers run for the values created in
//!   it […]; then the handler runs" (§8.3.1), but it still needs that one.

mod common;

use common::cases::{Case, assert_none, wrong_cases};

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
        // A trap handler that takes the block's own trap needs what it captured.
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
