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

//! End-to-end tests of the concurrency features (Plan §11.7.14): Crag
//! projects compiled and run on the scheduler. A watchdog ends the process
//! if a test hangs.

mod common;

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crag_driver::{EXIT_TRAP, crag_run};

use common::modes::{self, ALL_MODES, BASELINE, Mode, REPEATED, since_met};

/// The test process ends if the tests take longer than this together.
const WATCHDOG_SECS: u64 = 1500;

/// Runs the project's `main`: its exit status and what it printed.
fn run(name: &str, app: &str) -> (u8, String) {
    common::watchdog(WATCHDOG_SECS, "the concurrency tests hung");
    let root = common::project(
        &format!("conc-{name}"),
        &[
            (
                "package.crag",
                "package demo 0.1\nruntime 0.0\nmain demo.app\n",
            ),
            ("app.crag", app),
        ],
    );
    let mut out = Vec::new();
    let code = crag_run(&root, &mut out);
    let _ = fs::remove_dir_all(&root);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn sleep_suspends_the_task() {
    let start = Instant::now();
    let (code, out) = run(
        "sleep",
        "import std.time\n\nfn main() -> ExitCode {\n  sleep(millis(50))\n  sleep(nanos(-1))\n  ExitCode(code: 3)\n}\n",
    );
    assert_eq!(code, 3, "{out}");
    assert!(start.elapsed() >= Duration::from_millis(50));
}

#[test]
fn refs_read_update_and_swap() {
    let (code, out) = run(
        "refs",
        r#"fn main() -> ExitCode {
  ref hits = 40
  hits.update { n -> n + 1 }
  let x = hits.use()
  let old = hits.swap(x + 1)
  ExitCode(code: hits.use { n -> n + old - 41 })
}
"#,
    );
    assert_eq!(code, 42, "{out}");
}

#[test]
fn a_ref_holds_counted_values() {
    let (code, out) = run(
        "ref-text",
        r#"fn main() -> ExitCode {
  ref s = "ab"
  s.update { t -> "{t} and a string too long to be inline" }
  let t = s.use()
  s.update { t -> t }
  if s.use() == "ab and a string too long to be inline" and t == s.use() {
    ExitCode(code: 1)
  } else {
    ExitCode(code: 2)
  }
}
"#,
    );
    assert_eq!(code, 1, "{out}");
}

#[test]
fn an_update_that_gives_an_error_writes_nothing() {
    let (code, out) = run(
        "ref-error",
        r#"type TooBig(..Error)

fn bump(r: Ref[Int]) -> () | TooBig {
  r.update { n -> if n > 1 { TooBig } else { n + 1 } }
}

fn main() -> ExitCode {
  ref n = 0
  let a = bump(n)
  let b = bump(n)
  let c = bump(n)
  case c {
    TooBig -> ExitCode(code: n.use() + 10)
    _ -> ExitCode(code: 0)
  }
}
"#,
    );
    assert_eq!(code, 12, "{out}");
}

#[test]
fn empty_takes_the_value_out() {
    let (code, out) = run(
        "ref-empty",
        r#"fn main() -> ExitCode {
  ref slot: Option[Int] = 7
  let first = slot.empty()
  let second = slot.empty()
  case first {
    n: Int -> case second {
      Empty -> ExitCode(code: n)
      _ -> ExitCode(code: 1)
    }
    _ -> ExitCode(code: 2)
  }
}
"#,
    );
    assert_eq!(code, 7, "{out}");
}

#[test]
fn a_commutative_update_applies_in_the_cell() {
    let (code, out) = run(
        "ref-apply",
        r#"fn main() -> ExitCode {
  ref n = 1
  let k = 3
  n.update { v -> v + k }
  n.update { v -> 2 * v }
  n.update { v -> v - 1 }
  ExitCode(code: n.use())
}
"#,
    );
    assert_eq!(code, 7, "{out}");
}

#[test]
fn a_commutative_update_traps_on_overflow() {
    let (code, out) = run(
        "ref-apply-overflow",
        r#"fn main() -> ExitCode {
  ref n: UInt8 = 250
  n.update { v -> v + 10 }
  ExitCode(code: 0)
}
"#,
    );
    assert_eq!(code, 70, "{out}");
    assert!(out.starts_with("trap: arithmetic overflow"), "{out}");
}

#[test]
fn an_atomic_block_commits_its_updates_together() {
    let (code, out) = run(
        "atomic",
        r#"fn move(from: Ref[Int], to: Ref[Int], amount: Int) -> () {
  from.update { b -> b - amount }
  to.update { b -> b + amount }
}

fn main() -> ExitCode {
  ref a = 100
  ref b = 0
  atomic {
    a.update { x -> x - 25 }
    b.update { x -> x + 25 }
  }
  atomic { move(a, b, 5) }
  let both = atomic { a.use() * 1000 + b.use() }
  ExitCode(code: both % 256)
}
"#,
    );
    // 70 * 1000 + 30 = 70030, and 70030 % 256 = 142.
    assert_eq!(code, 142, "{out}");
}

#[test]
fn an_atomic_block_with_an_error_value_writes_nothing() {
    let (code, out) = run(
        "atomic-abort",
        r#"type InsufficientFunds(..Error)

fn transfer(from: Ref[Int], to: Ref[Int], amount: Int) -> () | InsufficientFunds {
  atomic {
    to.update { b -> b + amount }
    if from.use() < amount { return InsufficientFunds }
    from.update { b -> b - amount }
  }
}

fn main() -> ExitCode {
  ref a = 10
  ref b = 0
  let first = transfer(a, b, 4)
  let second = transfer(a, b, 7)
  case second {
    InsufficientFunds -> ExitCode(code: a.use() * 10 + b.use())
    _ -> ExitCode(code: 0)
  }
}
"#,
    );
    assert_eq!(code, 64, "{out}");
}

#[test]
fn nested_atomic_blocks_keep_the_inner_writes() {
    let (code, out) = run(
        "atomic-nested",
        r#"type Nope(..Error)

fn main() -> ExitCode {
  ref n = 1
  atomic {
    n.update { v -> v + 1 }
    let inner = atomic {
      n.update { v -> v * 100 }
      Nope
    }
    atomic { n.update { v -> v * 10 } }
  }
  ExitCode(code: n.use())
}
"#,
    );
    assert_eq!(code, 20, "{out}");
}

#[test]
fn a_group_runs_its_tasks_before_it_returns() {
    let (code, out) = run(
        "group",
        r#"import std.task

fn main() -> ExitCode {
  ref hits = 0
  let n = all(limit: 3) { g ->
    for i in 1..20 {
      g.start { -> hits.update { h -> h + i } }
    }
    7
  }
  ExitCode(code: hits.use() - 200 + n)
}
"#,
    );
    // 1 + 2 + ... + 20 = 210.
    assert_eq!(code, 17, "{out}");
}

#[test]
fn refs_of_flat_values_keep_every_update_under_contention() {
    let (code, out) = run(
        "flat-refs",
        r#"import std.task

type Tally(sum: Int, odd: Bool)
type Named(text: Str)

fn main() -> ExitCode {
  ref p = Tally(sum: 0, odd: False)
  ref name = Named(text: "a name long enough for a heap buffer ")
  all(limit: 8) { g ->
    for i in 1..40 {
      g.start { ->
        p.update { v -> Tally(sum: v.sum + i, odd: if v.odd { False } else { True }) }
        name.update { v -> Named(text: "{v.text}x") }
      }
    }
    0
  }
  atomic {
    p.update { v -> Tally(sum: v.sum + 1, odd: if v.odd { False } else { True }) }
    name.update { v -> Named(text: "{v.text}!") }
  }
  let v = p.use()
  let tally = if v.sum == 821 and v.odd { 0 } else { 1 }
  let names = if name.use().text == "a name long enough for a heap buffer xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx!" { 0 } else { 2 }
  ExitCode(code: tally + names)
}
"#,
    );
    // 1 + 2 + ... + 40 = 820, and 41 flips of `odd`.
    assert_eq!(code, 0, "{out}");
}

#[test]
fn first_result_takes_the_first_value_a_task_gives() {
    let (code, out) = run(
        "first-result",
        r#"import std.task
import std.time

fn main() -> ExitCode {
  let found: Option[Int] = firstResult { g ->
    g.start { -> Empty }
    g.start { -> sleep(millis(5))
      42 }
    g.start { -> sleep(seconds(30))
      1 }
  }
  case found {
    n: Int -> ExitCode(code: n)
    _ -> ExitCode(code: 0)
  }
}
"#,
    );
    assert_eq!(code, 42, "{out}");
}

#[test]
fn transactions_keep_their_invariant_under_contention() {
    for round in 0..3 {
        let (code, out) = run(
            &format!("contention-{round}"),
            r#"import std.task

fn transfer(from: Ref[Int], to: Ref[Int], amount: Int) -> () {
  from.update { b -> b - amount }
  to.update { b -> b + amount }
}

fn main() -> ExitCode {
  ref a = 1000
  ref b = 1000
  ref bad = 0
  ref bumps = 0
  all(limit: 32) { g ->
    for i in 1..200 {
      g.start { -> atomic { transfer(a, b, 3) } }
      g.start { -> atomic { transfer(b, a, 2) } }
      g.start { -> atomic {
        if a.use() + b.use() != 2000 { bad.update { n -> n + 1 } }
      } }
      g.start { -> bumps.update { n -> if n >= 0 { n + 1 } else { n } } }
    }
  }
  if bad.use() == 0 and a.use() == 800 and b.use() == 1200 and bumps.use() == 200 {
    ExitCode(code: 0)
  } else {
    ExitCode(code: 1)
  }
}
"#,
        );
        assert_eq!(code, 0, "{out}");
    }
}

#[test]
fn ext_runs_each_closure_once_under_its_lock() {
    let (code, out) = run(
        "ext",
        r#"import std.task

fn main() -> ExitCode {
  ext log = ""
  ext n = 0
  all(limit: 8) { g ->
    for i in 1..50 {
      g.start { -> n.update { v -> v + 1 } }
    }
  }
  log.update { s -> "{s} and a text too long to be inline" }
  let old = log.swap("short")
  let k = n.use { v -> v * 2 }
  if old == " and a text too long to be inline" and log.use() == "short" {
    ExitCode(code: k - n.use())
  } else {
    ExitCode(code: 1)
  }
}
"#,
    );
    assert_eq!(code, 50, "{out}");
}

#[test]
fn a_lazy_value_is_computed_once() {
    let (code, out) = run(
        "lazy",
        r#"import std.task
import std.time

fn main() -> ExitCode {
  ref runs = 0
  let text = lazy {
    runs.update { n -> n + 1 }
    sleep(millis(10))
    "computed once by its first reader"
  }
  ref same = 0
  all { g ->
    for i in 1..20 {
      g.start { ->
        if text.value == "computed once by its first reader" {
          same.update { n -> n + 1 }
        }
      }
    }
  }
  ExitCode(code: runs.use() * 100 + same.use())
}
"#,
    );
    assert_eq!(code, 120, "{out}");
}

#[test]
fn a_lazy_value_that_traps_traps_its_readers() {
    let (code, out) = run(
        "lazy-trap",
        r#"fn main() -> ExitCode {
  let n = 0
  let bad = lazy 10 / n
  ExitCode(code: bad.value)
}
"#,
    );
    assert_eq!(code, 70, "{out}");
    assert!(out.starts_with("trap: division by zero"), "{out}");
}

#[test]
fn a_stream_carries_values_from_a_producer_to_a_consumer() {
    let (code, out) = run(
        "stream",
        r#"import std.stream
import std.task

fn main() -> ExitCode {
  let ends = stream[Str](capacity: 2)
  let sink = ends.sink
  let source = ends.source
  ref total = 0
  all { g ->
    g.start { -> sink.putAll(["a", "a string too long to be inline", "bc"]) }
    g.start { ->
      for s in source {
        if s == "a string too long to be inline" {
          total.update { n -> n + 30 }
        } else {
          total.update { n -> n + 1 }
        }
      }
    }
  }
  ExitCode(code: total.use())
}
"#,
    );
    assert_eq!(code, 32, "{out}");
}

#[test]
fn a_consumer_reads_abandoned_when_the_producer_goes_without_closing() {
    // §10.5.2: "An end disposed without `close()`, because […] a sink of an infinite
    // stream whose task ended […], makes the other side read `Abandoned`." §13.1: "a
    // binding holds its reference until the end of its scope", so the stream is made in
    // the group's body, which ends before the tasks do. A binding of `main` would keep
    // the sink until the group is over, and the group waits for the consumer.
    let (code, out) = run(
        "stream-abandoned",
        r#"import std.stream
import std.task

fn main() -> ExitCode {
  ref seen = 0
  all { g ->
    let ends = infiniteStream[Int](capacity: 0)
    let sink = ends.sink
    let source = ends.source
    g.start { -> let sent = sink.put(7) }
    g.start { ->
      let first = source.next()
      let second = source.next()
      let k = case first {
        n: Int -> case second {
          Abandoned -> n
          _ -> 1
        }
        _ -> 2
      }
      seen.update { _ -> k }
    }
  }
  ExitCode(code: seen.use())
}
"#,
    );
    assert_eq!(code, 7, "{out}");
}

