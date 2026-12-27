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

//! Dispose handlers and transactions (Specification §9.5, §13.3; ruling 53): "A
//! value dropped inside is disposed of when the outermost block or closure is over:
//! after its commit or abort, and for an attempt that is discarded, before the next
//! one starts (§13.3). So no dispose handler runs inside a transaction."
//!
//! The signals of the block wait with them, and all of it "then runs in the order in
//! which it happened inside" (§11.2, ruling 54), before a cancellation that waited
//! (§10.4, ruling 55).
//!
//! Every program runs in both tiers, each with torture and without. One thing is open
//! and in no test: in which order the bindings of one scope go where one of them is not
//! used up to its end, a known gap against ruling 35.

mod common;

use common::modes::{ALL_MODES, Mode, REPEATED, child, since_met};

/// A function `name() -> ()` with what it declares, and what it prints after its name
/// and a colon: `lines` in this order, and `loose` once each at any place after the
/// first `before` of them.
struct Case {
    name: String,
    code: String,
    lines: Vec<String>,
    loose: Vec<String>,
    before: usize,
}

fn case(name: &str, code: &str, lines: &[&str], loose: &[&str]) -> Case {
    let owned = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect();
    Case {
        name: name.into(),
        code: code.into(),
        lines: owned(lines),
        loose: owned(loose),
        before: 0,
    }
}

/// `Loud` prints that it is disposed of. A `Says` tells that it is gone by the signal
/// `Begun`, prints its text after `ms` milliseconds, and ends with `Said`.
const SHARED: &str = r#"
type Refused(..Error)
type Begun(..Signal)
type Said(..Signal)

pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("{l.name} disposed") }

fn renew(r: Ref[Loud], name: Str) -> () { r.update { l -> Loud(name: name) } }

fn drops(name: Str) -> Int {
  let l = Loud(name: name)
  l.name.byteCount()
}

pub opaque type Says(text: Str, ms: Int) is Immediate on Dispose said

fn said(s: Says) -> () {
  emit Begun
  sleep(millis(s.ms))
  printLine(s.text)
  emit Said
}

fn says(text: Str, ms: Int) -> Int {
  let s = Says(text: text, ms: ms)
  s.ms - ms + 7
}

fn await(begun: Ref[Bool]) -> () {
  for i in 1..5000 { if not begun.use() { sleep(millis(1)) } }
}
"#;

/// Runs the cases, which use `shared`, one after the other in one program, in every
/// mode: which are wrong.
/// If the program breaks off, each runs in one of its own instead of in the other
/// modes, to tell which it was.
fn wrong_cases(name: &str, shared: &str, cases: &[Case]) -> Vec<String> {
    common::watchdog(900, "the tests of transactions hung");
    let run = |cases: &[Case], mode: Mode| -> Result<Vec<String>, String> {
        let codes: String = cases.iter().map(|case| case.code.as_str()).collect();
        let calls: String = cases.iter().map(|c| format!("  {}()\n", c.name)).collect();
        let app = format!("{SHARED}{shared}{codes}\nfn main() {{\n{calls}}}\n");
        let (out, err) = child(name, &app, mode)?;
        let mut wrong = Vec::new();
        for case in cases {
            let printed = since_met(&out, &case.name);
            let is_loose = |line: &&str| case.loose.iter().any(|l| l == line);
            let early = printed.iter().take(case.before).any(is_loose);
            let (mut loose, found): (Vec<&str>, Vec<&str>) =
                printed.into_iter().partition(is_loose);
            loose.sort_unstable();
            let mut expected: Vec<&str> = case.loose.iter().map(String::as_str).collect();
            expected.sort_unstable();
            if found != case.lines || loose != expected || early {
                wrong.push(format!(
                    "{} ({mode:?})\n  expected {:?}, anywhere {expected:?}\n  \
                     found    {found:?}, anywhere {loose:?}{}\n{err}",
                    case.name,
                    case.lines,
                    if early { ", too early" } else { "" }
                ));
            }
        }
        Ok(wrong)
    };
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        match run(cases, mode) {
            Ok(found) => wrong.extend(found),
            Err(message) => {
                wrong.push(message.lines().take(12).collect::<Vec<_>>().join("\n"));
                for case in cases {
                    let found = run(std::slice::from_ref(case), mode);
                    wrong
                        .extend(found.unwrap_or_else(|m| vec![format!("only {}: {m}", case.name)]));
                }
                break;
            }
        }
    }
    wrong
}

fn assert_right(name: &str, shared: &str, cases: &[Case]) {
    let wrong = wrong_cases(name, shared, cases);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

// ---- The ways out of a transaction, against what holds the value ----

/// What holds a value that the transaction drops. `$C` is the name of the case, and
/// `o` tells the attempts apart: 0, and 1 for one that a conflict started.
struct Holder {
    name: &'static str,
    /// Statements that make the value and give it up.
    drops: &'static str,
    /// What the block gives in place of nothing.
    result: &'static str,
    /// The names of the values in the order in which they are dropped.
    order: &'static [&'static str],
}

/// Without `outside` and `result`, whose values depend on the way out.
const HOLDERS: [Holder; 7] = [
    Holder {
        name: "binding",
        drops: r#"let b = {
  let v = Loud(name: "$C: v {o}")
  v.name.byteCount()
}"#,
        result: "()",
        order: &["v"],
    },
    Holder {
        name: "temporary",
        drops: r#"let b = Loud(name: "$C: v {o}").name.byteCount()"#,
        result: "()",
        order: &["v"],
    },
    // §9.3: `update` replaces the value, so `old` goes first, and `new` with the ref.
    Holder {
        name: "own",
        drops: "ref r = Loud(name: \"$C: old {o}\")\nrenew(r, \"$C: new {o}\")",
        result: "()",
        order: &["old", "new"],
    },
    Holder {
        name: "inner",
        drops: "ref r = Loud(name: \"$C: old {o}\")\natomic { renew(r, \"$C: new {o}\") }",
        result: "()",
        order: &["old", "new"],
    },
    // "An aborted block discards all its ref changes" (§9.5.1): `new` goes first.
    Holder {
        name: "undone",
        drops: "ref r = Loud(name: \"$C: old {o}\")\nlet u = atomic {\n  \
                renew(r, \"$C: new {o}\")\n  Refused\n}",
        result: "()",
        order: &["new", "old"],
    },
    Holder {
        name: "outside",
        drops: "renew(out, \"$C: new {o}\")",
        result: "()",
        order: &[],
    },
    Holder {
        name: "result",
        drops: "",
        result: "Loud(name: \"$C: v {o}\")",
        order: &["v"],
    },
];

/// A way out of a transaction. Its code drops the value by `$drops`, then reads
/// `gate`, and may give `$result`.
struct Way {
    name: &'static str,
    code: &'static str,
    /// Whether the transaction commits what it wrote to refs from outside.
    commits: bool,
    /// Whether the block that drops the value gives a result, which isn't used.
    gives: bool,
    /// The attempts, by their `o`.
    attempts: &'static [u32],
    /// What is printed once the transaction and its dispose handlers are over.
    after: &'static [&'static str],
}

