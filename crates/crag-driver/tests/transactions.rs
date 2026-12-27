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
//! Every program runs in both tiers, each with torture and without. Two things are
//! open and in no test: whether these handlers or the block's own signals (§11.2)
//! come first, and in which order the bindings of one scope go where one of them is
//! not used up to its end, a known gap against ruling 35.

mod common;

use common::modes::{ALL_MODES, Mode, child};

/// A function `name() -> ()` with what it declares, and what it prints after its name
/// and a colon: `lines` in this order, and `loose` once each at any place.
struct Case {
    name: String,
    code: String,
    lines: Vec<String>,
    loose: Vec<String>,
}

fn case(name: &str, code: &str, lines: &[&str], loose: &[&str]) -> Case {
    let owned = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect();
    Case {
        name: name.into(),
        code: code.into(),
        lines: owned(lines),
        loose: owned(loose),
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
            let start = format!("{}: ", case.name);
            let (mut loose, found): (Vec<&str>, Vec<&str>) = out
                .lines()
                .filter_map(|line| line.strip_prefix(&start))
                .partition(|line| case.loose.iter().any(|l| l == line));
            loose.sort_unstable();
            let mut expected: Vec<&str> = case.loose.iter().map(String::as_str).collect();
            expected.sort_unstable();
            if found != case.lines || loose != expected {
                wrong.push(format!(
                    "{} ({mode:?})\n  expected {:?}, anywhere {expected:?}\n  \
                     found    {found:?}, anywhere {loose:?}\n{err}",
                    case.name, case.lines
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