#[test]
fn a_fan_out_hub_hands_each_value_to_one_worker() {
    let (code, out) = run(
        "hub",
        r#"import std.stream
import std.task

fn main() -> ExitCode {
  let jobs = fanOut[Int](capacity: 4)
  ref sum = 0
  all { g ->
    let feed = jobs.sink()
    g.start { -> feed.putAll([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) }
    jobs.seal()
    for w in 1..3 {
      let src = jobs.source()
      g.start { -> for job in src { sum.update { n -> n + job } } }
    }
  }
  ExitCode(code: sum.use())
}
"#,
    );
    assert_eq!(code, 55, "{out}");
}

/// The M4 exit example (Plan §6): a server that serves its connections
/// from a task group, each in a task of its own, echoing what it reads.
const ECHO_SERVER: &str = r#"import std.io
import std.task

fn serve(c: Connection) -> () {
  case c.read() {
    bytes: Bytes -> {
      let written = c.write(bytes)
      serve(c)
    }
    _ -> ()
  }
}

fn main() -> ExitCode {
  case listen(PORT) {
    l: Listener -> {
      all(limit: 64) { g ->
        for i in 1..CONNECTIONS {
          case l.accept() {
            c: Connection -> g.start { -> serve(c) }
            _ -> ()
          }
        }
      }
      ExitCode(code: 0)
    }
    _ -> ExitCode(code: 1)
  }
}
"#;

/// Runs the echo server for `connections` clients, each sending
/// `messages` messages of growing length, and checks every echo.
fn echo(name: &str, connections: usize, messages: usize) {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let app = ECHO_SERVER
        .replace("PORT", &port.to_string())
        .replace("CONNECTIONS", &connections.to_string());
    let server = std::thread::spawn({
        let name = name.to_string();
        move || run(&name, &app)
    });
    let clients: Vec<_> = (0..connections)
        .map(|k| {
            std::thread::spawn(move || {
                let mut stream = loop {
                    match TcpStream::connect(("127.0.0.1", port)) {
                        Ok(stream) => break stream,
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                };
                for m in 0..messages {
                    let message = format!("client {k} message {m} {}", "x".repeat(m * 37));
                    stream.write_all(message.as_bytes()).unwrap();
                    let mut echoed = vec![0; message.len()];
                    stream.read_exact(&mut echoed).unwrap();
                    assert_eq!(echoed, message.as_bytes());
                }
            })
        })
        .collect();
    for client in clients {
        client.join().unwrap();
    }
    let (code, out) = server.join().unwrap();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_server_echoes_for_many_connections_at_once() {
    echo("echo", 50, 20);
}

#[test]
fn a_server_echoes_for_hundreds_of_connections() {
    echo("echo-many", 200, 5);
}

#[test]
fn large_lists_are_freed_between_fibers() {
    let (code, out) = run(
        "teardown",
        r#"import std.task

type Node(label: Str, children: List[Node])

fn build(depth: Int) -> Node {
  if depth == 0 {
    return Node(label: "a leaf with a label too long to be inline", children: [])
  }
  let c = [build(depth - 1), build(depth - 1), build(depth - 1), build(depth - 1)]
  Node(label: "a node at depth {depth} of the tree", children: c)
}

fn main() -> ExitCode {
  ref built = 0
  all(limit: 4) { g ->
    for i in 1..8 {
      g.start { ->
        let forest = [build(7), build(7)]
        built.update { n -> n + 1 }
      }
    }
  }
  ExitCode(code: built.use())
}
"#,
    );
    assert_eq!(code, 8, "{out}");
}

#[test]
fn signals_reach_the_most_specific_handler_of_the_innermost_block() {
    let (code, out) = run(
        "signals",
        r#"import std.task

pub distinct type ShopSignal(..Signal)
type OrderPlaced(..ShopSignal, total: Int)
type Note(..ShopSignal, n: Int)

fn place(total: Int) -> () {
  emit OrderPlaced(total: total)
}

fn main() -> ExitCode {
  ref orders = 0
  ref shop = 0
  ref outer = 0
  on ShopSignal { s -> outer.update { n -> n + 1 } }
  {
    on ShopSignal { s -> shop.update { n -> n + 1 } }
    on OrderPlaced { o ->
      orders.update { n -> n + o.total }
      // Passes the signal on outward.
      emit o
    }
    place(5)
    emit Note(n: 1)
    all { g ->
      g.start { -> place(7) }
    }
  }
  place(100)
  ExitCode(code: orders.use() * 10 + shop.use() + outer.use())
}
"#,
    );
    // Orders 5 and 7 reach OrderPlaced; each also passes on to the outer
    // ShopSignal handler, the note reaches the inner one, and 100 the
    // outer one after the block: 12 * 10 + 1 + 3.
    assert_eq!(code, 124, "{out}");
}

#[test]
fn signals_of_a_transaction_wait_for_its_outcome() {
    let (code, out) = run(
        "signals-atomic",
        r#"type Failed(..Error)
type Done(..Signal, n: Int)

fn main() -> ExitCode {
  ref seen = 0
  ref a = 0
  on Done { d -> seen.update { s -> s * 10 + d.n } }
  atomic {
    a.update { v -> v + 1 }
    emit ok Done(n: 1)
    emit fail Done(n: 2)
  }
  let r = atomic {
    emit ok Done(n: 3)
    emit fail Done(n: 4)
    Failed
  }
  a.update { v ->
    emit Done(n: 5)
    v + 1
  }
  ExitCode(code: seen.use() % 256)
}
"#,
    );
    // 1, then 4, then 5: 145.
    assert_eq!(code, 145, "{out}");
}

#[test]
fn a_trap_in_a_signal_handler_goes_on_from_the_emit() {
    // §11.3, §8.3.1: a handler runs where the signal is emitted, so a trap
    // in it goes to the trap handlers around the `emit`, in the emitting
    // function or past it, also after an `atomic` block commits; the
    // handler runs again for the next signal.
    let (code, out) = run(
        "signals-trap",
        r#"type Tick(..Signal, n: Int)

fn emitter() -> Int {
  on DivisionByZero { t -> 1 }
  emit Tick(n: 0)
  0
}

fn around() -> Int {
  on Trap { t -> 0 }
  on Tick { s -> let x = 1 / s.n }
  emitter()
}

fn same() -> Int {
  ref seen = 0
  on Tick { s ->
    seen.update { v -> v + 1 }
    let x = 1 / s.n
  }
  let first = {
    on DivisionByZero { t -> 1 }
    emit Tick(n: 0)
    0
  }
  emit Tick(n: 1)
  first * seen.use()
}

fn committed() -> Int {
  on DivisionByZero { t -> 1 }
  on Tick { s -> let x = 1 / s.n }
  atomic {
    emit Tick(n: 0)
  }
  0
}

fn main() -> ExitCode {
  ExitCode(code: around() + 10 * same() + 100 * committed())
}
"#,
    );
    assert_eq!(code, 121, "{out}");
    let (code, out) = run(
        "signals-trap-root",
        r#"type Tick(..Signal, n: Int)

fn main() -> ExitCode {
  on Tick { s -> let x = 1 / s.n }
  emit Tick(n: 0)
  ExitCode(code: 3)
}
"#,
    );
    assert_eq!(code, EXIT_TRAP, "{out}");
    assert!(out.contains("trap: division by zero"), "{out}");
}

#[test]
fn a_signal_no_handler_takes_reaches_the_root() {
    let (code, out) = run(
        "signals-root",
        r#"type Lost(..Signal, n: Int)

fn main() -> ExitCode {
  emit Lost(n: 1)
  ExitCode(code: 3)
}
"#,
    );
    assert_eq!(code, 3, "{out}");
}

// ---- Handlers that a started task inherits (plan resource-declaration, step 1) ----

/// Runs the project's `main` in a child process, first with
/// `CRAG_TORTURE=1` and then without, and asserts that both runs end with
/// exit status 0 and print `expected`. With `sorted`, the order of the
/// lines does not count, for programs whose tasks print side by side.
///
/// A handler whose captured values are gone crashes or hangs the program,
/// which would take the other tests of this file with it. What the
/// program then finds in the memory depends on its reuse, which the
/// tortured run varies.
fn prints(name: &str, app: &str, expected: &[String], sorted: bool) {
    in_children(name, app, &BASELINE, |out, run| {
        let mut lines: Vec<&str> = out.lines().collect();
        let mut expected: Vec<&str> = expected.iter().map(String::as_str).collect();
        if sorted {
            lines.sort_unstable();
            expected.sort_unstable();
        }
        assert_eq!(lines, expected, "{run}");
    });
}

/// Runs the project's `main` in a child process, once in each of `modes`,
/// asserts that every run ends with exit status 0, and gives `check` what
/// each printed and which run it was.
fn in_children(name: &str, app: &str, modes: &[Mode], check: impl Fn(&str, &str)) {
    for &mode in modes {
        match child(name, app, mode) {
            Ok((out, err)) => check(&out, &format!("{name} ({mode:?}): {err}")),
            Err(wrong) => panic!("{wrong}"),
        }
    }
}

/// As `modes::child`, under the watchdog of this file.
fn child(name: &str, app: &str, mode: Mode) -> Result<(String, String), String> {
    common::watchdog(WATCHDOG_SECS, "the concurrency tests hung");
    modes::child(name, app, mode)
}

/// Runs `app` as `in_children` does, in front of it the type `Token`, whose
/// dispose handler suspends before it prints `<name>: freed`, and the
/// function `noise`, which starts tasks that only sleep. They keep the
/// workers awake, so that a task that suspends often goes on on another
/// one.
///
/// Asserts that every one of `rounds` prints `<round>: freed a`, `b` and
/// `c` once each, in any order, and only then `<round>: end`.
fn frees_before_the_end(name: &str, app: &str, rounds: &[String]) {
    let app = format!(
        r#"type Ping(..Signal)

pub opaque type Token(round: Str, name: Str) is Immediate on Dispose freed

fn freed(t: Token) -> () {{
  sleep(millis(5))
  printLine("{{t.round}}: freed {{t.name}}")
}}

fn noise(g: Group[()]) -> () {{
  for k in 1..8 {{
    g.start {{ -> for i in 1..500 {{ sleep(nanos(700000)) }} }}
  }}
}}

{app}"#
    );
    in_children(name, &app, &BASELINE, |out, run| {
        let mut wrong = Vec::new();
        for round in rounds {
            let prefix = format!("{round}: ");
            let mut lines: Vec<&str> = out
                .lines()
                .filter_map(|line| line.strip_prefix(&prefix))
                .collect();
            // Only the order of the handlers among themselves is free.
            let end = lines.iter().position(|&line| line == "end");
            lines[..end.unwrap_or(0)].sort_unstable();
            if lines != ["freed a", "freed b", "freed c", "end"] {
                wrong.push(format!("{round}: {lines:?}"));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} rounds are wrong, {run}\n{}",
            wrong.len(),
            rounds.len(),
            wrong.join("\n")
        );
        assert_eq!(out.lines().count(), 4 * rounds.len(), "{run}\n{out}");
    });
}

/// The names of the rounds 1 to `n` of `what`.
fn rounds(what: &str, n: usize) -> Vec<String> {
    (1..=n).map(|k| format!("{what} {k}")).collect()
}

#[test]
fn a_handler_runs_for_a_task_that_emits_after_the_block() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // The program of the fifth review, with a captured value too long to be
    // stored inline.
    let expected: Vec<String> = vec!["handler: a value on the heap, number 1".into()];
    prints(
        "handler-plain",
        r#"type Ping(..Signal)

fn work(n: Int) -> () {
  all { g ->
    let text = "a value on the heap, number {n}"
    if 1 < 2 {
      on Ping { s -> printLine("handler: {text}") }
      g.start { ->
        sleep(millis(20))
        emit Ping()
      }
    }
    ()
  }
}

fn main() {
  work(1)
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_handler_outlives_its_block_for_one_task() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // The body goes on after the handler's block, in the memory the block had,
    // and the program repeats the whole.
    let expected: Vec<String> = (1..=20)
        .flat_map(|n| {
            [
                format!("another value on the heap, number {n}, {n}"),
                format!("handler: a value on the heap, number {n}"),
            ]
        })
        .collect();
    prints(
        "handler-one",
        r#"type Ping(..Signal)

fn main() {
  for n in 1..20 {
    all { g ->
      if n > 0 {
        let text = "a value on the heap, number {n}"
        on Ping { s -> printLine("handler: {text}") }
        g.start { ->
          sleep(millis(5))
          emit Ping()
        }
      }
      if n > 0 {
        let other = "another value on the heap, number {n}"
        let show = { a: Int -> "{other}, {a}" }
        printLine(show(n))
      }
    }
  }
}
"#,
        &expected,
        true,
    );
}

#[test]
fn a_handler_outlives_its_block_for_several_tasks() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // §11.3: "a block may emit any number of" signals, so each of the twenty
    // tasks reaches the handler twice.
    let expected: Vec<String> = (1..=20)
        .chain(101..=120)
        .map(|n| format!("{n}: a value on the heap, of length 2"))
        .collect();
    prints(
        "handler-several",
        r#"type Ping(..Signal, n: Int)

fn main() {
  all { g ->
    let text = "a value on the heap, of length"
    if 1 < 2 {
      let long = "{text} {1 + 1}"
      on Ping { s -> printLine("{s.n}: {long}") }
      for k in 1..20 {
        g.start { ->
          sleep(millis(5))
          emit Ping(n: k)
          sleep(millis(5))
          emit Ping(n: k + 100)
        }
      }
    }
    ()
  }
}
"#,
        &expected,
        true,
    );
}

#[test]
fn a_task_started_in_a_loop_reaches_the_handler_of_its_iteration() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // The block of the loop's body is entered once for each value, so a task
    // reaches the handler of the iteration that started it.
    let expected: Vec<String> = (1..=20)
        .map(|k| format!("{k}: the handler of iteration {k}, on the heap"))
        .collect();
    prints(
        "handler-loop",
        r#"type Ping(..Signal, n: Int)

fn main() {
  all { g ->
    for k in 1..20 {
      let text = "the handler of iteration {k}, on the heap"
      on Ping { s -> printLine("{s.n}: {text}") }
      g.start { ->
        sleep(millis(5))
        emit Ping(n: k)
      }
    }
  }
}
"#,
        &expected,
        true,
    );
}

#[test]
fn a_task_keeps_the_inner_handler_that_the_body_has_left() {
    // §11.3: "A signal travels up the scope tree, including across task
    // boundaries, to the nearest enclosing handler for its type", and a
    // handler covers "every task started there". "Inside a handler, `emit s`
    // passes the signal on to the next outer handler." So the task's ping
    // goes to the inner handler and from there to the outer one, its pong to
    // the outer one, and the ping of the body, after the inner block, only to
    // the outer one.
    let expected: Vec<String> = (1..=10)
        .flat_map(|n| {
            [
                format!("outer handler {n}, on the heap: ping of body"),
                format!("inner handler {n}, on the heap: ping of task"),
                format!("outer handler {n}, on the heap: ping of task"),
                format!("outer handler {n}, on the heap: pong of task"),
            ]
        })
        .collect();
    prints(
        "handler-nested",
        r#"type Ping(..Signal, by: Str)
type Pong(..Signal, by: Str)

fn main() {
  for n in 1..10 {
    let far = "outer handler {n}, on the heap"
    on Ping { s -> printLine("{far}: ping of {s.by}") }
    on Pong { s -> printLine("{far}: pong of {s.by}") }
    all { g ->
      let near = "inner handler {n}, on the heap"
      if n > 0 {
        on Ping { s ->
          printLine("{near}: ping of {s.by}")
          emit s
        }
        g.start { ->
          sleep(millis(5))
          emit Ping(by: "task")
          emit Pong(by: "task")
        }
      }
      emit Ping(by: "body")
    }
  }
}
"#,
        &expected,
        true,
    );
}

#[test]
fn a_task_started_by_a_task_keeps_the_handlers_of_ended_blocks() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // A task started by a covered task is started there too. Both blocks, and
    // the task between, have ended when the inner task emits.
    let expected: Vec<String> = (1..=10)
        .flat_map(|n| {
            [
                format!("inner handler {n}, on the heap: ping"),
                format!("outer handler {n}, on the heap: pong"),
            ]
        })
        .collect();
    prints(
        "handler-task-in-task",
        r#"type Ping(..Signal)
type Pong(..Signal)

fn main() {
  for n in 1..10 {
    all { g ->
      let far = "outer handler {n}, on the heap"
      let near = "inner handler {n}, on the heap"
      if n > 0 {
        on Pong { s -> printLine("{far}: pong") }
        if n > 0 {
          on Ping { s -> printLine("{near}: ping") }
          g.start { ->
            g.start { ->
              sleep(millis(10))
              emit Ping()
              emit Pong()
            }
          }
        }
      }
      ()
    }
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_handler_updates_a_captured_ref_for_a_task() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // §9.1: resolving a ref "always yields the latest value within the
    // lifetime of the scope", so the updates that the handler makes in the
    // tasks, 1 + 2 + … + 20, are all there after the group.
    let expected: Vec<String> = vec![format!("total 210, marks {}", "+".repeat(20))];
    prints(
        "handler-ref",
        r#"type Ping(..Signal, n: Int)

fn main() {
  ref total = 0
  ref marks = ""
  all { g ->
    if 1 < 2 {
      on Ping { s ->
        total.update { t -> t + s.n }
        marks.update { t -> "{t}+" }
      }
      for k in 1..20 {
        g.start { ->
          sleep(millis(5))
          emit Ping(n: k)
        }
      }
    }
    ()
  }
  printLine("total {total.use()}, marks {marks.use()}")
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_handler_reads_a_captured_var_for_a_task() {
    // §11.3: a signal handler "covers the rest of its block, including
    // everything called from there and every task started there."
    // §6.4.1 rule 1: "A closure may read captured `let` and `var` bindings."
    // The `var` is last written before the handler.
    let expected: Vec<String> = (1..=20)
        .map(|n| format!("handler: the second value, number {n}, on the heap"))
        .collect();
    prints(
        "handler-var",
        r#"type Ping(..Signal)

fn main() {
  for n in 1..20 {
    all { g ->
      var text = "the first value, on the heap"
      text = "the second value, number {n}, on the heap"
      if n > 0 {
        on Ping { s -> printLine("handler: {text}") }
        g.start { ->
          sleep(millis(5))
          emit Ping()
        }
      }
      ()
    }
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_value_the_handler_captures_lives_until_the_task_ends() {
    // §13.3: "When the last reference to a value goes away, the runtime runs
    // the type's `on Dispose` handler", and for an `Immediate` type "at the
    // drop" (§3.11). The handler still covers the task (§11.3), so the
    // value is there when it runs, and is disposed once before the group
    // returns: "Nothing outlives it" (§10.2.1).
    let expected: Vec<String> = (1..=10)
        .flat_map(|n| {
            [
                format!("handler: token {n}, on the heap"),
                format!("freed token {n}, on the heap"),
                format!("end {n}"),
            ]
        })
        .collect();
    prints(
        "handler-dispose",
        r#"type Ping(..Signal)

pub opaque type Token(name: Str) is Immediate on Dispose freed

fn freed(t: Token) -> () {
  printLine("freed {t.name}")
}

fn main() {
  for n in 1..10 {
    all { g ->
      if n > 0 {
        let token = Token(name: "token {n}, on the heap")
        on Ping { s -> printLine("handler: {token.name}") }
        g.start { ->
          sleep(millis(5))
          emit Ping()
        }
      }
      ()
    }
    printLine("end {n}")
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_silent_task_gives_up_the_handlers_it_inherits() {
    // §13.3: "When the last reference to a value goes away, the runtime runs
    // the type's `on Dispose` handler", and for an `Immediate` type "at the
    // drop" (§3.11). A task that never emits
    // keeps nothing past its end: "Nothing outlives it" (§10.2.1).
    let expected: Vec<String> = (1..=10)
        .flat_map(|n| [format!("freed token {n}, on the heap"), format!("end {n}")])
        .collect();
    prints(
        "handler-silent",
        r#"type Ping(..Signal)

pub opaque type Token(name: Str) is Immediate on Dispose freed

fn freed(t: Token) -> () {
  printLine("freed {t.name}")
}

fn main() {
  for n in 1..10 {
    all { g ->
      if n > 0 {
        let token = Token(name: "token {n}, on the heap")
        on Ping { s -> printLine("handler: {token.name}") }
        g.start { -> sleep(millis(5)) }
      }
      ()
    }
    printLine("end {n}")
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_cancelled_task_gives_up_the_handlers_it_inherits() {
    // §13.3: "When the last reference to a value goes away, the runtime runs
    // the type's `on Dispose` handler", and for an `Immediate` type "at the
    // drop" (§3.11). In `firstResult`, "the
    // first task to return a `T` wins, and the body and all other tasks are
    // cancelled" (§10.2.1), and cancellation "unwinds the task as a trap
    // does, running dispose handlers" (§10.4). The cancelled task never gets
    // to its `emit`.
    let expected: Vec<String> = (1..=10)
        .flat_map(|n| [format!("freed token {n}, on the heap"), format!("end {n}")])
        .collect();
    prints(
        "handler-cancelled",
        r#"type Ping(..Signal)

pub opaque type Token(name: Str) is Immediate on Dispose freed

fn freed(t: Token) -> () {
  printLine("freed {t.name}")
}

fn main() {
  for n in 1..10 {
    let won = firstResult[Int] { g ->
      if n > 0 {
        let token = Token(name: "token {n}, on the heap")
        on Ping { s -> printLine("handler: {token.name}") }
        g.start { ->
          sleep(millis(60000))
          emit Ping()
          Empty
        }
      }
      g.start { ->
        sleep(millis(5))
        n
      }
    }
    printLine("end {n}")
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_trap_of_a_task_goes_to_the_handlers_around_the_group() {
    // The counterpart for traps. §10.4: "a trap in the body or any task
    // likewise cancels everything else in the group and continues to the
    // handlers around it." §8.3.1 has no "every task started there": a trap
    // handler covers the rest of its block, "including everything called from
    // there". So the handler inside the group does not see the task's trap.
    let expected: Vec<String> = (1..=20)
        .map(|n| format!("around group {n}, on the heap: trapped"))
        .collect();
    prints(
        "handler-trap",
        r#"fn half(n: Int) -> Int {
  sleep(millis(5))
  10 / n
}

fn work(n: Int) -> Str {
  let far = "around group {n}, on the heap"
  on DivisionByZero { t -> "{far}: trapped" }
  all { g ->
    let near = "inside group {n}, on the heap"
    if n > 0 {
      on Trap { t -> printLine("{near}: trapped") }
      g.start { -> printLine("not reached: {half(n - n)}") }
    }
    ()
  }
  "no trap"
}

fn main() {
  for n in 1..20 {
    printLine(work(n))
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn a_signal_after_the_block_does_not_reach_its_handler() {
    // §11.3: a signal handler "covers the rest of its block", and a signal
    // goes "to the nearest enclosing handler for its type". What is emitted
    // after the block, by the code that left it, goes to the outer handler.
    let expected: Vec<String> = [
        "inner handler, on the heap: 1",
        "outer handler, on the heap: 2",
        "inner handler, on the heap, iteration 3: 3",
        "inner handler, on the heap, iteration 4: 4",
        "outer handler, on the heap: 5",
        "inner handler, on the heap, in the group: 6",
        "outer handler, on the heap: 7",
    ]
    .map(String::from)
    .into();
    prints(
        "handler-after-block",
        r#"type Ping(..Signal, n: Int)

fn main() {
  let far = "outer handler, on the heap"
  on Ping { s -> printLine("{far}: {s.n}") }
  let near = "inner handler, on the heap"
  if 1 < 2 {
    on Ping { s -> printLine("{near}: {s.n}") }
    emit Ping(n: 1)
  }
  emit Ping(n: 2)
  for k in 3..4 {
    on Ping { s -> printLine("{near}, iteration {k}: {s.n}") }
    emit Ping(n: k)
  }
  emit Ping(n: 5)
  all { g ->
    if 1 < 2 {
      on Ping { s -> printLine("{near}, in the group: {s.n}") }
      emit Ping(n: 6)
    }
    emit Ping(n: 7)
  }
}
"#,
        &expected,
        false,
    );
}

#[test]
fn values_of_an_inherited_handler_are_disposed_before_the_group_ends() {
    // §10.2.1: "The scope completes when the body and every started task have
    // finished. Nothing outlives it." §13.3: the handler of an `Immediate`
    // type runs "At the drop, on the thread that dropped the last reference".
    // The task holds the last reference to the signal handler (§11.3), and so
    // to the three values. Their dispose handlers suspend, and still end
    // before the group does.
    frees_before_the_end(
        "dispose-handler",
        r#"fn work(round: Str) -> () {
  all { g ->
    if 1 < 2 {
      let a = Token(round: round, name: "a")
      let b = Token(round: round, name: "b")
      let c = Token(round: round, name: "c")
      on Ping { s -> printLine("{a.name} {b.name} {c.name}") }
      g.start { -> sleep(millis(5)) }
    }
    ()
  }
  printLine("{round}: end")
}

fn main() {
  all { g ->
    noise(g)
    for n in 1..20 { work("round {n}") }
  }
}
"#,
        &rounds("round", 20),
    );
}

#[test]
fn values_of_a_tasks_closure_are_disposed_before_the_group_ends() {
    // §10.2.1: "The scope completes when the body and every started task have
    // finished. Nothing outlives it." §13.3: the handler of an `Immediate`
    // type runs "At the drop", and "A type containing an `Immediate` value is
    // `Immediate`", so the list is too. Only the task's closure holds it once
    // the block is left.
    frees_before_the_end(
        "dispose-closure",
        r#"fn work(round: Str) -> () {
  all { g ->
    if 1 < 2 {
      let held = [
        Token(round: round, name: "a"),
        Token(round: round, name: "b"),
        Token(round: round, name: "c"),
      ]
      g.start { ->
        sleep(millis(5))
        if held.count() != 3 { printLine("lost a token") }
      }
    }
    ()
  }
  printLine("{round}: end")
}

fn main() {
  all { g ->
    noise(g)
    for n in 1..20 { work("round {n}") }
  }
}
"#,
        &rounds("round", 20),
    );
}

#[test]
fn values_of_a_cancelled_task_are_disposed_before_the_group_ends() {
    // §10.2.1: in `firstResult`, "the first task to return a `T` wins, and
    // the body and all other tasks are cancelled", and "Nothing outlives" the
    // scope. §10.4: a cancellation "waits while the task is inside [...] a
    // dispose handler, and takes effect when that finishes", so the handlers
    // run to their end. §13.3: they run "At the drop".
    frees_before_the_end(
        "dispose-cancelled",
        r#"fn work(round: Str) -> () {
  let won = firstResult[Int] { g ->
    if 1 < 2 {
      let a = Token(round: round, name: "a")
      let b = Token(round: round, name: "b")
      let c = Token(round: round, name: "c")
      g.start { ->
        sleep(millis(60000))
        printLine("not reached: {a.name} {b.name} {c.name}")
        Empty
      }
    }
    g.start { ->
      sleep(millis(5))
      1
    }
  }
  printLine("{round}: end")
}

fn main() {
  all { g ->
    noise(g)
    for n in 1..20 { work("round {n}") }
  }
}
"#,
        &rounds("round", 20),
    );
}

#[test]
fn groups_side_by_side_dispose_their_own_values() {
    // §10.2.1: "The scope completes when the body and every started task have
    // finished. Nothing outlives it." That holds for each of two groups that
    // have nothing to do with each other: neither takes the values whose
    // dispose handlers the other has yet to run, nor ends before its own are
    // through (§13.3, "At the drop").
    frees_before_the_end(
        "dispose-two-groups",
        r#"fn work(round: Str) -> () {
  all { g ->
    if 1 < 2 {
      let a = Token(round: round, name: "a")
      let b = Token(round: round, name: "b")
      let c = Token(round: round, name: "c")
      on Ping { s -> printLine("{a.name} {b.name} {c.name}") }
      g.start { -> sleep(millis(2)) }
    }
    ()
  }
  printLine("{round}: end")
}

fn main() {
  all { g ->
    noise(g)
    g.start { -> for n in 1..20 { work("left {n}") } }
    g.start { -> for n in 1..20 { work("right {n}") } }
  }
}
"#,
        &[rounds("left", 20), rounds("right", 20)].concat(),
    );
}

#[test]
fn values_dropped_together_are_disposed_at_the_drop() {
    // §13.3: the handler of an `Immediate` type runs "At the drop, on the
    // thread that dropped the last reference", and "A type containing an
    // `Immediate` value is `Immediate`", so dropping the list at the end of
    // the block runs three handlers before the next statement: "Statements
    // always run in order, and their effects happen in that order" (§10.1.1).
    // `work` has no group of its own.
    frees_before_the_end(
        "dispose-block",
        r#"fn work(round: Str) -> () {
  if 1 < 2 {
    let held = [
      Token(round: round, name: "a"),
      Token(round: round, name: "b"),
      Token(round: round, name: "c"),
    ]
    if held.count() != 3 { printLine("lost a token") }
  }
  printLine("{round}: end")
}

fn main() {
  all { g ->
    noise(g)
    for n in 1..20 { work("round {n}") }
  }
}
"#,
        &rounds("round", 20),
    );
}

#[test]
fn tasks_replace_and_read_a_ref_of_a_heap_value() {
    // §9.1: a ref "gives access to the latest version of a value; resolving
    // it always yields the latest value within the lifetime of the scope".
    // §9.3: "Every access is an atomic operation". The functions end with
    // the last read of their ref, after the tasks are gone, so the read
    // holds the last reference to the ref's cell. Four times the numbers 1
    // to 25 make 1300.
    let expected: Vec<String> = (1..=20)
        .flat_map(|n| {
            [
                format!("a value on the heap, round {n}; another value, round {n}"),
                format!("100 numbers, sum 1300, round {n}"),
            ]
        })
        .collect();
    prints(
        "ref-last-read",
        r#"fn text(n: Int) -> Str {
  ref text = "the first value on the heap, round {n}"
  all { g ->
    for k in 1..4 {
      g.start { ->
        for i in 1..25 {
          text.update { t -> "a value on the heap, round {n}" }
          let seen = text.use()
          if seen != "a value on the heap, round {n}" {
            printLine("wrong: {seen}")
          }
        }
      }
    }
  }
  text.use()
}

fn numbers() -> List[Int] {
  ref numbers: List[Int] = []
  all { g ->
    for k in 1..4 {
      g.start { ->
        for i in 1..25 {
          numbers.update { l -> l.append(i) }
          let seen = numbers.use()
          if seen.count() < i { printLine("lost: {seen.count()}") }
        }
      }
    }
  }
  numbers.use()
}

fn main() {
  for n in 1..20 {
    let last = text(n)
    let other = "another value, round {n}"
    printLine("{last}; {other}")
    let list = numbers()
    printLine("{list.count()} numbers, sum {list.fold(0) { a, b -> a + b }}, round {n}")
  }
}
"#,
        &expected,
        false,
    );
}

// ---- Dispose handlers that a trap runs (plan resource-declaration, step 1, second review) ----

/// Runs `app` as `prints` does, in all four modes. Only the order of
/// neighbouring lines that start with `value ` does not count: the
/// specification does not say in which order the elements of a list are
/// disposed of. That of bindings (§13.1) is tested with `PLACES`.
fn prints_values(name: &str, app: &str, expected: &[String]) {
    let sorted = |lines: Vec<&str>| -> Vec<String> {
        let mut lines: Vec<String> = lines.into_iter().map(String::from).collect();
        for run in lines.chunk_by_mut(|a, b| a.starts_with("value ") && b.starts_with("value ")) {
            run.sort_unstable();
        }
        lines
    };
    let expected = sorted(expected.iter().map(String::as_str).collect());
    in_children(name, app, &ALL_MODES, |out, run| {
        assert_eq!(sorted(out.lines().collect()), expected, "{run}");
    });
}

/// Runs `app` as `prints_values` does, in front of it the type `Loud`, whose
/// dispose handler emits the signal `Ping` with the value's name.
fn hears(name: &str, app: &str, expected: &[String]) {
    let app = format!(
        r#"type Ping(..Signal, name: Str)

pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () {{ emit Ping(name: l.name) }}

{app}"#
    );
    prints_values(name, &app, expected);
}

#[test]
fn a_trap_disposes_under_the_handlers_of_its_block() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // Each round leaves the block at its normal end and by a trap. The handler
    // captures a value on the heap.
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| {
            let heard = format!("value {n} heard by the function, round {n}");
            [heard.clone(), "end 20".into(), heard, "trap -1".into()]
        })
        .collect();
    hears(
        "trap-signal-own",
        r#"fn work(n: Int, by: Int) -> Int {
  let text = "the function, round {n}"
  on Trap { t -> -1 }
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let a = Loud(name: "value {n}")
  let r = 100 / by
  if a.name == "" { return 0 }
  r
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 {
    printLine("end {work(n, 5)}")
    printLine("trap {work(n, 0)}")
  }
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_disposes_under_the_handlers_of_a_called_function() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // The trap leaves a called function, which has a handler and a value of its
    // own, and stops at the caller's `on Trap`.
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| {
            ["end 20", "trap -1"].into_iter().flat_map(move |end| {
                [
                    format!("value b{n} heard by the callee, round {n}"),
                    format!("value a{n} heard by the caller, round {n}"),
                    end.into(),
                ]
            })
        })
        .collect();
    hears(
        "trap-signal-called",
        r#"fn share(n: Int, by: Int) -> Int {
  let text = "the callee, round {n}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let b = Loud(name: "value b{n}")
  let r = 100 / by
  if b.name == "" { return 0 }
  r
}

fn work(n: Int, by: Int) -> Int {
  let text = "the caller, round {n}"
  on Trap { t -> -1 }
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let a = Loud(name: "value a{n}")
  let r = share(n, by)
  if a.name == "" { return 0 }
  r
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 {
    printLine("end {work(n, 5)}")
    printLine("trap {work(n, 0)}")
  }
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_disposes_under_the_handlers_of_each_nested_block() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // A handler "covers the rest of its block", so each value is heard by the
    // handler of its own block. The value of the outermost block was there
    // before the inner blocks with their handlers, and outlives them: it is
    // heard by the handler in `main`.
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| {
            ["end 1", "trap -1"].into_iter().flat_map(move |end| {
                [
                    format!("value c{n} heard by the second block, round {n}"),
                    format!("value b{n} heard by the first block, round {n}"),
                    format!("value a{n} heard by main"),
                    end.into(),
                ]
            })
        })
        .collect();
    hears(
        "trap-signal-nested",
        r#"fn work(n: Int, by: Int) -> Int {
  let text = "round {n}"
  on Trap { t -> -1 }
  let a = Loud(name: "value a{n}")
  if n > 0 {
    on Ping { s -> printLine("{s.name} heard by the first block, {text}") }
    let b = Loud(name: "value b{n}")
    if n > 0 {
      on Ping { s -> printLine("{s.name} heard by the second block, {text}") }
      let c = Loud(name: "value c{n}")
      let r = 100 / by
      if c.name == "" { printLine("{r}") }
    }
    if b.name == "" { return 0 }
  }
  if a.name == "" { return 0 }
  1
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 {
    printLine("end {work(n, 5)}")
    printLine("trap {work(n, 0)}")
  }
}
"#,
        &expected,
    );
}

#[test]
fn a_cancellation_disposes_under_the_handlers_of_the_task() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // §10.4: cancellation "unwinds the task as a trap does, running dispose
    // handlers". The first task of each round ends by itself in the first
    // group, and is cancelled by the other task's value in the second (§10.2.1).
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| {
            let heard = format!("value {n} heard by the task, round {n}");
            [
                heard.clone(),
                format!("end {n}"),
                heard,
                format!("cancelled {n}"),
            ]
        })
        .collect();
    hears(
        "cancel-signal",
        r#"fn wait(n: Int, time: Int) -> Int {
  let won = firstResult[Int] { g ->
    g.start { ->
      let text = "the task, round {n}"
      on Ping { s -> printLine("{s.name} heard by {text}") }
      let a = Loud(name: "value {n}")
      sleep(millis(time))
      if a.name == "" { printLine("lost the value") }
      Empty
    }
    g.start { ->
      sleep(millis(50))
      n
    }
  }
  if won is Int { won } else { 0 }
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 {
    printLine("end {wait(n, 1)}")
    printLine("cancelled {wait(n, 60000)}")
  }
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_disposes_under_the_handlers_of_the_task() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // §10.4: a trap in a task "continues to the handlers around" the group, so
    // it ends the task, whose own block has the signal handler.
    let expected = [
        "value 1 heard by the task, round 1",
        "end 1",
        "value 2 heard by the task, round 2",
        "end 1",
        "value 3 heard by the task, round 3",
        "end 1",
        "value 4 heard by the task, round 4",
        "trap -1",
    ]
    .map(String::from);
    hears(
        "trap-signal-task",
        r#"fn work(n: Int, by: Int) -> Int {
  on Trap { t -> -1 }
  all { g ->
    g.start { ->
      let text = "the task, round {n}"
      on Ping { s -> printLine("{s.name} heard by {text}") }
      let a = Loud(name: "value {n}")
      let r = 100 / by
      if a.name == "" { printLine("{r}") }
    }
  }
  1
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 { printLine("end {work(n, 5)}") }
  printLine("trap {work(4, 0)}")
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_in_a_signal_handler_disposes_under_its_handlers() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // Here the trap leaves a function that a signal handler called, with a
    // handler and a value of its own, and stops at the `on Trap` around the
    // `emit`.
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| {
            [
                format!("value {n} heard by inner, a value on the heap, number {n}"),
                "trap -1".into(),
            ]
        })
        .collect();
    hears(
        "trap-signal-handler",
        r#"type Note(..Signal, by: Int)

fn inner(n: Int, by: Int) -> () {
  let text = "a value on the heap, number {n}"
  on Ping { s -> printLine("{s.name} heard by inner, {text}") }
  let a = Loud(name: "value {n}")
  let r = 100 / by
  if a.name == "" { printLine("{r}") }
}

fn work(n: Int) -> Int {
  on Trap { t -> -1 }
  on Note { s -> inner(n, s.by) }
  emit Note(by: 0)
  1
}

fn main() {
  on Ping { s -> printLine("{s.name} heard by main") }
  for n in 1..3 { printLine("trap {work(n)}") }
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_in_a_dispose_handler_does_not_replace_the_trap() {
    // §13.3 rule 5: "A trap inside a dispose handler emits a trap signal (§8.3),
    // and teardown continues." §8.3.1: "Dispose handlers run for the values
    // created in it [...]; then the handler runs", and it takes the trap that it
    // covers: the division, not the index out of bounds in a dispose handler.
    // One of three values traps in its dispose handler, the first or the last
    // created, or all do; the values belong to the handler's block, or to a
    // list of a called function.
    let expected: Vec<String> = ["own", "called"]
        .into_iter()
        .flat_map(|place| {
            let round = [
                format!("value {place} a"),
                format!("value {place} b"),
                format!("value {place} c"),
                "caught".into(),
                format!("{place} -1"),
            ];
            [round.clone(), round.clone(), round].concat()
        })
        .collect();
    prints_values(
        "trap-in-dispose",
        r#"pub opaque type Item(name: Str, bad: Bool) is Immediate on Dispose dispose
fn dispose(i: Item) -> () {
  printLine("value {i.name}")
  if i.bad {
    let none: List[Int] = []
    printLine("not reached: {none[i.name.codePointCount()]}")
  }
}

fn own(a: Bool, b: Bool, c: Bool, by: Int) -> Int {
  on DivisionByZero { t ->
    printLine("caught")
    -1
  }
  let x = Item(name: "own a", bad: a)
  let y = Item(name: "own b", bad: b)
  let z = Item(name: "own c", bad: c)
  let r = 100 / by
  if x.name == "" or y.name == "" or z.name == "" { return 0 }
  r
}

fn hold(a: Bool, b: Bool, c: Bool, by: Int) -> Int {
  let l = [
    Item(name: "called a", bad: a),
    Item(name: "called b", bad: b),
    Item(name: "called c", bad: c),
  ]
  let r = 100 / by
  if l.count() == 0 { return 0 }
  r
}

fn callee(a: Bool, b: Bool, c: Bool, by: Int) -> Int {
  on DivisionByZero { t ->
    printLine("caught")
    -1
  }
  hold(a, b, c, by) + 0
}

fn around(f: () -> Int) -> Int {
  on Trap { t -> -2 }
  f() + 0
}

fn main() {
  printLine("own {around { -> own(True, False, False, 0) }}")
  printLine("own {around { -> own(False, False, True, 0) }}")
  printLine("own {around { -> own(True, True, True, 0) }}")
  printLine("called {around { -> callee(True, False, False, 0) }}")
  printLine("called {around { -> callee(False, False, True, 0) }}")
  printLine("called {around { -> callee(True, True, True, 0) }}")
}
"#,
        &expected,
    );
}

#[test]
fn values_of_a_long_list_are_disposed_at_the_drop() {
    // §13.3: the handler of an `Immediate` type runs "At the drop, on the thread
    // that dropped the last reference"; rule 2: "`List[T] for an Immediate T` is
    // `Immediate`"; rule 3: "An `Immediate` structure is never queued for
    // deferred teardown." So all handlers are through when `hold` returns, also
    // for a list above the size from which a teardown is deferred (§13.5).
    // Every 500th value prints.
    let expected: Vec<String> = (1..=3)
        .flat_map(|k| {
            let values = (1..=10).map(|i| format!("value {}", 500 * i));
            values.chain([format!("end {k}")])
        })
        .collect();
    prints_values(
        "dispose-long-list",
        r#"pub opaque type Tick(n: Int) is Immediate on Dispose tick
fn tick(t: Tick) -> () {
  if t.n % 500 == 0 { printLine("value {t.n}") }
}

fn hold(n: Int) -> () {
  var l: List[Tick] = []
  for i in 1..n { l = l.append(Tick(n: i)) }
  if l.count() != n { printLine("lost a value") }
}

fn main() {
  for k in 1..3 {
    hold(5000)
    printLine("end {k}")
  }
}
"#,
        &expected,
    );
}

#[test]
fn disposing_of_many_values_costs_the_same_for_each() {
    // §13.3: the handlers of `Immediate` values run at the drop, so the
    // program waits for them. The specification states no cost; the second
    // review of the plan asks that it is linear in the number of values. The
    // same 10,000 values go in 20 lists and in one, so the machine's speed
    // does not count: the one list may take five times as long, and takes
    // about as long if the cost is linear, but over ten times if each
    // handler costs a pass over the values behind it. Both are measured by turns
    // and the shortest time of each counts: other work on the machine only makes
    // a time longer, and would have to spoil every turn of the one list and leave
    // out one of the others. The function in each value keeps the list out of
    // deferred teardown.
    common::watchdog(WATCHDOG_SECS, "the concurrency tests hung");
    let root = common::project(
        "conc-dispose-cost",
        &[
            (
                "package.crag",
                "package demo 0.1\nruntime 0.0\nmain demo.app\n",
            ),
            (
                "app.crag",
                r#"import std.io

pub opaque type Tick(n: Int, f: () -> Int) is Immediate on Dispose tick
fn tick(t: Tick) -> () {
  if t.n == 0 { printLine("zero") }
}

fn hold(n: Int) -> () {
  var l: List[Tick] = []
  for i in 1..n { l = l.append(Tick(n: i, f: { -> i })) }
  if l.count() != n { printLine("lost a value") }
}

fn main() {
  hold(1000)
  printLine("start")
  for turn in 1..6 {
    for k in 1..20 { hold(500) }
    printLine("many")
    hold(10000)
    printLine("one")
  }
}
"#,
            ),
        ],
    );
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let mut ratios = Vec::new();
        while ratios.len() < 3 && ratios.iter().all(|&r| r >= 5.0) {
            let mut child = mode
                .command()
                .current_dir(&root)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines: Vec<(String, Instant)> = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .map(|line| (line.unwrap(), Instant::now()))
                .collect();
            assert!(child.wait().unwrap().success(), "{mode:?}");
            let texts: Vec<&str> = lines.iter().map(|(text, _)| text.as_str()).collect();
            assert_eq!(texts[0], "start", "{mode:?}");
            assert_eq!(texts[1..], ["many", "one"].repeat(6), "{mode:?}");
            let shortest = |text: &str| {
                lines
                    .windows(2)
                    .filter(|pair| pair[1].0 == text)
                    .map(|pair| (pair[1].1 - pair[0].1).as_secs_f64())
                    .fold(f64::INFINITY, f64::min)
            };
            ratios.push(shortest("one") / shortest("many"));
        }
        if ratios.iter().all(|&r| r >= 5.0) {
            wrong.push(format!("{mode:?}: {ratios:.1?}"));
        }
    }
    let _ = fs::remove_dir_all(&root);
    assert!(
        wrong.is_empty(),
        "one list takes this many times as long as twenty with as many values: {wrong:?}"
    );
}

#[test]
fn a_task_is_cancelled_after_a_trap_ended_its_group() {
    // §10.4: "A cancelled task never runs on. Cancellation takes effect at every
    // suspension point and at checks the compiler inserts in every call and
    // loop, so a task that only computes stops too." The first task had a group
    // that ended by a trap, which `caught` took, and then only computes. The
    // second task's value cancels it (§10.2.1).
    let expected = ["over".to_string()];
    prints_values(
        "cancel-after-trap",
        r#"fn caught(z: Int) -> Int {
  on Trap { t -> -1 }
  all { g -> g.start { -> printLine("{1 / z}") } }
  0
}

fn spin(n: Int) -> Int {
  var x = 0
  for i in 1..n { x = (x * 31 + i) % 1000003 }
  x
}

fn main() {
  let won = firstResult[Int] { g ->
    g.start { ->
      let c = caught(0)
      printLine("spun {spin(3000000000)} on {c}")
      Empty
    }
    g.start { ->
      sleep(millis(50))
      1
    }
  }
  printLine("over")
}
"#,
        &expected,
    );
}

// ---- What a dispose handler does to the handlers around it (plan resource-declaration, step 1, third review) ----

/// Where the values of a case live: a function `place`, called with `by`
/// 0, and the values in the order in which they are disposed of, each with
/// the block whose signal handler hears it. The values whose names start
/// with `b` have the dispose handler of the case; at least one more waits
/// behind each of them.
struct Place {
    name: &'static str,
    code: &'static str,
    heard: &'static [(&'static str, &'static str)],
    /// What `place` gives.
    result: i32,
    /// Whether each case has a program of its own: a group's trap that a
    /// handler took is raised again when the task next suspends, which is a
    /// gap of its own.
    alone: bool,
}

const PLACES: [Place; 5] = [
    Place {
        name: "function",
        code: r#"fn place(end: Str, by: Int) -> Int {
  let text = "the function, {end}"
  on Trap { t -> -1 }
  let z = Loud(name: "z", end: "returns")
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let a = Loud(name: "a", end: "returns")
  let b1 = Loud(name: "b1", end: end)
  let b2 = Loud(name: "b2", end: end)
  let c = Loud(name: "c", end: "returns")
  let r = 100 / by
  if "{z.name}{a.name}{b1.name}{b2.name}{c.name}" == "" { return 0 }
  r
}
"#,
        heard: &[
            ("c", "the function"),
            ("b2", "the function"),
            ("b1", "the function"),
            ("a", "the function"),
            ("z", "main"),
        ],
        result: -1,
        alone: false,
    },
    Place {
        name: "called",
        code: r#"fn callee(end: Str, by: Int) -> Int {
  let text = "the callee, {end}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let a1 = Loud(name: "a1", end: "returns")
  let b1 = Loud(name: "b1", end: end)
  let c1 = Loud(name: "c1", end: "returns")
  let r = 100 / by
  if "{a1.name}{b1.name}{c1.name}" == "" { return 0 }
  r
}

fn deep(n: Int, end: Str, by: Int) -> Int {
  if n == 0 { callee(end, by) } else { deep(n - 1, end, by) + 0 }
}

fn place(end: Str, by: Int) -> Int {
  let text = "the caller, {end}"
  on Trap { t -> -1 }
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let a2 = Loud(name: "a2", end: "returns")
  let b2 = Loud(name: "b2", end: end)
  let r = deep(50, end, by)
  if "{a2.name}{b2.name}" == "" { return 0 }
  r
}
"#,
        heard: &[
            ("c1", "the callee"),
            ("b1", "the callee"),
            ("a1", "the callee"),
            ("b2", "the caller"),
            ("a2", "the caller"),
        ],
        result: -1,
        alone: false,
    },
    Place {
        name: "nested",
        code: r#"fn place(end: Str, by: Int) -> Int {
  on Trap { t -> -1 }
  let z = Loud(name: "z", end: "returns")
  if by == 0 {
    let first = "the first block, {end}"
    on Ping { s -> printLine("{s.name} heard by {first}") }
    let a1 = Loud(name: "a1", end: "returns")
    let b1 = Loud(name: "b1", end: end)
    if by == 0 {
      let second = "the second block, {end}"
      on Ping { s -> printLine("{s.name} heard by {second}") }
      let a2 = Loud(name: "a2", end: "returns")
      let b2 = Loud(name: "b2", end: end)
      let r = 100 / by
      if "{a2.name}{b2.name}" == "" { printLine("{r}") }
    }
    if "{a1.name}{b1.name}" == "" { return 0 }
  }
  if z.name == "" { return 0 }
  1
}
"#,
        heard: &[
            ("b2", "the second block"),
            ("a2", "the second block"),
            ("b1", "the first block"),
            ("a1", "the first block"),
            ("z", "main"),
        ],
        result: -1,
        alone: false,
    },
    Place {
        name: "trapped-task",
        code: r#"fn place(end: Str, by: Int) -> Int {
  let around = "the caller, {end}"
  on Trap { t -> -1 }
  on Ping { s -> printLine("{s.name} heard by {around}") }
  let d = Loud(name: "d", end: "returns")
  all { g ->
    g.start { ->
      let text = "the task, {end}"
      on Ping { s -> printLine("{s.name} heard by {text}") }
      let a = Loud(name: "a", end: "returns")
      let b = Loud(name: "b", end: end)
      let c = Loud(name: "c", end: "returns")
      let r = 100 / by
      if "{a.name}{b.name}{c.name}" == "" { printLine("{r}") }
    }
  }
  if d.name == "" { return 0 }
  1
}
"#,
        heard: &[
            ("c", "the task"),
            ("b", "the task"),
            ("a", "the task"),
            ("d", "the caller"),
        ],
        result: -1,
        alone: true,
    },
    // The second task's value cancels the first (§10.2.1).
    Place {
        name: "cancelled-task",
        code: r#"fn place(end: Str, by: Int) -> Int {
  let won = firstResult[Int] { g ->
    g.start { ->
      let text = "the task, {end}"
      on Ping { s -> printLine("{s.name} heard by {text}") }
      let a = Loud(name: "a", end: "returns")
      let b = Loud(name: "b", end: end)
      let c = Loud(name: "c", end: "returns")
      sleep(millis(60000))
      if "{a.name}{b.name}{c.name}" == "" { printLine("lost a value") }
      Empty
    }
    g.start { ->
      sleep(millis(50))
      by + 7
    }
  }
  if won is Int { won } else { 0 }
}
"#,
        heard: &[("c", "the task"), ("b", "the task"), ("a", "the task")],
        result: 7,
        alone: false,
    },
];

/// How the dispose handler of a case ends, and what it prints after its
/// value was heard; `{}` stands for the value's name.
const ENDINGS: [(&str, &[&str]); 4] = [
    ("returns", &[]),
    ("traps", &[]),
    ("catches", &["{} caught -1"]),
    (
        "registers",
        &[
            "again {} heard by the dispose handler of {}",
            "inside {} heard by the dispose handler of {}",
        ],
    ),
];

/// In front of each place: the type `Loud`, whose dispose handler emits
/// `Ping` with the value's name and then ends as the value says.
const LOUD: &str = r#"type Ping(..Signal, name: Str)

pub opaque type Loud(name: Str, end: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  emit Ping(name: l.name)
  let none: List[Int] = []
  if l.end == "traps" { printLine("not reached: {none[3]}") }
  if l.end == "catches" { printLine("{l.name} caught {guarded(0)}") }
  if l.end == "registers" {
    let text = "the dispose handler of {l.name}"
    on Ping { s -> printLine("{s.name} heard by {text}") }
    let inside = Loud(name: "inside {l.name}", end: "returns")
    emit Ping(name: "again {l.name}")
    printLine("not reached: {none[3]} {inside.name}")
  }
}

fn divide(by: Int) -> Int { 100 / by }

fn guarded(by: Int) -> Int {
  on Trap { t -> -1 }
  divide(by) + 0
}
"#;

#[test]
fn a_dispose_handler_leaves_the_handlers_to_the_values_behind_it() {
    // §11.3: a signal handler "stays active until every value created under it is
    // gone, however the block is left: a dispose handler (§13.3) that runs because
    // of a trap or a cancellation is heard by the same handlers as at the block's
    // normal end."
    // §13.3 rule 5: "A trap inside a dispose handler emits a trap signal (§8.3),
    // and teardown continues."
    // §13.1: "The bindings of a scope let go of their values in reverse order of
    // creation, at the scope's normal end as after a trap or a cancellation. A
    // signal or trap handler of the scope ends at its place in that order
    // (§11.3)."
    // So however the dispose handler of one value ends, those behind it are
    // disposed of, each heard by the handler of its own block, and the original
    // trap (§8.3.1) or cancellation (§10.4) decides the result.
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = PLACES
            .iter()
            .map(|place| scope.spawn(move || wrong_cases(place)))
            .collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The cases of a place, one for each of `ENDINGS`, that go wrong, in all
/// four modes.
fn wrong_cases(place: &Place) -> Vec<String> {
    let cases = if place.alone { 1 } else { ENDINGS.len() };
    let programs = ENDINGS.chunks(cases);
    programs.flat_map(|e| wrong_endings(place, e)).collect()
}

/// As `wrong_cases`, for the `endings` that share a program.
fn wrong_endings(place: &Place, endings: &[(&str, &[&str])]) -> Vec<String> {
    let mut app = format!("{LOUD}\n{}\nfn main() {{\n", place.code);
    app += "  on Ping { s -> printLine(\"{s.name} heard by main\") }\n";
    for (end, _) in endings {
        app += &format!("  printLine(\"case {end}\")\n");
        app += &format!("  printLine(\"result {{place(\"{end}\", 0)}}\")\n");
    }
    app += "}\n";
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let (out, _) = match child(&format!("matrix-{}", place.name), &app, mode) {
            Ok(printed) => printed,
            Err(message) => {
                wrong.push(message);
                continue;
            }
        };
        let mut found = out.split("case ").skip(1);
        for (end, prints) in endings {
            let mut expected = vec![end.to_string()];
            for (value, by) in place.heard {
                expected.push(match *by {
                    "main" => format!("{value} heard by main"),
                    by => format!("{value} heard by {by}, {end}"),
                });
                if value.starts_with('b') {
                    expected.extend(prints.iter().map(|line| line.replace("{}", value)));
                }
            }
            expected.push(format!("result {}", place.result));
            let found: Vec<&str> = found.next().unwrap_or("").lines().collect();
            if found != expected {
                wrong.push(format!(
                    "{}, {end} ({mode:?})\n  expected {expected:?}\n  found    {found:?}",
                    place.name
                ));
            }
        }
    }
    wrong
}

#[test]
fn a_handler_keeps_what_it_captured_until_a_trap_has_left_its_block() {
    // §11.3: a signal handler "covers the rest of its block, including everything
    // called from there [...]. It stays active until every value created under it
    // is gone, however the block is left". §13.1: "a binding holds its reference
    // until the end of its scope".
    // The code that emits the signal always traps after it, so an optimizer that
    // copies it into the handler's function sees that nothing there needs the
    // handler any more. The texts of the signal and of the handlers are equally
    // long but differ, so that a text whose memory was freed and used again shows.
    let mut expected = Vec::new();
    for n in 1..=3 {
        let signal = format!("the signal's next text, number {n}");
        let own = format!("the handler's own text, number {n}");
        let second = format!("the second one's words, number {n}");
        for variant in ["function", "closure", "caller", "several", "blocks"] {
            expected.push(format!("{signal} heard by {own}"));
            if variant == "several" || variant == "blocks" {
                expected.push(format!("{signal} heard by {second}"));
            }
            expected.push(format!("{variant} -1"));
        }
    }
    prints_values(
        "trap-inlined",
        r#"type Ping(..Signal, name: Str)
type Pong(..Signal, name: Str)

fn check(n: Int) -> Int {
  if n > 0 {
    emit Ping(name: "the signal's next text, number {n}")
    ???
  }
  n
}

fn checkBoth(n: Int) -> Int {
  if n > 0 {
    emit Ping(name: "the signal's next text, number {n}")
    emit Pong(name: "the signal's next text, number {n}")
    ???
  }
  n
}

fn inFunction(n: Int) -> Int {
  let text = "the handler's own text, number {n}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  check(n) + 1
}

fn inClosure(n: Int) -> Int {
  let text = "the handler's own text, number {n}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  let f: (Int) -> Int = { k ->
    if k > 0 {
      emit Ping(name: "the signal's next text, number {k}")
      ???
    }
    k
  }
  f(n) + 1
}

fn between(n: Int) -> Int { check(n) + 1 }

fn inCaller(n: Int) -> Int {
  let text = "the handler's own text, number {n}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  between(n) + 1
}

fn several(n: Int) -> Int {
  let text = "the handler's own text, number {n}"
  let words = "the second one's words, number {n}"
  on Ping { s -> printLine("{s.name} heard by {text}") }
  on Pong { s -> printLine("{s.name} heard by {words}") }
  checkBoth(n) + 1
}

fn blocks(n: Int) -> Int {
  let words = "the second one's words, number {n}"
  on Pong { s -> printLine("{s.name} heard by {words}") }
  if n > 0 {
    let text = "the handler's own text, number {n}"
    on Ping { s -> printLine("{s.name} heard by {text}") }
    printLine("not reached: {checkBoth(n) + 1}")
  }
  n
}

fn caught(f: (Int) -> Int, n: Int) -> Int {
  on Trap { t -> -1 }
  f(n) + 0
}

fn main() {
  for n in 1..3 {
    printLine("function {caught(inFunction, n)}")
    printLine("closure {caught(inClosure, n)}")
    printLine("caller {caught(inCaller, n)}")
    printLine("several {caught(several, n)}")
    printLine("blocks {caught(blocks, n)}")
  }
}
"#,
        &expected,
    );
}

// ---- What a function's entry gives up (plan resource-declaration, step 1, fourth review) ----

/// The kinds of parameters whose values a function takes over, each as the
/// letters `parameter` knows.
const PARAMETERS: [(&str, &str); 9] = [
    ("boxed", "b"),
    ("flat", "h"),
    ("union", "u"),
    ("recordUnion", "r"),
    ("closure", "f"),
    ("boxedAfterNumbers", "pb"),
    ("boxedAfterFlat", "hb"),
    ("boxedAfterUnion", "ub"),
    ("boxedAfterClosure", "fb"),
];

/// A kind of parameter: its type, a value of it that holds the `Loud` of
/// the name, and an `Int` of the parameter `p`. `p` has two numbers and
/// nothing with a dispose handler.
fn parameter(kind: char, p: &str, name: &str) -> (&'static str, String, String) {
    let loud = format!("Loud(name: \"{name}\")");
    match kind {
        'b' => ("Loud", loud, format!("{p}.name.byteCount()")),
        'h' => (
            "Held",
            format!("Held(n: n, d: {loud})"),
            format!("{p}.d.name.byteCount()"),
        ),
        'u' => (
            "Loud | Int",
            format!("if n > 100 {{ n }} else {{ {loud} }}"),
            format!("(if {p} is Int {{ {p} }} else {{ {p}.name.byteCount() }})"),
        ),
        'r' => (
            "Held | Int",
            format!("if n > 100 {{ n }} else {{ Held(n: n, d: {loud}) }}"),
            format!("(if {p} is Int {{ {p} }} else {{ {p}.d.name.byteCount() }})"),
        ),
        'f' => ("(Int) -> Int", format!("counts({loud})"), format!("{p}(n)")),
        'p' => ("Point", "Point(x: n, y: n)".into(), format!("{p}.y")),
        _ => unreachable!("no parameter of kind {kind}"),
    }
}

/// How a function is stopped where it is entered.
#[derive(Clone, Copy, PartialEq)]
enum Entered {
    /// The stack has no room for it.
    Full,
    /// Its task was cancelled while a dispose handler ran.
    Cancelled,
}

/// A function that takes over values of `kinds`, called `name`, and one
/// that makes them and calls it. With `large`, its frame takes more than the
/// 512 bytes that a function may use before it asks for room. The numbers in
/// it also keep it from being copied into its caller.
fn entered(name: &str, kinds: &str, large: bool, how: Entered) -> String {
    let numbers = if large { 90 } else { 1 };
    let mut params = String::new();
    let mut args = String::new();
    let mut made = String::new();
    let mut sum = String::from("r");
    for (i, kind) in kinds.chars().enumerate() {
        let (ty, value, number) = parameter(kind, &format!("p{i}"), &format!("{name} {i}"));
        params += &format!("p{i}: {ty}, ");
        args += &format!("p{i}, ");
        made += &format!("  let p{i}: {ty} = {value}\n");
        sum += &format!(" + {number}");
    }
    let mut lets = String::new();
    for k in 0..numbers {
        lets += &format!("  let a{k} = n * {} + 1\n", k + 2);
        sum += &format!(" + a{k}");
    }
    let (rest, before) = match how {
        Entered::Full => (format!("{name}({args}n + 1)"), "n"),
        Entered::Cancelled => (
            format!("if n > 0 {{ {name}({args}n - 1) }} else {{ reached(\"{name}\") }}"),
            "wait(n)",
        ),
    };
    format!(
        r#"
fn {name}({params}n: Int) -> Int {{
{lets}  let r = {rest}
  {sum}
}}

fn enter_{name}(n: Int) -> Int {{
{made}  let m = {before}
  {name}({args}m) + 0
}}
"#
    )
    .replace("enter_", "enter")
}

/// In front of the functions of `entered`.
const ENTERED: &str = r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("disposed {l.name}") }

type Point(x: Int, y: Int)
type Held(n: Int, d: Loud)

fn counts(l: Loud) -> (Int) -> Int { { k -> k + l.name.byteCount() } }
"#;

/// What the values of `kinds` print when they are disposed of.
fn disposed(name: &str, kinds: &str) -> Vec<String> {
    let values = kinds.chars().enumerate().filter(|(_, kind)| *kind != 'p');
    values
        .map(|(i, _)| format!("disposed {name} {i}"))
        .collect()
}

#[test]
fn a_function_entered_after_a_cancellation_disposes_of_its_parameters() {
    // §10.4: "A cancelled task never runs on. Cancellation takes effect at every
    // suspension point and at checks the compiler inserts in every call and
    // loop [...]. It waits while the task is inside [...] a dispose handler, and
    // takes effect when that finishes." "Cancellation unwinds the task as a trap
    // does, running dispose handlers".
    // §13.3: "When the last reference to a value goes away, the runtime runs the
    // type's `on Dispose` handler".
    // So a function that is called next is not run, and what was passed to it is
    // disposed of once, whatever its parameters are and however large its frame.
    let mut app = String::from(ENTERED);
    app += r#"
pub opaque type Slow(n: Int) is Immediate on Dispose slow

fn slow(s: Slow) -> () { sleep(millis(400)) }

fn wait(n: Int) -> Int {
  let s = Slow(n: n)
  s.n
}

fn reached(name: Str) -> Int {
  printLine("not reached: {name}")
  1
}

fn cancelled(f: (Int) -> Int) -> Int {
  let won = firstResult[Int] { g ->
    g.start { ->
      printLine("not reached: {f(1)}")
      Empty
    }
    g.start { ->
      sleep(millis(100))
      7
    }
  }
  if won is Int { won } else { 0 }
}
"#;
    let mut tasks = String::new();
    let mut expected = Vec::new();
    for (kind, kinds) in PARAMETERS {
        for (size, large) in [("Small", false), ("Large", true)] {
            let name = format!("{kind}{size}");
            app += &entered(&name, kinds, large, Entered::Cancelled);
            tasks +=
                &format!("    g.start {{ -> printLine(\"{name} {{cancelled(enter{name})}}\") }}\n");
            expected.extend(disposed(&name, kinds));
            expected.push(format!("{name} 7"));
        }
    }
    app += &format!("\nfn main() {{\n  all {{ g ->\n{tasks}  }}\n}}\n");
    in_children("entered-cancelled", &app, &ALL_MODES, |out, run| {
        same_lines(out, &expected, run);
    });
}

#[test]
fn a_function_without_room_on_the_stack_disposes_of_its_parameters() {
    // §8.3.1: "When a covered trap occurs, unwinding stops at the handler's
    // block. Dispose handlers run for the values created in it [...]; then the
    // handler runs." §13.3 as above.
    // A function calls itself until the stack is full, and passes its values on.
    // Without `CRAG_TORTURE`, which checks the whole stack again and again.
    let mut app = String::from(ENTERED);
    app += "\nfn guarded(f: (Int) -> Int) -> Int {\n  on Trap { t -> -1 }\n  f(0) + 0\n}\n";
    let mut calls = String::new();
    let mut expected = Vec::new();
    for (name, kinds, large) in [
        ("numbersLarge", "pb", true),
        ("flatLarge", "hb", true),
        ("unionLarge", "ub", true),
        ("numbersSmall", "pb", false),
    ] {
        app += &entered(name, kinds, large, Entered::Full);
        calls += &format!("  printLine(\"{name} {{guarded(enter{name})}}\")\n");
        expected.extend(disposed(name, kinds));
        expected.push(format!("{name} -1"));
    }
    app += &format!("\nfn main() {{\n{calls}}}\n");
    let modes = [ALL_MODES[1], ALL_MODES[3]];
    in_children("entered-full", &app, &modes, |out, run| {
        same_lines(out, &expected, run);
    });
}

/// Asserts that `out` has the `expected` lines, in any order: only those
/// that differ are shown.
fn same_lines(out: &str, expected: &[String], run: &str) {
    let mut missing: Vec<&str> = expected.iter().map(String::as_str).collect();
    let mut more = Vec::new();
    for line in out.lines() {
        match missing.iter().position(|m| *m == line) {
            Some(at) => drop(missing.swap_remove(at)),
            None => more.push(line),
        }
    }
    missing.sort_unstable();
    assert!(
        missing.is_empty() && more.is_empty(),
        "missing: {missing:#?}\nnot expected: {more:#?}\n{run}"
    );
}

// ---- Two reads of one value with a trap between them (plan resource-declaration, step 1, fourth review) ----

/// Functions that read two parts of a value `v` that dies there, with what
/// may trap, `$trap`, between the two reads. `p`, `t` and `xs` belong to the
/// caller, `own` is the function's. The third text is what the function
/// gives when nothing traps there, `$m` being the text of `$trap`.
const READS: [(&str, &str, &str); 9] = [
    (
        "split",
        "let v = Two(a: p, b: \"{t} {own.name}\")\n  joined(v.a, $trap, v.b)",
        "$p$m$t $own",
    ),
    (
        "splitInSteps",
        "let v = Two(a: p, b: \"{t} {own.name}\")\n  let a = v.a\n  let m = $trap\n  let b = v.b\n  joined(a, m, b)",
        "$p$m$t $own",
    ),
    (
        "boxed",
        "let v = Wide(a: p, b: t, c: own, xs: xs)\n  joined(v.a, $trap, v.b)",
        "$p$m$t",
    ),
    (
        "nested",
        "let v = (t: Two(a: p, b: t), u: Two(a: own, b: t))\n  joined(v.t.a, $trap, v.u.b)",
        "$p$m$t",
    ),
    (
        "unionField",
        "let v = Half(l: p, b: \"{t} {own.name}\")\n  joined(v.l, $trap, v.b)",
        "$p$m$t $own",
    ),
    (
        "listField",
        "let v = Parts(items: xs, b: \"{t} {own.name}\")\n  joined(v.items, $trap, v.b)",
        "1$m$t $own",
    ),
    (
        "elements",
        "let v = [p, own]\n  joined(v[0], $trap, v[1].name)",
        "$p$m$own",
    ),
    (
        "bound",
        "let v = orGone(Two(a: p, b: \"{t} {own.name}\"), by)\n  case v {\n    Two(a:, b:) -> joined(a, $trap, b)\n    Gone -> \"gone\"\n  }",
        "$p$m$t $own",
    ),
    (
        "updated",
        "let v = Wide(a: p, b: t, c: own, xs: xs)\n  let w = Wide(..v, b: latter($trap, v.b))\n  joined(w.a, w.b, w.c.name)",
        "$p$t$own",
    ),
];

/// The types and functions that the code of `READS` names.
const READING: &str = r#"type Ping(..Signal, name: Str)

pub opaque type Loud(name: Str, traps: Bool) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  printLine("disposed {l.name}")
  let none: List[Int] = []
  if l.traps { printLine("not reached: {none[3]}") }
}

type Gone
type Two(a: Loud, b: Str)
type Half(l: Loud | Gone, b: Str)
type Parts(items: List[Int] | Gone, b: Str)
type Wide(a: Loud, b: Str, c: Loud, xs: List[Int])

fn joined(l: Loud | Gone, m: Str, b: Str) -> Str {
  if l is Gone { m } else { "{l.name}{m}{b}" }
}

fn joined(l: Loud, m: Str, b: Str) -> Str { "{l.name}{m}{b}" }

fn joined(items: List[Int] | Gone, m: Str, b: Str) -> Str {
  if items is Gone { m } else { "{items[0]}{m}{b}" }
}

fn latter(a: Str, b: Str) -> Str { if a == "" { a } else { b } }

fn orGone(t: Two, by: Int) -> Two | Gone { if by > 0 { Gone } else { t } }

fn number(n: Int) -> Str { "{n}" }

fn named(name: Str, traps: Bool) -> Str {
  let l = Loud(name: name, traps: traps)
  l.name
}
"#;

/// What traps between the reads. The first only calls a function that drops a value
/// at its end, whose dispose handler traps.
const BETWEEN: [(&str, &str); 4] = [
    ("Dispose", "named(\"x of $name\", by == 0)"),
    ("Call", "number(check(by))"),
    ("Signal", "rung(by)"),
    ("Divide", "number(100 / by)"),
];

#[test]
fn a_trap_between_two_reads_of_a_value_gives_up_each_reference_once() {
    // §13.3: "When the last reference to a value goes away, the runtime runs the
    // type's `on Dispose` handler", and rule 4: "A trap unwinding to its handler
    // (§8.3.1) still runs the `Immediate` handlers of the values it drops."
    // §13.1: "a binding holds its reference until the end of its scope".
    // So the function's own values are disposed of once, and those of the caller
    // are as they were, also when an optimizer lets the first part read take over
    // the reference that the value still holds.
    //
    // Where a dispose handler traps, "the code that dropped the value goes on as
    // if the handler had ended, and no trap handler around the drop takes the
    // trap" (§13.3 rule 5), so the function gives what it read.
    let mut app = String::from(READING);
    app += r#"
fn check(n: Int) -> Int { if n == 0 { ??? } else { n } }

fn rung(by: Int) -> Str {
  on Ping { s -> printLine("not reached: {s.name} {100 / by}") }
  emit Ping(name: "ping")
  "rung"
}

fn guarded(
  f: (Loud, Str, List[Int], Int) -> Str,
  p: Loud,
  t: Str,
  xs: List[Int],
  by: Int,
) -> Str {
  on Trap { trap -> "trapped" }
  "gave {f(p, t, xs, by)}"
}

fn place(name: Str, f: (Loud, Str, List[Int], Int) -> Str, by: Int) -> () {
  let p = Loud(name: "the value of {name}", traps: False)
  let t = "the text of {name}"
  let xs = [by + 1, by + 2, by + 3]
  let gave = guarded(f, p, t, xs, by)
  // They take the memory of what was freed too early.
  let us = "not a text of {name}"
  let ys = [by + 1001, by + 1002, by + 1003]
  printLine("{name} {gave}")
  if us.byteCount() + ys[0] == 0 { printLine("not reached") }
  printLine("{p.name}, {t}, {xs[0]} {xs[1]} {xs[2]}")
}
"#;
    let mut calls = String::new();
    let mut expected = Vec::new();
    for (shape, code, text) in READS {
        for (between, trap) in BETWEEN {
            let name = format!("{shape}{between}");
            let disposes = between == "Dispose";
            let trap = trap.replace("$name", &name);
            app += &format!(
                "\nfn {name}(p: Loud, t: Str, xs: List[Int], by: Int) -> Str {{\n  \
                 let own = Loud(name: \"own of {name}\", traps: by > 0)\n  {}\n}}\n",
                code.replace("$trap", &trap)
            );
            calls += &format!("  place(\"{name}\", {name}, 0)\n");
            match disposes {
                true => {
                    let text = text
                        .replace("$p", &format!("the value of {name}"))
                        .replace("$m", &format!("x of {name}"))
                        .replace("$t", &format!("the text of {name}"))
                        .replace("$own", &format!("own of {name}"));
                    expected.push(format!("{name} gave {text}"));
                    expected.push(format!("disposed x of {name}"));
                }
                false => expected.push(format!("{name} trapped")),
            }
            expected.push(format!("disposed own of {name}"));
            expected.push(format!("disposed the value of {name}"));
            expected.push(format!("the value of {name}, the text of {name}, 1 2 3"));
        }
    }
    app += &format!("\nfn main() {{\n{calls}}}\n");
    in_children("two-reads", &app, &ALL_MODES, |out, run| {
        same_lines(out, &expected, run);
    });
}

#[test]
fn a_trap_in_a_dispose_handler_runs_no_handler_of_its_block() {
    // §13.3 rule 5: "The code that dropped the value goes on as if the handler had
    // ended, and no trap handler around the drop takes the trap (§8.3.1)." That
    // is so for the trap handler of the value's own block and for one further out.
    let expected = ["disposed x", "gave 1"].map(String::from);
    prints_values(
        "dispose-trap-block",
        r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  printLine("disposed {l.name}")
  let none: List[Int] = []
  printLine("not reached: {none[3]}")
}

fn block(by: Int) -> Int {
  if by == 0 {
    on Trap { t -> printLine("the block's handler") }
    let x = Loud(name: "x")
    if x.name == "" { return 0 }
  }
  1
}

fn guarded(f: (Int) -> Int) -> Int {
  on Trap { t -> -1 }
  f(0) + 0
}

fn main() {
  printLine("gave {guarded(block)}")
}
"#,
        &expected,
    );
}

#[test]
fn a_trap_of_an_inlined_function_leaves_what_the_caller_holds() {
    // §8.3.1, §13.1 and §13.3 as above, where the function is small enough to be
    // copied into the one with the trap handler. The trap in the dispose handler
    // of `x` reaches neither: "The code that dropped the value goes on as if the
    // handler had ended" (§13.3 rule 5). `main` holds `shared` "until the end of its
    // binding's scope" (§13.1), past its last use.
    let mut expected: Vec<String> = Vec::new();
    for n in 1..=3 {
        expected.push(format!("dispose x {n}"));
        expected.push(format!("result {n} 1"));
    }
    expected.push("still here: shared".into());
    expected.push("dispose shared".into());
    in_children(
        "kept-inlined",
        r#"pub opaque type Loud(name: Str, traps: Bool) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  printLine("dispose {l.name}")
  let none: List[Int] = []
  if l.traps { printLine("not reached: {none[3]}") }
}

type Two(a: Loud, b: Str)

fn work(shared: Loud, n: Int) -> Int {
  let p = Two(a: shared, b: "the second text, number {n}")
  let x = Loud(name: "x {n}", traps: True)
  let a = p.a
  let s = x.name
  let b = p.b
  if "{a.name}{s}{b}" == "" { return 0 }
  1
}

fn guarded(shared: Loud, n: Int) -> Int {
  on Trap { t -> -1 }
  work(shared, n) + 0
}

fn main() {
  let shared = Loud(name: "shared", traps: False)
  for n in 1..3 { printLine("result {n} {guarded(shared, n)}") }
  printLine("still here: {shared.name}")
}
"#,
        &ALL_MODES,
        |out, run| assert_eq!(out.lines().collect::<Vec<_>>(), expected, "{run}"),
    );
}

// ---- A trap in a dispose handler ends only the handler (ruling 46) ----

/// The types of the cases below: `$T`, whose dispose handler ends as the
/// value says, `Shell`, which holds one and has a handler of its own that
/// traps, and `Quiet`, whose handler only traps. `$Marker` says when the
/// handlers run.
const ENDING: &str = r#"pub opaque type $T(name: Str, end: Str) is $Marker on Dispose dispose

fn dispose(l: $T) -> () {
  printLine("disposed {l.name}")
  if l.end == "traps" { printLine("lost {100 / zero(l.name)}") }
  if l.end == "calls" { printLine("lost {deep(2, l.name)}") }
  if l.end == "catches" {
    if l.name != "" {
      on Trap { t -> printLine("{l.name} caught it") }
      printLine("lost {100 / zero(l.name)}")
    }
    printLine("{l.name} goes on")
  }
  if l.end == "nests" {
    let held = $T(name: "held by {l.name}", end: "returns")
    if l.name != "" {
      let inner = $T(name: "inside {l.name}", end: "traps")
      if inner.name == "" { printLine("lost a name") }
    }
    printLine("{l.name} goes on")
    printLine("lost {100 / zero(held.name)}")
  }
}

fn zero(s: Str) -> Int { s.byteCount() - s.byteCount() }

fn deep(n: Int, name: Str) -> Int {
  let own = $T(name: "{name} at {n}", end: "returns")
  let r = if n == 0 { 100 / zero(name) } else { deep(n - 1, name) }
  r + own.name.byteCount()
}

pub opaque type Shell(name: Str, held: $T) is $Marker on Dispose crack

fn crack(s: Shell) -> () {
  printLine("disposed {s.name}")
  printLine("lost {100 / zero(s.name)}")
}

pub opaque type Quiet(n: Int) is $Marker on Dispose quiet

fn quiet(q: Quiet) -> () { if q.n == 0 { ??? } }

type Three(a: $T, b: $T, c: $T)

fn guarded(f: (Int) -> Int) -> Int {
  on Trap { t -> -1 }
  f(1) + 0
}
"#;

/// A function of this name from `Int`, called with 1, with what it needs,
/// and the lines that it prints.
type Ended = (&'static str, &'static str, &'static [&'static str]);

/// Where the last reference goes away in code that goes on. The order of
/// neighbours whose names start with `part` is not compared: that of the parts
/// of one value is not fixed (§13.1), and that of bindings (rulings 35 and 36)
/// is not the subject here.
const DROPS: [Ended; 17] = [
    (
        "block",
        r#"fn block(k: Int) -> Int {
  on Trap { t -> -2 }
  if k > 0 {
    let x = $T(name: "x", end: "traps")
    if x.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &["disposed x", "after the block", "gave 7"],
    ),
    (
        "function",
        r#"fn text(k: Int) -> Str {
  let x = $T(name: "x", end: "traps")
  "the text of {x.name}, number {k}"
}

fn function(k: Int) -> Int {
  let s = text(k)
  printLine(s)
  s.byteCount()
}"#,
        &["disposed x", "the text of x, number 1", "gave 23"],
    ),
    (
        "returned",
        r#"fn early(k: Int) -> Str {
  let x = $T(name: "part x", end: "traps")
  if k > 0 {
    let y = $T(name: "part y", end: "traps")
    return "early, {x.name}, {y.name}"
  }
  "late"
}

fn returned(k: Int) -> Int {
  printLine(early(k))
  7
}"#,
        &[
            "disposed part x",
            "disposed part y",
            "early, part x, part y",
            "gave 7",
        ],
    ),
    (
        "turns",
        r#"fn turns(k: Int) -> Int {
  var sum = 0
  for i in 1..3 {
    let x = $T(name: "x{i}", end: "traps")
    if x.name != "" { sum = sum + i }
  }
  printLine("after the loop")
  sum
}"#,
        &[
            "disposed x1",
            "disposed x2",
            "disposed x3",
            "after the loop",
            "gave 6",
        ],
    ),
    (
        "several",
        r#"fn several(k: Int) -> Int {
  if k > 0 {
    let a = $T(name: "part a", end: "returns")
    let b = $T(name: "part b", end: "traps")
    let c = $T(name: "part c", end: "traps")
    let d = $T(name: "part d", end: "returns")
    if "{a.name}{b.name}{c.name}{d.name}" == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed part a",
            "disposed part b",
            "disposed part c",
            "disposed part d",
            "after the block",
            "gave 7",
        ],
    ),
    (
        "overwritten",
        r#"fn overwritten(k: Int) -> Int {
  ref r = $T(name: "part one", end: "traps")
  r.update { old -> if old.name == "" { old } else { $T(name: "part two", end: "traps") } }
  let n = r.use { x -> x.name.byteCount() }
  if k > 0 {
    let old = r.swap($T(name: "part three", end: "traps"))
    if old.name != "part two" { return 0 }
  }
  r.use { x -> x.name.byteCount() } * 100 + n
}"#,
        &[
            "disposed part one",
            "disposed part two",
            "disposed part three",
            "gave 1008",
        ],
    ),
    (
        "assigned",
        r#"fn assigned(k: Int) -> Int {
  var v = $T(name: "part one", end: "traps")
  if k > 0 { v = $T(name: "part two", end: "traps") }
  v = $T(name: "part three", end: "traps")
  v.name.byteCount()
}"#,
        &[
            "disposed part one",
            "disposed part two",
            "disposed part three",
            "gave 10",
        ],
    ),
    (
        "listed",
        r#"fn listed(k: Int) -> Int {
  if k > 0 {
    let l = [
      $T(name: "part a", end: "returns"),
      $T(name: "part b", end: "traps"),
      $T(name: "part c", end: "returns"),
      $T(name: "part d", end: "traps"),
      $T(name: "part e", end: "returns"),
    ]
    if l.count() == 0 { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed part a",
            "disposed part b",
            "disposed part c",
            "disposed part d",
            "disposed part e",
            "after the block",
            "gave 7",
        ],
    ),
    (
        "recorded",
        r#"fn recorded(k: Int) -> Int {
  if k > 0 {
    let t = Three(
      a: $T(name: "part a", end: "traps"),
      b: $T(name: "part b", end: "returns"),
      c: $T(name: "part c", end: "traps"),
    )
    if t.b.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed part a",
            "disposed part b",
            "disposed part c",
            "after the block",
            "gave 7",
        ],
    ),
    (
        "mapped",
        r#"fn mapped(k: Int) -> Int {
  if k > 0 {
    let m = [
      "a": $T(name: "part a", end: "returns"),
      "b": $T(name: "part b", end: "traps"),
      "c": $T(name: "part c", end: "returns"),
    ]
    if m.count() == 0 { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed part a",
            "disposed part b",
            "disposed part c",
            "after the block",
            "gave 7",
        ],
    ),
    // "What the value held is still given up" (ruling 46).
    (
        "held",
        r#"fn held(k: Int) -> Int {
  if k > 0 {
    let s = Shell(name: "part shell", held: $T(name: "part inner", end: "traps"))
    if s.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed part shell",
            "disposed part inner",
            "after the block",
            "gave 7",
        ],
    ),
    (
        "calls",
        r#"fn calls(k: Int) -> Int {
  if k > 0 {
    let x = $T(name: "x", end: "calls")
    if x.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed x",
            "disposed x at 0",
            "disposed x at 1",
            "disposed x at 2",
            "after the block",
            "gave 7",
        ],
    ),
    // The handler goes on after the drop of `inside x`, whose handler traps.
    (
        "nests",
        r#"fn nests(k: Int) -> Int {
  if k > 0 {
    let x = $T(name: "x", end: "nests")
    if x.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed x",
            "disposed inside x",
            "x goes on",
            "disposed held by x",
            "after the block",
            "gave 7",
        ],
    ),
    // The `on Trap` inside the handler covers the trap (§8.3.1).
    (
        "catches",
        r#"fn catches(k: Int) -> Int {
  if k > 0 {
    let x = $T(name: "x", end: "catches")
    if x.name == "" { return 0 }
  }
  printLine("after the block")
  7
}"#,
        &[
            "disposed x",
            "x caught it",
            "x goes on",
            "after the block",
            "gave 7",
        ],
    ),
    (
        "task",
        r#"fn task(k: Int) -> Int {
  all { g ->
    g.start { ->
      if k > 0 {
        let x = $T(name: "x", end: "traps")
        if x.name == "" { printLine("lost a name") }
      }
      printLine("the task goes on")
      let y = $T(name: "y", end: "traps")
      if y.name == "" { printLine("lost a name") }
    }
  }
  printLine("after the group")
  7
}"#,
        &[
            "disposed x",
            "the task goes on",
            "disposed y",
            "after the group",
            "gave 7",
        ],
    ),
    // No trap leaves the first task, so nothing cancels the second (§10.4).
    (
        "beside",
        r#"fn beside(k: Int) -> Int {
  ref done = 0
  all { g ->
    g.start { ->
      if k > 0 {
        let x = $T(name: "x", end: "traps")
        if x.name == "" { printLine("lost a name") }
      }
      done.update { n -> n + 1 }
    }
    g.start { ->
      for i in 1..5000 { if done.use() == 0 { sleep(millis(1)) } }
      printLine("the other task goes on")
    }
  }
  7
}"#,
        &["disposed x", "the other task goes on", "gave 7"],
    ),
    // "A trap aborts it" (§9.5.1), but none reaches the `atomic` block or the
    // update closure: the handlers of what they drop run after them (§9.5).
    (
        "atomically",
        r#"fn atomically(k: Int) -> Int {
  ref n = 0
  let r = atomic {
    n.update { v -> v + 1 }
    if k > 0 {
      let q = Quiet(n: 0)
      if q.n == 1 { n.update { v -> v + 100 } }
    }
    n.update { v -> v + 1 }
    5
  }
  n.update { v ->
    if k > 0 {
      let q = Quiet(n: 0)
      if q.n == 1 { ??? }
    }
    v + 40
  }
  printLine("committed {n.use()}")
  r
}"#,
        &["committed 42", "gave 5"],
    ),
];