/// §9.5.1: "An `atomic` block commits when its value is a success value and aborts
/// when its value is an error value", and "`return` aborts early from the block's own
/// body". `x` starts at 0 and `zero` is 0. The block of `conflict` has read `other`
/// when another task writes it.
const WAYS: [Way; 10] = [
    Way {
        name: "commit",
        code: r#"atomic {
  let o = other.use()
  $drops
  let g = gate.value
  x.update { n -> n + g }
  $result
}
printLine("$C: after, x {x.use()}")"#,
        commits: true,
        gives: true,
        attempts: &[0],
        after: &["after, x 7"],
    },
    Way {
        name: "abort",
        code: r#"let refused = atomic {
  let o = other.use()
  $drops
  let g = gate.value
  x.update { n -> n + g }
  Refused
}
printLine("$C: after, x {x.use()}")"#,
        commits: false,
        gives: false,
        attempts: &[0],
        after: &["after, x 0"],
    },
    Way {
        name: "early",
        code: r#"let refused = atomic {
  let o = other.use()
  $drops
  let g = gate.value
  x.update { n -> n + g }
  if g == 7 { return Refused }
  x.update { n -> n + 100 }
}
printLine("$C: after, x {x.use()}")"#,
        commits: false,
        gives: false,
        attempts: &[0],
        after: &["after, x 0"],
    },
    // §8.3.1: "Dispose handlers run for the values created in it […]; then the
    // handler runs."
    Way {
        name: "trap",
        code: r#"let done = {
  on Trap { t -> printLine("$C: taken") }
  atomic {
    let o = other.use()
    $drops
    let g = gate.value
    let q = g / zero
    x.update { n -> n + q }
  }
}
printLine("$C: after, x {x.use()}")"#,
        commits: false,
        gives: false,
        attempts: &[0],
        after: &["taken", "after, x 0"],
    },
    // The handler is in the block, which goes on and commits.
    Way {
        name: "caught",
        code: r#"atomic {
  let o = other.use()
  let q = {
    on Trap { t -> 1 }
    $drops
    let g = gate.value
    g / zero
  }
  x.update { n -> n + q + 6 }
  $result
}
printLine("$C: after, x {x.use()}")"#,
        commits: true,
        gives: true,
        attempts: &[0],
        after: &["after, x 7"],
    },
    Way {
        name: "conflict",
        code: r#"atomic {
  let o = other.use()
  $drops
  let g = gate.value
  x.update { n -> n + g }
  $result
}
printLine("$C: after, x {x.use()}")"#,
        commits: true,
        gives: true,
        attempts: &[0, 1],
        after: &["after, x 7"],
    },
    // §10.4: "It waits while the task is inside an atomic block or update closure",
    // and "a waiting cancellation takes effect after these handlers" (ruling 53).
    Way {
        name: "cancelled",
        code: r#"let won = firstResult[Int] { f ->
  f.start { ->
    atomic {
      let o = other.use()
      $drops
      let g = gate.value
      x.update { n -> n + g }
      $result
    }
    printLine("$C: ran on")
    Empty
  }
  f.start { ->
    sleep(millis(30))
    7
  }
}
printLine("$C: after, x {x.use()}, {won is Int}")"#,
        commits: true,
        gives: true,
        attempts: &[0],
        after: &["after, x 7, True"],
    },
    // "When the outermost block or closure is over" (§9.5), not the inner one.
    Way {
        name: "innerFails",
        code: r#"atomic {
  let o = other.use()
  let i = atomic {
    $drops
    x.update { n -> n + 100 }
    Refused
  }
  let g = gate.value
  x.update { n -> n + g }
}
printLine("$C: after, x {x.use()}")"#,
        commits: false,
        gives: false,
        attempts: &[0],
        after: &["after, x 7"],
    },
    Way {
        name: "innerCommits",
        code: r#"atomic {
  let o = other.use()
  atomic {
    $drops
    x.update { n -> n + 1 }
    $result
  }
  let g = gate.value
  x.update { n -> n + g - 1 }
}
printLine("$C: after, x {x.use()}")"#,
        commits: true,
        gives: true,
        attempts: &[0],
        after: &["after, x 7"],
    },
    Way {
        name: "outerFails",
        code: r#"let refused = atomic {
  let o = other.use()
  atomic {
    $drops
    x.update { n -> n + 1 }
    $result
  }
  let g = gate.value
  if g == 7 { return Refused }
}
printLine("$C: after, x {x.use()}")"#,
        commits: false,
        gives: true,
        attempts: &[0],
        after: &["after, x 0"],
    },
];

/// The transaction is an update closure, which reads no second ref (§9.5).
const CLOSURE: Way = Way {
    name: "closure",
    code: r#"x.update { n ->
  let o = 0
  $drops
  let g = gate.value
  n + g
}
printLine("$C: after, x {x.use()}")"#,
    commits: true,
    gives: false,
    attempts: &[0],
    after: &["after, x 7"],
};

/// The case of a way and a holder.
///
/// Another task computes `gate`, which takes a while and then prints `inside`. The
/// transaction reads it after it has dropped the value, so it is not over before that
/// line, and no dispose handler comes before it. In a `conflict`, `other` is written
/// right after the line.
fn crossed(way: &Way, holder: &Holder) -> Case {
    let name = format!("{}_{}", way.name, holder.name);
    let conflict = way.attempts.len() > 1;
    let mut lines = vec!["inside".to_string()];
    let mut loose = Vec::new();
    for (at, o) in way.attempts.iter().enumerate() {
        if holder.name == "outside" {
            // What the ref has in the end goes with it, after the block.
            if way.commits && at + 1 == way.attempts.len() {
                lines.push("old disposed".into());
                loose.push(format!("new {o} disposed"));
            } else {
                lines.push(format!("new {o} disposed"));
            }
        }
        lines.extend(holder.order.iter().map(|v| format!("{v} {o} disposed")));
    }
    if holder.name == "outside" && !way.commits {
        loose.push("old disposed".into());
    }
    lines.extend(way.after.iter().map(|line| line.to_string()));
    let out = match holder.name {
        "outside" => "ref out = Loud(name: \"$C: old\")",
        _ => "",
    };
    let write = match conflict {
        true => "other.update { n -> n + 1 }",
        false => "()",
    };
    let code = format!(
        r#"
fn $C() -> () {{
  ref x = 0
  ref other = 0
  ref begun: Bool = False
  {out}
  let zero = "".byteCount()
  on Begun {{ s -> begun.update {{ b -> True }} }}
  on Said {{ s -> {write} }}
  let gate = lazy says("$C: inside", {ms})
  all {{ tasks ->
    tasks.start {{ -> if gate.value != 7 {{ printLine("$C: another value") }} }}
    await(begun)
    {way}
  }}
}}
"#,
        ms = if conflict { 100 } else { 60 },
        way = way.code
    );
    Case {
        code: code
            .replace("$drops", holder.drops)
            .replace("$result", holder.result)
            .replace("$C", &name),
        name,
        lines,
        loose,
        before: 0,
    }
}

#[test]
fn what_a_transaction_drops_is_disposed_of_when_the_outermost_is_over() {
    // §9.5, quoted above, for each way out and each holder. "Each value once, in the
    // order of the drops", and "a waiting cancellation takes effect after these
    // handlers" (ruling 53).
    let mut cases: Vec<Case> = Vec::new();
    for way in &WAYS {
        let holders = HOLDERS.iter().filter(|h| way.gives || h.name != "result");
        cases.extend(holders.map(|holder| crossed(way, holder)));
    }
    for holder in &HOLDERS[..2] {
        cases.push(crossed(&CLOSURE, holder));
    }
    // One program for them all would take too long to compile.
    let wrong: Vec<String> = cases
        .chunks(12)
        .flat_map(|cases| wrong_cases("ways", "", cases))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn several_values_are_disposed_of_in_the_order_of_their_drops() {
    // Ruling 53: "Each value once, in the order of the drops", whichever block, call
    // or closure drops them.
    let cases = [
        case(
            "several",
            r#"
fn several() -> () {
  ref x = 0
  ref out = Loud(name: "several: 3")
  atomic {
    let a = drops("several: 1")
    atomic {
      let b = drops("several: 2")
      renew(out, "several: 4")
      renew(out, "several: 5")
      let c = drops("several: 6")
    }
    x.update { n -> n + drops("several: 7") }
    for i in 8..10 { let d = drops("several: {i}") }
  }
  printLine("several: after {x.use()}")
}
"#,
            // The old value of `out` goes when the outermost block commits, and what a
            // later update of the block replaces before that.
            &[
                "1 disposed",
                "2 disposed",
                "6 disposed",
                "7 disposed",
                "8 disposed",
                "9 disposed",
                "10 disposed",
                "after 10",
            ],
            &["3 disposed", "4 disposed", "5 disposed"],
        ),
        case(
            "trapped",
            r#"
fn trapped() -> () {
  let zero = "".byteCount()
  let got = {
    on Trap { t -> 1 }
    atomic {
      let a = drops("trapped: 1")
      atomic {
        let b = drops("trapped: 2")
        let c = drops("trapped: 3")
        let q = 1 / zero
        drops("trapped: never") + q
      }
    }
  }
  printLine("trapped: after {got}")
}
"#,
            &["1 disposed", "2 disposed", "3 disposed", "after 1"],
            &[],
        ),
    ];
    assert_right("order", "", &cases);
}

// ---- What the dispose handlers may do then ----

#[test]
fn a_dispose_handler_after_a_transaction_sees_and_changes_what_was_committed() {
    // §9.5: the handler runs "after its commit or abort, and for an attempt that is
    // discarded, before the next one starts". It holds no ref (§9.2), but its signal is
    // "delivered as soon as it is safe: immediately outside transactions" (§11.2), so
    // what a signal handler writes then is in no transaction: it adds to what was
    // committed, no abort takes it back, and the next attempt reads it.
    let shared = r#"
type Went(..Signal, name: Str)

pub opaque type Tells(name: Str) is Immediate on Dispose tells

fn tells(t: Tells) -> () { emit Went(name: t.name) }

fn told(name: Str) -> Int {
  let t = Tells(name: name)
  t.name.byteCount()
}
"#;
    let cases = [
        case(
            "committed",
            r#"
fn committed() -> () {
  ref x = 1
  on Went { s ->
    printLine("committed: went at {x.use()}")
    x.update { n -> n * 10 }
  }
  atomic {
    x.update { n -> n + 1 }
    let t = told("t")
    x.update { n -> n + 1 }
  }
  printLine("committed: after {x.use()}")
}
"#,
            &["went at 3", "after 30"],
            &[],
        ),
        case(
            "aborted",
            r#"
fn aborted() -> () {
  ref x = 1
  on Went { s ->
    printLine("aborted: went at {x.use()}")
    x.update { n -> n * 10 }
  }
  let r = atomic {
    x.update { n -> n + 1 }
    let t = told("t")
    Refused
  }
  printLine("aborted: after {x.use()}")
}
"#,
            &["went at 1", "after 10"],
            &[],
        ),
        // The first attempt has read `other` when it is written, and is discarded. Its
        // value is disposed of then, so the second attempt starts with 10.
        case(
            "discarded",
            r#"
fn discarded() -> () {
  ref x = 0
  ref other = 0
  ref begun: Bool = False
  on Begun { s -> begun.update { b -> True } }
  on Said { s -> other.update { n -> n + 1 } }
  on Went { s ->
    printLine("discarded: {s.name} went at {x.use()}")
    x.update { n -> n + 10 }
  }
  let gate = lazy says("discarded: inside", 100)
  all { g ->
    g.start { -> if gate.value != 7 { printLine("discarded: another value") } }
    await(begun)
    let from = atomic {
      let o = other.use()
      let start = x.use()
      let t = told("{o}")
      let v = gate.value
      x.update { n -> n + v }
      start
    }
    printLine("discarded: from {from}, after {x.use()}")
  }
}
"#,
            &["inside", "0 went at 0", "1 went at 17", "from 10, after 27"],
            &[],
        ),
        // Of two blocks, the second starts when the handlers of the first are over.
        case(
            "next",
            r#"
fn next() -> () {
  ref x = 0
  on Went { s -> x.update { n -> n * 2 } }
  for i in 1..3 {
    let from = atomic {
      let start = x.use()
      let t = told("t")
      x.update { n -> n + 1 }
      start
    }
    printLine("next: {from}")
  }
  printLine("next: after {x.use()}")
}
"#,
            &["0", "2", "6", "after 14"],
            &[],
        ),
    ];
    assert_right("written", shared, &cases);
}

#[test]
fn a_dispose_handler_after_a_transaction_may_sleep_start_tasks_and_run_blocks() {
    // §9.5 forbids all this in a transaction, "So no dispose handler runs inside" one.
    // The next block starts after the handler, and neither has anything of the other.
    let cases = [case(
        "busy",
        r#"
pub opaque type Busy(name: Str) is Immediate on Dispose works

fn works(b: Busy) -> () {
  ref n = 0
  ref m = 0
  sleep(millis(5))
  all { g ->
    for i in 1..4 {
      g.start { ->
        for k in 1..50 {
          atomic {
            n.update { v -> v + 1 }
            m.update { v -> v + 2 }
          }
        }
      }
    }
  }
  let both = atomic {
    let l = drops("busy: in {b.name}")
    n.use() + m.use()
  }
  printLine("busy: {b.name} counted {both}")
}

fn dropped(name: Str) -> Int {
  let b = Busy(name: name)
  b.name.byteCount()
}

fn blocks(x: Ref[Int], y: Ref[Int]) -> () {
  atomic {
    x.update { n -> n + 1 }
    let d = dropped("one")
    y.update { n -> n + 1 }
  }
  printLine("busy: {x.use()} {y.use()}")
  let r = atomic {
    x.update { n -> n + 1 }
    let d = dropped("two")
    Refused
  }
  printLine("busy: {x.use()} {y.use()}")
  x.update { n -> n + dropped("six") }
  atomic {
    x.update { n -> n + 1 }
    y.update { n -> n + 1 }
  }
  printLine("busy: {x.use()} {y.use()}")
}

fn busy() -> () {
  ref x = 0
  ref y = 0
  blocks(x, y)
}
"#,
        &[
            "in one disposed",
            "one counted 600",
            "1 1",
            "in two disposed",
            "two counted 600",
            "1 1",
            "in six disposed",
            "six counted 600",
            "5 2",
        ],
        &[],
    )];
    assert_right("busy", "", &cases);
}

#[test]
fn a_trap_in_a_dispose_handler_after_a_transaction_ends_only_the_handler() {
    // §13.3 rule 5: "A trap inside a dispose handler emits a trap signal (§8.3), and
    // teardown continues. The code that dropped the value goes on as if the handler
    // had ended, and no trap handler around the drop takes the trap". So the block has
    // committed or aborted as it would have, and the other values are disposed of.
    let shared = r#"
pub opaque type Cracks(name: Str) is Immediate on Dispose cracks

fn cracks(c: Cracks) -> () {
  printLine("{c.name} cracks")
  let q = 1 / (c.name.byteCount() - c.name.byteCount())
  printLine("{c.name} never {q}")
}

fn crack(name: Str) -> Int {
  let c = Cracks(name: name)
  c.name.byteCount()
}
"#;
    let cases = [
        case(
            "commits",
            r#"
fn commits() -> () {
  ref x = 0
  on TrapSignal { s -> printLine("commits: heard") }
  let got = {
    on Trap { t -> -1 }
    atomic {
      let a = crack("commits: a")
      let b = drops("commits: b")
      let c = crack("commits: c")
      let d = drops("commits: d")
      x.update { n -> n + 1 }
      5
    }
  }
  printLine("commits: after {got}, x {x.use()}")
}
"#,
            &[
                "a cracks",
                "heard",
                "b disposed",
                "c cracks",
                "heard",
                "d disposed",
                "after 5, x 1",
            ],
            &[],
        ),
        // The trap of the block goes on after these handlers, not theirs.
        case(
            "traps",
            r#"
fn traps() -> () {
  let zero = "".byteCount()
  ref x = 0
  on TrapSignal { s -> printLine("traps: heard") }
  let got = {
    on Trap { t -> -1 }
    atomic {
      x.update { n -> n + 1 }
      let a = crack("traps: a")
      let b = drops("traps: b")
      5 / zero
    }
  }
  printLine("traps: after {got}, x {x.use()}")
}
"#,
            &["a cracks", "heard", "b disposed", "after -1, x 0"],
            &[],
        ),
    ];
    assert_right("cracks", shared, &cases);
}

#[test]
fn in_an_ext_closure_a_dispose_handler_runs_at_the_drop() {
    // §13.3: an `Immediate` handler runs "At the drop", and "Only inside an atomic
    // block or update closure does its handler wait" (rule 3). An `ext` closure isn't
    // meant (ruling 53), nor is a transaction in it, which ends in it.
    let cases = [case(
        "closure",
        r#"
fn closure() -> () {
  ext lock = 0
  ref x = 0
  lock.update { n ->
    let a = drops("closure: a")
    printLine("closure: inside")
    atomic {
      let b = drops("closure: b")
      x.update { k -> k + b }
    }
    printLine("closure: still inside")
    n + a
  }
  printLine("closure: after {lock.use()} {x.use()}")
}
"#,
        &[
            "a disposed",
            "inside",
            "b disposed",
            "still inside",
            "after 10 10",
        ],
        &[],
    )];
    assert_right("ext", "", &cases);
}

// ---- The programs of the seventh review ----

/// A value whose dispose handler starts tasks that emit `Ping`.
const PINGS: &str = r#"
type Ping(..Signal)

pub opaque type Pings(tasks: Int, each: Int) is Immediate on Dispose pinged

fn pinged(p: Pings) -> () {
  all { g ->
    for i in 1..p.tasks {
      g.start { -> for k in 1..p.each { emit Ping } }
    }
  }
}

fn pings(tasks: Int, each: Int) -> Int {
  let p = Pings(tasks: tasks, each: each)
  p.tasks - tasks
}

fn longer(t: Ref[Str]) -> () { t.update { x -> "{x}." } }

fn more(n: Ref[Int]) -> () { n.update { x -> x + 1 } }
"#;

#[test]
fn a_signal_handler_of_a_block_hears_the_dispose_handlers_that_follow_it() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left" (ruling 34 stands beside ruling 53), and with it
    // what it captured. The handlers run after the block has given its result, so that
    // has nothing of the signals; a ref around the block has all of them when the block
    // is over, as the handler's group "awaits all of them before it completes" (§10.1).
    // `race` and `stamp` are the review's `handler_race` and `handler_stamp`.
    let cases = [
        case(
            "race",
            r#"
fn race() -> () {
  let got = atomic {
    ref n = 0
    ref text = "a text that is long enough for a box"
    on Ping { s ->
      atomic {
        more(n)
        longer(text)
      }
    }
    let one = pings(8, 500)
    (n: n.use(), long: text.use().byteCount(), one: one)
  }
  printLine("race: {got.n} pings, {got.long} bytes")
}
"#,
            &["0 pings, 36 bytes"],
            &[],
        ),
        case(
            "around",
            r#"
fn around() -> () {
  ref n = 0
  ref text = "a text that is long enough for a box"
  let got = atomic {
    on Ping { s ->
      atomic {
        more(n)
        longer(text)
      }
    }
    let one = pings(8, 500)
    n.use() + one
  }
  printLine("around: gave {got}, then {n.use()} pings, {text.use().byteCount()} bytes")
}
"#,
            &["gave 0, then 4000 pings, 4036 bytes"],
            &[],
        ),
        case(
            "stamp",
            r#"
fn stamp() -> () {
  ref all = 0
  let got = atomic {
    ref n = 0
    on Ping { s ->
      more(n)
      more(all)
    }
    let one = pings(1, 1)
    n.use() + one
  }
  printLine("stamp: {got}, then {all.use()}")
}
"#,
            &["0, then 1"],
            &[],
        ),
        // The handler of the block, not the one around it.
        case(
            "nearest",
            r#"
fn nearest() -> () {
  on Ping { s -> printLine("nearest: heard around") }
  let zero = "".byteCount()
  let r = {
    on Trap { t -> -1 }
    atomic {
      on Ping { s -> printLine("nearest: heard in the block") }
      let one = pings(1, 1)
      one / zero
    }
  }
  printLine("nearest: after {r}")
}
"#,
            &["heard in the block", "after -1"],
            &[],
        ),
    ];
    assert_right("pings", PINGS, &cases);
}