/// The program that runs the cases one after the other, with the type
/// `name` marked `marker` for `$T`.
fn ended_program(cases: &[Ended], name: &str, marker: &str) -> String {
    let mut app = String::from(ENDING);
    let mut calls = String::new();
    for (case, code, _) in cases {
        app += &format!("\n{code}\n");
        calls +=
            &format!("  printLine(\"case {case}\")\n  printLine(\"gave {{guarded({case})}}\")\n");
    }
    app += &format!("\nfn main() {{\n{calls}  sleep(millis(20))\n}}\n");
    app.replace("$T", name).replace("$Marker", marker)
}

/// The lines, neighbours that start with `part` or `disposed part` sorted:
/// their order is not compared.
fn parts_sorted(lines: impl IntoIterator<Item = impl Into<String>>) -> Vec<String> {
    let mut lines: Vec<String> = lines.into_iter().map(Into::into).collect();
    let part = |l: &str| l.trim_start_matches("disposed ").starts_with("part ");
    for run in lines.chunk_by_mut(|a, b| part(a) && part(b)) {
        run.sort_unstable();
    }
    lines
}

/// Runs the cases in all four modes, with `Immediate` handlers, and
/// compares what each prints, in order but for names that start with `part`.
fn ends_only_the_handler(name: &str, cases: &[Ended]) {
    let app = ended_program(cases, "Loud", "Immediate");
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let out = match child(name, &app, mode) {
            Ok((out, _)) => out,
            Err(message) => {
                wrong.push(message);
                continue;
            }
        };
        let mut found = out.split("case ").skip(1);
        for (case, _, expected) in cases {
            let found: Vec<&str> = found.next().unwrap_or("").lines().skip(1).collect();
            let (found, expected) = (parts_sorted(found), parts_sorted(expected.to_vec()));
            if found != expected {
                wrong.push(format!(
                    "{case} ({mode:?})\n  expected {expected:?}\n  found    {found:?}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_code_that_drops_a_value_goes_on_after_a_trap_in_its_dispose_handler() {
    // §13.3 rule 5: "A trap inside a dispose handler emits a trap signal (§8.3),
    // and teardown continues. The code that dropped the value goes on as if the
    // handler had ended, and no trap handler around the drop takes the trap
    // (§8.3.1)." An `Immediate` handler runs "At the drop", so its lines come
    // before those of the code that goes on.
    ends_only_the_handler("ended-immediate", &DROPS);
}

#[test]
fn a_trap_in_a_deferred_dispose_handler_ends_only_the_handler() {
    // §8.3: "Nothing waits (a dispose handler, whether `Immediate` or `Deferred`,
    // and deferred teardown): the trap becomes a signal only, and execution
    // continues." A `Deferred` handler runs "Later, during deferred teardown"
    // (§13.3), so the order of the lines is open.
    let app = ended_program(&DROPS, "Late", "Deferred");
    let mut expected = Vec::new();
    for (case, _, lines) in &DROPS {
        expected.push(format!("case {case}"));
        expected.extend(lines.iter().map(|line| line.to_string()));
    }
    in_children("ended-deferred", &app, &ALL_MODES, |out, run| {
        same_lines(out, &expected, run);
    });
}

/// Who hears the signal of a trap in an `Immediate` handler. `TrapSignal`
/// spreads `Signal`, and "A parent signal type catches its subtypes" (§11.3).
const HEARD: [Ended; 6] = [
    // "To the nearest enclosing handler for its type" (§11.3).
    (
        "nearest",
        r#"fn nearest(k: Int) -> Int {
  on Signal { s -> printLine("heard by the function") }
  if k > 0 {
    on Signal { s -> printLine("heard by the block") }
    let x = $T(name: "x", end: "traps")
    if x.name == "" { return 0 }
  }
  if k > 0 {
    let y = $T(name: "y", end: "traps")
    if y.name == "" { return 0 }
  }
  printLine("after the blocks")
  7
}"#,
        &[
            "disposed x",
            "heard by the block",
            "disposed y",
            "heard by the function",
            "after the blocks",
            "gave 7",
        ],
    ),
    (
        "caller",
        r#"fn callee(k: Int) -> Int {
  let x = $T(name: "x", end: "traps")
  x.name.byteCount() + k
}

fn caller(k: Int) -> Int {
  on Signal { s -> printLine("heard by the caller") }
  on Trap { t -> -2 }
  callee(k) + 5
}"#,
        &["disposed x", "heard by the caller", "gave 7"],
    ),
    // A trap that a handler takes becomes no signal.
    (
        "taken",
        r#"fn taken(k: Int) -> Int {
  on Signal { s -> printLine("heard a signal") }
  if k > 0 {
    let x = $T(name: "x", end: "catches")
    if x.name == "" { return 0 }
  }
  7
}"#,
        &["disposed x", "x caught it", "x goes on", "gave 7"],
    ),
    // The dispose handler runs because of another trap, which goes on.
    (
        "unwound",
        r#"fn unwound(k: Int) -> Int {
  on DivisionByZero { t -> -3 }
  on Signal { s -> printLine("heard by the function") }
  let x = $T(name: "x", end: "traps")
  100 / zero(x.name)
}"#,
        &["disposed x", "heard by the function", "gave -3"],
    ),
    // The second task's value cancels the first (§10.2.1).
    (
        "cancelled",
        r#"fn cancelled(k: Int) -> Int {
  let won = firstResult[Int] { g ->
    g.start { ->
      on Signal { s -> printLine("heard by the task") }
      let x = $T(name: "x", end: "traps")
      sleep(millis(60000))
      if x.name == "" { printLine("lost a name") }
      Empty
    }
    g.start { ->
      sleep(millis(50))
      7
    }
  }
  if won is Int { won } else { 0 }
}"#,
        &["disposed x", "heard by the task", "gave 7"],
    ),
    // "Signals from an `atomic` block go to the handlers of whatever encloses
    // it" (§11.3).
    (
        "transaction",
        r#"fn transaction(k: Int) -> Int {
  ref n = 0
  if k > 0 {
    on Signal { s -> printLine("heard around the transaction") }
    atomic {
      let q = Quiet(n: 0)
      n.update { v -> v + 7 + q.n }
    }
  }
  n.use()
}"#,
        &["heard around the transaction", "gave 7"],
    ),
];