#[test]
fn a_replaced_value_is_disposed_of_at_the_update_where_no_transaction_is() {
    // §13.3: "At the drop". The update of a dispose handler is in no transaction, as
    // that "is over" (§9.5), and that of a task beside a block never was in it. So
    // `old` goes before the code after the update. When `new` goes is not looked at.
    // These are the review's `replaced_in_handler` and `replaced_beside_block`.
    let cases = [
        case(
            "within",
            r#"
pub opaque type Renews(name: Str) is Immediate on Dispose renews

fn renews(d: Renews) -> () {
  ref r = Loud(name: "{d.name}: old")
  renew(r, "{d.name}: new")
  printLine("{d.name}: after the update")
}

fn within() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let d = Renews(name: "within")
    if d.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("within: seen {seen.use()}")
}
"#,
            &["old disposed", "after the update", "seen 1"],
            &["new disposed"],
        ),
        // `slow` tells by `begun` that its handler runs, and takes 400 milliseconds.
        case(
            "beside",
            r#"
fn changes() -> () {
  ref r = Loud(name: "beside: old")
  renew(r, "beside: new")
  printLine("beside: after the update")
}

fn beside() -> () {
  ref seen = 0
  ref begun: Bool = False
  on Begun { s -> begun.update { b -> True } }
  all { g ->
    g.start { ->
      atomic {
        seen.update { n -> n + 1 }
        let s = says("beside: slow", 400)
        seen.update { n -> n + s - 7 }
      }
    }
    g.start { ->
      await(begun)
      changes()
    }
  }
  printLine("beside: seen {seen.use()}")
}
"#,
            &["old disposed", "after the update", "slow", "seen 1"],
            &["new disposed"],
        ),
    ];
    assert_right("replaced", "", &cases);
}

#[test]
fn a_failed_block_gives_a_ref_of_the_block_around_it_its_value_back() {
    // §9.5.1: "An aborted block discards all its ref changes". The value that is given
    // up so is dropped then, and disposed of after the outermost block (§9.5). In
    // `undo`, the review's `undo_own_ref`, `second` replaces `first`, the abort drops
    // `second`, and `old` goes with its ref. In `trap`, the review's `trap_order`, "the
    // bindings of a scope let go of their values in reverse order of creation, at the
    // scope's normal end as after a trap" (§13.1): `old` before `a`. When the inner
    // block drops `new` there is not looked at.
    let cases = [
        case(
            "undo",
            r#"
fn undo() -> () {
  let got = atomic {
    ref r = Loud(name: "undo: old")
    let i = atomic {
      atomic { renew(r, "undo: first") }
      renew(r, "undo: second")
      if r.use().name == "undo: second" { return Refused }
      0
    }
    if i is Refused { r.use().name } else { "undo: kept" }
  }
  printLine("undo: got {got}")
}
"#,
            &[
                "first disposed",
                "second disposed",
                "old disposed",
                "got undo: old",
            ],
            &[],
        ),
        case(
            "trap",
            r#"
fn broken() -> Int {
  let a = Loud(name: "trap: a")
  ref r = Loud(name: "trap: old")
  atomic {
    renew(r, "trap: new")
    1 / (a.name.byteCount() - a.name.byteCount())
  }
}

fn guarded() -> Int {
  on Trap { t -> -1 }
  atomic { broken() }
}

fn trap() -> () { printLine("trap: gave {guarded()}") }
"#,
            &["old disposed", "a disposed", "gave -1"],
            &["new disposed"],
        ),
    ];
    assert_right("undone", "", &cases);
}

// ---- Signals and dispose handlers in the order in which they happened ----

/// `Went` has a name, a `Tells` tells it by a `Went` when it is disposed of.
const WENT: &str = r#"
type Went(..Signal, name: Str)

pub opaque type Tells(name: Str) is Immediate on Dispose tells

fn tells(t: Tells) -> () { emit Went(name: t.name) }

fn told(name: Str) -> Int {
  let t = Tells(name: name)
  t.name.byteCount()
}
"#;

/// How the block ended in which something happened.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Commits,
    /// By an error, a `return` or a trap.
    Aborts,
    Discarded,
    /// It committed in a block that then aborted.
    Undone,
}