#[test]
fn the_signal_of_a_trap_in_a_dispose_handler_goes_to_the_handlers_around_the_drop() {
    // §13.3 rule 5: "A trap inside a dispose handler emits a trap signal (§8.3),
    // and teardown continues." §11.3: a signal travels "to the nearest enclosing
    // handler for its type", which "stays active until every value created under
    // it is gone, however the block is left".
    ends_only_the_handler("ended-signals", &HEARD);
}

#[test]
fn a_trap_signal_carries_the_trap_of_the_dispose_handler() {
    // §8.3: "A trap that becomes a signal is delivered as `TrapSignal(..Signal,
    // trap: Trap)`. Traps [...] carry a message and an origin", and the origin has
    // a module, a line and a column. What the message says is not specified, so
    // the same trap is shown as an `on Trap` takes it: both are the division in
    // `divide`, here on line 5 behind the four lines of imports.
    let app = r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("lost {divide(l.name.byteCount() - 1)}") }

fn divide(by: Int) -> Int { 100 / by }

fn seen(t: Trap) -> Str {
  "{t.message} in {t.origin.module}, {t.origin.line}:{t.origin.column}"
}

fn direct(by: Int) -> Int {
  on Trap { t ->
    printLine("line {t.origin.line}")
    printLine(seen(t))
    -1
  }
  divide(by) + 0
}

fn dropped(k: Int) -> Int {
  on Trap { t -> -1 }
  on TrapSignal { s ->
    printLine("line {s.trap.origin.line}")
    printLine(seen(s.trap))
  }
  if k == 0 {
    let x = Loud(name: "x")
    if x.name == "" { return 0 }
  }
  7
}

fn main() {
  printLine("direct {direct(0)}")
  printLine("dropped {dropped(0)}")
}
"#;
    in_children("trap-signal", app, &ALL_MODES, |out, run| {
        let lines: Vec<&str> = out.lines().collect();
        let [line, direct, "direct -1", other, signal, "dropped 7"] = lines[..] else {
            panic!("{out}\n{run}");
        };
        assert_eq!((line, other), ("line 9", "line 9"), "{run}");
        assert_eq!(signal, direct, "{run}");
    });
}

#[test]
fn a_trap_signal_that_no_one_hears_is_written_and_the_program_goes_on() {
    // §11.3: "A signal that no handler takes reaches the root, whose default
    // handler writes it to stderr with its automatic `Show`." The trap itself
    // does not reach the root, which would end the program (§8.3.1), also when
    // the value goes at the end of `main`: the exit status is 0.
    let app = r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () {
  printLine("disposed {l.name}")
  printLine("lost {100 / (l.name.byteCount() - 1)}")
}

fn work(k: Int) -> Int {
  let x = Loud(name: "x")
  x.name.byteCount() + k
}

fn main() {
  let y = Loud(name: "y")
  printLine("gave {work(6)}")
  if y.name == "" { printLine("lost a name") }
}
"#;
    for mode in ALL_MODES {
        let (out, err) = child("trap-signal-root", app, mode).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(out, "disposed x\ngave 7\ndisposed y\n", "{mode:?}: {err}");
        let shown = err.matches("TrapSignal(trap: ").count();
        assert_eq!(shown, 2, "{mode:?}: {err}");
    }
}

#[test]
fn a_full_stack_in_a_dispose_handler_ends_only_the_handler() {
    // §8.3: "Stack overflow traps too: a task's stack reaching its maximum is a
    // trap, not an abort". So §13.3 rule 5 holds for it as well. The numbers make
    // the frames large, so that the stack is soon full. Without `CRAG_TORTURE`,
    // which checks the whole stack again and again.
    let numbers: String = (0..90)
        .map(|k| format!("  let a{k} = n * {} + 1\n", k + 2))
        .collect();
    let sum: String = (0..90).map(|k| format!(" + a{k}")).collect();
    let app = format!(
        r#"pub opaque type Loud(name: Str, endless: Bool) is Immediate on Dispose loud

fn loud(l: Loud) -> () {{
  printLine("disposed {{l.name}}")
  if l.endless {{
    let own = Loud(name: "own", endless: False)
    printLine("lost {{fill(own.name.byteCount())}}")
  }}
}}

fn fill(n: Int) -> Int {{
{numbers}  let r = fill(n + 1)
  r{sum}
}}

fn work(k: Int) -> Int {{
  on Trap {{ t -> -1 }}
  if k > 0 {{
    let x = Loud(name: "x", endless: True)
    if x.name == "" {{ return 0 }}
  }}
  printLine("after the block")
  7
}}

fn main() {{ printLine("gave {{work(1)}}") }}
"#
    );
    let expected = "disposed x\ndisposed own\nafter the block\ngave 7\n";
    in_children(
        "dispose-full",
        &app,
        &[ALL_MODES[1], ALL_MODES[3]],
        |out, run| {
            assert_eq!(out, expected, "{run}");
        },
    );
}

// ---- A cancellation that waited for a dispose handler (§10.4) ----

/// A name, the function of that name, whose task is cancelled while the dispose
/// handler of a `Slow` runs, and what is printed for it. `seen` counts what
/// the function did.
const STOPPED: [Ended; 13] = [
    (
        "block",
        r#"fn block(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "block: kept")
  if kept.name != "" {
    let s = Slow(name: "block: slow")
    if s.name == "" { return 0 }
  }
  seen.update { n -> n + 1 }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
    ),
    (
        "swapped",
        r#"fn swapped(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "swapped: kept")
  if kept.name != "" {
    let s = Slow(name: "swapped: slow")
    if s.name == "" { return 0 }
  }
  let old = seen.swap(5)
  kept.name.byteCount() + old
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
    ),
    (
        "assigned",
        r#"fn assigned(seen: Ref[Int]) -> Int {
  var v: Slow | Loud = Slow(name: "assigned: slow")
  if v is Slow { v = Loud(name: "assigned: next") }
  seen.update { n -> n + 1 }
  if v is Loud { v.name.byteCount() } else { 0 }
}"#,
        &["slow disposed", "next disposed", "gave 7, seen 0"],
    ),
    // The function that drops the value may be copied into its caller.
    (
        "called",
        r#"fn called(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "called: kept")
  let n = slowly("called: slow")
  seen.update { m -> m + n }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
    ),
    // The first argument is made before the drop, and the call is not.
    (
        "argument",
        r#"fn both(l: Loud, n: Int, seen: Ref[Int]) -> Int {
  seen.update { m -> m + 1 }
  l.name.byteCount() + n
}

fn argument(seen: Ref[Int]) -> Int {
  both(Loud(name: "argument: first"), slowly("argument: slow"), seen)
}"#,
        &["slow disposed", "first disposed", "gave 7, seen 0"],
    ),
    // The result was on its way to the caller.
    (
        "result",
        r#"fn made() -> Loud {
  let l = Loud(name: "result: made")
  let s = Slow(name: "result: slow")
  if s.name == "" { Loud(name: "result: other") } else { l }
}

fn result(seen: Ref[Int]) -> Int {
  let l = made()
  seen.update { n -> n + 1 }
  l.name.byteCount()
}"#,
        &["slow disposed", "made disposed", "gave 7, seen 0"],
    ),
    // Only the first round runs.
    (
        "loop",
        r#"fn loop(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "loop: kept")
  for i in 1..3 {
    seen.update { n -> n + 1 }
    let s = Slow(name: "loop: slow {i}")
    if s.name == "" { return 0 }
  }
  kept.name.byteCount()
}"#,
        &["slow 1 disposed", "kept disposed", "gave 7, seen 1"],
    ),
    // "No `on` handler sees it" (§10.4).
    (
        "signals",
        r#"fn signals(seen: Ref[Int]) -> Int {
  on Ping { p -> seen.update { n -> n + 1 } }
  if seen.use() == 0 {
    let s = Slow(name: "signals: slow")
    if s.name == "" { return 0 }
  }
  emit Ping(name: "ping")
  1
}"#,
        &["slow disposed", "gave 7, seen 0"],
    ),
    // The trap after the drop is never reached, nor its handler.
    (
        "traps",
        r#"fn traps(seen: Ref[Int]) -> Int {
  let zero = seen.use()
  on Trap { t ->
    seen.update { n -> n + 1 }
    0
  }
  if zero == 0 {
    let s = Slow(name: "traps: slow")
    if s.name == "" { return 0 }
  }
  100 / zero + 1
}"#,
        &["slow disposed", "gave 7, seen 0"],
    ),
    // The block goes on to give up `b`, which was there before `slow` (§13.1).
    (
        "several",
        r#"fn several(seen: Ref[Int]) -> Int {
  let a = Loud(name: "several: a")
  if a.name != "" {
    let b = Loud(name: "several: b")
    let s = Slow(name: "several: slow")
    let c = Loud(name: "several: c")
    if "{b.name}{s.name}{c.name}" == "" { return 0 }
  }
  seen.update { n -> n + 1 }
  a.name.byteCount()
}"#,
        &[
            "c disposed",
            "slow disposed",
            "b disposed",
            "a disposed",
            "gave 7, seen 0",
        ],
    ),
    (
        "field",
        r#"fn field(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "field: kept")
  if kept.name != "" {
    let h = Held(n: 1, d: Slow(name: "field: slow"))
    if h.d.name == "" { return 0 }
  }
  seen.update { n -> n + 1 }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
    ),
    // The inner handler ends inside the outer one, which goes on to its end first.
    (
        "nested",
        r#"fn nested(seen: Ref[Int]) -> Int {
  let kept = Loud(name: "nested: kept")
  if kept.name != "" {
    let s = Shell(name: "nested: shell")
    if s.name == "" { return 0 }
  }
  seen.update { n -> n + 1 }
  kept.name.byteCount()
}"#,
        &[
            "shell inside disposed",
            "shell goes on",
            "kept disposed",
            "gave 7, seen 0",
        ],
    ),
    // It also waits while the task is inside "an `ext` closure" (§10.4).
    (
        "access",
        r#"fn access(seen: Ref[Int]) -> Int {
  ext cell = 1
  cell.use { c ->
    if c == 1 {
      let s = Slow(name: "access: slow")
      if s.name == "" { printLine("lost a name") }
    }
    seen.update { n -> n + 10 }
  }
  seen.update { n -> n + 1 }
  1
}"#,
        &["slow disposed", "gave 7, seen 10"],
    ),
];

/// `Slow`, whose dispose handler tells by `Begun` that it runs and goes on long
/// enough for a cancellation to come before its end.
const SLOW: &str = r#"
type Begun(..Signal, name: Str)

pub opaque type Slow(name: Str) is Immediate on Dispose slow

fn slow(s: Slow) -> () {
  emit Begun(name: s.name)
  sleep(millis(400))
  printLine("{s.name} disposed")
}

fn slowly(name: Str) -> Int {
  let s = Slow(name: name)
  s.name.byteCount()
}
"#;

/// Statements that run `$call` in a task, cancel that while a dispose handler
/// of a `Slow` runs, and bind the 7 of the other task to `won`.
const CANCELS: &str = r#"  ref begun: Bool = False
  on Begun { b -> begun.update { x -> True } }
  let won = firstResult[Int] { g ->
    g.start { ->
      let gave = $call
      printLine("$name: ran on with {gave}")
      Empty
    }
    g.start { ->
      for i in 1..5000 { if not begun.use() { sleep(millis(1)) } }
      7
    }
  }
"#;

/// The other types of the cases.
const STOPPING: &str = r#"type Ping(..Signal, name: Str)

pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("{l.name} disposed") }

pub opaque type Shell(name: Str) is Immediate on Dispose shell

fn shell(s: Shell) -> () {
  if s.name != "" {
    let inner = Slow(name: "{s.name} inside")
    if inner.name == "" { printLine("lost a name") }
  }
  printLine("{s.name} goes on")
}

type Held(n: Int, d: Slow)
"#;