/// What `happenings` has: a drop, one of a value that tells of it by a signal, and
/// an `emit` with its qualifier.
#[derive(Clone, Copy)]
enum What {
    Drop,
    Told,
    Emit(&'static str),
}

/// What happens in a block, in this order, and whether it does under the block's own
/// signal handler, which has started and ended before the block is over.
const HAPPENS: [(What, bool); 15] = [
    (What::Emit(""), false),
    (What::Drop, false),
    (What::Emit("ok "), false),
    (What::Emit("fail "), false),
    (What::Emit("retry "), false),
    (What::Told, false),
    (What::Emit("fail "), true),
    (What::Told, true),
    (What::Emit(""), true),
    (What::Drop, true),
    (What::Emit("retry "), true),
    (What::Emit("ok "), true),
    (What::Emit("fail "), false),
    (What::Emit(""), false),
    (What::Drop, false),
];

/// Whether the `n`th happens where the names begin with `u`: those are of an `Undone`
/// block, and whether its own `fail` signals are delivered is not said.
fn happens(names: &str, what: What) -> bool {
    !(names.starts_with('u') && matches!(what, What::Emit("fail ")))
}

/// The statements for `HAPPENS`. The names begin with `names` and end with `o`.
fn happenings(names: &str, o: &str) -> String {
    let mut code = String::new();
    let mut inside = false;
    for (n, (what, own)) in HAPPENS.into_iter().enumerate() {
        if own && !inside {
            code.push_str(&format!(
                "let {names}own = {{\n  on Went {{ s -> printLine(\"$C: in the block {{s.name}}\") }}\n"
            ));
        } else if inside && !own {
            code.push_str("  0\n}\n");
        }
        inside = own;
        if !happens(names, what) {
            continue;
        }
        let name = format!("{names}{n}{o}");
        code.push_str(&match what {
            What::Drop => format!("let {names}v{n} = drops(\"$C: {name}\")\n"),
            What::Told => format!("let {names}v{n} = told(\"{name}\")\n"),
            What::Emit(how) => format!("emit {how}Went(name: \"{name}\")\n"),
        });
    }
    code
}

/// What is printed for `happenings` when all is over (§11.2): `emit` and `emit ok`
/// "on commit", `emit fail` when "the block fails", `emit retry` when an attempt "is
/// discarded and rerun". A drop is one whatever comes of the block (§9.5).
fn printed(names: &str, o: &str, end: End) -> Vec<String> {
    let mut lines = Vec::new();
    for (n, (what, own)) in HAPPENS.into_iter().enumerate() {
        let delivered = match what {
            What::Drop | What::Told => true,
            What::Emit("fail ") => end == End::Aborts,
            What::Emit("retry ") => end == End::Discarded,
            What::Emit(_) => end == End::Commits,
        };
        if !delivered || !happens(names, what) {
            continue;
        }
        lines.push(match (what, own) {
            (What::Drop, _) => format!("{names}{n}{o} disposed"),
            (_, true) => format!("in the block {names}{n}{o}"),
            (_, false) => format!("around {names}{n}{o}"),
        });
    }
    lines
}

/// What runs beside a transaction that reads `gate`.
#[derive(Clone, Copy, PartialEq)]
enum Beside {
    Nothing,
    /// Another task writes `other`, which the first attempt has read.
    Conflict,
    /// The task is cancelled while it is in the transaction.
    Cancellation,
}

/// A function with the transaction `code`, which prints `lines`.
///
/// As in `crossed`, another task computes `gate` and then prints `inside`, and the
/// transaction reads it before it is over. A task that is cancelled there does not
/// come to the end of its closure, which prints `ran on`.
fn beside(name: &str, beside: Beside, code: &str, lines: Vec<String>) -> Case {
    let mut lines = lines;
    let code = match beside {
        Beside::Nothing => code.to_string(),
        Beside::Conflict => format!("all {{ tasks ->\n$gate\n{code}\n}}"),
        Beside::Cancellation => format!(
            r#"all {{ tasks ->
  $gate
  let won = firstResult[Int] {{ f ->
    f.start {{ ->
      {code}
      printLine("$C: ran on")
      Empty
    }}
    f.start {{ ->
      sleep(millis(30))
      7
    }}
  }}
  printLine("$C: won {{won is Int}}")
}}"#
        ),
    };
    match beside {
        Beside::Nothing => {}
        Beside::Conflict => lines.insert(0, "inside".into()),
        Beside::Cancellation => {
            lines.insert(0, "inside".into());
            lines.push("won True".into());
        }
    }
    lines.push("after".into());
    let write = match beside {
        Beside::Conflict => "other.update { n -> n + 1 }",
        _ => "()",
    };
    let gate = format!(
        r#"on Begun {{ s -> begun.update {{ b -> True }} }}
  on Said {{ s -> {write} }}
  let gate = lazy says("$C: inside", 80)
  tasks.start {{ -> if gate.value != 7 {{ printLine("$C: another value") }} }}
  await(begun)"#
    );
    let code = format!(
        r#"
fn $C() -> () {{
  ref x = 0
  ref other = 0
  ref begun: Bool = False
  let zero = "".byteCount()
  on Went {{ s -> printLine("$C: around {{s.name}}") }}
  {code}
  printLine("$C: after")
}}
"#
    );
    Case {
        code: code.replace("$gate", &gate).replace("$C", name),
        name: name.into(),
        lines,
        loose: Vec::new(),
        before: 0,
    }
}

/// Runs the cases, some at a time: one program for all would take too long to compile.
fn assert_all_right(name: &str, shared: &str, cases: &[Case]) {
    let wrong: Vec<String> = cases
        .chunks(6)
        .flat_map(|cases| wrong_cases(name, shared, cases))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn signals_and_dispose_handlers_run_in_the_order_in_which_they_happened() {
    // §11.2: "What waits for the end of the outermost block or closure, its signals and
    // its dispose handlers (§9.5), then runs in the order in which it happened inside."
    // Ruling 54: "`emit ok`, `emit fail` and `emit retry` keep the place of their
    // `emit`, if the outcome lets them be delivered. Each goes to the handlers that were
    // active at that place". §9.5.1: "An aborted block […] delivers its `emit fail`
    // signals", and "a trap aborts it and continues to the nearest trap handler".
    use Beside::{Cancellation, Conflict, Nothing};
    use End::{Aborts, Commits, Discarded, Undone};
    // In the codes, `@p` stands for the happenings with names that begin with `p`.
    type Row = (
        &'static str,
        Beside,
        &'static str,
        &'static [(&'static str, End)],
        &'static [&'static str],
    );
    let rows: [Row; 19] = [
        (
            "commits",
            Nothing,
            "atomic {\n@p\n}",
            &[("p", Commits)],
            &[],
        ),
        (
            "aborts",
            Nothing,
            "let r = atomic {\n@p\nRefused\n}",
            &[("p", Aborts)],
            &[],
        ),
        (
            "returns",
            Nothing,
            "let r = atomic {\n@p\nif zero == 0 { return Refused }\nx.update { n -> n + 1 }\n}",
            &[("p", Aborts)],
            &[],
        ),
        (
            "traps",
            Nothing,
            "let r = {\non Trap { t ->\nprintLine(\"$C: taken\")\n1\n}\n\
             atomic {\n@p\n1 / zero\n}\n}",
            &[("p", Aborts)],
            &["taken"],
        ),
        (
            "closure",
            Nothing,
            "x.update { n ->\n@p\nn + 1\n}",
            &[("p", Commits)],
            &[],
        ),
        // §9.3: "An `update` closure may also produce an error value. Then the ref keeps
        // its value".
        (
            "closureFails",
            Nothing,
            "let r = x.update { n ->\n@p\nRefused\n}",
            &[("p", Aborts)],
            &[],
        ),
        (
            "innerCommits",
            Nothing,
            "atomic {\n@p\natomic {\n@q\n}\n@r\n}",
            &[("p", Commits), ("q", Commits), ("r", Commits)],
            &[],
        ),
        (
            "innerAborts",
            Nothing,
            "atomic {\n@p\nlet i = atomic {\n@q\nRefused\n}\n@r\n}",
            &[("p", Commits), ("q", Aborts), ("r", Commits)],
            &[],
        ),
        (
            "bothAbort",
            Nothing,
            "let o = atomic {\n@p\nlet i = atomic {\n@q\nRefused\n}\n@r\nRefused\n}",
            &[("p", Aborts), ("q", Aborts), ("r", Aborts)],
            &[],
        ),
        (
            "outerAborts",
            Nothing,
            "let o = atomic {\n@p\natomic {\n@u\n}\n@r\nRefused\n}",
            &[("p", Aborts), ("u", Undone), ("r", Aborts)],
            &[],
        ),
        (
            "innerTraps",
            Nothing,
            "atomic {\n@p\nlet i = {\non Trap { t -> 1 }\natomic {\n@q\n1 / zero\n}\n}\n@r\n}",
            &[("p", Commits), ("q", Aborts), ("r", Commits)],
            &[],
        ),
        (
            "trapThroughBoth",
            Nothing,
            "let r = {\non Trap { t ->\nprintLine(\"$C: taken\")\n1\n}\n\
             atomic {\n@p\natomic {\n@q\n1 / zero\n}\n}\n}",
            &[("p", Aborts), ("q", Aborts)],
            &["taken"],
        ),
        (
            "innerClosure",
            Nothing,
            "atomic {\n@p\nx.update { n ->\n@q\nn + 1\n}\n@r\n}",
            &[("p", Commits), ("q", Commits), ("r", Commits)],
            &[],
        ),
        (
            "innerClosureFails",
            Nothing,
            "atomic {\n@p\nlet i = x.update { n ->\n@q\nRefused\n}\n@r\n}",
            &[("p", Commits), ("q", Aborts), ("r", Commits)],
            &[],
        ),
        (
            "conflict",
            Conflict,
            "atomic {\nlet o = other.use()\n@o\nlet g = gate.value\nx.update { n -> n + g }\n}",
            &[("o0", Discarded), ("o1", Commits)],
            &[],
        ),
        // §10.4: "After an atomic block or update closure, the signals and dispose
        // handlers that waited for its end run first".
        (
            "cancelled",
            Cancellation,
            "atomic {\n@p\nlet g = gate.value\nx.update { n -> n + g }\n}",
            &[("p", Commits)],
            &[],
        ),
        (
            "cancelledAborts",
            Cancellation,
            "let r = atomic {\n@p\nlet g = gate.value\nx.update { n -> n + g }\nRefused\n}",
            &[("p", Aborts)],
            &[],
        ),
        (
            "cancelledInner",
            Cancellation,
            "atomic {\n@p\nlet i = atomic {\n@q\nlet g = gate.value\nRefused\n}\n@r\n}",
            &[("p", Commits), ("q", Aborts), ("r", Commits)],
            &[],
        ),
        (
            "cancelledClosure",
            Cancellation,
            "x.update { n ->\n@p\nlet g = gate.value\nn + g\n}",
            &[("p", Commits)],
            &[],
        ),
    ];
    let cases: Vec<Case> = rows
        .into_iter()
        .map(|(name, what, code, ends, then)| {
            let mut code = code.replace("@o", &happenings("o", "of{o}"));
            for names in ["p", "q", "r", "u"] {
                code = code.replace(&format!("@{names}\n"), &happenings(names, ""));
            }
            let mut lines: Vec<String> = Vec::new();
            for (names, end) in ends {
                lines.extend(match *names {
                    "o0" => printed("o", "of0", *end),
                    "o1" => printed("o", "of1", *end),
                    names => printed(names, "", *end),
                });
            }
            lines.extend(then.iter().map(|line| line.to_string()));
            beside(name, what, &code, lines)
        })
        .collect();
    assert_all_right("ordered", WENT, &cases);
}