#[test]
fn a_task_cancelled_in_a_dispose_handler_stops_at_the_drop() {
    // §10.4: "A cancelled task never runs on. [...] It waits while the task is
    // inside an atomic block or update closure, an `ext` closure, a foreign call,
    // or a dispose handler, and takes effect when that finishes." "Cancellation
    // unwinds the task as a trap does, running dispose handlers".
    // So once the handler has ended, nothing after the drop runs, and what the
    // task still holds is disposed of once.
    let mut app = format!("{STOPPING}{SLOW}");
    let mut starts = String::new();
    for (name, code, _) in &STOPPED {
        let cancels = CANCELS.replace("$call", &format!("{name}(seen)"));
        app += &format!(
            "\n{code}\n\nfn {name}Cancelled() -> () {{\n  ref seen = 0\n{}  \
             if won is Int {{ printLine(\"{name}: gave {{won}}, seen {{seen.use()}}\") }}\n}}\n",
            cancels.replace("$name", name)
        );
        starts += &format!("    g.start {{ -> {name}Cancelled() }}\n");
    }
    app += &format!("\nfn main() {{\n  all {{ g ->\n{starts}  }}\n}}\n");
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let (out, err) = match child("stopped", &app, mode) {
            Ok(printed) => printed,
            Err(message) => {
                wrong.push(message);
                continue;
            }
        };
        for (name, _, expected) in &STOPPED {
            let start = format!("{name}: ");
            let found: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix(&start)).collect();
            if found != *expected {
                wrong.push(format!(
                    "{name} ({mode:?})\n  expected {expected:?}\n  found    {found:?}\n{err}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_cancellation_between_two_reads_of_a_value_gives_up_each_reference_once() {
    // §10.4 as above; §13.3: "When the last reference to a value goes away, the
    // runtime runs the type's `on Dispose` handler".
    // The task stops at a drop between the two reads. So the function's own values
    // are disposed of once, and those of the caller are as they were, also when an
    // optimizer lets the first part read take over the reference that the value
    // still holds.
    let mut app = format!("{READING}{SLOW}");
    let mut starts = String::new();
    let mut expected = Vec::new();
    for (shape, code, _) in READS {
        for (between, drops) in [
            ("Called", "number(slowly(\"x of $name\"))"),
            (
                "Block",
                "(if by == 0 { let x = Slow(name: \"x of $name\")\n  x.name } else { t })",
            ),
        ] {
            let name = format!("{shape}{between}");
            let code = code.replace("$trap", drops).replace("$name", &name);
            let cancels = CANCELS.replace("$call", &format!("{name}(p, t, xs, by)"));
            app += &format!(
                r#"
fn {name}(p: Loud, t: Str, xs: List[Int], by: Int) -> Str {{
  let own = Loud(name: "own of {name}", traps: False)
  {code}
}}

fn {name}Cancelled(by: Int) -> () {{
  let p = Loud(name: "the value of {name}", traps: False)
  let t = "the text of {name}"
  let xs = [by + 1, by + 2, by + 3]
{}  // They take the memory of what was freed too early.
  let us = "not a text of {name}"
  let ys = [by + 1001, by + 1002, by + 1003]
  if won is Int {{ printLine("{name} {{won}}") }}
  if us.byteCount() + ys[0] == 0 {{ printLine("not reached") }}
  printLine("{{p.name}}, {{t}}, {{xs[0]}} {{xs[1]}} {{xs[2]}}")
}}
"#,
                cancels.replace("$name", &name)
            );
            starts += &format!("    g.start {{ -> {name}Cancelled(0) }}\n");
            expected.push(format!("x of {name} disposed"));
            expected.push(format!("disposed own of {name}"));
            expected.push(format!("{name} 7"));
            expected.push(format!("the value of {name}, the text of {name}, 1 2 3"));
            expected.push(format!("disposed the value of {name}"));
        }
    }
    app += &format!("\nfn main() {{\n  all {{ g ->\n{starts}  }}\n}}\n");
    in_children("two-reads-cancelled", &app, &ALL_MODES, |out, run| {
        same_lines(out, &expected, run);
    });
}

// ---- A cancellation that waits for an atomic block or update closure (§9.5, §10.4) ----

/// A name, the function of that name, whose task is cancelled while it is in an
/// atomic block or update closure, what is printed for it, and whether the order
/// of these lines counts. `seen` counts what the function did.
type Whole = (&'static str, &'static str, &'static [&'static str], bool);

/// The block or closure drops a `Slow`, whose dispose handler takes 600
/// milliseconds and runs when the outermost one is over (§9.5, ruling 53). The
/// cancellation comes 200 milliseconds after the function was called, so while that
/// handler runs: the block has committed or not, and the handlers of all it dropped
/// come before the cancellation takes effect. `COMPUTING` has the cases in which the
/// cancellation comes in the block itself.
const WHOLE: [Whole; 17] = [
    (
        "block",
        r#"fn block(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "block: kept")
  atomic {
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let s = Slow(name: "block: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 11"],
        true,
    ),
    // `held` lives to the end of the block (§13.1), which is reached.
    (
        "holds",
        r#"fn holds(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "holds: kept")
  atomic {
    let held = Loud(name: "holds: held")
    if rounds > 0 {
      let s = Slow(name: "holds: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + held.name.byteCount() }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &[
            "slow disposed",
            "held disposed",
            "kept disposed",
            "gave 7, seen 11",
        ],
        true,
    ),
    // The value is dropped at the end of the block.
    (
        "end",
        r#"fn end(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "end: kept")
  atomic {
    let s = Slow(name: "end: slow")
    seen.update { n -> n + s.name.byteCount() }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 9"],
        true,
    ),
    (
        "closure",
        r#"fn closure(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "closure: kept")
  seen.update { n ->
    if rounds > 0 {
      let s = Slow(name: "closure: slow")
      if s.name == "" { return n }
    }
    n + 11
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 11"],
        true,
    ),
    // The value is dropped in the inner block, and the outer one counts.
    (
        "inner",
        r#"fn inner(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "inner: kept")
  atomic {
    seen.update { n -> n + 10 }
    atomic {
      if rounds > 0 {
        let s = Slow(name: "inner: slow")
        if s.name == "" { seen.update { n -> n + 100 } }
      }
      seen.update { n -> n + 1 }
    }
    seen.update { n -> n + 20 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 31"],
        true,
    ),
    // The inner block has ended, and the outer one still counts.
    (
        "outer",
        r#"fn outer(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "outer: kept")
  atomic {
    atomic { seen.update { n -> n + 10 } }
    if rounds > 0 {
      let s = Slow(name: "outer: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 11"],
        true,
    ),
    (
        "called",
        r#"fn adds(seen: Ref[Int], rounds: Int) -> () {
  seen.update { n -> n + 10 }
  if rounds > 0 {
    let s = Slow(name: "called: slow")
    if s.name == "" { seen.update { n -> n + 100 } }
  }
  seen.update { n -> n + 1 }
}

fn called(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "called: kept")
  atomic {
    adds(seen, rounds)
    seen.update { n -> n + 20 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 31"],
        true,
    ),
    // The block is in a dispose handler, which goes on after it to its own end.
    (
        "handler",
        r#"pub opaque type Books(name: Str) is Immediate on Dispose books

fn books(b: Books) -> () {
  ref n = 0
  atomic {
    n.update { x -> x + 10 }
    if b.name != "" {
      let s = Slow(name: "handler: slow")
      if s.name == "" { n.update { x -> x + 100 } }
    }
    n.update { x -> x + 1 }
  }
  printLine("{b.name} counted {n.use()}")
}

fn handler(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "handler: kept")
  if rounds > 0 {
    let b = Books(name: "handler: books")
    if b.name == "" { return 0 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &[
            "slow disposed",
            "books counted 11",
            "kept disposed",
            "gave 7, seen 0",
        ],
        true,
    ),
    // The handler of a value that a block dropped has a block of its own.
    (
        "both",
        r#"pub opaque type Pages(name: Str) is Immediate on Dispose pages

fn pages(p: Pages) -> () {
  let s = Slow(name: "{p.name} slow")
  ref n = 0
  atomic { n.update { x -> x + s.name.byteCount() } }
  if n.use() == 0 { printLine("lost a name") }
}

fn both(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "both: kept")
  atomic {
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let p = Pages(name: "both: pages")
      if p.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["pages slow disposed", "kept disposed", "gave 7, seen 11"],
        true,
    ),
    // The cancellation waits already when the second value is disposed of.
    (
        "twice",
        r#"fn twice(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "twice: kept")
  atomic {
    if rounds > 0 {
      let s = Slow(name: "twice: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let l = Loud(name: "twice: next")
      if l.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &[
            "slow disposed",
            "next disposed",
            "kept disposed",
            "gave 7, seen 11",
        ],
        true,
    ),
    // "A trap aborts it and continues to the nearest trap handler" (§9.5.1). The
    // block has finished then, and "a cancelled task never runs on" (§10.4).
    (
        "traps",
        r#"fn traps(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let zero = seen.use()
  let kept = Loud(name: "traps: kept")
  on Trap { t ->
    let by = if cancelled.use() { 1000 } else { 100000 }
    seen.update { n -> n + by }
    0
  }
  atomic {
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let s = Slow(name: "traps: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    let q = 100 / zero
    seen.update { n -> n + q }
  }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
        true,
    ),
    (
        "breaks",
        r#"fn breaks(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let zero = seen.use()
  let kept = Loud(name: "breaks: kept")
  on Trap { t ->
    let by = if cancelled.use() { 1000 } else { 100000 }
    seen.update { n -> n + by }
    0
  }
  seen.update { n ->
    if rounds > 0 {
      let s = Slow(name: "breaks: slow")
      if s.name == "" { return n }
    }
    n + 100 / zero
  }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
        true,
    ),
    // The trap is handled inside the block (§8.3.1), which goes on.
    (
        "catches",
        r#"fn catches(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let zero = seen.use()
  let kept = Loud(name: "catches: kept")
  atomic {
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let s = Slow(name: "catches: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    let q = {
      on Trap { t -> 5 }
      100 / zero
    }
    seen.update { n -> n + q }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 15"],
        true,
    ),
    // "Aborts when its value is an error value" (§9.5.1).
    (
        "fails",
        r#"type Refused(..Error)

fn fails(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "fails: kept")
  let r = atomic {
    seen.update { n -> n + 10 }
    if rounds > 0 {
      let s = Slow(name: "fails: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    if rounds > 0 { return Refused }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  if r is Refused { 0 } else { kept.name.byteCount() }
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 0"],
        true,
    ),
    // The block writes a value with a dispose handler. The specification doesn't
    // say in which order those of a ref go.
    (
        "writes",
        r#"fn writes(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  ref cell = Loud(name: "writes: old")
  atomic {
    seen.update { n -> n + 10 }
    cell.update { l -> Loud(name: "writes: new") }
    if rounds > 0 {
      let s = Slow(name: "writes: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  cell.use { l -> l.name.byteCount() }
}"#,
        &[
            "slow disposed",
            "old disposed",
            "new disposed",
            "gave 7, seen 11",
        ],
        false,
    ),
    (
        "discards",
        r#"fn discards(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let zero = seen.use()
  ref cell = Loud(name: "discards: old")
  on Trap { t ->
    let by = if cancelled.use() { 1000 } else { 100000 }
    seen.update { n -> n + by }
    0
  }
  atomic {
    seen.update { n -> n + 10 }
    cell.update { l -> Loud(name: "discards: new") }
    if rounds > 0 {
      let s = Slow(name: "discards: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    let q = 100 / zero
    seen.update { n -> n + q }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  cell.use { l -> l.name.byteCount() }
}"#,
        &[
            "slow disposed",
            "old disposed",
            "new disposed",
            "gave 7, seen 0",
        ],
        false,
    ),
    // One block after the other: the first is whole, the second never starts.
    (
        "next",
        r#"fn next(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "next: kept")
  atomic {
    if rounds > 0 {
      let s = Slow(name: "next: slow")
      if s.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 11 }
  }
  atomic {
    let by = if cancelled.use() { 1000 } else { 100000 }
    seen.update { n -> n + by }
  }
  kept.name.byteCount()
}"#,
        &["slow disposed", "kept disposed", "gave 7, seen 11"],
        true,
    ),
];

/// The cancellation comes while the function computes, in `rounds` calls of
/// `spin`, which are enough to last until it comes (`enough`).
const COMPUTING: [Whole; 5] = [
    (
        "computes",
        r#"fn computes(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "computes: kept")
  atomic {
    seen.update { n -> n + 10 }
    let x = spins(rounds)
    seen.update { n -> n + 1 + x - x }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["kept disposed", "gave 7, seen 11"],
        true,
    ),
    (
        "updates",
        r#"fn updates(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "updates: kept")
  seen.update { n ->
    let x = spins(rounds)
    n + 11 + x - x
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["kept disposed", "gave 7, seen 11"],
        true,
    ),
    // The loop is in the block itself.
    (
        "loops",
        r#"fn loops(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "loops: kept")
  atomic {
    var x = 0
    for i in 1..rounds { x = (x + spin(i)) % 1000003 }
    seen.update { n -> n + 11 + x - x }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &["kept disposed", "gave 7, seen 11"],
        true,
    ),
    // One value is dropped before the cancellation comes, and one after.
    (
        "between",
        r#"fn between(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let kept = Loud(name: "between: kept")
  atomic {
    if rounds > 0 {
      let a = Loud(name: "between: first")
      if a.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 10 }
    let x = spins(rounds)
    if rounds > 0 {
      let b = Loud(name: "between: second")
      if b.name == "" { seen.update { n -> n + 100 } }
    }
    seen.update { n -> n + 1 + x - x }
  }
  let by = if cancelled.use() { 1000 } else { 100000 }
  seen.update { n -> n + by }
  kept.name.byteCount()
}"#,
        &[
            "first disposed",
            "second disposed",
            "kept disposed",
            "gave 7, seen 11",
        ],
        true,
    ),
    (
        "overflows",
        r#"fn overflows(seen: Ref[Int], rounds: Int, cancelled: Ref[Bool]) -> Int {
  let zero = seen.use()
  let kept = Loud(name: "overflows: kept")
  on Trap { t ->
    let by = if cancelled.use() { 1000 } else { 100000 }
    seen.update { n -> n + by }
    0
  }
  atomic {
    seen.update { n -> n + 10 }
    let q = (spins(rounds) + 1) / zero
    seen.update { n -> n + q }
  }
  kept.name.byteCount()
}"#,
        &["kept disposed", "gave 7, seen 0"],
        true,
    ),
];

/// The types and functions of the cases. `spins(rounds)` computes for a time that grows
/// with `rounds`.
///
/// How many rounds a block needs to last until the cancellation is sent depends on the
/// machine and on what else it does. One that was over before was not met: `enough`
/// (`REPEATED`) runs the case again with twice the rounds until it is. So no block
/// computes for much more than twice the time needed.
///
/// Whether the cancellation was sent, a case knows from a task that is cancelled
/// together with its own, after it, and tells by the signal of a dispose handler
/// (§11.3). Code that goes on after a block reads that before it does anything else.
/// Then `cancelled` is false only if the block ended before the cancellation, or so
/// shortly after it that the case tells nothing.
const WAITING: &str = r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("{l.name} disposed") }

pub opaque type Slow(name: Str) is Immediate on Dispose slow

fn slow(s: Slow) -> () {
  sleep(millis(600))
  printLine("{s.name} disposed")
}

fn spin(n: Int) -> Int {
  var x = n
  for i in 1..10000 { x = (x * 31 + i) % 1000003 }
  x
}

fn spins(rounds: Int) -> Int {
  var x = 0
  for i in 1..rounds { x = (x + spin(i)) % 1000003 }
  x
}

fn await(begun: Ref[Bool]) -> () {
  for i in 1..5000 { if not begun.use() { sleep(millis(1)) } }
}

type Gone(..Signal)

pub opaque type Tells(n: Int) is Immediate on Dispose tells

fn tells(t: Tells) -> () { emit Gone }

fn waits(ready: Ref[Bool]) -> Option[Int] {
  let t = Tells(n: 1)
  ready.update { x -> True }
  sleep(seconds(60))
  if t.n == 0 { 1 } else { Empty }
}
"#;

/// The program of the cases: those of `WHOLE` side by side, for they sleep,
/// then those of `COMPUTING` one by one. Only the cases with these names, and all waits
/// `patience` times as long.
fn waiting_program(names: &[&str], patience: u32) -> String {
    let slow = 600 * patience;
    let mut app = format!("{WAITING}{REPEATED}");
    app = app.replace("sleep(millis(600))", &format!("sleep(millis({slow}))"));
    let (mut starts, mut computing) = (String::new(), String::new());
    for (cases, computes) in [(&WHOLE[..], false), (&COMPUTING[..], true)] {
        for (name, code, _, _) in cases.iter().filter(|case| names.contains(&case.0)) {
            app += &format!(
                r#"
{code}

fn {name}Cancelled(rounds: Int) -> Bool {{
  ref seen = 0
  ref begun: Bool = False
  ref ready: Bool = False
  ref cancelled: Bool = False
  on Gone {{ s -> cancelled.update {{ x -> True }} }}
  let won = firstResult[Int] {{ g ->
    g.start {{ ->
      await(ready)
      begun.update {{ x -> True }}
      let gave = {name}(seen, rounds, cancelled)
      printLine("{name}: ran on with {{gave}}")
      Empty
    }}
    g.start {{ ->
      await(begun)
      sleep(millis({}))
      7
    }}
    g.start {{ -> waits(ready) }}
  }}
  if won is Int {{ printLine("{name}: gave {{won}}, seen {{seen.use()}}") }}
  seen.use() < 100000
}}
"#,
                200 * patience
            );
            if computes {
                computing += &format!(
                    "  rounds = enough(\"{name}\", rounds, 14, {{ n -> {name}Cancelled(n) }})\n"
                );
            } else {
                starts += &format!(
                    "    g.start {{ -> repeated(\"{name}\", 1, {{ n -> {name}Cancelled(n) }}) }}\n"
                );
            }
        }
    }
    app + &format!(
        "\nfn main() {{\n  all {{ g ->\n{starts}  }}\n  var rounds = 100\n{computing}}}\n"
    )
}

#[test]
fn a_cancellation_never_splits_an_atomic_block_or_update_closure() {
    // §10.4: "It waits while the task is inside an atomic block or update closure,
    // an `ext` closure, a foreign call, or a dispose handler, and takes effect when
    // that finishes. Code whose changes must happen together already uses `atomic`
    // (§9.5), which cancellation never splits." "A cancelled task never runs on."
    // So the block commits, or aborts by its own error or trap (§9.5.1), and nothing
    // after it runs but the dispose handlers of what it dropped: such a value "is
    // disposed of when the outermost block or closure is over" (§9.5), and "a waiting
    // cancellation takes effect after these handlers" (ruling 53). §13.3: each value
    // is disposed of once.
    // A task that is cancelled before it has entered its function makes nothing at all,
    // so only the last line is there. A block that is entered comes after `kept` or
    // `old`, whose line is there also when it is split. Such a case runs again, alone and
    // with more time.
    let unentered = ["gave 7, seen 0"];
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let mut cases: Vec<&Whole> = WHOLE.iter().chain(&COMPUTING).collect();
        for patience in [1, 5] {
            let names: Vec<&str> = cases.iter().map(|case| case.0).collect();
            let (out, err) = match child("whole", &waiting_program(&names, patience), mode) {
                Ok(printed) => printed,
                Err(message) => {
                    wrong.push(message);
                    cases.clear();
                    break;
                }
            };
            cases.retain(|(name, _, expected, ordered)| {
                let mut found = since_met(&out, name);
                let mut expected = expected.to_vec();
                if !ordered {
                    found.sort_unstable();
                    expected.sort_unstable();
                }
                if found != expected && found != unentered {
                    wrong.push(format!(
                        "{name} ({mode:?})\n  expected {expected:?}\n  found    {found:?}\n{err}"
                    ));
                }
                found == unentered
            });
            if cases.is_empty() {
                break;
            }
        }
        wrong.extend(cases.iter().map(|case| {
            format!(
                "{} ({mode:?}) was never met: each time the task was cancelled before it \
                 had entered the function",
                case.0
            )
        }));
    }
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_block_that_conflicts_after_a_cancellation_ends_and_is_never_split() {
    // §10.4: "`atomic` (§9.5), which cancellation never splits"; §9.5.1: "a
    // conflict reruns the block". The specification doesn't say whether a
    // cancelled task's block is rerun or given up at the conflict, so both count:
    // `a` and `b` are updated together, once or not at all, and the lines of the
    // dispose handlers in the block, one for each attempt, are only checked to be
    // there. In `once`, a single write conflicts with the attempt in which the
    // cancellation comes; in `often`, another task writes until the block has
    // ended, and the cancellation comes in a later attempt. In `after`, the block has committed when both come, as the handler of its
    // `Slow` runs after it (§9.5, ruling 53): it was `once` before that ruling.
    let app = format!(
        r#"{WAITING}{REPEATED}
fn told(name: Str, a: Int, b: Int, won: Option[Int]) -> () {{
  printLine("{{name}}: together {{a == b}}, at most once {{a < 2}}")
  if won is Int {{ printLine("{{name}}: gave {{won}}") }}
}}

fn once(rounds: Int) -> Bool {{
  ref ran = 0
  ref ready: Bool = False
  ref cancelled: Bool = False
  on Gone {{ s -> cancelled.update {{ x -> True }} }}
  ref a = 0
  ref b = 0
  ref other = 0
  ref begun: Bool = False
  let won = firstResult[Int] {{ g ->
    g.start {{ ->
      await(ready)
      let kept = Loud(name: "once: kept")
      begun.update {{ x -> True }}
      atomic {{
        let o = other.use()
        a.update {{ n -> n + 1 }}
        if o >= 0 {{
          let l = Loud(name: "once: tried")
          if l.name == "" {{ a.update {{ n -> n + 100 }} }}
        }}
        let x = spins(rounds)
        b.update {{ n -> n + 1 + x - x }}
      }}
      let by = if cancelled.use() {{ 1 }} else {{ 100 }}
      ran.update {{ n -> n + by }}
      if kept.name != "" {{ printLine("{{kept.name}} ran on") }}
      Empty
    }}
    g.start {{ ->
      await(begun)
      sleep(millis(200))
      other.update {{ n -> n + 1 }}
      7
    }}
    g.start {{ -> waits(ready) }}
  }}
  told("once", a.use(), b.use(), won)
  ran.use() < 100
}}

fn after() -> Bool {{
  ref ran = 0
  ref ready: Bool = False
  ref cancelled: Bool = False
  on Gone {{ s -> cancelled.update {{ x -> True }} }}
  ref a = 0
  ref b = 0
  ref other = 0
  ref begun: Bool = False
  let won = firstResult[Int] {{ g ->
    g.start {{ ->
      await(ready)
      let kept = Loud(name: "after: kept")
      begun.update {{ x -> True }}
      atomic {{
        let o = other.use()
        a.update {{ n -> n + 1 }}
        if o >= 0 {{
          let s = Slow(name: "after: tried")
          if s.name == "" {{ a.update {{ n -> n + 100 }} }}
        }}
        b.update {{ n -> n + 1 }}
      }}
      let by = if cancelled.use() {{ 1 }} else {{ 100 }}
      ran.update {{ n -> n + by }}
      if kept.name != "" {{ printLine("{{kept.name}} ran on") }}
      Empty
    }}
    g.start {{ ->
      await(begun)
      sleep(millis(200))
      other.update {{ n -> n + 1 }}
      7
    }}
    g.start {{ -> waits(ready) }}
  }}
  told("after", a.use(), b.use(), won)
  ran.use() < 100
}}

fn often(rounds: Int) -> Bool {{
  ref ran = 0
  ref ready: Bool = False
  ref cancelled: Bool = False
  on Gone {{ s -> cancelled.update {{ x -> True }} }}
  ref a = 0
  ref b = 0
  ref other = 0
  ref begun: Bool = False
  ref over: Bool = False
  all {{ h ->
    h.start {{ ->
      for i in 1..60000 {{
        if not over.use() {{
          other.update {{ n -> n + 1 }}
          sleep(millis(1))
        }}
      }}
    }}
    h.start {{ ->
      let won = firstResult[Int] {{ g ->
        g.start {{ ->
          await(ready)
          let kept = Loud(name: "often: kept")
          begun.update {{ x -> True }}
          atomic {{
            let o = other.use()
            a.update {{ n -> n + 1 }}
            let x = spins(rounds)
            if o >= 0 {{
              let l = Loud(name: "often: tried")
              if l.name == "" {{ a.update {{ n -> n + 100 }} }}
            }}
            b.update {{ n -> n + 1 + x - x }}
          }}
          let by = if cancelled.use() {{ 1 }} else {{ 100 }}
          ran.update {{ n -> n + by }}
          if kept.name != "" {{ printLine("{{kept.name}} ran on") }}
          Empty
        }}
        g.start {{ ->
          await(begun)
          sleep(millis(140))
          7
        }}
        g.start {{ -> waits(ready) }}
      }}
      over.update {{ x -> True }}
      told("often", a.use(), b.use(), won)
    }}
  }}
  ran.use() < 100
}}

fn main() {{
  let rounds = enough("once", 100, 14, {{ n -> once(n) }})
  repeated("after", 1, {{ n -> after() }})
  let again = enough("often", rounds / 4, 14, {{ n -> often(n) }})
}}
"#
    );
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        let (out, err) = match child("conflicts", &app, mode) {
            Ok(printed) => printed,
            Err(message) => {
                wrong.push(message);
                continue;
            }
        };
        for name in ["once", "after", "often"] {
            let (tried, found): (Vec<&str>, Vec<&str>) = since_met(&out, name)
                .into_iter()
                .partition(|l| *l == "tried disposed");
            let expected = [
                "kept disposed",
                "together True, at most once True",
                "gave 7",
            ];
            if tried.is_empty() || found != expected {
                wrong.push(format!(
                    "{name} ({mode:?}), {} attempts\n  expected {expected:?}\n  \
                     found    {found:?}\n{err}",
                    tried.len()
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

// ---- Every region where a cancellation waits, against every wait in it (§10.4) ----

/// A region where a cancellation waits. In its texts, `$inner` is an expression of
/// type `Int` that the region runs, `$l` tells the levels of a nest apart, and
/// `$Type` and `$make` are names of its own. `name` is the case, `what` its wait.
struct Region {
    name: &'static str,
    /// The regions it may be directly in.
    within: &'static [&'static str],
    /// An expression of type `Int` that gives 7 when `$inner` does.
    code: &'static str,
    /// The declarations it needs.
    declares: &'static str,
    /// What it adds to `seen` and to `lock` when it finishes whole.
    adds: (i64, i64),
}

/// The regions §10.4 names, but for a foreign call, in which no Crag code waits.
/// §9.5 keeps a second ref out of an update closure, and §9.6 an `ext` out of all
/// but a dispose handler, whose refs and `ext`s are its own.
const REGIONS: [Region; 4] = [
    Region {
        name: "atomic",
        within: &["atomic", "ext", "handler"],
        code: r#"atomic {
  let held$l = Loud(name: "{name}: held $l")
  let o$l = other.use()
  seen.update { a$l -> a$l + 10 + o$l - o$l }
  let v$l = $inner
  seen.update { b$l -> b$l + v$l }
  if held$l.name == "" { 0 } else { v$l }
}"#,
        declares: "",
        adds: (17, 0),
    },
    Region {
        name: "update",
        within: &["atomic", "ext", "handler"],
        code: r#"{
  seen.update { a$l ->
    let held$l = Loud(name: "{name}: held $l")
    let v$l = $inner
    if held$l.name == "" { a$l } else { a$l + v$l + 20 }
  }
  7
}"#,
        declares: "",
        adds: (27, 0),
    },
    Region {
        name: "ext",
        within: &["handler"],
        code: r#"{
  lock.update { a$l ->
    let held$l = Loud(name: "{name}: held $l")
    let v$l = $inner
    if held$l.name == "" { a$l } else { a$l + v$l + 30 }
  }
  7
}"#,
        declares: "",
        adds: (0, 37),
    },
    Region {
        name: "handler",
        within: &["atomic", "update", "ext", "handler"],
        code: r#"{
  let d$l = $Type(name: name, what: what, port: port, slow: slow)
  d$l.port - port + 7
}"#,
        declares: r#"
pub opaque type $Type(name: Str, what: Str, port: Int, slow: Lazy[Int]) is Immediate on Dispose $make

fn $make(d: $Type) -> () {
  let name = d.name
  let what = d.what
  let port = d.port
  let slow = d.slow
  ref seen = 0
  ref other = 0
  ext lock = 0
  let held$l = Loud(name: "{name}: held $l")
  let v$l = $inner
  printLine("{name}: handler $l gave {v$l}, seen {seen.use()}, lock {lock.use()}")
  if held$l.name == "" { printLine("lost a name") }
}
"#,
        adds: (0, 0),
    },
];

/// A way to wait or to be checked.
struct Wait {
    name: &'static str,
    /// The regions it may be directly in.
    within: &'static [&'static str],
    /// An expression of type `Int` that gives 7.
    code: &'static str,
    /// What it prints.
    prints: &'static [&'static str],
}

const EVERYWHERE: &[&str] = &["atomic", "update", "ext", "handler"];

/// The waits. §9.5: "Nothing that suspends or lets other tasks see an attempt is
/// allowed" in an atomic block or update closure, but §10.1.1 names the reading of
/// "a `Lazy` another task is computing". A dispose handler may do all of it, for it
/// runs when the outermost of these is over (ruling 53). In a `conflict`, another
/// task writes what the region's transaction has read, or has written before the
/// handler runs.
const WAITS: [Wait; 9] = [
    Wait {
        name: "lazy",
        within: EVERYWHERE,
        code: "slow.value",
        prints: &[],
    },
    Wait {
        name: "call",
        within: EVERYWHERE,
        code: "calls(500)",
        prints: &[],
    },
    Wait {
        name: "loop",
        within: EVERYWHERE,
        code: "{\n  var x = 0\n  for i in 1..5000 { x = (x * 31 + i) % 1000003 }\n  \
               if x < 0 { 0 } else { 7 }\n}",
        prints: &[],
    },
    Wait {
        name: "drop",
        within: EVERYWHERE,
        code: "drops(\"{name}: dropped\")",
        prints: &["dropped disposed"],
    },
    Wait {
        name: CONFLICT,
        within: EVERYWHERE,
        code: "7",
        prints: &[],
    },
    Wait {
        name: "sleep",
        within: &["ext", "handler"],
        code: "{\n  sleep(millis(30))\n  7\n}",
        prints: &[],
    },
    Wait {
        name: "tasks",
        within: &["handler"],
        code: "tasks(port)",
        prints: &[],
    },
    Wait {
        name: "race",
        within: &["handler"],
        code: "races(port)",
        prints: &[],
    },
    Wait {
        name: "lock",
        within: &["handler"],
        code: "locks(port)",
        prints: &[],
    },
];

const CONFLICT: &str = "conflict";

/// What the cases share.
///
/// A value holds no ref (§9.2), but a dispose handler may do I/O, so `ask` drops a
/// value whose handler connects to the `port` of its case, and goes on once it has its
/// answer:
///
/// - "mark" says that the region is entered. With `after`, the answer comes once
///   the task is cancelled, else at once, and the cancellation follows.
/// - "gate" is answered 20 milliseconds after the task was cancelled and had the
///   answer to its mark. So the region always ends with the cancellation waiting for
///   it.
/// - "lazy" is asked by the `Lazy`, which another task computes: like "gate".
///
/// Nobody outside a transaction sees how far it is (§9.5), and what it drops is
/// disposed of after it (ruling 53), so it can't ask. If the innermost region is one,
/// `inside`, "mark" is asked right before the outermost transaction and answered at
/// once. A conflict is written 20 milliseconds later, and the cancellation comes 80
/// after that: these the task has to enter the region. That reads the `Lazy` in place
/// of "gate": before its wait as well if the case is one with `after`, so that the wait
/// begins with the cancellation there.
///
/// A task that is cancelled together with the region's, after it, tells of that by
/// the signal of a dispose handler (§11.3). So no other expected result depends on how
/// fast the machine is. Only whether the wait has begun when the cancellation or its end
/// comes does, for which the region has the 15 or 20 milliseconds: were they too
/// short, the case would pass without having been met. And whether a task enters an
/// `inside` region in time: `unmet` tells, and such a case runs again with a longer
/// wait, `patience` times as long.
const MATRIX: &str = r#"type Gone(..Signal)

pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine("{l.name} disposed") }

pub opaque type Slow(name: Str) is Immediate on Dispose slowly

fn slowly(s: Slow) -> () {
  sleep(millis(30))
  printLine("{s.name} disposed")
}

pub opaque type Tells(n: Int) is Immediate on Dispose tells

fn tells(t: Tells) -> () { emit Gone }

pub opaque type Asks(port: Int, what: Str) is Immediate on Dispose asks

fn asks(a: Asks) -> () {
  case connect(a.port) {
    c: Connection -> {
      if c.write(a.what.bytes()) is IoError { printLine("not asked") }
      let answer = c.read()
    }
    _ -> printLine("not connected")
  }
}

fn ask(port: Int, what: Str) -> Int {
  let a = Asks(port: port, what: what)
  a.port - port + 7
}

fn await(begun: Ref[Bool]) -> () {
  for i in 1..5000 { if not begun.use() { sleep(millis(1)) } }
}

fn calls(n: Int) -> Int { if n == 0 { 7 } else { calls(n - 1) } }

fn drops(name: Str) -> Int {
  let s = Slow(name: name)
  if s.name == "" { 0 } else { 7 }
}

fn tasks(port: Int) -> Int {
  ref sum = 0
  all { g ->
    for i in 1..3 {
      g.start { ->
        let got = ask(port, "gate")
        sum.update { n -> n + got }
      }
    }
  }
  sum.use() - 14
}

fn races(port: Int) -> Int {
  let won = firstResult[Int] { g ->
    g.start { ->
      sleep(seconds(60))
      1
    }
    g.start { -> ask(port, "gate") }
  }
  if won is Int { won } else { 0 }
}

fn locks(port: Int) -> Int {
  ext own = 0
  ref taken: Bool = False
  all { g ->
    g.start { ->
      own.update { n ->
        taken.update { x -> True }
        n + ask(port, "gate")
      }
    }
    g.start { ->
      await(taken)
      own.update { n -> n * 2 }
    }
  }
  own.use() - 7
}

fn plays(
  name: Str,
  after: Bool,
  inside: Bool,
  region: (Int, Lazy[Int]) -> Int,
  conflict: () -> (),
  take: () -> (),
) -> Option[Int] {
  case listen(0) {
    l: Listener -> played(name, after, inside, region, conflict, take, l, l.port())
    _ -> Empty
  }
}

fn played(
  name: Str,
  after: Bool,
  inside: Bool,
  region: (Int, Lazy[Int]) -> Int,
  conflict: () -> (),
  take: () -> (),
  l: Listener,
  port: Int,
) -> Option[Int] {
  let slow = lazy { ask(port, "lazy") }
  ref cancelled: Bool = False
  ref computing: Bool = False
  ref entered: Bool = False
  ref ready: Bool = False
  ref answered: Bool = False
  ref marks = 0
  on Gone { s -> cancelled.update { x -> True } }
  all { h ->
    h.start { ->
      for i in 1..100 {
        case l.accept() {
          c: Connection -> {
            let what = c.read()
            if what is Bytes {
              if what == "end".bytes() { return () }
              h.start { ->
                if what == "lazy".bytes() { computing.update { x -> True } }
                if what == "mark".bytes() {
                  if after and not inside {
                    entered.update { x -> True }
                    await(cancelled)
                  }
                  marks.update { n -> n + 1 }
                  if not inside {
                    if marks.use() == 1 { conflict() }
                    entered.update { x -> True }
                  }
                } else {
                  await(cancelled)
                  await(answered)
                  sleep(millis(20))
                }
                if c.write("go".bytes()) is IoError { printLine("not answered") }
                if what == "mark".bytes() {
                  answered.update { x -> True }
                  if inside {
                    sleep(millis(20 * patience()))
                    conflict()
                    sleep(millis(80 * patience()))
                    entered.update { x -> True }
                  }
                }
              }
            }
          }
          _ -> ()
        }
      }
    }
    h.start { -> if slow.value != 7 { printLine("{name}: another value") } }
    h.start { ->
      await(entered)
      take()
    }
    let won = firstResult[Int] { g ->
      g.start { ->
        await(computing)
        await(ready)
        let gave = region(port, slow)
        printLine("{name}: ran on with {gave}")
        Empty
      }
      g.start { ->
        let t = Tells(n: 1)
        ready.update { x -> True }
        sleep(seconds(60))
        if t.n == 0 { 1 } else { Empty }
      }
      g.start { ->
        await(entered)
        sleep(millis(15))
        7
      }
    }
    if ask(port, "end") != 7 { printLine("{name}: not ended") }
    won
  }
}
"#;

/// Regions in one another, the first outermost.
type Nest = Vec<&'static Region>;

/// The nests of up to two regions.
fn nests() -> Vec<Nest> {
    let mut nests: Vec<Nest> = REGIONS.iter().map(|region| vec![region]).collect();
    for inner in &REGIONS {
        let outer = REGIONS.iter().filter(|r| inner.within.contains(&r.name));
        nests.extend(outer.map(|outer| vec![outer, inner]));
    }
    nests
}

fn name_of(nest: &Nest) -> String {
    let names: Vec<&str> = nest.iter().map(|region| region.name).collect();
    names.join("_")
}

/// The transaction of the nest that another task can conflict with: the refs of a
/// handler are its own.
fn transaction(nest: &Nest) -> Option<&'static Region> {
    nest.iter()
        .take_while(|region| region.name != "handler")
        .find(|region| is_transaction(region))
        .copied()
}

fn is_transaction(region: &Region) -> bool {
    ["atomic", "update"].contains(&region.name)
}

/// Whether the wait is in a transaction, and not in a dispose handler, which comes
/// after it.
fn inside(nest: &Nest) -> bool {
    is_transaction(nest[nest.len() - 1])
}

/// The waits that the last region of the nest allows.
fn waits_in(nest: &Nest) -> impl Iterator<Item = &'static Wait> {
    let innermost = nest[nest.len() - 1].name;
    let conflicts = transaction(nest).is_some();
    WAITS
        .iter()
        .filter(move |w| w.within.contains(&innermost) && (w.name != CONFLICT || conflicts))
}

/// The function that runs the nest, and `<nest>Plays`, which runs a case of it.
fn code_of(nest: &Nest) -> String {
    let nested = name_of(nest);
    // One function for all waits, as compiling takes most of the time.
    let waits = waits_in(nest).fold("0".to_string(), |rest, wait| {
        format!(
            "if what == \"{}\" {{ {} }} else {{ {rest} }}",
            wait.name, wait.code
        )
    });
    let inside = inside(nest);
    let mut region = if inside {
        format!(
            "{{\n  let first = if name.contains(\"True\") {{ slow.value }} else {{ 7 }}\n  \
             let w = {waits}\n  let gate = slow.value\n  w + first - gate\n}}"
        )
    } else {
        format!(
            "{{\n  let mark = ask(port, \"mark\")\n  let w = {waits}\n  \
             let gate = ask(port, \"gate\")\n  w + mark - gate\n}}"
        )
    };
    let outermost = nest.iter().position(|region| is_transaction(region));
    let mut declares = String::new();
    for (at, outer) in nest.iter().enumerate().rev() {
        let text = |text: &str| {
            text.replace("$Type", &format!("D{nested}{at}"))
                .replace("$make", &format!("{nested}{at}"))
                .replace("$l", &(at + 1).to_string())
                .replace("$inner", &region)
        };
        declares += &text(outer.declares);
        region = text(outer.code);
        if inside && outermost == Some(at) {
            region = format!(
                "{{\n  let mark = ask(port, \"mark\")\n  let whole = {region}\n  \
                 whole + mark - 7\n}}"
            );
        }
    }
    let inside_text = if inside { "True" } else { "False" };
    let conflict = match transaction(nest).map(|region| region.name) {
        Some("update") => "seen.update { n -> n + 100000 }",
        Some(_) => "other.update { n -> n + 1 }",
        None => "()",
    };
    format!(
        r#"{declares}
fn {nested}Runs(
  name: Str,
  what: Str,
  seen: Ref[Int],
  other: Ref[Int],
  lock: Ext[Int],
  port: Int,
  slow: Lazy[Int],
) -> Int {{
  let kept = Loud(name: "{{name}}: kept")
  let v = {region}
  seen.update {{ n -> n + 1000 }}
  if kept.name == "" {{ 0 }} else {{ v }}
}}

fn {nested}Plays(what: Str, after: Bool) -> () {{
  let name = "{nested} {{what}} {{after}}"
  ref seen = 0
  ref other = 0
  ext lock = 0
  let won = plays(
    name,
    after,
    {inside_text},
    {{ port, slow -> {nested}Runs(name, what, seen, other, lock, port, slow) }},
    {{ -> if what == "{CONFLICT}" {{ {conflict} }} }},
    {{ -> lock.update {{ n -> n + 1 }} }},
  )
  if won is Int {{ printLine("{{name}}: gave {{won}}, seen {{seen.use()}}, lock {{lock.use()}}") }}
}}
"#
    )
}

/// Whether `found` is what a case has to print.
fn fits(nest: &Nest, wait: &Wait, found: &[&str]) -> Result<(), Vec<String>> {
    let mut lines: Vec<String> = wait.prints.iter().map(|line| line.to_string()).collect();
    // What the regions add to the `seen` and `lock` they are at.
    let (mut seen, mut lock) = (0, 0);
    for (at, region) in nest.iter().enumerate().rev() {
        let level = at + 1;
        if region.name == "handler" {
            lines.push(format!("handler {level} gave 7, seen {seen}, lock {lock}"));
            (seen, lock) = (0, 0);
        }
        lines.push(format!("held {level} disposed"));
        seen += region.adds.0;
        lock += region.adds.1;
    }
    lines.push("kept disposed".into());
    // A handler runs after the commit, which the other task then can't undo.
    let conflicts = wait.name == CONFLICT && inside(nest);
    let by_other = match transaction(nest) {
        Some(region) if wait.name == CONFLICT && region.name == "update" => 100_000,
        _ => 0,
    };
    // Another task has taken the lock once.
    let last = |seen: i64| format!("gave 7, seen {}, lock {}", seen + by_other, lock + 1);
    let whole = last(seen);
    let fits = if conflicts {
        // An attempt that is discarded has run its dispose handlers too, so their
        // lines only have to be there. The specification doesn't say whether the
        // block of a cancelled task is rerun, so it may also have written nothing,
        // but not in an `ext` closure, which finishes in any case.
        let (end, found) = found.split_last().unwrap_or((&"", &[]));
        let kept = found.iter().filter(|line| **line == "kept disposed");
        let ends = if *end == whole {
            lines.iter().all(|line| found.contains(&line.as_str()))
        } else {
            nest[0].name != "ext" && *end == last(0)
        };
        ends && kept.count() == 1 && found.iter().all(|f| lines.iter().any(|line| line == f))
    } else {
        found
            .split_last()
            .is_some_and(|(end, found)| *end == whole && found == lines)
    };
    lines.push(whole);
    if fits { Ok(()) } else { Err(lines) }
}

/// Whether `found` shows that the cancellation came before the task had entered its
/// region: nothing but what is around the region was disposed of, and nothing written.
///
/// A region that is entered makes its `held` first, whose line comes in any case, also
/// when the region is cut off or its attempt discarded (§13.3). Were that line lost as
/// well, a region that is cut off would look the same: then it does each time, however
/// long the wait, and the case fails for that.
fn unmet(nest: &Nest, found: &[&str]) -> bool {
    inside(nest) && is_transaction(nest[0]) && found == ["kept disposed", "gave 7, seen 0, lock 1"]
}

/// The cases with `waits`, or all of them.
fn cases_of(waits: Option<&str>) -> Vec<Crossed> {
    let mut cases = Vec::new();
    for nest in nests() {
        for wait in waits_in(&nest).filter(|w| waits.is_none_or(|name| w.name == name)) {
            cases.extend([false, true].map(|after| (nest.clone(), wait, after)));
        }
    }
    cases
}

/// A nest, the wait in it, and whether the wait begins after the cancellation.
type Crossed = (Nest, &'static Wait, bool);

/// Runs the cases side by side in one program, and those that were not met again with
/// more `patience`: which are wrong in `mode`.
fn crossed(cases: &[Crossed], mode: Mode) -> Result<Vec<String>, String> {
    let mut wrong = Vec::new();
    let mut cases = cases.to_vec();
    for patience in [1, 5, 25] {
        let (unmet, found) = crossed_once(&cases, patience, mode)?;
        wrong.extend(found);
        cases = unmet;
        if cases.is_empty() {
            return Ok(wrong);
        }
    }
    let never = cases.iter().map(|(nest, wait, after)| {
        let name = name_of(nest);
        format!(
            "{name} {} {after} ({mode:?}) was never met: each time the task was cancelled \
             before it had entered its region, or one that it had entered was cut off \
             without a line of what it held",
            wait.name
        )
    });
    wrong.extend(never);
    Ok(wrong)
}

/// Runs the cases side by side in one program: which were not met, and which are wrong.
fn crossed_once(
    all: &[Crossed],
    patience: u32,
    mode: Mode,
) -> Result<(Vec<Crossed>, Vec<String>), String> {
    let mut app = format!("{MATRIX}\nfn patience() -> Int {{ {patience} }}\n");
    let mut starts = String::new();
    let mut cases = Vec::new();
    let mut written = HashSet::new();
    for (nest, wait, after) in all {
        let (nested, what) = (name_of(nest), wait.name);
        if written.insert(nested.clone()) {
            app += &code_of(nest);
        }
        let after = if *after { "True" } else { "False" };
        starts += &format!("    g.start {{ -> {nested}Plays(\"{what}\", {after}) }}\n");
        cases.push(format!("{nested} {what} {after}"));
    }
    app += &format!("\nfn main() {{\n  all(limit: 40) {{ g ->\n{starts}  }}\n}}\n");
    let (out, err) = child("crossed", &app, mode).map_err(|message| {
        // Without what the cases printed.
        let of_a_case = |line: &str| cases.iter().any(|name| line.starts_with(name));
        let lines: Vec<&str> = message.lines().filter(|line| !of_a_case(line)).collect();
        lines.join("\n")
    })?;
    let (mut again, mut wrong) = (Vec::new(), Vec::new());
    for (name, case) in cases.iter().zip(all) {
        let (nest, wait, _) = case;
        let start = format!("{name}: ");
        let found: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix(&start)).collect();
        if unmet(nest, &found) {
            again.push(case.clone());
        } else if let Err(expected) = fits(nest, wait, &found) {
            wrong.push(format!(
                "{name} ({mode:?})\n  expected {expected:?}\n  found    {found:?}"
            ));
        }
    }
    if !err.is_empty() {
        wrong.push(format!("{mode:?} wrote errors: {err}"));
    }
    Ok((again, wrong))
}

#[test]
fn every_region_finishes_before_a_cancellation_whatever_it_waits_for() {
    // §10.4: "It waits while the task is inside an atomic block or update closure,
    // an `ext` closure, a foreign call, or a dispose handler, and takes effect when
    // that finishes." "A cancelled task never runs on." "Cancellation unwinds the
    // task as a trap does, running dispose handlers and releasing `ext` locks".
    // §10.1.1: "reading a `Lazy` another task is computing [...] suspends only that
    // task". §13.3: each value is disposed of once, in reverse order of creation
    // (ruling 36). §9.5: "A value dropped inside is disposed of when the outermost
    // block or closure is over: after its commit or abort, and for an attempt that is
    // discarded, before the next one starts", in the order of the drops, and a waiting
    // cancellation takes effect after these handlers (ruling 53).
    // So the outermost region finishes whole, whatever happens in it, nothing after
    // it runs, and another task gets the lock.
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        match crossed(&cases_of(None), mode) {
            Ok(found) => wrong.extend(found),
            Err(message) => {
                wrong.push(message);
                // Each wait in a program of its own tells which of them ends it. The
                // other modes can wait.
                for wait in &WAITS {
                    match crossed(&cases_of(Some(wait.name)), mode) {
                        Ok(found) => wrong.extend(found),
                        Err(message) => wrong.push(format!("only {}: {message}", wait.name)),
                    }
                }
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

// ---- Refs that live and die in an atomic block (§9.5.1, §13.3) ----

/// A name, declarations with a function of that name, and what is printed for it,
/// in any order.
type Lived = (&'static str, &'static str, &'static [&'static str]);

/// The cases of `shared`, whose functions run one after the other in one program:
/// which are wrong. If the program breaks off, each runs in one of its own instead of
/// in the other modes, to tell which it was.
fn wrong_lived(name: &str, shared: &str, cases: &[Lived]) -> Vec<String> {
    let run = |cases: &[Lived], mode: Mode| -> Result<Vec<String>, String> {
        let codes: String = cases.iter().map(|case| case.1).collect();
        let calls: String = cases.iter().map(|c| format!("  {}()\n", c.0)).collect();
        let app = format!("{shared}{codes}\nfn main() {{\n{calls}}}\n");
        let (out, err) = child(name, &app, mode)?;
        let mut wrong = Vec::new();
        for (case, _, expected) in cases {
            let mut found = since_met(&out, case);
            let mut expected = expected.to_vec();
            found.sort_unstable();
            expected.sort_unstable();
            if found != expected {
                wrong.push(format!(
                    "{case} ({mode:?})\n  expected {expected:?}\n  found    {found:?}\n{err}"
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
                wrong.push(message);
                for case in cases {
                    let found = run(std::slice::from_ref(case), mode);
                    wrong.extend(found.unwrap_or_else(|m| vec![format!("only {}: {m}", case.0)]));
                }
                break;
            }
        }
    }
    wrong
}

/// Dispose handlers of values that a block dropped, whose own refs other tasks write.
/// They run after the block (§9.5, ruling 53), and what a handler prints tells how
/// often that ran.
const HANDLED: [Lived; 9] = [
    (
        "counts",
        r#"
pub opaque type Counts(name: Str) is Immediate on Dispose countsGone

fn countsGone(c: Counts) -> () {
  ref n = 0
  all { g -> g.start { -> n.update { x -> x + 1 } } }
  printLine("{c.name}: counted {n.use()}")
}

fn counts() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let c = Counts(name: "counts")
    if c.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("counts: seen {seen.use()}")
}
"#,
        &["counted 1", "seen 1"],
    ),
    (
        "updates",
        r#"
pub opaque type Updates(name: Str) is Immediate on Dispose updatesGone

fn updatesGone(u: Updates) -> () {
  ref n = 0
  all { g -> g.start { -> n.update { x -> x + 1 } } }
  printLine("{u.name}: counted {n.use()}")
}

fn updates() -> () {
  ref seen = 0
  seen.update { n ->
    let u = Updates(name: "updates")
    if u.name == "" { n } else { n + 1 }
  }
  printLine("updates: seen {seen.use()}")
}
"#,
        &["counted 1", "seen 1"],
    ),
    // "Resolving it always yields the latest value" (§9.1), also when the handler
    // has read the ref before.
    (
        "again",
        r#"
pub opaque type Again(name: Str) is Immediate on Dispose againGone

fn againGone(a: Again) -> () {
  ref n = 0
  let before = n.use()
  all { g -> for i in 1..3 { g.start { -> n.update { x -> x + i } } } }
  printLine("{a.name}: counted {before}, then {n.use()}")
}

fn again() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let a = Again(name: "again")
    if a.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("again: seen {seen.use()}")
}
"#,
        &["counted 0, then 6", "seen 1"],
    ),
    // The task sees what the handler wrote, and the handler what the task wrote.
    (
        "both",
        r#"
pub opaque type Both(name: Str) is Immediate on Dispose bothGone

fn bothGone(b: Both) -> () {
  ref n = 0
  n.update { x -> x + 10 }
  all { g -> g.start { -> n.update { x -> x * 2 } } }
  n.update { x -> x + 1 }
  printLine("{b.name}: counted {n.use()}")
}

fn both() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let b = Both(name: "both")
    if b.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("both: seen {seen.use()}")
}
"#,
        &["counted 21", "seen 1"],
    ),
    // A value with a count of its own.
    (
        "texts",
        r#"
pub opaque type Texts(name: Str) is Immediate on Dispose textsGone

fn textsGone(t: Texts) -> () {
  ref text = "{t.name} at first"
  all { g -> g.start { -> text.update { x -> "{x}, then more" } } }
  printLine("{text.use()}")
}

fn texts() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let t = Texts(name: "texts:")
    if t.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("texts: seen {seen.use()}")
}
"#,
        &["at first, then more", "seen 1"],
    ),
    // The value goes in the inner of two blocks, and its handler has one too.
    (
        "blocks",
        r#"
pub opaque type Blocks(name: Str) is Immediate on Dispose blocksGone

fn blocksGone(b: Blocks) -> () {
  ref n = 0
  ref m = 0
  all { g -> g.start { -> atomic { n.update { x -> x + 1 } } } }
  atomic {
    let k = n.use()
    m.update { x -> x + k + 1 }
  }
  printLine("{b.name}: counted {n.use()} and {m.use()}")
}

fn blocks() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    atomic {
      let b = Blocks(name: "blocks")
      if b.name == "" { seen.update { n -> n + 100 } }
      seen.update { n -> n + 1 }
    }
  }
  printLine("blocks: seen {seen.use()}")
}
"#,
        &["counted 1 and 2", "seen 2"],
    ),
    // The handler reads while a task writes.
    (
        "meanwhile",
        r#"
pub opaque type Meanwhile(name: Str) is Immediate on Dispose meanwhileGone

fn meanwhileGone(m: Meanwhile) -> () {
  ref n = 0
  ref back = 0
  all { g ->
    g.start { ->
      for i in 1..400 {
        n.update { x -> x + 1 }
        if i % 40 == 0 { sleep(nanos(200000)) }
      }
    }
    var last = 0
    for i in 1..400 {
      let now = n.use()
      if now < last { back.update { x -> x + 1 } }
      last = now
      if i % 40 == 0 { sleep(nanos(200000)) }
    }
  }
  printLine("{m.name}: counted {n.use()}, back {back.use()}")
}

fn meanwhile() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let m = Meanwhile(name: "meanwhile")
    if m.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("meanwhile: seen {seen.use()}")
}
"#,
        &["counted 400, back 0", "seen 1"],
    ),
    // The handler's own blocks read two refs that a task writes together.
    (
        "together",
        r#"
pub opaque type Together(name: Str) is Immediate on Dispose togetherGone

fn togetherGone(t: Together) -> () {
  ref a = 0
  ref b = 0
  ref apart = 0
  all { g ->
    g.start { ->
      for i in 1..400 {
        atomic {
          a.update { x -> x + 1 }
          b.update { x -> x + 1 }
        }
        if i % 40 == 0 { sleep(nanos(200000)) }
      }
    }
    for i in 1..400 {
      let same = atomic { a.use() == b.use() }
      if not same { apart.update { x -> x + 1 } }
      if i % 40 == 0 { sleep(nanos(200000)) }
    }
  }
  printLine("{t.name}: counted {a.use()} and {b.use()}, apart {apart.use()}")
}

fn together() -> () {
  ref seen = 0
  atomic {
    seen.update { n -> n + 1 }
    let t = Together(name: "together")
    if t.name == "" { seen.update { n -> n + 100 } }
  }
  printLine("together: seen {seen.use()}")
}
"#,
        &["counted 400 and 400, apart 0", "seen 1"],
    ),
    // Here the blocks do conflict, with one another. How often is open, so the
    // handler only tells of a wrong count.
    (
        "contends",
        r#"
pub opaque type Contends(name: Str) is Immediate on Dispose contendsGone

fn contendsGone(c: Contends) -> () {
  ref n = 0
  all { g -> g.start { -> n.update { x -> x + 1 } } }
  if n.use() != 1 { printLine("{c.name}: counted {n.use()}") }
}

fn contends() -> () {
  ref seen = 0
  all { g ->
    for i in 1..4 {
      g.start { ->
        for k in 1..5 {
          atomic {
            seen.update { n -> n + 1 }
            let c = Contends(name: "contends")
            if c.name == "" { seen.update { n -> n + 100 } }
          }
        }
      }
    }
  }
  printLine("contends: seen {seen.use()}")
}
"#,
        &["seen 20"],
    ),
];

#[test]
fn a_block_whose_dispose_handler_waits_for_tasks_commits_once() {
    // §9.5.1: "a conflict reruns the block". Here nothing outside touches what the
    // block uses: the refs are the dispose handler's own, and gone with it. So the
    // block runs and commits once, and its values are disposed of when it is over
    // (§9.5), before the code after it.
    // §9.1: "resolving it always yields the latest value within the lifetime of the
    // scope"; §10.1: a scope "awaits all of them before it completes".
    let wrong = wrong_lived("handled", "", &HANDLED);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Boxes of several sizes, which take the memory of the refs that are gone. `tally`
/// passes its ref on, so that it stays one.
const GONE: &str = r#"pub distinct type End

pub type One(a: Int, next: One | End)
pub type Two(a: Int, b: Int, next: Two | End)
pub type Three(a: Int, b: Int, c: Int, next: Three | End)
pub type Four(a: Int, b: Int, c: Int, d: Int, next: Four | End)

type Kept(one: One | End, two: Two | End, three: Three | End, four: Four | End)

fn keep(k: Kept, n: Int) -> Kept {
  Kept(
    one: One(a: n, next: k.one),
    two: Two(a: n, b: n, next: k.two),
    three: Three(a: n, b: n, c: n, next: k.three),
    four: Four(a: n, b: n, c: n, d: n, next: k.four),
  )
}

fn sum(o: One | End) -> Int { if o is One { o.a + sum(o.next) } else { 0 } }

fn sum(t: Two | End) -> Int { if t is Two { t.a + t.b + sum(t.next) } else { 0 } }

fn sum(t: Three | End) -> Int { if t is Three { t.a + t.b + t.c + sum(t.next) } else { 0 } }

fn sum(f: Four | End) -> Int { if f is Four { f.a + f.b + f.c + f.d + sum(f.next) } else { 0 } }

fn sums(k: Kept) -> Str { "{sum(k.one)} {sum(k.two)} {sum(k.three)} {sum(k.four)}" }

fn none() -> Kept { Kept(one: End, two: End, three: End, four: End) }

fn more(x: Ref[Int], k: Int) -> () { x.update { n -> n + k } }

fn read(x: Ref[Int]) -> Int { x.use() }

fn tally(k: Int) -> Int {
  ref x = 0
  more(x, k)
  read(x)
}

pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn loud(l: Loud) -> () { printLine(l.name) }
"#;

/// Blocks that call functions with refs of their own. `ran` tells how often.
const GONE_BEFORE: [Lived; 7] = [
    (
        "written",
        r#"
fn written() -> () {
  ref seen = 0
  let kept = atomic {
    let ran = Loud(name: "written: ran")
    var boxes = none()
    var total = 0
    for k in 1..200 {
      total = total + tally(k)
      boxes = keep(boxes, k)
    }
    seen.update { n -> n + total + ran.name.byteCount() - 12 }
    boxes
  }
  printLine("written: kept {sums(kept)}, seen {seen.use()}")
}
"#,
        &["ran", "kept 20100 40200 60300 80400, seen 20100"],
    ),
    // The refs are all gone before the boxes are made.
    (
        "first",
        r#"
fn first() -> () {
  ref seen = 0
  let kept = atomic {
    let ran = Loud(name: "first: ran")
    var total = 0
    for k in 1..200 { total = total + tally(k) }
    var boxes = none()
    for k in 1..200 { boxes = keep(boxes, k) }
    seen.update { n -> n + total + ran.name.byteCount() - 10 }
    boxes
  }
  printLine("first: kept {sums(kept)}, seen {seen.use()}")
}
"#,
        &["ran", "kept 20100 40200 60300 80400, seen 20100"],
    ),
    // Only read, so all that is left of a ref is the version that was read.
    (
        "reads",
        r#"
fn peek(k: Int) -> Int {
  ref x = k
  read(x)
}

fn reads() -> () {
  ref seen = 0
  let kept = atomic {
    let ran = Loud(name: "reads: ran")
    var boxes = none()
    var total = 0
    for k in 1..200 {
      total = total + peek(k)
      boxes = keep(boxes, k)
    }
    seen.update { n -> n + total + ran.name.byteCount() - 10 }
    boxes
  }
  printLine("reads: kept {sums(kept)}, seen {seen.use()}")
}
"#,
        &["ran", "kept 20100 40200 60300 80400, seen 20100"],
    ),
    // Values with a count of their own.
    (
        "texts",
        r#"
fn longer(t: Ref[Str]) -> () { t.update { x -> "{x} and more" } }

fn text(k: Int) -> Str {
  ref t = "text {k}"
  longer(t)
  t.use()
}

fn texts() -> () {
  ref seen: List[Str] = []
  let kept = atomic {
    let ran = Loud(name: "texts: ran")
    var boxes = none()
    for k in 1..200 {
      let t = text(k)
      seen.update { s -> s.append(t) }
      boxes = keep(boxes, k)
    }
    if ran.name == "" { none() } else { boxes }
  }
  let all = seen.use()
  var wrong = 0
  for k in 1..200 { if all[k - 1] != "text {k} and more" { wrong = wrong + 1 } }
  printLine("texts: kept {sums(kept)}, seen {all.count()}, wrong {wrong}")
}
"#,
        &["ran", "kept 20100 40200 60300 80400, seen 200, wrong 0"],
    ),
    // Each value is disposed of once.
    (
        "louds",
        r#"
fn renew(l: Ref[Loud], k: Int) -> () { l.update { old -> Loud(name: "louds: new {k}") } }

fn renewed(k: Int) -> Int {
  ref l = Loud(name: "louds: old {k}")
  renew(l, k)
  k
}

fn louds() -> () {
  ref seen = 0
  let kept = atomic {
    var boxes = none()
    var total = 0
    for k in 1..3 {
      total = total + renewed(k)
      boxes = keep(boxes, k)
    }
    seen.update { n -> n + total }
    boxes
  }
  printLine("louds: kept {sums(kept)}, seen {seen.use()}")
}
"#,
        &[
            "old 1",
            "new 1",
            "old 2",
            "new 2",
            "old 3",
            "new 3",
            "kept 6 12 18 24, seen 6",
        ],
    ),
    // "An aborted block discards all its ref changes" (§9.5.1), here an inner one
    // whose refs are gone.
    (
        "refused",
        r#"
type Refused(..Error)

fn refused() -> () {
  ref seen = 0
  let kept = atomic {
    let ran = Loud(name: "refused: ran")
    var boxes = none()
    var total = 0
    for k in 1..200 {
      let inner = atomic {
        let t = tally(k)
        seen.update { n -> n + t }
        if k % 2 == 0 { return Refused }
        t
      }
      if inner is Int { total = total + inner }
      boxes = keep(boxes, k)
    }
    seen.update { n -> n + total + ran.name.byteCount() - 12 }
    boxes
  }
  printLine("refused: kept {sums(kept)}, seen {seen.use()}")
}
"#,
        &["ran", "kept 20100 40200 60300 80400, seen 20000"],
    ),
    // Blocks that conflict with one another leave the refs of their attempts.
    (
        "contends",
        r#"
fn contends() -> () {
  ref seen = 0
  ref wrong = 0
  all { g ->
    for i in 1..4 {
      g.start { ->
        for j in 1..10 {
          let kept = atomic {
            let before = seen.use()
            var boxes = none()
            var total = 0
            for k in 1..50 {
              total = total + tally(k)
              boxes = keep(boxes, k)
            }
            seen.update { n -> before + total }
            boxes
          }
          if sums(kept) != "1275 2550 3825 5100" { wrong.update { n -> n + 1 } }
        }
      }
    }
  }
  printLine("contends: seen {seen.use()}, wrong {wrong.use()}")
}
"#,
        &["seen 51000, wrong 0"],
    ),
];

#[test]
fn refs_that_are_gone_before_their_block_commits_leave_the_memory_alone() {
    // §9.1: a ref lives as long as its scope, here a function called in the block.
    // §9.5.1: "An `atomic` block commits when its value is a success value", and "a
    // conflict reruns the block": with none, it runs once. §13.1 frees the ref when
    // the function ends, so its memory belongs to what the block makes next, and the
    // commit neither writes nor checks it there.
    let wrong = wrong_lived("gone", GONE, &GONE_BEFORE);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_dispose_handlers_closure_that_uses_the_value_compiles_and_its_trap_ends_the_handler() {
    // §6.4.1: "A closure may read captured `let` and `var` bindings", also the value
    // a dispose handler was given. §13.3 rule 5 (ruling 46): "The code that dropped
    // the value goes on as if the handler had ended". So both updates of `g` count,
    // and its lock is free after the first.
    let app = r#"pub opaque type Loud(name: Str) is Immediate on Dispose loud

fn zero(s: Str) -> Int { s.byteCount() - s.byteCount() }

fn loud(l: Loud) -> () {
  ext e = 1
  e.update { n -> n / zero(l.name) }
  printLine("not reached")
}

fn main() {
  ext g = 1
  g.update { n ->
    let l = Loud(name: "a")
    n + l.name.byteCount()
  }
  g.update { n -> n + 1 }
  printLine("g {g.use()}")
}
"#;
    in_children("handlers-closure", app, &ALL_MODES, |out, run| {
        assert_eq!(out, "g 3\n", "{run}");
    });
}

/// Closures inside a handler written as a closure, and inside a condition.
const CAPTURED: [Lived; 6] = [
    (
        "handler",
        r#"
pub opaque type Handler(n: Int) is Immediate on Dispose { l ->
  let k = l.n + 1
  let f = { x: Int -> x + k }
  printLine("handler: f {f(1)}")
}

fn handler() -> () {
  let l = Handler(n: 5)
  printLine("handler: made {l.n}")
}
"#,
        &["made 5", "f 7"],
    ),
    // A closure in a closure, and values with a count of their own.
    (
        "nested",
        r#"
pub opaque type Nested(name: Str, parts: List[Str]) is Immediate on Dispose { l ->
  let mark = "{l.name}!"
  let each = l.parts.map { p ->
    let ends = [1, 2].map { i -> "{p}{i}{mark}" }
    ends.join("-")
  }
  printLine("nested: {each.join(" ")}")
}

fn nested() -> () {
  let l = Nested(name: "n", parts: ["a", "b"])
  printLine("nested: made {l.parts.count()}")
}
"#,
        &["made 2", "a1n!-a2n! b1n!-b2n!"],
    ),
    (
        "refs",
        r#"
pub opaque type Refs(xs: List[Int]) is Immediate on Dispose { l ->
  ref sum = l.xs.count()
  let add = { x: Int -> sum.update { n -> n + x } }
  for x in l.xs { add(x) }
  printLine("refs: sum {sum.use()}")
}

fn refs() -> () {
  let l = Refs(xs: [10, 20, 30])
  printLine("refs: made {l.xs.count()}")
}
"#,
        &["made 3", "sum 63"],
    ),
    (
        "condition",
        r#"
pub distinct type Below(xs: List[Int], n: Int)
  where xs.all { x -> x < n }

fn below(xs: List[Int], n: Int) -> Str {
  on ConditionFailed { t -> "refused" }
  let b = Below(xs: xs, n: n)
  "{b.xs.count()} below {b.n}"
}

fn condition() -> () {
  printLine("condition: {below([1, 2, 3], 4)}")
  printLine("condition: {below([1, 4, 3], 4)}, as it should be")
}
"#,
        &["3 below 4", "refused, as it should be"],
    ),
    // Several conditions, the second with a closure in a closure.
    (
        "conditions",
        r#"
pub distinct type Parts(names: List[Str], known: List[Str])
  where {
    any: names.count() > 0
    all: names.all { n -> known.any { k -> k == n } }
  }

fn parts(names: List[Str], known: List[Str]) -> Str {
  on ConditionFailed { t -> "refused by {t.condition}" }
  let p = Parts(names: names, known: known)
  "{p.names.count()} known"
}

fn conditions() -> () {
  let known = ["a", "b", "c"]
  printLine("conditions: {parts(["c", "a"], known)}")
  printLine("conditions: {parts(["c", "d"], known)}")
  printLine("conditions: {parts([], known)}")
}
"#,
        &["2 known", "refused by all", "refused by any"],
    ),
    // `this` is the whole value (§3.10.1).
    (
        "alias",
        r#"
type Short = List[Int] where this.all { x -> x <= this.count() }

fn short(xs: List[Int]) -> Str {
  if Short(xs) is Invalid { "refused" } else { "{xs.count()} short" }
}

fn alias() -> () {
  printLine("alias: {short([1, 2, 3])}")
  printLine("alias: {short([1, 2, 4])}")
}
"#,
        &["3 short", "refused"],
    ),
];

#[test]
fn closures_in_a_handler_and_in_a_condition_capture_what_they_use() {
    // §6.4.1: "A closure may read captured `let` and `var` bindings." §11.5: "A
    // type declares its cleanup with an `on Dispose` clause that names a function
    // or a closure", whose bindings a closure in it may read as in a function.
    // §3.10.1: "Constructing a value that fails its `where` condition at runtime
    // traps with `ConditionFailed`", which names the condition (§3.10), and a
    // conversion to a conditioned alias returns `Invalid`; a closure in the
    // condition reads the fields, or `this`.
    let wrong = wrong_lived("captured", "", &CAPTURED);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Lazy values whose expressions capture a ref. `keep` and its boxes take the
/// memory of a ref that is given up too early (`GONE`).
const LAZY_REFS: [Lived; 5] = [
    (
        "number",
        r#"
fn number() -> () {
  ref x = 40
  more(x, 1)
  let v = lazy read(x) + 1
  let kept = keep(none(), 3)
  printLine("number: {v.value} {v.value}, kept {sums(kept)}")
}
"#,
        &["42 42, kept 3 6 9 12"],
    ),
    (
        "text",
        r#"
fn text() -> () {
  ref t = "text"
  t.update { s -> "{s} and more" }
  let v = lazy { "{t.use()} to read" }
  var kept = none()
  for k in 1..50 { kept = keep(kept, k) }
  printLine("text: {v.value}, kept {sums(kept)}")
}
"#,
        &["text and more to read, kept 1275 2550 3825 5100"],
    ),
    // §9.1: "resolving it always yields the latest value", here at the first read.
    (
        "latest",
        r#"
fn latest() -> () {
  ref x = 1
  let v = lazy x.use()
  let same = v
  x.update { n -> n + 1 }
  let kept = keep(none(), 3)
  let first = same.value
  x.update { n -> n + 1 }
  printLine("latest: {first} {v.value} {x.use()}, kept {sums(kept)}")
}
"#,
        &["2 2 3, kept 3 6 9 12"],
    ),
    // The ref is captured by a closure that the lazy expression captures.
    (
        "through",
        r#"
fn through() -> () {
  ref x = 20
  let add = { n: Int -> x.use() + n }
  let v = lazy add(1) + add(1)
  let kept = keep(none(), 3)
  printLine("through: {v.value}, kept {sums(kept)}")
}
"#,
        &["42, kept 3 6 9 12"],
    ),
    // The value of the ref has a dispose handler, which runs once, after the read.
    (
        "disposed",
        r#"
fn disposed() -> () {
  ref l = Loud(name: "disposed: gone")
  let v = lazy l.use { x -> x.name.byteCount() }
  let kept = keep(none(), 3)
  printLine("disposed: {v.value}, kept {sums(kept)}")
}
"#,
        &["14, kept 3 6 9 12", "gone"],
    ),
];

#[test]
fn a_lazy_value_keeps_the_ref_it_captures() {
    // §6.10 item 3: "A `lazy` expression captures like a closure (§6.4.1) … and one
    // that captures a ref, ext or dur binding is bindings-only". §9.1: a ref yields
    // "the latest value within the lifetime of the scope", and the scope has not
    // ended where `.value` is read. §6.10: "It is evaluated on the first read of
    // `.value` and cached".
    let wrong = wrong_lived("lazy-refs", GONE, &LAZY_REFS);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// `caught` reads a lazy value and says which trap it took. The read is in a
/// function that calls itself, which the optimizing tier does not inline: a read in
/// the handler's own block is the test after this one.
const LEFT: &str = r#"
fn reads(v: Lazy[Int], n: Int) -> Int { if n == 0 { v.value } else { reads(v, n - 1) } }

fn caught(v: Lazy[Int]) -> Str {
  on DivisionByZero { t -> "zero" }
  on Cycle { t -> "cycle" }
  "{reads(v, 3)}"
}
"#;

/// Lazy values whose computation ends without a value.
const LEFT_BEHIND: [Lived; 5] = [
    // Each read traps as the first did, not as one that waits for itself.
    (
        "again",
        r#"
fn again() -> () {
  var none = 0
  let v = lazy 10 / none
  printLine("again: {caught(v)} {caught(v)} {caught(v)}")
}
"#,
        &["zero zero zero"],
    ),
    // Two values, of which one computes the other.
    (
        "inner",
        r#"
fn inner() -> () {
  var none = 0
  let a = lazy 10 / none
  let b = lazy a.value + 1
  printLine("inner: {caught(b)} {caught(a)} {caught(b)}")
}
"#,
        &["zero zero zero"],
    ),
    // The trap is taken in the computation of another value, which goes on.
    (
        "within",
        r#"
fn within() -> () {
  var none = 0
  let a = lazy 10 / none
  let b = lazy caught(a).byteCount()
  printLine("within: {b.value} {caught(a)} {b.value}")
}
"#,
        &["4 zero 4"],
    ),
    // The task whose read trapped goes on and waits for one that reads too.
    (
        "other",
        r#"
fn other() -> () {
  var none = 0
  let v = lazy 10 / none
  let first = caught(v)
  ref second = ""
  all { g ->
    g.start { ->
      let found = caught(v)
      second.update { s -> found }
    }
  }
  printLine("other: {first} {second.use()}")
}
"#,
        &["zero zero"],
    ),
    // Another task writes `x` once, while the block's first attempt computes the
    // value. The attempt that commits has read `x` after that, and so has `v`, which
    // reads it last. If `v` is 1, it had read `x` before the write, which came too late
    // for the case: it was not met (`enough`). So one where `v` is always 1 fails, as
    // it is never met.
    (
        "rerun",
        r#"
fn rerun() -> () {
  let rounds = enough("rerun", 100, 14, { n -> rerunWith(n) })
}

fn rerunWith(rounds: Int) -> Bool {
  ref x = 1
  ref seen = 0
  ref begun: Bool = False
  let v = lazy {
    let s = spins(rounds)
    x.use() + s - s
  }
  all { g ->
    g.start { ->
      await(begun)
      sleep(millis(20))
      x.update { n -> n + 1 }
    }
    begun.update { b -> True }
    atomic {
      let before = x.use()
      let n = v.value
      seen.update { s -> s + before * 10 + n }
    }
  }
  printLine("rerun: seen {seen.use()}, value {v.value}")
  v.value != 1
}
"#,
        &["seen 22, value 2"],
    ),
];

#[test]
fn a_lazy_value_whose_computation_was_left_does_not_wait_for_itself() {
    // §6.10 item 5: "A trap during `.value` traps at the read", for each read and
    // each reader; it is item 6 alone, "A `lazy` expression whose evaluation reads
    // its own `.value`", that is a `Cycle` (§8.3), and none of these does. §8.3.1: a
    // handler takes the trap and its value becomes that of its block, so the task
    // goes on. §9.5.1: "a conflict reruns the block", which then reads the value
    // again.
    let wrong = wrong_lived(
        "lazy-left",
        &format!("{WAITING}{REPEATED}{LEFT}"),
        &LEFT_BEHIND,
    );
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_trap_handler_takes_the_trap_of_each_read_in_its_own_block() {
    // §6.10 item 5: "A trap during `.value` traps at the read". §8.3.1: a trap
    // handler "covers the rest of its block", so also a read that is written there
    // and not in a function it calls, the first and every later one.
    let app = r#"fn read(v: Lazy[Int]) -> Int {
  on DivisionByZero { t -> -1 }
  v.value + 0
}

fn main() {
  var none = 0
  let v = lazy 10 / none
  for i in 1..3 { printLine("{i}: {read(v)}") }
}
"#;
    in_children("lazy-own-block", app, &ALL_MODES, |out, run| {
        assert_eq!(out, "1: -1\n2: -1\n3: -1\n", "{run}");
    });
}

#[test]
fn a_trap_that_a_handler_passes_on_goes_to_the_next_outer_handler() {
    // §8.3.1: "Inside a handler, `emit t` passes the trap on to the next outer handler",
    // so none runs twice, whichever other handlers the block has. That for
    // `DivisionByZero` takes no `OutOfBounds`.
    let app = r#"fn general(xs: List[Int]) -> Int {
  on Trap { t ->
    printLine("first")
    emit t
  }
  on DivisionByZero { t -> 2 }
  xs[3]
}

fn generalLast(xs: List[Int]) -> Int {
  on DivisionByZero { t -> 2 }
  on Trap { t ->
    printLine("first")
    emit t
  }
  xs[3]
}

fn special(xs: List[Int]) -> Int {
  on OutOfBounds { t ->
    printLine("first")
    emit t
  }
  on DivisionByZero { t -> 2 }
  xs[3]
}

fn alone(xs: List[Int]) -> Int {
  on Trap { t ->
    printLine("first")
    emit t
  }
  xs[3]
}

fn around(name: Str, f: (List[Int]) -> Int) -> () {
  printLine(name)
  on Trap { t -> printLine("outer") }
  printLine("not reached {f([])}")
}

fn main() {
  around("general", general)
  around("generalLast", generalLast)
  around("special", special)
  around("alone", alone)
}
"#;
    let expected = ["general", "generalLast", "special", "alone"]
        .map(|name| format!("{name}\nfirst\nouter\n"))
        .concat();
    in_children("trap-passed-on", app, &ALL_MODES, |out, run| {
        assert_eq!(out, expected, "{run}");
    });
}

#[test]
fn a_trap_handler_passes_on_the_trap_it_was_given() {
    // §8.3.1: "Inside a handler, `emit t` passes the trap on to the next outer handler":
    // the one in `t`, whatever other trap the handler's own code had and took before.
    let app = r#"fn divides(by: Int) -> Int { 100 / by }

fn third(xs: List[Int]) -> Int { xs[3] }

fn takes() -> Int {
  on OutOfBounds { u -> 1 }
  third([])
}

fn called() -> Int {
  on DivisionByZero { t ->
    let n = takes()
    printLine("took {n}")
    emit t
  }
  divides(0)
}

fn inBlock() -> Int {
  on DivisionByZero { t ->
    let n = {
      on OutOfBounds { u -> 1 }
      third([])
    }
    printLine("took {n}")
    emit t
  }
  divides(0)
}

fn nothing() -> Int {
  on DivisionByZero { t ->
    printLine("took nothing")
    emit t
  }
  divides(0)
}

fn around(name: Str, f: () -> Int) -> () {
  printLine(name)
  on DivisionByZero { t -> printLine("divided") }
  on OutOfBounds { t -> printLine("out of bounds") }
  printLine("not reached {f()}")
}

fn main() {
  around("called", called)
  around("inBlock", inBlock)
  around("nothing", nothing)
}
"#;
    let expected = "called\ntook 1\ndivided\ninBlock\ntook 1\ndivided\n\
                    nothing\ntook nothing\ndivided\n";
    in_children("trap-given", app, &ALL_MODES, |out, run| {
        assert_eq!(out, expected, "{run}");
    });
}

#[test]
fn a_signal_handler_covers_only_the_trap_handlers_after_it() {
    // §11.3: a signal handler "covers the rest of its block", so what a trap handler
    // that stands before it emits goes to the one around the block, whatever other
    // handlers follow. In `after` and `between` the trap handler that runs stands after
    // the signal handler and is covered.
    let app = r#"type Mark(..Signal, name: Str)

fn third(xs: List[Int]) -> Int { xs[3] }

fn before() -> Int {
  on Trap { t ->
    emit Mark(name: "handled")
    2
  }
  on Mark { m -> printLine("inner {m.name}") }
  third([])
}

fn beside() -> Int {
  on Trap { t ->
    emit Mark(name: "handled")
    2
  }
  on Mark { m -> printLine("inner {m.name}") }
  on DivisionByZero { t -> 3 }
  third([])
}

fn after() -> Int {
  on Mark { m -> printLine("inner {m.name}") }
  on Trap { t ->
    emit Mark(name: "handled")
    2
  }
  third([])
}

fn between() -> Int {
  on DivisionByZero { t -> 3 }
  on Mark { m -> printLine("inner {m.name}") }
  on Trap { t ->
    emit Mark(name: "handled")
    2
  }
  third([])
}

fn main() {
  on Mark { m -> printLine("outer {m.name}") }
  printLine("before {before()}")
  printLine("beside {beside()}")
  printLine("after {after()}")
  printLine("between {between()}")
}
"#;
    let expected = "outer handled\nbefore 2\nouter handled\nbeside 2\n\
                    inner handled\nafter 2\ninner handled\nbetween 2\n";
    in_children("trap-handler-signals", app, &ALL_MODES, |out, run| {
        assert_eq!(out, expected, "{run}");
    });
}

#[test]
fn an_ext_can_be_read_in_what_it_is_swapped_for() {
    // §9.6: "the closure runs exactly once while holding the lock" and "these locks never
    // nest and cannot deadlock". The read is over before the swap, whose argument it is,
    // and §9.3: `swap` places "a new value and return[s] the old one". A program that is
    // stuck is killed (`modes::run_to_end`).
    let app = r#"fn main() {
  ext n = 1
  let old = n.swap(n.use() + 1)
  printLine("{old} {n.use()}")
}
"#;
    in_children("ext-swap-own", app, &ALL_MODES, |out, run| {
        assert_eq!(out, "1 2\n", "{run}");
    });
}

/// Updates that replace a value with a dispose handler. Each prints when the old
/// value goes and when the code after the update runs. The value the ref has in the
/// end is called `new` and goes with the ref, at the end of its scope (§13.1). "A call
/// in tail position ends the scope before it starts" (§13.1, §5.6.3 rule 1), so a scope
/// that holds a ref does not end with the call that prints, but with `()`.
const REPLACED: [Lived; 5] = [
    (
        "update",
        r#"
fn update() -> () {
  ref l = Loud(name: "update: 1 old")
  l.update { old -> Loud(name: "update: new") }
  printLine("update: 2 after")
  ()
}
"#,
        &["1 old", "2 after", "new"],
    ),
    // Each round gives up the value of the one before.
    (
        "rounds",
        r#"
fn rounds() -> () {
  ref l = Loud(name: "rounds: 0 old")
  for i in 1..3 {
    l.update { old -> Loud(name: if i < 3 { "rounds: {i * 2} old" } else { "rounds: new" }) }
    printLine("rounds: {i * 2 - 1} after")
  }
}
"#,
        &[
            "0 old", "1 after", "2 old", "3 after", "4 old", "5 after", "new",
        ],
    ),
    // The value is a part of another.
    (
        "part",
        r#"
type Held(l: Loud, n: Int)

fn part() -> () {
  ref h = Held(l: Loud(name: "part: 1 old"), n: 1)
  h.update { old -> Held(l: Loud(name: "part: new"), n: old.n + 1) }
  printLine("part: 2 after")
  ()
}
"#,
        &["1 old", "2 after", "new"],
    ),
    // The closure reads the old value, whose name goes into the new one.
    (
        "read",
        r#"
fn read() -> () {
  ref l = Loud(name: "read: 1 old")
  l.update { old -> Loud(name: "{old.name.replace("1 old", "")}new") }
  printLine("read: 2 after")
  ()
}
"#,
        &["1 old", "2 after", "new"],
    ),
    // The ref is one that a function was given.
    (
        "given",
        r#"
fn renew(l: Ref[Loud]) -> () {
  l.update { old -> Loud(name: "given: new") }
  printLine("given: 2 after")
}

fn given() -> () {
  ref l = Loud(name: "given: 1 old")
  renew(l)
  printLine("given: 3 returned")
  ()
}
"#,
        &["1 old", "2 after", "3 returned", "new"],
    ),
];

#[test]
fn an_update_disposes_of_the_value_it_replaces_before_the_code_after_it() {
    // §13.3: "When the last reference to a value goes away, the runtime runs the
    // type's `on Dispose` handler", and for `Immediate` "At the drop, on the thread
    // that dropped the last reference". §9.3: `update` replaces "the value with the
    // closure's result", so the ref's reference to the old value ends there, and no
    // binding holds it.
    let loud = "pub opaque type Loud(name: Str) is Immediate on Dispose loud\n\n\
                fn loud(l: Loud) -> () { printLine(l.name) }\n";
    let codes: String = REPLACED.iter().map(|case| case.1).collect();
    let calls: String = REPLACED.iter().map(|c| format!("  {}()\n", c.0)).collect();
    let app = format!("{loud}{codes}\nfn main() {{\n{calls}}}\n");
    let expected: Vec<String> = REPLACED
        .iter()
        .flat_map(|(name, _, lines)| lines.iter().map(move |line| format!("{name}: {line}")))
        .collect();
    in_children("replaced", &app, &ALL_MODES, |out, run| {
        assert_eq!(out.lines().collect::<Vec<_>>(), expected, "{run}");
    });
}