#[test]
fn a_trap_taken_inside_a_block_leaves_the_order_as_it_happened() {
    // §11.2, as above. The trap leaves no `atomic` block, so nothing is aborted
    // (§9.5.1): what was emitted before it is delivered on commit.
    let case = beside(
        "within",
        Beside::Nothing,
        r#"atomic {
    emit Went(name: "1")
    let q = {
      on Trap { t -> 1 }
      on Went { s -> printLine("$C: in the block {s.name}") }
      emit Went(name: "2")
      let a = drops("$C: 3")
      let b = told("4")
      a / zero
    }
    emit Went(name: "5")
    let c = drops("$C: 6")
  }"#,
        [
            "around 1",
            "in the block 2",
            "3 disposed",
            "in the block 4",
            "around 5",
            "6 disposed",
        ]
        .map(String::from)
        .to_vec(),
    );
    assert_right("within", WENT, &[case]);
}

#[test]
fn a_signal_handler_after_a_transaction_may_be_slow_trap_or_run_blocks() {
    // §10.4: "After an atomic block or update closure, the signals and dispose handlers
    // that waited for its end run first", so the cancellation waits for the handlers
    // too, whatever they do, and only then "a cancelled task never runs on". §11.3:
    // "Handlers may do I/O", and what they run is in no transaction. A trap of a handler
    // goes to the trap handlers around the `emit` (§8.3.1), once "Dispose handlers run
    // for the values created in it", so what was dropped is disposed of before. Whether a
    // later signal of the block is still delivered then is not said, nor which comes
    // first in a cancelled task, the trap handler or the end: it prints nothing there.
    let ways = [
        (
            "commit",
            "atomic {\n@\nlet g = $g\nx.update { n -> n + g }\n}",
            "",
        ),
        (
            "abort",
            "let r = atomic {\n@\nlet g = $g\nx.update { n -> n + g }\nRefused\n}",
            "fail ",
        ),
        ("closure", "x.update { n ->\n@\nlet g = $g\nn + g\n}", ""),
        (
            "closureFails",
            "let r = x.update { n ->\n@\nlet g = $g\nRefused\n}",
            "fail ",
        ),
    ];
    let both = "emit $qWent(name: \"1\")\nlet d = drops(\"$C: 2\")\nemit $qWent(name: \"3\")";
    let one = "emit $qWent(name: \"1\")\nlet d = drops(\"$C: 2\")";
    let handlers: [(&str, &str, &str, &[&str]); 3] = [
        (
            "slow",
            "sleep(millis(20))\nprintLine(\"$C: heard {s.name}\")",
            both,
            &["heard 1", "2 disposed", "heard 3"],
        ),
        (
            "traps",
            "printLine(\"$C: heard {s.name}\")\n\
             printLine(\"$C: never {1 / zero}\")",
            one,
            &["heard 1", "2 disposed"],
        ),
        (
            "blocks",
            "let k = atomic {\nlet b = drops(\"$C: in {s.name}\")\n\
             y.update { n -> n + 1 }\ny.use()\n}\n\
             printLine(\"$C: heard {s.name} as {k}\")",
            both,
            &[
                "in 1 disposed",
                "heard 1 as 1",
                "2 disposed",
                "in 3 disposed",
                "heard 3 as 2",
            ],
        ),
    ];
    let mut cases = Vec::new();
    for cancelled in [false, true] {
        for (way, code, how) in ways {
            for (handler, does, happens, lines) in handlers {
                let what = if cancelled {
                    Beside::Cancellation
                } else {
                    Beside::Nothing
                };
                let trap = match cancelled {
                    true => "()",
                    false => "printLine(\"$C: taken\")",
                };
                let code = code
                    .replace('@', &happens.replace("$q", how))
                    .replace("$g", if cancelled { "gate.value" } else { "7" });
                let code = format!(
                    "ref y = 0\non Went {{ s ->\n{does}\n}}\n\
                     let done = {{\non Trap {{ t -> {trap} }}\n{code}\n()\n}}"
                );
                let mut lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
                if handler == "traps" && !cancelled {
                    lines.push("taken".into());
                }
                let name = format!("{handler}_{way}_{cancelled}");
                cases.push(beside(&name, what, &code, lines));
            }
        }
    }
    assert_all_right("handlers", WENT, &cases);
}

#[test]
fn a_block_that_a_cancelled_task_ends_has_both_its_writes_and_its_signals() {
    // Ruling 55: "State and signals always match." The signal counts in `heard` what the
    // block adds to `x`.
    let cases = [("commit", "", "()", 7), ("abort", "fail ", "Refused", 0)].map(
        |(name, how, result, x)| {
            let code = format!(
                "on Went {{ s -> heard.update {{ n -> n + 1 }} }}\nlet r = atomic {{\n\
                 emit {how}Went(name: \"a\")\nlet g = gate.value\nx.update {{ n -> n + g }}\n\
                 {result}\n}}"
            );
            let mut case = beside(name, Beside::Cancellation, &code, Vec::new());
            case.code = case
                .code
                .replace("  ref x = 0\n", "  ref x = 0\n  ref heard = 0\n")
                .replace(": after\"", ": x {x.use()}, heard {heard.use()}\"");
            case.lines.pop();
            case.lines.push(format!("x {x}, heard 1"));
            case
        },
    );
    assert_right("match", WENT, &cases);
}

// ---- The programs of the eighth review ----

#[test]
fn a_signal_that_waited_goes_to_the_handlers_at_its_emit() {
    // Ruling 54: "Each goes to the handlers that were active at that place", so not to
    // one further out, and to none of a dispose handler that runs after it (§11.3: a
    // handler covers "the rest of its block, including everything called from there").
    // `midway`: the first signal's handler traps, and what `told` dropped after it is
    // still disposed of, under the handler of the block, before the trap goes on.
    let shared = format!(
        r#"{WENT}
pub opaque type Counts(name: Str) is Immediate on Dispose counts

fn counts(c: Counts) -> () {{
  on Went {{ s -> printLine("{{c.name}} heard {{s.name}}") }}
  ref n = 0
  n.update {{ k -> if k == 0 {{ k + 1 }} else {{ k }} }}
  printLine("{{c.name}} counted {{n.use()}}")
}}
"#
    );
    let row = |name: &str, what: Beside, code: &str, lines: &[&str]| {
        let lines = lines.iter().map(|line| line.to_string()).collect();
        beside(name, what, code, lines)
    };
    let cases = [
        row(
            "failThenTrap",
            Beside::Nothing,
            r#"let r = {
    on Trap { t ->
      printLine("$C: taken")
      -1
    }
    atomic {
      on Went { s -> printLine("$C: in the block {s.name}") }
      let i = atomic {
        emit fail Went(name: "a")
        Refused
      }
      1 / zero
    }
  }"#,
            &["in the block a", "taken"],
        ),
        row(
            "failInLazy",
            Beside::Nothing,
            r#"let inner = lazy {
    ref y = 0
    let r = y.update { m ->
      emit fail Went(name: "a")
      Refused
    }
    7
  }
  x.update { n ->
    let g = {
      on Went { s -> printLine("$C: in the closure {s.name}") }
      inner.value
    }
    n + g
  }"#,
            &["in the closure a"],
        ),
        row(
            "strays",
            Beside::Cancellation,
            r#"let c = Counts(name: "$C: c")
      atomic {
        emit Went(name: "a")
        let g = gate.value
        x.update { n -> n + g }
      }
      if c.name == "" { printLine("$C: no name") }"#,
            &["around a", "c counted 1"],
        ),
        row(
            "midway",
            Beside::Nothing,
            r#"let r = {
    on Trap { t ->
      printLine("$C: taken")
      -1
    }
    atomic {
      on Went { s ->
        let q = if s.name == "first" { 1 / zero } else { 0 }
        printLine("$C: in the block {s.name} {q}")
      }
      let i = atomic {
        emit fail Went(name: "first")
        Refused
      }
      told("second")
    }
  }"#,
            &["in the block second 0", "taken"],
        ),
    ];
    assert_right("strayed", &shared, &cases);
}

#[test]
fn a_waiting_signal_of_a_cancelled_task_reaches_the_root() {
    // §11.3: "A signal that no handler takes reaches the root, whose default handler
    // writes it to stderr". As `strays` above, where nothing else hears it.
    let app = format!(
        r#"{SHARED}
type Lost(..Signal, n: Int)

pub opaque type Hears(name: Str) is Immediate on Dispose hears

fn hears(h: Hears) -> () {{
  on Lost {{ s -> printLine("heard in the dispose handler") }}
  ref n = 0
  n.update {{ k -> if k == 0 {{ k + 1 }} else {{ k }} }}
  printLine("{{h.name}} counted {{n.use()}}")
}}

fn main() -> () {{
  ref x = 0
  ref begun: Bool = False
  on Begun {{ s -> begun.update {{ b -> True }} }}
  on Said {{ s -> () }}
  let gate = lazy says("inside", 80)
  all {{ tasks ->
    tasks.start {{ -> if gate.value != 7 {{ printLine("another value") }} }}
    await(begun)
    let won = firstResult[Int] {{ f ->
      f.start {{ ->
        let h = Hears(name: "h")
        atomic {{
          emit Lost(n: 41)
          let g = gate.value
          x.update {{ n -> n + g }}
        }}
        printLine("ran on {{h.name}}")
        Empty
      }}
      f.start {{ ->
        sleep(millis(30))
        7
      }}
    }}
    printLine("won {{won is Int}}, x {{x.use()}}")
  }}
}}
"#
    );
    common::watchdog(900, "the tests of transactions hung");
    for mode in ALL_MODES {
        let (out, err) = child("root", &app, mode).unwrap();
        assert_eq!(
            out, "inside\nh counted 1\nwon True, x 7\n",
            "{mode:?}: {err}"
        );
        assert!(err.contains("Lost(n: 41)"), "{mode:?}: {err}");
    }
}

// ---- The programs of the ninth review ----

#[test]
fn a_trap_in_a_signal_handler_of_a_block_is_taken_around_the_block() {
    // §8.3.1: a trap handler "covers the rest of its block, including everything called
    // from there", and "The handler's value becomes the value of the block". A handler
    // of a signal that waited "runs in the emitting task at delivery time" (§11.3), at
    // the end of the block or closure (§11.2, ruling 54), so its trap is covered there.
    // `outer` has its last use in the block, after the `emit`, so it is disposed of
    // after the signal; where exactly, against the trap handler, is ruling 35's.
    let ways = [
        (
            "commit",
            "atomic {\n emit Went(name: \"a\")\n l.name.byteCount()\n }",
        ),
        (
            "closure",
            "x.update { n ->\n emit Went(name: \"a\")\n n + l.name.byteCount()\n }\n 0",
        ),
        (
            "fails",
            "let q = atomic {\n emit fail Went(name: \"a\")\n \
             if l.name.byteCount() > 0 { return Refused }\n 1\n }\n \
             if q is Refused { 0 } else { q }",
        ),
        (
            "closureFails",
            "let q = x.update { n ->\n emit fail Went(name: \"a\")\n \
             if l.name.byteCount() > 0 { return Refused }\n n\n }\n \
             if q is Refused { 0 } else { 1 }",
        ),
        (
            "retry",
            "atomic {\n let o = other.use()\n emit retry Went(name: \"a\")\n \
             let g = gate.value\n x.update { n -> n + g }\n l.name.byteCount() + o\n }",
        ),
    ];
    let cases = ways.map(|(name, block)| {
        let code = format!(
            r#"
fn {name}() -> () {{ repeated("{name}", 50, {{ ms -> {name}In(ms) }}) }}

fn {name}In(ms: Int) -> Bool {{
  let zero = "".byteCount()
  ref x = 0
  ref other = 0
  ref heard: Bool = False
  ref begun: Bool = False
  on Begun {{ s -> begun.update {{ b -> True }} }}
  on Said {{ s -> other.update {{ n -> n + 1 }} }}
  on Went {{ s ->
    heard.update {{ b -> True }}
    printLine("{name}: heard {{s.name}}")
    printLine("{name}: never {{1 / zero}}")
  }}
  let gate = lazy says("inside", ms)
  all {{ tasks ->
    tasks.start {{ -> if gate.value != 7 {{ printLine("{name}: another value") }} }}
    await(begun)
    let l = Loud(name: "{name}: outer")
    let r = {{
      on Trap {{ t ->
        printLine("{name}: taken")
        -1
      }}
      {block}
    }}
    printLine("{name}: went on {{r}}")
  }}
  heard.use()
}}
"#
        );
        let lines = ["heard a", "taken", "went on -1"];
        Case {
            before: 1,
            ..case(name, &code, &lines, &["outer disposed"])
        }
    });
    assert_right("trap-heard", &format!("{WENT}{REPEATED}"), &cases);
}

#[test]
fn a_task_cancelled_in_a_signal_handler_of_a_block_is_heard_around_it_after_that() {
    // §11.3: a signal handler "covers the rest of its block" and "stays active until
    // every value created under it is gone", so the one of the block hears the block's
    // signal and never `late`, a value from around the block that the cancellation
    // disposes of: "a dispose handler (§13.3) that runs because of a trap or a
    // cancellation is heard by the same handlers as at the block's normal end." §10.4:
    // "Cancellation takes effect at every suspension point", so also in the signal
    // handler, which is no dispose handler and whose signal isn't in the block any more
    // (ruling 54), and "a cancelled task never runs on".
    let ways = [
        ("trap", "atomic {\n$on\nemit fail $slow\n1 / zero\n}"),
        ("commit", "atomic {\n$on\nemit $slow\n1\n}"),
        (
            "fails",
            "let q = atomic {\n$on\nemit fail $slow\n\
             if zero == 0 { return Refused }\n1\n}\nif q is Refused { 0 } else { q }",
        ),
        (
            "retry",
            "atomic {\n$on\nlet o = other.use()\nemit retry $slow\n\
             let g = gate.value\nx.update { n -> n + g }\no\n}",
        ),
    ];
    // What the handler captures: nothing, or a text on the heap, whose memory torture
    // gives to others once the handler is dead.
    let captures = [("plain", "", ""), ("text", TEXT, " {q}")];
    let mut cases = Vec::new();
    for (way, block) in ways {
        for (captured, before, shown) in captures {
            let name = format!("{way}_{captured}");
            let on = format!(
                "{before}on Went {{ s ->\n\
                 printLine(\"{name}: in the block {{s.name}}{shown}\")\n\
                 entered.update {{ b -> True }}\n\
                 if s.name == \"slow\" {{ sleep(seconds(60)) }}\n}}"
            );
            let block = block
                .replace("$on", &on)
                .replace("$slow", "Went(name: \"slow\")");
            let code = format!(
                r#"
fn {name}() -> () {{ repeated("{name}", 50, {{ ms -> {name}In(ms) }}) }}

fn {name}In(ms: Int) -> Bool {{
  let zero = "".byteCount()
  ref x = 0
  ref other = 0
  ref entered: Bool = False
  ref over: Bool = False
  ref begun: Bool = False
  on Begun {{ s -> begun.update {{ b -> True }} }}
  on Said {{ s -> other.update {{ n -> n + 1 }} }}
  on Went {{ s -> printLine("{name}: around {{s.name}}") }}
  let gate = lazy says("inside", ms)
  all {{ tasks ->
    tasks.start {{ -> if gate.value != 7 {{ printLine("{name}: another value") }} }}
    await(begun)
    let won = firstResult[Int] {{ f ->
      f.start {{ ->
        let t = Tells(name: "late")
        let r = {{
          on Trap {{ e -> 1 }}
          {block}
        }}
        over.update {{ b -> True }}
        printLine("{name}: ran on {{t.name}} {{r}}")
        Empty
      }}
      f.start {{ ->
        for i in 1..30000 {{ if not (entered.use() or over.use()) {{ sleep(millis(1)) }} }}
        7
      }}
    }}
    printLine("{name}: won {{won is Int}}")
  }}
  entered.use()
}}
"#
            );
            let text = if captured == "text" {
                " a long text on the heap that is counted 0 0 0"
            } else {
                ""
            };
            let lines = [
                &format!("in the block slow{text}"),
                "around late",
                "won True",
            ];
            cases.push(case(&name, &code, &lines, &[]));
        }
    }
    assert_right("heard-around", &format!("{WENT}{REPEATED}"), &cases);
}

/// A text that the program makes, so that it lies on the heap.
const TEXT: &str = "let q = \"a long text on the heap that is counted {zero} {zero} {zero}\"\n";

#[test]
fn a_retry_handler_that_runs_a_block_in_an_ext_access_leaves_the_task_cancellable() {
    // §10.4: a cancellation "waits while the task is inside an atomic block or update
    // closure, an `ext` closure, a foreign call, or a dispose handler, and takes effect
    // when that finishes", and "A cancelled task never runs on". The handler of a
    // `retry` signal runs before the next attempt, which waits here for another value, outside the transaction (§11.2), so
    // it may use an `ext` (§9.6, §11.3), and all of these are over when the task is
    // cancelled: once another task sees what the block committed. After `cancelled`,
    // which a task tells that is cancelled after this one, it suspends once more.
    let cases = [case(
        "leaves",
        r#"
fn tells(t: Stopped) -> () { emit Gone }

pub opaque type Stopped(n: Int) is Immediate on Dispose tells

type Gone(..Signal)

fn leaves() -> () { repeated("leaves", 50, { ms -> leavesIn(ms) }) }

fn leavesIn(ms: Int) -> Bool {
  ref x = 0
  ref y = 0
  ref other = 0
  ref again: Bool = False
  ref begun: Bool = False
  ref ready: Bool = False
  ref cancelled: Bool = False
  ext e = 0
  on Begun { s -> begun.update { b -> True } }
  on Said { s -> other.update { n -> n + 1 } }
  on Gone { s -> cancelled.update { b -> True } }
  on Went { s ->
    let k = e.use { v ->
      atomic { y.update { n -> n + 1 } }
      v
    }
    again.update { b -> True }
  }
  let gate = lazy says("inside", ms)
  let gate2 = lazy says("inside", ms)
  all { tasks ->
    tasks.start { ->
      if gate.value + gate2.value != 14 { printLine("leaves: another value") }
    }
    await(begun)
    let won = firstResult[Int] { f ->
      f.start { ->
        await(ready)
        atomic {
          let o = other.use()
          emit retry Went(name: "again")
          let g = if o == 0 { gate.value } else { gate2.value }
          x.update { n -> n + g }
        }
        for i in 1..30000 { if not cancelled.use() { sleep(millis(1)) } }
        sleep(millis(1))
        printLine("leaves: ran on")
        Empty
      }
      f.start { ->
        let t = Stopped(n: 1)
        ready.update { b -> True }
        sleep(seconds(60))
        if t.n == 0 { 1 } else { Empty }
      }
      f.start { ->
        for i in 1..30000 { if x.use() == 0 { sleep(millis(1)) } }
        7
      }
    }
    printLine("leaves: won {won is Int}, x {x.use()}")
  }
  again.use()
}
"#,
        &["won True, x 7"],
        &[],
    )];
    assert_right("retry-ext", &format!("{WENT}{REPEATED}"), &cases);
}

// ---- The programs of the tenth review ----

#[test]
fn a_value_that_a_later_handler_captures_goes_before_the_handlers_in_front_of_it() {
    // §13.1: "The bindings of a scope let go of their values in reverse order of
    // creation, at the scope's normal end as after a trap or a cancellation. A signal or
    // trap handler of the scope ends at its place in that order (§11.3)." So the later
    // handler, which captures `v`, ends first, then `v` goes, and only then the first
    // handler ends, which "stays active until every value created under it is gone,
    // however the block is left" (§11.3, rulings 34 and 36): it hears `v` in any case,
    // and the one around never does. In an `atomic` block all of that waits for its end,
    // in this order (§11.2, ruling 54).
    let captures: [(&str, &str, &[&str]); 4] = [
        (
            "signal",
            "on Other { o -> printLine(\"$C: other {v.name}\") }\nemit Other",
            &["other $v"],
        ),
        (
            "part",
            "let h = Held(t: v, n: 1)\n\
             on Other { o -> printLine(\"$C: other {h.t.name} {h.n}\") }\nemit Other",
            &["other $v 1"],
        ),
        (
            "two",
            "on Other { o -> printLine(\"$C: other {v.name}\") }\n\
             on Third { o -> printLine(\"$C: third {v.name}\") }\nemit Third\nemit Other",
            &["third $v", "other $v"],
        ),
        // Without a trap, so it only ends.
        (
            "trap",
            "on Trap { t -> printLine(\"$C: trap {v.name}\") }",
            &[],
        ),
    ];
    // The body of a function that gets 1 in `by`; `@` makes the value and the handlers.
    let never = "printLine(\"$C: not reached\")";
    let ways: [(&str, String, &[&str]); 10] = [
        ("end", "@".into(), &["v"]),
        (
            "returns",
            format!("@\nif by > 0 {{ return () }}\n{never}"),
            &["v"],
        ),
        (
            "error",
            format!("@\nif by > 0 {{ return Refused }}\n{never}"),
            &["v"],
        ),
        (
            "block",
            "let r = {\n@\nby\n}\nprintLine(\"$C: gave {r}\")".into(),
            &["v"],
        ),
        ("round", "for i in 1..2 {\n@\n}".into(), &["v1", "v2"]),
        (
            "returnsInRound",
            format!("for i in 1..2 {{\n@\nif by > 0 {{ return () }}\n{never}\n}}"),
            &["v1"],
        ),
        ("atomic", "atomic {\n@\n()\n}".into(), &["v"]),
        (
            "closure",
            "ref x = 0\nx.update { n ->\n@\nn + by\n}".into(),
            &["v"],
        ),
        (
            "task",
            "all { g ->\ng.start { ->\n@\n()\n}\n}".into(),
            &["v"],
        ),
        (
            "traps",
            format!("@\nlet q = 100 / (by - 1)\nif q > 0 {{ {never} }}"),
            &["v"],
        ),
    ];
    let mut cases = Vec::new();
    for (captured, handler, heard) in captures {
        for (way, body, values) in &ways {
            // The value of its handler is no number, it would take the trap, and in an
            // `atomic` block it could not print (§9.5).
            let others = ["block", "closure", "traps", "atomic"];
            if captured == "trap" && others.contains(way) {
                continue;
            }
            let value = if values[0] == "v" { "v" } else { "v{i}" };
            let made = format!(
                "on Went {{ s -> printLine(\"$C: inside {{s.name}}\") }}\n\
                 let v = Tells(name: \"{value}\")\n{handler}"
            );
            let name = format!("{captured}_{way}");
            let result = if *way == "error" {
                "() | Refused"
            } else {
                "()"
            };
            let code = format!(
                r#"
fn $CIn(by: Int) -> {result} {{
{body}
}}

fn $C() -> () {{
  on Went {{ s -> printLine("$C: around {{s.name}}") }}
  on Trap {{ t -> printLine("$C: taken") }}
  let r = $CIn(1)
  printLine("$C: after")
}}
"#
            )
            .replace('@', &made)
            .replace("$C", &name);
            let mut lines: Vec<String> = Vec::new();
            for value in *values {
                lines.extend(heard.iter().map(|line| line.replace("$v", value)));
                lines.push(format!("inside {value}"));
            }
            if *way == "block" {
                lines.push("gave 1".into());
            }
            lines.push(if *way == "traps" { "taken" } else { "after" }.into());
            cases.push(Case {
                name,
                code,
                lines,
                loose: Vec::new(),
                before: 0,
            });
        }
    }
    let shared = format!(
        "{WENT}\ntype Other(..Signal)\ntype Third(..Signal)\ntype Held(t: Tells, n: Int)\n"
    );
    assert_all_right("captured", &shared, &cases);
}
