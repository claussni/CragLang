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

//! Linear resources: resource forms, `ext`-owned resources and their
//! release (Specification Chapter 23, the part `Store` needs; plan
//! `resource-forms`), and what a resource type declares (plan
//! `resource-declaration`). The codes E0660–E0680 are those of the decisions
//! "Diagnostic codes of Chapter 23", "Diagnostic codes of Chapter 23:
//! the rulings", "Diagnostic codes of Chapter 23: rulings 10 to 12" and
//! "Diagnostic codes of Chapter 23: ruling 14" in
//! `docs/agents/decisions.md`; those from E0683 on are those of the plan
//! `resource-declaration` ("Diagnostics").
//!
//! `tests/resources/` is the must-refuse table: one small program per
//! file, after the shared resource type `RES`, in two groups. The
//! leading comment of a program cites the sentence of the specification
//! or the ruling that decides it, and a refused program states in
//! brackets the codes it is refused with, all of them; the two tests at
//! the end of this file walk the groups. A program that breaks two rules
//! where neither the specification nor a ruling says which is reported
//! is not in the table: it is a test of this file that takes either
//! code.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use common::modes::{ALL_MODES, child};
use crag_driver::{Project, Repl, Scratch};

/// The test process ends if the tests take longer than this together. They take a
/// few minutes, and longer beside other builds.
const WATCHDOG_SECS: u64 = 600;

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\n";

/// The resource type the programs share (§23.2, the shape of the `File`
/// and `Db` examples): an acquirer that can fail, one that cannot, a
/// borrowing function, the consume function of `Closable` and the
/// `Dispose` backstop. `close` and `abandonRes` print, so a run shows
/// which of them ran; `close` traps on a `Res` of 0.
const RES: &str = r#"import std.io
import std.resource

type MakeError(..Error, n: Int)

opaque type Res(n: Int) is { Closable, Immediate } on Dispose abandonRes

fn make(n: Int) -> Res | MakeError {
  if n < 0 { return MakeError(n: n) }
  Res(n: n)
}

fn fresh() -> Res {
  Res(n: 1)
}

fn read(r: Res) -> Int {
  r.n
}

fn close(r: Res) -> () | CloseError {
  printLine("closing")
  if r.n == 13 { return CloseError(message: "unlucky") }
  let part = 100 / r.n
  ()
}

fn abandonRes(r: Res) -> () {
  printLine("abandoned")
}

"#;

/// The codes and messages of the diagnostics of a one-module project.
fn diagnose(name: &str, source: &str) -> Vec<(String, String)> {
    diagnose_modules(name, &[("app.crag", source)])
}

/// The codes and messages of the diagnostics of the project `demo` with
/// the module files given: `lib.crag` is the module `demo.lib`.
fn diagnose_modules(name: &str, modules: &[(&str, &str)]) -> Vec<(String, String)> {
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let mut files = vec![("package.crag", MANIFEST)];
    files.extend_from_slice(modules);
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
        .collect();
    common::diagnose(&format!("res-{name}"), &files).unwrap()
}

fn codes(found: &[(String, String)]) -> Vec<&str> {
    found.iter().map(|(code, _)| code.as_str()).collect()
}

/// The message of the diagnostic `code` of the program. The program is
/// valid but for the rule it breaks: it parses and its imports resolve.
fn refused(name: &str, source: &str, code: &str) -> String {
    let found = diagnose(name, source);
    for other in ["E0001", "E0101"] {
        assert!(!codes(&found).contains(&other), "{name}: {found:?}");
    }
    match found.iter().find(|(c, _)| c == code) {
        Some((_, message)) => message.clone(),
        None => panic!("{name}: no {code} among {found:?}"),
    }
}

/// Asserts that the program is refused with exactly the codes of `all`,
/// each at least once.
fn refused_with_exactly(name: &str, found: &[(String, String)], all: &[&str]) {
    let mut reported = codes(found);
    reported.sort_unstable();
    reported.dedup();
    let mut stated = all.to_vec();
    stated.sort_unstable();
    assert_eq!(reported, stated, "{name}: {found:?}");
}

/// Asserts that the program is refused, and by no code outside `either`:
/// it breaks the rules of those codes with one expression, and neither
/// the specification nor a ruling says which of them is reported.
fn refused_by_one_of(name: &str, source: &str, either: &[&str]) {
    let found = diagnose(name, source);
    assert!(!found.is_empty(), "{name}: accepted");
    for code in codes(&found) {
        assert!(either.contains(&code), "{name}: {found:?}");
    }
}

/// As `refused`, for a function written after the shared resource type.
fn refused_with_res(name: &str, body: &str, code: &str) -> String {
    refused(name, &format!("{RES}{body}"), code)
}

/// `crag run` on the shared resource type and `body`, which holds `main`.
fn run(name: &str, body: &str) -> Output {
    run_modules(name, &[("app.crag", &format!("{RES}{body}"))], &[])
}

/// `crag run` on the project `demo` with the module files given, `app.crag`
/// with its `main` among them, and the variables of `set` set to 1.
fn run_modules(name: &str, modules: &[(&str, &str)], set: &[&str]) -> Output {
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let manifest = format!("{MANIFEST}main demo.app\n");
    let mut files = vec![("package.crag", manifest.as_str())];
    files.extend_from_slice(modules);
    let dir = common::project(&format!("res-run-{name}"), &files);
    let output = Command::new(env!("CARGO_BIN_EXE_crag"))
        .arg("run")
        .current_dir(&dir)
        .env("CRAG_HOME", dir.join("home"))
        .envs(set.iter().map(|variable| (variable, "1")))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    output
}

/// The variables set in each mode: both tiers, each without torture and with.
const MODES: [&[&str]; 4] = [
    &[],
    &["CRAG_TORTURE"],
    &["CRAG_OPT"],
    &["CRAG_TORTURE", "CRAG_OPT"],
];

/// What goes wrong when the project runs in both tiers, each with torture and
/// without: every run should succeed and print the lines of `expected`, in this
/// order or, with `sorted`, in any.
fn wrong_runs(
    name: &str,
    modules: &[(&str, &str)],
    expected: &[String],
    sorted: bool,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for set in MODES {
        let output = run_modules(name, modules, set);
        let found = stdout(&output);
        let mut lines: Vec<&str> = found.lines().collect();
        if sorted {
            lines.sort_unstable();
        }
        if !output.status.success() || lines != expected {
            wrong.push(format!(
                "{name} {set:?}: {}\n  expected {expected:?}\n  found    {}",
                output.status,
                all_of(&output)
            ));
        }
    }
    wrong
}

/// Asserts that the project prints `expected` in all four modes.
fn prints(name: &str, modules: &[(&str, &str)], expected: &[&str]) {
    let expected: Vec<String> = expected.iter().map(|line| line.to_string()).collect();
    let wrong = wrong_runs(name, modules, &expected, false);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn all_of(output: &Output) -> String {
    format!(
        "{}{}",
        stdout(output),
        String::from_utf8_lossy(&output.stderr)
    )
}

// ---- Accepted programs ----

#[test]
fn the_binding_form_checks_clean() {
    // §23.3.1: "The initializer follows `let … else` (§7.1.1) … the
    // `else` part runs when the value is not the resource member,
    // receives the remainder (the error members) and must leave"; the
    // example `ext f = File.open(path) else e { return e }`. §23.3.2:
    // `let n = f.use { h -> h.read(16) }`. §23.3.4: the example's
    // `let done = f.close()`, `if done is CloseError { return done }`.
    // §23.8 item 8: "Appendix D.2 allows it in form bodies and an `else`
    // part on `ext` initializers", so E0806 does not fire here.
    let body = "fn good() -> Int | MakeError | CloseError {\n  \
                ext r = make(1) else e { return e }\n  \
                let n = r.use { h -> h.read() }\n  \
                let done = r.close()\n  \
                if done is CloseError { return done }\n  n\n}\n";
    assert_eq!(diagnose("good", &format!("{RES}{body}")), []);
}

#[test]
fn an_else_part_on_var_or_ref_is_still_e0806() {
    // Appendix D.2: `varDecl = "var" name (":" type)? "=" expr`, and on
    // `refDecl`: "else: ext and dur only, §23.3.1, §21.2".
    for binding in ["var", "ref"] {
        let source =
            format!("fn f() -> Int {{\n  {binding} x = 1 else e {{ return 1 }}\n  0\n}}\n");
        let found = diagnose(&format!("else-{binding}"), &source);
        assert_eq!(codes(&found), ["E0806"], "{binding}: {found:?}");
    }
}

#[test]
fn consume_is_a_keyword_only_before_a_form_function() {
    // §23.2 rule 1: "`consume` is a contextual keyword, valid only before
    // a function in a form body (§2.5)". §2.5: "Contextual keywords, such
    // as consume in a form body …, are reserved only in their position".
    // Appendix D.2: `formFn = "consume"? name "(" params? ")" "->" type`.
    let source = "form Ending[T] {\n  consume end(t: T) -> ()\n}\n\
                  fn f() -> Int {\n  let consume = 1\n  consume + 1\n}\n";
    assert_eq!(diagnose("consume-keyword", source), []);
}

#[test]
fn a_type_that_only_defines_close_is_no_resource() {
    // §23.2 rule 2: "A resource form is nominal. A type fits it only by
    // declaring it with `is`; defining the functions is not enough."
    // §23.1 item 4: "Types that do not opt in are unchanged."
    let source = "import std.resource\n\nopaque type Plain(n: Int)\n\n\
                  fn close(p: Plain) -> () | CloseError {\n  ()\n}\n\n\
                  fn f() -> Int {\n  let p = Plain(n: 1)\n  let done = p.close()\n  p.n\n}\n";
    assert_eq!(diagnose("no-resource", source), []);
}

// ---- §23.1, §23.3.1: bindings and acquirer positions ----

#[test]
fn a_let_var_or_ref_of_a_resource_type_is_e0660_and_suggests_ext() {
    // §23.1 item 1: "Only an `ext` binding (§9.6) names a resource. A
    // `let`, `var` or `ref` binding of a resource type is a compile
    // error". §23.7: "A `let`, `var` or `ref` binding of a resource type.
    // The message suggests `ext`."
    for binding in ["let", "var", "ref"] {
        let body = format!("fn f() -> Int {{\n  {binding} r = fresh()\n  0\n}}\n");
        let message = refused_with_res(&format!("bind-{binding}"), &body, "E0660");
        assert!(message.contains("ext"), "{binding}: {message}");
    }
}

#[test]
fn an_acquirer_call_or_constructor_elsewhere_is_e0662() {
    // §23.3.1: "An acquirer call or the constructor of a resource type is
    // allowed in exactly two positions …, and anywhere else is a compile
    // error: 1. as the initializer of an `ext` binding; 2. as the result
    // expression of an acquirer". §23.7: "An acquirer call or resource
    // constructor outside the initializer of an `ext` binding, the result
    // of an acquirer …".
    let cases = [
        ("argument", "fn f() -> Int {\n  read(fresh())\n}\n"),
        (
            "in-let",
            "fn f() -> Int {\n  let n = fresh().read()\n  n\n}\n",
        ),
        ("constructor", "fn f() -> Int {\n  read(Res(n: 1))\n}\n"),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("position-{name}"), body, "E0662");
    }
}

#[test]
fn an_ext_initializer_with_error_members_and_no_else_is_e0673() {
    // §23.3.1: "Without `else`, the initializer's type must have no other
    // members." §23.7: "an ext initializer with other members and no else
    // part".
    let body = "fn f() -> () | CloseError {\n  ext r = make(1)\n  r.close()\n}\n";
    refused_with_res("no-else", body, "E0673");
}

// ---- §23.3.2: using a binding ----

#[test]
fn a_borrowing_call_on_the_binding_is_e0675() {
    // §23.3.2: "Calling it on the binding itself, as `f.read(16)`, is a
    // compile error, so every lock a program takes is visible." §23.8
    // item 1: "No call sugar. … `f.read(16)` on the binding is a compile
    // error (§23.3.2). The only calls made on the binding itself are
    // consume calls."
    let body = "fn f() -> Int | CloseError {\n  ext r = fresh()\n  let n = r.read()\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  n\n}\n";
    refused_with_res("call-sugar", body, "E0675");
}

#[test]
fn a_resource_binding_offers_only_use_with_a_closure() {
    // §23.3.2: "Of the access functions of §9.3 a resource binding offers
    // only `use` with a closure; the closure-less use() would hand the
    // value out, so it does not exist for it. `update`, `swap` and
    // `empty` would move a resource into or out of the binding, so they
    // do not exist for it."
    let cases = [
        ("use", "let n = r.use().read()"),
        ("update", "r.update { h -> h }"),
        ("swap", "r.swap(fresh())"),
        ("empty", "r.empty()"),
    ];
    for (name, statement) in cases {
        let body = format!(
            "fn f() -> () | CloseError {{\n  ext r = fresh()\n  {statement}\n  r.close()\n}}\n"
        );
        refused_with_res(&format!("access-{name}"), &body, "E0675");
    }
}

#[test]
fn the_plain_call_forms_of_the_access_functions_are_e0675_too() {
    // §23.3.2: "Of the access functions of §9.3 a resource binding offers
    // only `use` with a closure; the closure-less use() would hand the
    // value out, so it does not exist for it. `update`, `swap` and
    // `empty` would move a resource into or out of the binding, so they
    // do not exist for it." §9.3 gives them as functions,
    // `swap[T](r: Ref[T], new: T) -> T`, so `use(r)` is the same call as
    // `r.use()`. In the first program the value handed out would become
    // a second owner of the one resource.
    let cases = [
        ("use-rebound", "ext r2 = use(r)\n  let a = r2.close()"),
        ("use", "let n = use(r).read()"),
        ("update", "update(r) { h -> h }"),
        ("swap", "swap(r, fresh())"),
        ("empty", "empty(r)"),
    ];
    for (name, statement) in cases {
        let body = format!(
            "fn f() -> () | CloseError {{\n  ext r = fresh()\n  {statement}\n  r.close()\n}}\n"
        );
        refused_with_res(&format!("plain-access-{name}"), &body, "E0675");
    }
}

#[test]
fn the_closure_less_use_does_not_exist_for_an_ext_parameter_either() {
    // §23.3.2: "a resource binding offers only `use` with a closure; the
    // closure-less use() would hand the value out, so it does not exist
    // for it." §23.3.3 rule 4: a function that needs "the binding itself
    // … takes a parameter of type `Ext[T]` and is called with the
    // binding", so the parameter is that resource binding. Nothing is
    // returned, stored or captured here, so §23.3.2 is the one rule
    // broken.
    for (name, call) in [("plain", "use(p)"), ("method", "p.use()")] {
        let body = format!("fn peek(p: Ext[Res]) -> Int {{\n  {call}.read()\n}}\n");
        refused_with_res(&format!("parameter-use-{name}"), &body, "E0675");
    }
}

#[test]
fn a_resource_taken_out_of_an_ext_parameter_and_returned_is_refused() {
    // §23.3.2: "the closure-less use() would hand the value out, so it
    // does not exist for it" (E0675). §23.3.3 rule 1: "A borrow cannot be
    // stored in a data structure or a ref, returned, or captured by a
    // closure that escapes"; rule 4, of an `Ext[T]` parameter: "It
    // borrows in the same way"; §23.7: "an acquirer that returns a
    // borrow" (E0661). The program breaks both rules; the spec does not
    // say which of them is reported, so either code refuses it.
    let body = "fn steal(p: Ext[Res]) -> Res {\n  use(p)\n}\n";
    let found = diagnose("parameter-steal", &format!("{RES}{body}"));
    for other in ["E0001", "E0101"] {
        assert!(!codes(&found).contains(&other), "{found:?}");
    }
    assert!(
        codes(&found)
            .iter()
            .any(|code| ["E0675", "E0661"].contains(code)),
        "{found:?}"
    );
}

// ---- §23.3.4: release ----

#[test]
fn a_resource_never_released_is_e0663_naming_the_end_of_the_scope() {
    // §23.3.4 rule 1: "On every path out of the binding's scope, exactly
    // one consume function of the form has run: normal completion, …".
    // §23.7: "A resource not released on some path. The message names the
    // exit, either a `return` or the end of the scope, and lists the
    // consume functions that would end it."
    let body = "fn f() -> Int {\n  ext r = fresh()\n  r.use { h -> h.read() }\n}\n";
    let message = refused_with_res("leak", body, "E0663");
    assert!(message.contains("end"), "{message}");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn a_return_path_without_a_release_is_e0663_naming_the_return() {
    // §23.3.4 rule 1: "… exactly one consume function of the form has
    // run: normal completion, `return`, an `else` part, and an error
    // value leaving the block." §23.7: "The message names the exit,
    // either a `return` or the end of the scope, and lists the consume
    // functions that would end it."
    let body = "fn f(flag: Bool) -> Int | CloseError {\n  ext r = fresh()\n  \
                if flag { return 0 }\n  let done = r.close()\n  \
                if done is CloseError { return done }\n  1\n}\n";
    let message = refused_with_res("leak-return", body, "E0663");
    assert!(message.contains("return"), "{message}");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn an_error_passed_on_with_the_resource_live_is_e0663() {
    // §23.3.4 rule 1: "On every path out of the binding's scope, exactly
    // one consume function of the form has run: normal completion,
    // `return`, an `else` part, and an error value leaving the block."
    // §8.2: "`pass` inside a `case` hands every unhandled alternative to
    // the caller". §23.6: "Normal completion, `return`, an `else` part,
    // an error value: Checked: a consume function must have run on the
    // path". The `MakeError` of `other` leaves `f` through `pass` before
    // `r.close()`. §23.7: the message "lists the consume functions that
    // would end it"; it gives no wording for this exit.
    let body = "fn other(n: Int) -> Int | MakeError {\n  \
                if n < 0 { return MakeError(n: n) }\n  n\n}\n\n\
                fn f(n: Int) -> Int | MakeError | CloseError {\n  \
                ext r = make(1) else e { return e }\n  \
                let v = case other(n) {\n    i: Int -> i\n    pass\n  }\n  \
                let done = r.close()\n  \
                if done is CloseError { return done }\n  v\n}\n";
    let message = refused_with_res("leak-pass", body, "E0663");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn a_release_on_one_arm_only_is_e0667_naming_the_arm() {
    // §23.3.4 rule 3: "Where paths join (`if` and `else`, `case` arms),
    // the binding must be in the same state on all of them. A resource
    // released on one arm only is a compile error that names the other
    // arm." §23.7: "Paths that join with the binding in different states.
    // The message names the arm that releases it."
    // In the first program the other arm is the `else` arm (rule 3); in
    // the second the `else` arm is the one that releases (§23.7).
    let cases = [
        (
            "if-arm",
            "if flag {\n    let done = r.close()\n  } else {\n    let n = r.use { h -> h.read() }\n  }",
        ),
        (
            "else-arm",
            "if flag {\n    let n = r.use { h -> h.read() }\n  } else {\n    let done = r.close()\n  }",
        ),
    ];
    for (name, statement) in cases {
        let body =
            format!("fn f(flag: Bool) -> Int {{\n  ext r = fresh()\n  {statement}\n  0\n}}\n");
        let message = refused_with_res(&format!("join-{name}"), &body, "E0667");
        assert!(message.contains("else"), "{name}: {message}");
    }
}

#[test]
fn a_second_release_is_e0664_naming_the_first() {
    // §23.3.4 rule 2: "After a consume call the binding is dead, and any
    // later use is a compile error." §23.7: "A resource used after its
    // release, or released twice. The message names the earlier consume
    // call."
    let body = "fn f() -> Int {\n  ext r = fresh()\n  let first = r.close()\n  \
                let second = r.close()\n  0\n}\n";
    let message = refused_with_res("twice", body, "E0664");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn a_use_after_the_release_is_e0664_naming_the_release() {
    // §23.1 item 3: "The compiler checks that one of them has run on
    // every path out of the owner's scope, and that nothing uses the
    // resource afterwards." §23.7: "A resource used after its release …
    // The message names the earlier consume call."
    let body = "fn f() -> Int {\n  ext r = fresh()\n  let done = r.close()\n  \
                r.use { h -> h.read() }\n}\n";
    let message = refused_with_res("use-after", body, "E0664");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn a_release_in_a_loop_over_an_outer_binding_is_e0670() {
    // §23.3.4 rule 2: "A consume call or a move inside a loop, on a
    // binding declared outside it, is a compile error." §23.7: "A consume
    // call or a move inside a loop or a closure".
    let body = "fn f() -> Int {\n  ext r = fresh()\n  for i in [1, 2] {\n    \
                let done = r.close()\n  }\n  0\n}\n";
    refused_with_res("loop", body, "E0670");
}

#[test]
fn a_release_outside_the_owners_own_scope_is_e0665() {
    // §23.3.4 rule 4: "Release happens only in the owner's own scope. A
    // consume call or a move inside a closure, a combinator branch, a
    // task started through a group, an `atomic` block or an update
    // closure is a compile error, because that code may run zero times,
    // several times or after the owner." §23.7: "A release inside a
    // closure, a combinator branch, a group task, an `atomic` block or an
    // update closure."
    let cases = [
        ("closure", "", "let shut = { -> r.close() }"),
        ("atomic", "", "atomic {\n    let done = r.close()\n  }"),
        (
            "group-task",
            "import std.task\n\n",
            "all { g ->\n    g.start { ->\n      let done = r.close()\n    }\n  }",
        ),
        (
            "update-closure",
            "",
            "ref count = 0\n  count.update { c ->\n    let done = r.close()\n    c + 1\n  }",
        ),
    ];
    for (name, import, statement) in cases {
        let source =
            format!("{import}{RES}fn f() -> Int {{\n  ext r = fresh()\n  {statement}\n  0\n}}\n");
        refused(&format!("owner-{name}"), &source, "E0665");
    }
}

// ---- §23.3.3: borrows ----

#[test]
fn a_borrow_that_escapes_is_e0661() {
    // §23.3.3 rule 1: "A borrow cannot be stored in a data structure or a
    // ref, returned, or captured by a closure that escapes (§6.4.1)."
    // Rule 3: "Only an acquirer can have a resource type in its result,
    // so a borrow cannot be passed through to the caller." §23.7: "A
    // resource stored in a data structure or ref, returned from a
    // function that is not an acquirer, or captured by a closure that
    // escapes." and "an acquirer that returns a borrow".
    let cases = [
        ("returned", "fn f(p: Res) -> Res {\n  p\n}\n"),
        (
            "stored",
            "fn f(p: Res) -> Int {\n  let kept = [p]\n  0\n}\n",
        ),
        (
            "captured",
            "fn f(p: Res) -> () -> Int {\n  { -> p.read() }\n}\n",
        ),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("borrow-{name}"), body, "E0661");
    }
}

#[test]
fn a_release_of_a_borrow_is_e0666() {
    // §23.3.3 rule 2: "A borrow cannot be released. Calling a consume
    // function on one is a compile error." Rule 4, of an `Ext[T]`
    // parameter: "It borrows in the same way and cannot release it."
    // §23.7: "A release of a borrow."
    let cases = [
        (
            "value",
            "fn f(p: Res) -> () | CloseError {\n  p.close()\n}\n",
        ),
        (
            "binding",
            "fn f(p: Ext[Res]) -> () | CloseError {\n  p.close()\n}\n",
        ),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("borrow-release-{name}"), body, "E0666");
    }
}

// ---- §23.2: resource forms and types ----

#[test]
fn a_resource_type_that_is_not_nominal_is_e0669() {
    // §23.2 rule 3: "A type that declares a resource form … must be
    // `opaque` or `distinct`, since a resource type with structural
    // identity could merge with a same-shaped declaration." §23.7: "a
    // resource type that is neither `opaque` nor `distinct`".
    let source = "import std.resource\n\ntype Plain(n: Int) is Closable\n\n\
                  fn close(p: Plain) -> () | CloseError {\n  ()\n}\n";
    refused("structural", source, "E0669");
}

#[test]
fn a_type_that_holds_a_resource_without_a_form_is_e0683_naming_it() {
    // §23.5.4: "A type with a resource field is itself a resource type. It
    // must be nominal and must name a resource form, and it is a compile
    // error that names the field otherwise." §23.7: "A type with a
    // resource field or parent that names no resource form". A type with
    // two fields: the message names the one that holds the resource.
    let field = "opaque type Holder(level: Int, inner: Res)\n";
    let message = refused_with_res("holder-field", field, "E0683");
    assert!(message.contains("inner"), "{message}");
    assert!(!message.contains("level"), "{message}");
    let parent = "opaque type Sub(..Res, m: Int)\n";
    let message = refused_with_res("holder-parent", parent, "E0683");
    assert!(message.contains("Res"), "{message}");
}

#[test]
fn a_type_that_holds_a_resource_and_names_a_form_must_still_be_nominal() {
    // §23.5.4: "A type with a resource field is itself a resource type. It
    // must be nominal and must name a resource form". §23.2 rule 3: "A
    // resource type must be `opaque` or `distinct`". `Holder` names its
    // form, so it is E0669 and not E0683. "Inside [the consume function],
    // the resource fields of that parameter are owned bindings, which must
    // each be released on every path": this part of §23.5.4 is not built
    // yet, so the test does not ask that E0669 is the only code.
    let body = "type Holder(r: Res) is Closable\n\n\
                fn close(h: Holder) -> () | CloseError {\n  h.r.close()\n}\n";
    let found = diagnose("holder-structural", &format!("{RES}{body}"));
    assert!(codes(&found).contains(&"E0669"), "{found:?}");
    assert!(!codes(&found).contains(&"E0683"), "{found:?}");
}

#[test]
fn a_resource_type_without_its_forms_functions_is_e0668() {
    // §23.2 rule 3: "A type that declares a resource form must define
    // every function of the form in its own module". §23.7: "a type that
    // declares one without defining all its functions".
    let source = "import std.resource\n\nopaque type Unclosed(n: Int) is Closable\n";
    refused("no-close", source, "E0668");
}

#[test]
fn a_resource_form_with_two_type_parameters_is_e0671() {
    // §23.2 rule 4: "A resource form has exactly one type parameter, the
    // resource type." §23.7: "a resource form without exactly one type
    // parameter".
    let source = "form Pair[A, B] {\n  consume end(a: A, b: B) -> ()\n}\n";
    let found = diagnose("two-parameters", source);
    assert!(!codes(&found).contains(&"E0001"), "{found:?}");
    assert!(codes(&found).contains(&"E0671"), "{found:?}");
}

#[test]
fn a_consume_function_that_returns_a_resource_is_e0672() {
    // §23.2 rule 6: "The result of a consume function cannot contain a
    // resource type." Rule 4: the form's type parameter is "the resource
    // type". §23.7: "a consume function whose result contains a resource
    // type".
    let renew = "form Renewable[T] {\n  consume renew(r: T) -> T | CloseError\n}\n";
    refused("consume-result", &format!("{RES}{renew}"), "E0672");
    let trade = "form Tradable[T] {\n  consume trade(r: T) -> Res | CloseError\n}\n";
    refused("consume-result-named", &format!("{RES}{trade}"), "E0672");
}

#[test]
fn a_direct_call_of_the_dispose_handler_is_e0674() {
    // §23.2 rule 3: "It should also declare an `on Dispose` handler
    // (§23.6); the runtime alone calls that function, and a direct call
    // of it is a compile error." §23.7: "a direct call of the function
    // named by on Dispose".
    let body = "fn f(p: Res) -> () {\n  abandonRes(p)\n}\n";
    refused_with_res("dispose-call", body, "E0674");
}

#[test]
fn a_resource_type_is_never_solid() {
    // §23.2 rule 8: "A resource type is never `Solid` (§3.11) or
    // `Storable` (Chapter 21)". E0607 is "A type that must be Solid and
    // is not". The type has no `on Dispose` handler, which alone would
    // keep it from being Solid (§3.11).
    let source = "import std.resource\n\nopaque type Bare(n: Int) is { Closable, Solid }\n\n\
                  fn close(b: Bare) -> () | CloseError {\n  ()\n}\n";
    refused("solid", source, "E0607");
}

// ---- §23.6: effects ----

#[test]
fn a_resource_used_where_io_is_forbidden_is_e0601() {
    // §23.6: "Borrowing calls and releases are `ext` accesses and
    // therefore `io` (§3.14). A resource cannot be used in an `is Pure`
    // function, an `atomic` block or an update closure." §23.3.2: "a
    // resource cannot be accessed inside an `atomic` block, an update
    // closure or another `ext` closure". E0601 is "An effect where the
    // context forbids it".
    let cases = [
        (
            "pure",
            "fn f(p: Ext[Res]) -> Int is Pure {\n  p.use { h -> h.read() }\n}\n",
        ),
        (
            "atomic",
            "fn f(p: Ext[Res]) -> Int {\n  atomic { p.use { h -> h.read() } }\n}\n",
        ),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("effect-{name}"), body, "E0601");
    }
}

// ---- §23.2 rule 5, §23.6: what runs at the end of a resource ----

#[test]
fn a_released_resource_is_not_disposed() {
    // §23.2 rule 5: "A consume function ends the resource whatever it
    // returns. … The value is then marked released, and its `Dispose`
    // handler does not run for it (§11.5)." §11.5: "the runtime runs its
    // `Dispose[T]` handler, unless a consume function released it".
    let main = "fn main() {\n  ext r = fresh()\n  let n = r.use { h -> h.read() }\n  \
                let done = r.close()\n  printLine(\"closed\")\n}\n";
    let output = run("released", main);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(stdout(&output), "closing\nclosed\n", "{}", all_of(&output));
}

#[test]
fn a_failed_release_is_not_disposed_either() {
    // §23.2 rule 5: "A failed release is reported through the result and
    // never retried: the resource is gone either way." §23.6: "A failed
    // release: The error is the result of the consume call. Nothing
    // retries it."
    let main = "fn main() {\n  ext r = make(13) else e { return () }\n  \
                let done = r.close()\n  \
                if done is CloseError { printLine(done.message) }\n}\n";
    let output = run("failed-release", main);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(stdout(&output), "closing\nunlucky\n", "{}", all_of(&output));
}

#[test]
fn a_trap_inside_a_consume_function_releases_the_resource() {
    // §23.2 rule 5: "A trap inside a consume function releases the value
    // the same way." §23.6: "A trap inside a consume function: The
    // resource counts as released, and `Dispose` does not run for it".
    // §8.3.1: "unwinding stops at the handler's block. Dispose handlers
    // run for the values created in it …; then the handler runs. The
    // handler's value becomes the value of the block". `close` traps on a
    // `Res` of 0, after it printed.
    let main = "fn shut() -> Int {\n  on Trap { t ->\n    printLine(\"trapped\")\n    -1\n  }\n  \
                ext r = make(0) else e { return -2 }\n  let done = r.close()\n  0\n}\n\n\
                fn main() {\n  if shut() == -1 { printLine(\"handled\") }\n}\n";
    let output = run("trap-in-consume", main);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(
        stdout(&output),
        "closing\ntrapped\nhandled\n",
        "{}",
        all_of(&output)
    );
}

#[test]
fn a_trap_disposes_a_live_immediate_resource_at_once() {
    // §23.6: "A trap (§8.3): Not a path. Unwinding runs the `Dispose`
    // handler of every live resource it drops, as for any value: at once
    // for an Immediate type". §8.3.1: "Dispose handlers run for the
    // values created in it and `ext` locks are released (§9.6); then the
    // handler runs." §23.1 item 5: "`Dispose` stays as the backstop for
    // exits the compiler cannot see: traps and cancellation".
    let main = "fn work(by: Int) -> Int {\n  on Trap { t ->\n    printLine(\"trapped\")\n    -1\n  }\n  \
                ext r = fresh()\n  let part = 100 / by\n  let done = r.close()\n  part\n}\n\n\
                fn main() {\n  if work(0) == -1 { printLine(\"handled\") }\n}\n";
    let output = run("trap-drops", main);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(
        stdout(&output),
        "abandoned\ntrapped\nhandled\n",
        "{}",
        all_of(&output)
    );
}

// ---- The rulings of 2026-12-23 ("Chapter 23 rulings after the two
// reviews", `docs/agents/decisions.md`); E0676 and E0677 are those of
// "Diagnostic codes of Chapter 23: the rulings" there ----

#[test]
fn an_unbounded_type_parameter_takes_no_resource_type() {
    // §23.3.3 rule 3: "Only an acquirer can have a resource type in its
    // result, so a borrow cannot be passed through to the caller."
    // §23.3.2: "the closure-less use() would hand the value out, so it
    // does not exist for it." §23.1 item 2: "A type parameter stands for
    // value types only, unless it is required to be a resource, …, or it
    // appears in the signature only as the `T` of `Ext[T]`". The `T` of
    // `through` is also its result. `through` would hand the one resource
    // of `r` to a second owner; the call `through(r)` is the one rule
    // broken (E0676).
    let body = "fn through[T](c: Ext[T]) -> T {\n  use(c)\n}\n\n\
                fn f() -> () | CloseError {\n  ext r = fresh()\n  \
                ext r2 = through(r)\n  let first = r2.close()\n  r.close()\n}\n";
    refused_with_res("generic-through", body, "E0676");
}

#[test]
fn a_borrow_passed_through_an_unbounded_generic_function_is_refused() {
    // §23.3.3 rule 1: "A borrow cannot be stored in a data structure or a
    // ref, returned, or captured by a closure that escapes"; rule 3:
    // "Only an acquirer can have a resource type in its result, so a
    // borrow cannot be passed through to the caller." Ruling 1: "A type
    // parameter of a function may be instantiated with a resource type
    // only when it is bounded by a resource form … This closes … `fn
    // same[T](x: T) -> T { x }`"; of the prelude's `use` with a closure:
    // "whose `T` takes the resource type of the binding (§23.3.2); its
    // `U` does not." Each program instantiates the `T` of `same` with
    // `Res` (E0676) and hands a borrow out (E0661); neither the spec nor
    // the ruling says which is reported, so either code refuses it.
    let cases = [
        ("returned", "fn steal(p: Res) -> Res {\n  same(p)\n}\n"),
        (
            "out-of-use",
            "fn f() -> () | CloseError {\n  ext r = fresh()\n  \
             ext r2 = r.use { h -> same(h) }\n  let first = r2.close()\n  r.close()\n}\n",
        ),
    ];
    for (name, body) in cases {
        let source = format!("{RES}fn same[T](x: T) -> T {{\n  x\n}}\n\n{body}");
        let found = diagnose(&format!("generic-same-{name}"), &source);
        for other in ["E0001", "E0101"] {
            assert!(!codes(&found).contains(&other), "{name}: {found:?}");
        }
        assert!(
            codes(&found)
                .iter()
                .any(|code| ["E0676", "E0661"].contains(code)),
            "{name}: {found:?}"
        );
    }
}

#[test]
fn a_type_parameter_bounded_by_a_resource_form_takes_a_resource_type() {
    // Ruling 1: "A type parameter of a function may be instantiated with
    // a resource type only when it is bounded by a resource form (as
    // `Pool[T: Closable]`, §23.5.3)". §23.5.3 writes such functions,
    // `borrow[T: Closable, V](p: Ext[Pool[T]], body: (T) -> V) -> V`.
    // §23.3.3 rule 4: a function "takes a parameter of type `Ext[T]` and
    // is called with the binding"; ruling 2: "A function whose first
    // parameter is `Ext[T]` may be called on the binding in method form".
    let body = "fn peekAny[T: Closable](c: Ext[T]) -> Int {\n  1\n}\n\n\
                fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let a = peekAny(r)\n  let b = r.peekAny()\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  a + b\n}\n";
    assert_eq!(diagnose("generic-bounded", &format!("{RES}{body}")), []);
}

#[test]
fn a_function_that_takes_the_binding_is_called_in_method_form() {
    // §23.3.3 rule 4: "A function that needs the binding itself rather
    // than one call's value … takes a parameter of type `Ext[T]` and is
    // called with the binding, as `Ref[T]` parameters are (§9.3)."
    // §23.5.2: `listener.serve(limit: 64) { conn -> handle(conn) }`;
    // §23.5.3: `p.borrow { c -> fetchInto(c, url) }` with
    // `borrow[T: Closable, V](p: Ext[Pool[T]], body: (T) -> V) -> V`.
    // Ruling 2: "A function whose first parameter is `Ext[T]` may be
    // called on the binding in method form, `r.f(…)` …; the function's
    // name does not matter." So a function of the program named as the
    // access function `update` is called in both forms too.
    let body = "fn peek(p: Ext[Res]) -> Int {\n  p.use { h -> h.read() }\n}\n\n\
                fn update(p: Ext[Res], n: Int) -> Int {\n  p.use { h -> h.read() + n }\n}\n\n\
                fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let a = r.peek()\n  let b = peek(r)\n  \
                let c = r.update(3)\n  let d = update(r, 3)\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  \
                a + b + c + d\n}\n";
    assert_eq!(diagnose("method-form", &format!("{RES}{body}")), []);
}

#[test]
fn use_takes_its_closure_by_name_too() {
    // §23.3.2: "Of the access functions of §9.3 a resource binding offers
    // only `use` with a closure". The prelude's function is
    // `use[T, U](r: Ext[T], f: (T) -> U) -> U` (`std/core.crag`), so
    // `f: { … }` is that closure, written as a named argument.
    let body = "fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let a = r.use(f: { h -> h.read() })\n  \
                let b = use(r, f: { h -> h.read() })\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  a + b\n}\n";
    assert_eq!(diagnose("use-named", &format!("{RES}{body}")), []);
}

#[test]
fn a_closure_that_captures_the_binding_is_dead_after_the_release() {
    // §23.3.4 rule 2: "After a consume call the binding is dead, and any
    // later use is a compile error." Ruling 3: "A closure that captures a
    // resource binding is dead once the binding is released: calling or
    // passing it afterwards is E0664". §23.7: "A resource used after its
    // release … The message names the earlier consume call."
    let body = "fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let g = { -> r.use { h -> h.read() } }\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  g()\n}\n";
    let message = refused_with_res("closure-after-release", body, "E0664");
    assert!(message.contains("close"), "{message}");
}

#[test]
fn a_closure_that_captures_the_binding_is_called_before_the_release() {
    // §23.3.4 rule 4: "Closures may still borrow: every branch and task
    // ends before the owner's scope does (§10.1)." §23.6: "A closure that
    // captures a resource binding borrows it". Ruling 3 makes the closure
    // dead "once the binding is released", not before.
    let body = "fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let g = { -> r.use { h -> h.read() } }\n  let n = g()\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  n\n}\n";
    assert_eq!(
        diagnose("closure-before-release", &format!("{RES}{body}")),
        []
    );
}

#[test]
fn a_type_whose_parent_is_a_resource_type_is_a_resource_type() {
    // §23.1 item 3: "So a `let`, `var` or `ref` binding of a resource
    // type is a compile error". Item 2: "A type with a resource as a
    // parent or field is itself a resource type and must name a form", so
    // `Sub` names its own. As in `let r = fresh()` above, the test asks
    // only for E0660.
    let body = "opaque type Sub(..Res, m: Int) is Closable\n\n\
                fn close(s: Sub) -> () | CloseError {\n  ()\n}\n\n\
                fn sub() -> Sub {\n  Sub(n: 1, m: 2)\n}\n\n\
                fn f() -> Int {\n  let s = sub()\n  0\n}\n";
    let message = refused_with_res("subtype-let", body, "E0660");
    assert!(message.contains("ext"), "{message}");
}

#[test]
fn an_ext_initializer_with_two_resource_members_is_e0677() {
    // §23.3.1: "the `else` part runs when the value is not the resource
    // member"; "its implicit pattern is the resource member". Ruling 5:
    // "An `ext` initializer with more than one resource member is
    // refused (§23.3.1: \"the resource member\")."
    let body = "opaque type Other(n: Int) is { Closable, Immediate } on Dispose abandonOther\n\n\
                fn close(o: Other) -> () | CloseError {\n  ()\n}\n\n\
                fn abandonOther(o: Other) -> () {}\n\n\
                fn either(n: Int) -> Res | Other {\n  \
                if n < 0 { return Other(n: n) }\n  Res(n: n)\n}\n\n\
                fn f() -> () | CloseError {\n  ext r = either(1)\n  r.close()\n}\n";
    refused_with_res("two-resource-members", body, "E0677");
}

#[test]
fn a_consume_function_cannot_release_its_parameter_either() {
    // §23.3.3: "A parameter of resource type `T` is a borrow"; rule 2:
    // "A borrow cannot be released. Calling a consume function on one is
    // a compile error." Ruling 8: "No exemption from E0666 inside a
    // consume function: a consume call on a parameter is a release of a
    // borrow there too". The form is the `Transaction` of §23.2, whose
    // `commit` here ends the transaction through `abort`.
    for (name, call) in [("method", "t.abort()"), ("plain", "abort(t)")] {
        let source = format!(
            "form Transaction[T] {{\n  consume commit(t: T) -> ()\n  consume abort(t: T) -> ()\n}}\n\n\
             opaque type Tx(n: Int) is {{ Transaction, Immediate }} on Dispose dropTx\n\n\
             fn abort(t: Tx) -> () {{\n  ()\n}}\n\n\
             fn commit(t: Tx) -> () {{\n  {call}\n}}\n\n\
             fn dropTx(t: Tx) -> () {{}}\n"
        );
        refused(&format!("consume-in-consume-{name}"), &source, "E0666");
    }
}

#[test]
fn an_else_part_on_an_ext_without_other_members_follows_let_else() {
    // §23.3.1: "The initializer follows `let … else` (§7.1.1)". Ruling 6:
    // "An `else` part on an `ext` whose initializer has no other member
    // stays as built: it follows `let … else`". The `let` program is the
    // measure: the `ext` program is refused or accepted as it is.
    let with = |binding: &str, result: &str| {
        let source =
            format!("fn f() -> Int {{\n  {binding} x = 1 else e {{ return 0 }}\n  {result}\n}}\n");
        diagnose(&format!("else-no-member-{binding}"), &source)
    };
    let found = with("ext", "x.use()");
    assert_eq!(codes(&found), codes(&with("let", "x")), "{found:?}");
}

#[test]
fn a_resource_type_has_no_automatic_eq() {
    // §23.2 rule 8: "The automatic forms that compare or copy values,
    // such as `Eq`, are switched off for it (§3.11)." Ruling 7: "§23.2
    // rule 8 switches off `Eq` and `Ordered` only, the forms that
    // compare". E0303 is the code of a call no function fits; `==` is
    // the call of `Eq`'s function.
    let body = "fn alike(a: Res, b: Res) -> Bool {\n  a == b\n}\n";
    refused_with_res("no-eq", body, "E0303");
}

// ---- Rulings 10 to 12 ("Chapter 23, closing by restriction (rulings
// 10 to 12)", `docs/agents/decisions.md`) and the plain fixes recorded
// with them; E0678 and E0679 are those of "Diagnostic codes of Chapter
// 23: rulings 10 to 12" there ----

#[test]
fn a_resource_type_with_a_parent_that_is_no_resource_type_is_e0678() {
    // §23.3.3 rule 1: "A borrow cannot be stored in a data structure or a
    // ref, returned, or captured by a closure that escapes". Ruling 10:
    // "A resource type has only resource types as parents: declaring one
    // with a parent that is not a resource type is an error." Otherwise a
    // borrowed `Res` fits `Base` (§3.13.3: "`S` spreads `T`"), and as a
    // `Base` it is stored and returned freely. §3.8: "anonymous parent
    // structure also works", so `(n: Int)` is a parent too; `Error` is
    // the parent that would let a resource leave as an error value.
    let cases = [
        ("named", "type Base(n: Int)\n\n", "..Base"),
        ("anonymous", "", "..(n: Int)"),
        ("error", "", "..Error, n: Int"),
    ];
    for (name, before, fields) in cases {
        let declared = format!(
            "{before}opaque type Res({fields}) is {{ Closable, Immediate }} on Dispose abandonRes"
        );
        let source = RES.replace(
            "opaque type Res(n: Int) is { Closable, Immediate } on Dispose abandonRes",
            &declared,
        );
        assert!(source.contains(&declared), "{name}");
        refused(&format!("parent-{name}"), &source, "E0678");
    }
}

#[test]
fn a_resource_converted_to_an_open_record_is_e0661() {
    // §3.8.1: "A trailing `..` in a record type accepts records with any
    // further fields. A named type is opened by spreading it into such a
    // record". Ruling 10: "A value of a resource type is never converted
    // to a type that does not have that resource type as a member; such
    // a conversion is an escape of the borrow (E0661, §23.3.3 rule 1)."
    // No parent is involved: as an open record the borrow would be
    // returned by `open` and kept by `f` after the release.
    let cases = [
        (
            "argument",
            "fn open(p: (n: Int, ..)) -> (n: Int, ..) {\n  p\n}\n\n\
             fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
             let kept = r.use { h -> open(h) }\n  let done = r.close()\n  \
             if done is CloseError { return done }\n  kept.n\n}\n",
        ),
        (
            "opened-type",
            "fn open(p: (..Res, ..)) -> Int {\n  p.n\n}\n\n\
             fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
             let n = r.use { h -> open(h) }\n  let done = r.close()\n  \
             if done is CloseError { return done }\n  n\n}\n",
        ),
        (
            "binding",
            "fn f(p: Res) -> Int {\n  let kept: (n: Int, ..) = p\n  kept.n\n}\n",
        ),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("widen-{name}"), body, "E0661");
    }
}

/// The shared resource type with a second resource form, `Tagged`, on
/// `Res`, and that form's consume function.
fn tagged_res() -> String {
    let source = RES.replace(
        "is { Closable, Immediate }",
        "is { Closable, Tagged, Immediate }",
    );
    assert_ne!(source, RES);
    format!(
        "{source}form Tagged[T] {{\n  consume drop(x: T) -> ()\n}}\n\n\
         fn drop(r: Res) -> () {{\n  ()\n}}\n\n"
    )
}

#[test]
fn a_bound_that_is_no_resource_form_refuses_a_resource_type() {
    // §23.3.3 rule 1: "A borrow cannot be stored in a data structure or a
    // ref, returned, or captured by a closure that escapes"; rule 2: "A
    // borrow cannot be released." Ruling 11: "A type parameter that is
    // instantiated with a resource type may be bounded by resource forms
    // only, in its bound and in `where` clauses alike. Any other bound
    // on it makes the instantiation E0676. So no function that fills a
    // slot of an ordinary form ever receives a resource." In the first
    // program the consume function `close` fills the slot of the
    // ordinary form `Shut`, so `shut` releases a borrow; in the second
    // the generic `keep` fills `Keeper` and stores one.
    let shut = "form Shut[T] {\n  close(x: T) -> () | CloseError\n}\n\n\
                fn shut[T: Tagged](x: T) -> () | CloseError where Shut[T] {\n  x.close()\n}\n\n\
                fn f() -> () | CloseError {\n  ext r = fresh()\n  \
                let first = r.use { h -> shut(h) }\n  r.close()\n}\n";
    refused(
        "bound-where-shut",
        &format!("{}{shut}", tagged_res()),
        "E0676",
    );
    let keep = "form Keeper[T] {\n  keep(x: T) -> List[T]\n}\n\n\
                fn keep[U](x: U) -> List[U] {\n  [x]\n}\n\n\
                fn g[T: Closable](x: T) -> List[T] where Keeper[T] {\n  x.keep()\n}\n\n\
                fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let kept = r.use { h -> g(h) }\n  let done = r.close()\n  \
                if done is CloseError { return done }\n  1\n}\n";
    refused_with_res("bound-where-keeper", keep, "E0676");
}

#[test]
fn a_type_parameter_bounded_by_two_resource_forms_takes_a_resource_type() {
    // Ruling 11: "A type parameter that is instantiated with a resource
    // type may be bounded by resource forms only, in its bound and in
    // `where` clauses alike." `Closable` and `Tagged` both have a consume
    // function, so both are resource forms (§23.2: "A resource form is a
    // form … in which at least one function is marked `consume`"), and
    // `Res` declares both. §23.3.3 rule 1: "Passing it on to another
    // borrowing call … is fine."
    let body = "fn both[T: Closable](x: T) -> Int where Tagged[T] {\n  1\n}\n\n\
                fn f() -> Int | CloseError {\n  ext r = fresh()\n  \
                let n = r.use { h -> both(h) }\n  let done = r.close()\n  \
                if done is CloseError { return done }\n  n\n}\n";
    assert_eq!(
        diagnose("bound-two-forms", &format!("{}{body}", tagged_res())),
        []
    );
}

#[test]
fn a_call_named_close_that_does_not_take_the_binding_is_e0675() {
    // §23.3.2: "A borrowing function … is called on the value inside the
    // binding's lock, through `use` (§9.3). Calling it on the binding
    // itself, as `f.read(16)`, is a compile error". §23.3.4: "The owner
    // releases a resource by calling a consume function on its binding,
    // the one kind of call made on the binding itself rather than
    // through `use`." Ruling 2: "A function whose first parameter is
    // `Ext[T]` may be called on the binding in method form". The plain
    // fix recorded with rulings 10 to 12: "whether a call on the binding
    // is a consume call is decided by the function the call resolves to,
    // never by its name". `r.close(7)` resolves to the two-parameter
    // `close` of the program, which is no consume function of `Closable`
    // and whose first parameter is `Res | Int`, not `Ext[T]`.
    let body = "fn close(x: Res | Int, hard: Int) -> Int {\n  1\n}\n\n\
                fn f() -> Int {\n  ext r = fresh()\n  let n = r.close(7)\n  \
                let done = r.close()\n  n\n}\n";
    refused_with_res("close-by-name", body, "E0675");
}

#[test]
fn a_function_named_close_that_takes_the_binding_is_no_release() {
    // Ruling 2: "A function whose first parameter is `Ext[T]` may be
    // called on the binding in method form, `r.f(…)` …; the function's
    // name does not matter." The plain fix recorded with rulings 10 to
    // 12: "whether a call on the binding is a consume call is decided by
    // the function the call resolves to, never by its name". So
    // `r.close(1)` borrows, and §23.3.4 rule 1 still asks for the
    // release: "On every path out of the binding's scope, exactly one
    // consume function of the form has run".
    let close = "fn close(c: Ext[Res], hard: Int) -> Int {\n  hard\n}\n\n";
    let released = "fn f() -> Int | CloseError {\n  ext r = fresh()\n  let n = r.close(1)\n  \
                    let done = r.close()\n  if done is CloseError { return done }\n  n\n}\n";
    assert_eq!(
        diagnose("close-on-cell", &format!("{RES}{close}{released}")),
        []
    );
    let leaked = "fn f() -> Int {\n  ext r = fresh()\n  r.close(1)\n}\n";
    let found = diagnose("close-on-cell-leak", &format!("{RES}{close}{leaked}"));
    assert_eq!(codes(&found), ["E0663"], "{found:?}");
}

#[test]
fn a_holder_is_dead_once_the_scope_of_its_binding_has_ended() {
    // §23.3.4 rule 2: "After a consume call the binding is dead, and any
    // later use is a compile error." Ruling 3: "A closure that captures
    // a resource binding is dead once the binding is released: calling
    // or passing it afterwards is E0664". The plain fix recorded with
    // rulings 10 to 12: "a holder of a resource binding (ruling 3) is
    // dead once that binding's scope has ended". In the second program
    // the second pass of the loop calls the closure over the `r` of the
    // first pass.
    let cases = [
        (
            "block",
            "fn f(flag: Bool) -> Int {\n  var g: () -> Int = { -> 0 }\n  if flag {\n    \
             ext r = fresh()\n    g = { -> r.use { h -> h.read() } }\n    \
             let done = r.close()\n  }\n  g()\n}\n",
        ),
        (
            "loop",
            "fn f() -> Int {\n  var g: () -> Int = { -> 0 }\n  var n = 0\n  \
             for i in [1, 2] {\n    n = n + g()\n    ext r = fresh()\n    \
             g = { -> r.use { h -> h.read() } }\n    let done = r.close()\n  }\n  n\n}\n",
        ),
    ];
    for (name, body) in cases {
        refused_with_res(&format!("holder-scope-{name}"), body, "E0664");
    }
}

#[test]
fn a_holder_bound_by_let_else_or_a_case_arm_is_dead_after_the_release() {
    // §23.3.4 rule 2: "After a consume call the binding is dead, and any
    // later use is a compile error." Ruling 3: "A closure that captures
    // a resource binding is dead once the binding is released: calling
    // or passing it afterwards is E0664". The plain fix recorded with
    // rulings 10 to 12: "a `let … else`, a `case` arm pattern and a
    // `for` pattern that bind a holder make holders". §23.7: "The
    // message names the earlier consume call."
    let cases = [
        (
            "let-else",
            "fn f() -> Int {\n  ext r = fresh()\n  \
             let k: () -> Int = { -> r.use { h -> h.read() } } else e {\n    \
             let early = r.close()\n    return 0\n  }\n  let done = r.close()\n  k()\n}\n",
        ),
        (
            "case-arm",
            "type Thunk = () -> Int\n\n\
             fn f() -> Int {\n  ext r = fresh()\n  \
             let g: Thunk = { -> r.use { h -> h.read() } }\n  case g {\n    \
             k: Thunk -> {\n      let done = r.close()\n      k()\n    }\n  }\n}\n",
        ),
    ];
    for (name, body) in cases {
        let message = refused_with_res(&format!("holder-{name}"), body, "E0664");
        assert!(message.contains("close"), "{name}: {message}");
    }
}

#[test]
fn a_case_arm_calls_its_holder_before_the_release() {
    // §23.3.4 rule 4: "Closures may still borrow: every branch and task
    // ends before the owner's scope does (§10.1)." Ruling 3 makes the
    // closure dead "once the binding is released", not before: this is
    // the `case` program above with the call first.
    let body = "type Thunk = () -> Int\n\n\
                fn f() -> Int {\n  ext r = fresh()\n  \
                let g: Thunk = { -> r.use { h -> h.read() } }\n  case g {\n    \
                k: Thunk -> {\n      let n = k()\n      let done = r.close()\n      n\n    }\n  }\n}\n";
    assert_eq!(
        diagnose("holder-case-arm-before", &format!("{RES}{body}")),
        []
    );
}

#[test]
fn a_type_that_only_defines_close_fits_no_resource_bound() {
    // §23.2 rule 2: "A resource form is nominal. A type fits it only by
    // declaring it with `is`; defining the functions is not enough."
    // Ruling 12: "A resource form is fitted only by a type that declares
    // it with `is` …, by a type whose parent does (ruling 4), or by a
    // type parameter bounded by it. This holds for bounds and `where`
    // clauses too." `Plain` has a `close` of the right type and declares
    // nothing. The accepted counterpart is
    // `a_type_parameter_bounded_by_a_resource_form_takes_a_resource_type`.
    let cases = [
        ("bound", "fn peekAny[T: Closable](x: T) -> Int {\n  1\n}\n"),
        (
            "where",
            "fn peekAny[T](x: T) -> Int where Closable[T] {\n  1\n}\n",
        ),
    ];
    for (name, peek) in cases {
        let body = format!(
            "type Plain(n: Int)\n\nfn close(p: Plain) -> () | CloseError {{\n  ()\n}}\n\n\
             {peek}\nfn f() -> Int {{\n  peekAny(Plain(n: 1))\n}}\n"
        );
        refused_with_res(&format!("fit-{name}"), &body, "E0679");
    }
}

#[test]
fn use_with_a_named_closure_runs_the_closure_on_the_value() {
    // §23.3.2: "The `use` call takes the binding's lock, runs its closure
    // once on the value and releases the lock"; "Of the access functions
    // of §9.3 a resource binding offers only `use` with a closure". The
    // prelude's function is `use[T, U](r: Ext[T], f: (T) -> U) -> U`, so
    // `f: { … }` is that closure by name (§5.6: a named argument gives
    // the parameter of that name). `fresh()` is a `Res` of 1 and `read`
    // gives its number.
    let main = "fn main() {\n  ext r = fresh()\n  \
                let a = r.use(f: { h -> h.read() })\n  \
                let b = use(r, f: { h -> h.read() + 1 })\n  \
                printLine(\"{a} {b}\")\n  let done = r.close()\n}\n";
    let output = run("use-named", main);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(stdout(&output), "1 2\nclosing\n", "{}", all_of(&output));
}

// ---- Rulings 13 to 15 ("Chapter 23, rulings 13 to 15 after the fourth
// review", `docs/agents/decisions.md`); E0680 is that of "Diagnostic
// codes of Chapter 23: ruling 14" there ----

#[test]
fn a_consume_function_fills_no_borrowing_slot() {
    // §23.2 rule 7: "Every other function of a resource form borrows
    // (§23.3.3)"; §23.3.3 rule 2: "A borrow cannot be released." Ruling
    // 14: "A consume function of a type fills only a consume slot. Where
    // a bound is fitted and a slot that is not marked `consume` would be
    // filled by a consume function of the type (the function a resource
    // form of the type declares `consume`), the fit is refused." `Peeky`
    // is a resource form by `finish`; its `close` is not marked, and for
    // `Res` only the consume function of `Closable` could fill it, so
    // `g` would release its borrow and `f` release the resource again.
    // The ruling does not say where the error is reported, at the type's
    // `is` clause or where `g` takes `Res`; the code is asked, not the
    // place.
    let source = RES.replace(
        "is { Closable, Immediate }",
        "is { Closable, Peeky, Immediate }",
    );
    assert_ne!(source, RES);
    let body = "form Peeky[T] {\n  consume finish(x: T) -> ()\n  close(x: T) -> () | CloseError\n}\n\n\
                fn finish(r: Res) -> () {\n  ()\n}\n\n\
                fn g[T: Peeky](x: T) -> () | CloseError {\n  x.close()\n}\n\n\
                fn f() -> () | CloseError {\n  ext r = fresh()\n  \
                let first = r.use { h -> g(h) }\n  r.close()\n}\n";
    let found = diagnose("consume-fills-slot", &format!("{source}{body}"));
    refused_with_exactly("consume-fills-slot", &found, &["E0680"]);
}

#[test]
fn a_release_under_a_handler_that_names_the_binding_is_e0664() {
    // §11.3: "A signal handler is a statement `on S { s -> … }` with a
    // signal type `S`. It covers the rest of its block, including
    // everything called from there and every task started there." §8.3.1:
    // "`on T { t -> … }` with a trap type `T` is a statement. It covers
    // the rest of its block, including everything called from there".
    // §23.3.4 rule 2: "After a consume call the binding is dead, and any
    // later use is a compile error." Ruling 15: "An `on` handler (§11.3,
    // signal or trap) that names a resource binding is a holder of it
    // (ruling 3) that may run at any point of what the handler covers. A
    // release of that binding inside what the handler covers is refused
    // with E0664." In the first program the `emit` after the release
    // runs the handler; in the second the division does, when it traps.
    let cases = [
        (
            "signal",
            "type Ping(..Signal)\n\n\
             fn f() -> () {\n  ext r = fresh()\n  \
             on Ping { s -> printLine(\"read in the handler: {r.use { h -> h.read() }}\") }\n  \
             let done = r.close()\n  emit Ping()\n}\n",
        ),
        (
            "trap",
            "fn f(by: Int) -> Int {\n  ext r = fresh()\n  \
             on Trap { t -> r.use { h -> h.read() } }\n  \
             let done = r.close()\n  100 / by\n}\n",
        ),
    ];
    for (name, body) in cases {
        let name = format!("handler-{name}");
        let found = diagnose(&name, &format!("{RES}{body}"));
        refused_with_exactly(&name, &found, &["E0664"]);
    }
}

#[test]
fn a_handler_that_names_the_binding_ends_before_the_release() {
    // Ruling 15: "A release of that binding inside what the handler
    // covers is refused"; §11.3: the handler "covers the rest of its
    // block". Here the handler's block is the block of the `if`, and the
    // release follows that block, so the handler cannot run after it.
    // §23.3.4 rule 4: "Closures may still borrow".
    let body = "type Ping(..Signal)\n\n\
                fn f(flag: Bool) -> () | CloseError {\n  ext r = fresh()\n  if flag {\n    \
                on Ping { s -> printLine(\"read in the handler: {r.use { h -> h.read() }}\") }\n    \
                emit Ping()\n  }\n  r.close()\n}\n";
    assert_eq!(diagnose("handler-inner-block", &format!("{RES}{body}")), []);
}

/// What `crag build --skip-tests` prints for a one-module project, or
/// `None` when it has not ended after `secs` seconds and was stopped.
/// For programs the compiler may not come back from: a check inside the
/// test process would take every other test of this file with it.
fn build_within(name: &str, source: &str, secs: u64) -> Option<String> {
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let dir = common::project(
        &format!("res-build-{name}"),
        &[("package.crag", MANIFEST), ("app.crag", source)],
    );
    let printed = dir.join("printed.txt");
    let file = std::fs::File::create(&printed).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_crag"))
        .args(["build", "--skip-tests"])
        .current_dir(&dir)
        .env("CRAG_HOME", dir.join("home"))
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let ended = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if started.elapsed().as_secs() >= secs {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let text = std::fs::read_to_string(&printed).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    ended.then_some(text)
}

#[test]
fn a_trap_in_an_argument_of_a_consume_call_disposes_of_the_resource() {
    // §23.6: on a trap, "Unwinding runs the `Dispose` handler of every live resource it
    // drops", and only for "a trap inside a consume function" the "resource counts as
    // released, and `Dispose` does not run for it". An argument is computed before the
    // function runs, so its trap leaves the resource live. §8.3.1: the dispose handlers
    // run, "then the handler runs".
    let app = r#"form Ends[R] {
  consume finish(r: R, n: Int) -> ()
}

pub opaque type Res(size: Int) is { Ends, Immediate } on Dispose gone

fn gone(r: Res) -> () { printLine("disposed {r.size}") }

fn finish(r: Res, n: Int) -> () {
  printLine("finishing {n}")
  let part = 100 / (n - 1)
  printLine("finished {part}")
}

fn open() -> Res { Res(size: 3) }

fn divides(by: Int) -> Int { 100 / by }

fn last(by: Int) -> () {
  ext a = open()
  a.finish(divides(by))
}

fn followed(by: Int) -> () {
  ext a = open()
  a.finish(divides(by))
  printLine("after")
  ()
}

fn around(name: Str, f: (Int) -> (), by: Int) -> () {
  printLine("{name} {by}")
  on Trap { t -> printLine("taken") }
  f(by)
  ()
}

fn main() {
  for by in [0, 100, 50] {
    around("last", last, by)
    around("followed", followed, by)
  }
}
"#;
    // By 0, the argument traps; by 100, which makes it 1, the consume function; by 50,
    // nothing.
    let expected = "last 0\ndisposed 3\ntaken\nfollowed 0\ndisposed 3\ntaken\n\
                    last 100\nfinishing 1\ntaken\nfollowed 100\nfinishing 1\ntaken\n\
                    last 50\nfinishing 2\nfinished 100\n\
                    followed 50\nfinishing 2\nfinished 100\nafter\n";
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    for mode in ALL_MODES {
        let (out, err) = child("res-argument-trap", app, mode).unwrap();
        assert_eq!(out, expected, "{mode:?}: {err}");
    }
}

#[test]
fn a_resource_type_in_a_parent_cycle_is_refused() {
    // §3.8: "A named type may amend exactly one parent by spreading it as
    // the first entry of its field list." A type that spreads itself,
    // directly or through another type, has no such field list; the
    // specification names no code for it, so the test asks only that the
    // compiler ends and refuses the program with an error. §23.1 item 4:
    // "Nothing in this chapter applies to a type until it declares a
    // resource form or contains a resource": each cycle has a type that
    // declares one, so it must not come out of the cycle as a plain type
    // in a program that checks clean (the fourth review's finding).
    let cases = [
        (
            "itself",
            "import std.resource\n\n\
             opaque type Loop(..Loop, n: Int) is { Closable, Immediate } on Dispose abandonLoop\n\n\
             fn close(l: Loop) -> () | CloseError {\n  ()\n}\n\n\
             fn abandonLoop(l: Loop) -> () {}\n",
        ),
        (
            "through-another",
            "import std.resource\n\n\
             opaque type Ping(..Pong, n: Int) is { Closable, Immediate } on Dispose abandonPing\n\n\
             opaque type Pong(..Ping, m: Int)\n\n\
             fn close(p: Ping) -> () | CloseError {\n  ()\n}\n\n\
             fn abandonPing(p: Ping) -> () {}\n",
        ),
    ];
    for (name, source) in cases {
        let Some(printed) = build_within(&format!("parent-cycle-{name}"), source, 60) else {
            panic!("{name}: the compiler did not end within 60 seconds");
        };
        assert!(printed.contains("error[E"), "{name}: accepted: {printed}");
        assert!(!printed.contains("error[E0001]"), "{name}: {printed}");
    }
}

// ---- The marker `Resource` (rulings 20 and 28 to 32; plan
// `resource-declaration`, step 2a). The programs are in the table; here
// are the words of the messages. ----

#[test]
fn an_access_that_the_type_parameter_does_not_settle_names_both_requirements() {
    // §9.6: "There is one `use` with a closure for `T is Resource` and one
    // for `T is not Resource`; the other access functions of an `ext`
    // require `T is not Resource`. A generic function that says neither can
    // therefore take the binding and pass it on, but not access it." The
    // way out is to say one of the two (plan, step 2a).
    let body = "fn peek[T](c: Ext[T]) -> Int {\n  c.use { h -> 1 }\n}\n";
    let message = refused_with_res("unmarked-use", body, "E0507");
    assert!(message.contains("T is Resource"), "{message}");
    assert!(message.contains("T is not Resource"), "{message}");
}

#[test]
fn an_owner_of_a_marked_type_parameter_is_told_to_bound_it_by_a_form() {
    // §23.3.4 rule 1: "On every path out of the binding's scope, exactly
    // one consume function of the form has run". §23.1 item 5: "A resource
    // type names a resource form (§23.2) whose `consume` functions end the
    // resource." The marker names no form, so there is no function to list
    // (§23.7), and the message asks for one (plan, step 2a).
    let body = "fn own[T](mk: () -> T) -> () where T is Resource {\n  ext x = mk()\n}\n";
    let message = refused_with_res("marked-owner", body, "E0663");
    assert!(message.contains("resource form"), "{message}");
}

// ---- Programs that break two rules with one expression, where neither
// the specification nor a ruling says which is reported ----

#[test]
fn a_borrow_handed_out_of_use_is_refused() {
    // §23.3.3 rule 1: "A borrow cannot be … returned"; rule 3: "Only an
    // acquirer can have a resource type in its result, so a borrow cannot
    // be passed through to the caller" (E0661). Ruling 1, of the
    // prelude's `use` with a closure: its `T` "takes the resource type of
    // the binding (§23.3.2); its `U` does not", and of a bounded
    // parameter: "inside that function the parameter counts as a resource
    // type and every rule of Chapter 23 applies to it" (E0676). The
    // closure `{ h -> h }` returns its borrow, and by that the result
    // parameter takes the resource type. "Diagnostic codes of Chapter 23:
    // the rulings": "Where a program breaks ruling 1 and hands a borrow
    // out as well …, the tests accept E0676 or E0661."
    let with = "fn with[T: Closable, V](c: Ext[T], body: (T) -> V) -> V {\n  \
                c.use { h -> body(h) }\n}\n\n";
    let owner = |call: &str| {
        format!(
            "fn f() -> () | CloseError {{\n  ext r = fresh()\n  ext r2 = {call}\n  \
             let first = r2.close()\n  r.close()\n}}\n"
        )
    };
    let cases = [
        ("use", owner("r.use { h -> h }")),
        ("use-named", owner("use(r, f: { h -> h })")),
        ("with", format!("{with}{}", owner("r.with { h -> h }"))),
        (
            "bounded",
            "fn through[T: Closable](c: Ext[T]) -> T {\n  c.use { h -> h }\n}\n".to_owned(),
        ),
    ];
    for (name, body) in cases {
        refused_by_one_of(
            &format!("hand-out-{name}"),
            &format!("{RES}{body}"),
            &["E0676", "E0661"],
        );
    }
}

#[test]
fn a_cell_of_a_resource_that_is_returned_is_refused() {
    // §23.3.3 rule 4, of an `Ext[T]` parameter: "It borrows in the same
    // way and cannot release it"; rule 1: "A borrow cannot be … returned"
    // (E0661). §9.2 refuses the same program for any cell: "Refs are
    // bindings only" (E0603).
    let body = "fn give(p: Ext[Res]) -> Ext[Res] {\n  p\n}\n";
    refused_by_one_of(
        "cell-returned",
        &format!("{RES}{body}"),
        &["E0661", "E0603"],
    );
}

#[test]
fn an_unbounded_generic_function_called_on_the_binding_is_refused() {
    // Ruling 2: "A function whose first parameter is `Ext[T]` may be
    // called on the binding in method form"; the first parameter of
    // `tally` is a bare `T`, so §23.8 item 1 holds: "The only calls made
    // on the binding itself are consume calls" (E0675). Ruling 1: "A type
    // parameter of a function may be instantiated with a resource type
    // only when it is bounded by a resource form" (E0676): the `T` of
    // `tally` would take the binding's `Ext[Res]`.
    let body = "fn tally[T](x: T) -> Int {\n  1\n}\n\n\
                fn f() -> Int | CloseError {\n  ext r = fresh()\n  let n = r.tally()\n  \
                let done = r.close()\n  if done is CloseError { return done }\n  n\n}\n";
    refused_by_one_of(
        "generic-on-binding",
        &format!("{RES}{body}"),
        &["E0675", "E0676"],
    );
}

// ---- §23.8 item 7: the REPL ----

#[test]
fn a_resource_binding_at_the_prompt_is_accepted_without_a_release() {
    // §23.8 item 7: "A resource binding at the prompt has the session as
    // its scope. … bindings still live when the session ends go to their
    // `Dispose` handlers." So no release is asked of the input that binds
    // it. Ruling 9: the test is "narrowed to what the plan lists: the
    // binding is accepted at the prompt without a release. Using it in a
    // later input needs a follow-up plan and spec answers", so no later
    // input uses `r` here.
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let module = "import std.resource\n\n\
                  pub opaque type Res(n: Int) is { Closable, Immediate } on Dispose abandonRes\n\n\
                  pub fn fresh() -> Res {\n  Res(n: 1)\n}\n\n\
                  pub fn read(r: Res) -> Int {\n  r.n\n}\n\n\
                  pub fn close(r: Res) -> () | CloseError {\n  ()\n}\n\n\
                  fn abandonRes(r: Res) -> () {}\n";
    let dir = common::project(
        "res-repl",
        &[("package.crag", MANIFEST), ("res.crag", module)],
    );
    let scratch = Scratch::start(common::image_command()).unwrap();
    let mut repl = Repl::new(Project::load(&dir).unwrap(), scratch);
    let mut eval = |text: &str| match repl.eval_input(text) {
        Ok(output) => output.render(),
        Err(errors) => errors,
    };
    assert_eq!(eval("import demo.res"), "");
    assert_eq!(eval("ext r = fresh()"), "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_function_defined_at_the_prompt_must_release_its_resource() {
    // §23.8 item 7: "A resource binding at the prompt has the session as
    // its scope." The binding of `leak` is not at the prompt: its scope
    // is the function's body, so §23.3.4 rule 1 holds for it: "On every
    // path out of the binding's scope, exactly one consume function of
    // the form has run". §23.7: "A resource not released on some path.
    // The message … lists the consume functions that would end it."
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let module = "import std.resource\n\n\
                  pub opaque type Res(n: Int) is { Closable, Immediate } on Dispose abandonRes\n\n\
                  pub fn fresh() -> Res {\n  Res(n: 1)\n}\n\n\
                  pub fn close(r: Res) -> () | CloseError {\n  ()\n}\n\n\
                  fn abandonRes(r: Res) -> () {}\n";
    let dir = common::project(
        "res-repl-fn",
        &[("package.crag", MANIFEST), ("res.crag", module)],
    );
    let scratch = Scratch::start(common::image_command()).unwrap();
    let mut repl = Repl::new(Project::load(&dir).unwrap(), scratch);
    let mut eval = |text: &str| match repl.eval_input(text) {
        Ok(output) => output.render(),
        Err(errors) => errors,
    };
    assert_eq!(eval("import demo.res"), "");
    let refused = eval("fn leak() -> () {\n  ext r = fresh()\n}");
    assert!(refused.contains("E0663"), "{refused:?}");
    assert!(refused.contains("close"), "{refused:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Who fills a slot, and what a type parameter takes ----

/// A resource form with one consume function and one borrowing function.
const LOOKS: &str = "form Looks[T] {\n  consume finish(t: T) -> ()\n  look(t: T) -> Int\n}\n\n";

#[test]
fn a_function_for_resources_only_does_not_serve_a_type_over_values() {
    // §23.2 rule 3: "Its module defines every function of its forms". The
    // `T` of `Box` stands for value types only (§23.1 item 2: "A type
    // parameter stands for value types only, unless it is required to be a
    // resource"), and the function takes only a `Box` of a resource, so no
    // `Box` has it: E0668. Its parameter `Box[T]` also gives a resource for
    // the `T` of `Box`: E0676. Nothing says which of the two is reported.
    let close = "\nfn close[T](b: Box[T]) -> () | CloseError {\n  ()\n}\n";
    for (kind, bound, clause) in [
        ("marker", "[T]", " where T is Resource"),
        ("form", "[T: Closable]", ""),
    ] {
        let consume = format!(
            "opaque type Box[T](size: Int) is Closable\n\n\
             fn close{bound}(b: Box[T]) -> () | CloseError{clause} {{\n  ()\n}}\n"
        );
        let borrowing = format!(
            "form Seen[T] {{\n  consume close(t: T) -> () | CloseError\n  look(t: T) -> Int\n}}\n\n\
             opaque type Box[T](size: Int) is Seen\n{close}\n\
             fn look{bound}(b: Box[T]) -> Int{clause} {{\n  b.size\n}}\n"
        );
        for (slot, body) in [("consume", consume), ("borrowing", borrowing)] {
            refused_by_one_of(
                &format!("value-type-{slot}-{kind}"),
                &format!("{RES}{body}"),
                &["E0668", "E0676"],
            );
        }
    }
}

#[test]
fn a_parameter_named_in_the_bound_of_another_takes_no_resource() {
    // §23.1 item 2: "A type parameter stands for value types only, unless
    // it is required to be a resource, …, or it appears in the signature
    // only as the `T` of `Ext[T]`". The `T` of `leak` is also in the bound
    // of `M`, so it does not take `Res`: E0676. The argument is a
    // `Maker[Res]`, and `Maker` is a value type ("As a type argument only
    // `Ext[T]`, function types and other resource types take one"): E0683
    // by the plan's table, where the rule on inferred types is built. The
    // table has the program without the second fault
    // (`refused/bound_names_unmarked_parameter`).
    let body = "type Maker[T](make: () -> T)\n\n\
                fn leak[T, M: Maker[T]](c: Ext[T], m: M) -> () {\n  \
                let make = m.make\n  let kept = [make()]\n}\n\n\
                fn f() -> () | CloseError {\n  ext r = fresh()\n  \
                leak(r, Maker(make: fresh))\n  r.close()\n}\n";
    refused_by_one_of(
        "bound-names-parameter",
        &format!("{RES}{body}"),
        &["E0676", "E0683"],
    );
}

#[test]
fn an_imported_function_is_not_one_of_the_types_module() {
    // §23.2 rule 3: "Its module defines every function of its forms".
    // `demo.lib` defines functions that could take a `Two`, but `Two` is
    // declared in `demo.app`. E0668, whatever the function asks of its
    // type parameter and whether it would fill the consume slot or the
    // borrowing one.
    let own = [
        ("finish", "fn finish(t: Two) -> () {\n  ()\n}\n"),
        ("look", "fn look(t: Two) -> Int {\n  1\n}\n"),
    ];
    for (kind, bound, clause) in [
        ("value", "[U]", ""),
        ("marker", "[U]", " where U is Resource"),
        ("form", "[U: Looks]", ""),
    ] {
        let lib = format!(
            "pub {LOOKS}pub fn finish{bound}(x: U) -> (){clause} {{\n  ()\n}}\n\n\
             pub fn look{bound}(x: U) -> Int{clause} {{\n  1\n}}\n"
        );
        for (missing, _) in own {
            let mut app = "import demo.lib\n\nopaque type Two(n: Int) is Looks\n\n".to_string();
            for (_, function) in own.iter().filter(|(slot, _)| *slot != missing) {
                app.push_str(function);
            }
            let name = format!("imported-{missing}-{kind}");
            let found = diagnose_modules(&name, &[("lib.crag", &lib), ("app.crag", &app)]);
            refused_with_exactly(&name, &found, &["E0668"]);
        }
    }
}

#[test]
fn a_function_of_the_caller_does_not_stand_in_for_the_types_own() {
    // §23.3.4 rule 7: "The slots of a resource form are filled only by the
    // type's own functions, or by the same slot of a generic caller."
    // `demo.app` has a `look` of its own for value types and hands on a
    // `Two` of `demo.lib`, which has all its functions.
    let lib = format!(
        "pub {LOOKS}pub opaque type Two(n: Int) is Looks\n\n\
         pub fn two() -> Two {{\n  Two(n: 2)\n}}\n\n\
         pub fn finish(t: Two) -> () {{\n  ()\n}}\n\n\
         pub fn look(t: Two) -> Int {{\n  t.n\n}}\n"
    );
    let app = "import demo.lib\n\nfn look[U](x: U) -> Int {\n  1\n}\n\n\
               fn peek[T: Looks](x: T) -> Int {\n  x.look()\n}\n\n\
               fn f() -> Int {\n  ext t = two()\n  let n = t.use { h -> peek(h) }\n  \
               t.finish()\n  n + look(\"one\")\n}\n";
    let found = diagnose_modules("caller-look", &[("lib.crag", &lib), ("app.crag", app)]);
    assert_eq!(found, []);
}

#[test]
fn the_types_own_function_fills_the_slot_beside_a_generic_one() {
    // §23.3.4 rule 7: "The slots of a resource form are filled only by the
    // type's own functions". §5.6.1: "A concrete type beats a type
    // parameter." So `peek` runs the `look` of `Two`, which gives 2.
    let body = format!(
        "{LOOKS}opaque type Two(n: Int) is Looks\n\n\
         fn finish(t: Two) -> () {{\n  printLine(\"own finish\")\n}}\n\n\
         fn finish[U](x: U) -> () {{\n  printLine(\"any finish\")\n}}\n\n\
         fn look(t: Two) -> Int {{\n  t.n\n}}\n\n\
         fn look[U](x: U) -> Int {{\n  1\n}}\n\n\
         fn peek[T: Looks](mk: () -> T) -> Int {{\n  ext x = mk()\n  \
         let n = x.use {{ h -> h.look() }}\n  x.finish()\n  n\n}}\n\n\
         fn two() -> Two {{\n  Two(n: 2)\n}}\n\n\
         fn main() -> () {{\n  printLine(\"look {{peek(two)}}\")\n}}\n"
    );
    let output = run("own-beside-generic", &body);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(stdout(&output), "own finish\nlook 2\n");
}

#[test]
fn the_types_own_close_runs_beside_a_generic_one_for_resources() {
    // §23.2 rule 3: "a function that takes a type parameter there, however
    // bounded, is not one" (a consume function). §23.3.4 rule 7: "The slots
    // of a resource form are filled only by the type's own functions".
    // §5.6.1: "A concrete type beats a type parameter." So the binding and
    // the form both release a `Two` with its own `close`.
    let body = "opaque type Two(n: Int) is Closable\n\n\
                fn close(t: Two) -> () | CloseError {\n  printLine(\"own close\")\n}\n\n\
                fn close[U](x: U) -> () | CloseError where U is Resource {\n  \
                printLine(\"any close\")\n}\n\n\
                fn two() -> Two {\n  Two(n: 2)\n}\n\n\
                fn hold[T: Closable](mk: () -> T) -> () | CloseError {\n  \
                ext x = mk()\n  x.close()\n}\n\n\
                fn main() -> () {\n  ext t = two()\n  let first = t.close()\n  \
                let second = hold(two)\n}\n";
    let output = run("own-close-beside-marked", body);
    assert!(output.status.success(), "{}", all_of(&output));
    assert_eq!(stdout(&output), "own close\nown close\n");
}

#[test]
fn a_direct_call_and_one_through_the_form_choose_the_same_function() {
    // §23.2 rule 3: "Each of them is written for the type: its first parameter
    // names it", and "A generic function never serves in place of one of them,
    // but one of them can call it" (ruling 47). §5.6.1: "A concrete type beats a
    // type parameter." So the function of the type runs, also where a generic
    // one asks for the marker, for the form itself or for another form, and the
    // one for `Box[Int]` runs before the one for every `Box`.
    let app = r#"import std.io

form P[T] {
  consume endP(t: T) -> ()
  pa(t: T) -> Str
}

form Q[T] {
  consume endQ(t: T) -> ()
  qa(t: T) -> Str
}

opaque type Two(n: Int) is { P, Q }

fn endP(t: Two) -> () { printLine("own endP") }
fn endQ(t: Two) -> () { printLine("own endQ") }
fn endP[U](x: U) -> () where U is Resource { printLine("generic endP") }

fn pa(t: Two) -> Str { "own pa, {pa(t, 3)}" }
fn pa[U](x: U) -> Str where U is Resource { "generic pa" }
fn pa[U: Q](x: U) -> Str { "generic pa with Q" }
fn pa[U](x: U, n: Int) -> Str where U is Resource { "generic pa with {n}" }

fn qa(t: Two) -> Str { "own qa, {twice(t)}" }
fn qa[U: Q](x: U) -> Str { "generic qa with Q" }

fn twice[U: P](x: U) -> Str { "{x.pa()} and {x.pa()}" }

opaque type Box[T](n: Int) is P

fn endP[T](b: Box[T]) -> () { printLine("own endP of a box") }
fn pa[T](b: Box[T]) -> Str { "own pa of a box" }
fn pa(b: Box[Int]) -> Str { "own pa of a box of Int" }

fn two() -> Two { Two(n: 2) }
fn boxed() -> Box[Str] { Box(n: 2) }
fn boxedInt() -> Box[Int] { Box(n: 2) }

fn peek[T: P](x: T) -> Str { x.pa() }
fn peekQ[T: Q](x: T) -> Str { x.qa() }

fn hold[T: P](make: () -> T) -> () {
  ext x = make()
  printLine("form {x.use { h -> h.pa() }}")
  x.endP()
}

fn main() -> () {
  ext t = two()
  printLine("direct {t.use { h -> h.pa() }}")
  printLine("form {t.use { h -> peek(h) }}")
  printLine("direct {t.use { h -> h.qa() }}")
  printLine("form {t.use { h -> peekQ(h) }}")
  t.endP()
  hold(two)
  ext b = boxed()
  printLine("direct {b.use { h -> h.pa() }}")
  printLine("form {b.use { h -> peek(h) }}")
  b.endP()
  hold(boxed)
  ext i = boxedInt()
  printLine("direct {i.use { h -> h.pa() }}")
  printLine("form {i.use { h -> peek(h) }}")
  i.endP()
  hold(boxedInt)
}
"#;
    let pa = "own pa, generic pa with 3";
    let qa = format!("own qa, {pa} and {pa}");
    prints(
        "same-function",
        &[("app.crag", app)],
        &[
            &format!("direct {pa}"),
            &format!("form {pa}"),
            &format!("direct {qa}"),
            &format!("form {qa}"),
            "own endP",
            &format!("form {pa}"),
            "own endP",
            "direct own pa of a box",
            "form own pa of a box",
            "own endP of a box",
            "form own pa of a box",
            "own endP of a box",
            "direct own pa of a box of Int",
            "form own pa of a box of Int",
            "own endP of a box",
            "form own pa of a box of Int",
            "own endP of a box",
        ],
    );
}

#[test]
fn a_callers_show_fills_the_slot_of_a_resource_types_function() {
    // §4.6: "A form's functions are looked up where the call that fixes the type
    // argument is written, so a caller's own `show` for its type fills `Show[T]`
    // in a library's generic code." The `look` of `Box[T]` asks for `Show` of T,
    // and `demo.app` gives a `Point` for it, in a direct call and through
    // `Looks`.
    let lib = r#"pub form Looks[T] {
  consume finish(t: T) -> ()
  look(t: T) -> Str
}

pub opaque type Box[T: Show](x: T) is Looks

pub fn box[T: Show](x: T) -> Box[T] { Box(x: x) }
pub fn finish[T: Show](b: Box[T]) -> () { () }
pub fn look[T: Show](b: Box[T]) -> Str { b.x.show() }
"#;
    let app = r#"import std.io
import demo.lib

type Point(x: Int)

fn show(p: Point) -> Str { "own show" }

fn peek[B: Looks](b: B) -> Str { b.look() }

fn main() -> () {
  ext b = box(Point(x: 1))
  let direct = b.use { h -> h.look() }
  let slot = b.use { h -> peek(h) }
  b.finish()
  printLine("direct {direct}")
  printLine("form {slot}")
}
"#;
    prints(
        "callers-show",
        &[("lib.crag", lib), ("app.crag", app)],
        &["direct own show", "form own show"],
    );
}

#[test]
fn a_requirement_that_asks_for_the_form_again_ends() {
    // §23.2 rule 3: "Its module defines every function of its forms", and each
    // names the type in its first parameter (ruling 47). For `Two` the slot `pa`
    // gives the U of `pa` the type `Two`, for which it asks for `Q`; the `qa` of
    // `Two` asks for `P` of `Two` in the same way. Nothing says whether functions
    // whose requirements come back to the type are those of the form. So the
    // program is accepted or refused with E0668, but it is checked: the compiler
    // neither crashes nor hangs.
    let source = format!(
        "{RES}form P[T] {{\n  consume endP(t: T) -> ()\n  pa(a: T, b: T) -> Int\n}}\n\n\
         form Q[T] {{\n  consume endQ(t: T) -> ()\n  qa(a: T, b: T) -> Int\n}}\n\n\
         opaque type Two(n: Int) is {{ P, Q }}\n\n\
         fn endP(t: Two) -> () {{\n  ()\n}}\n\n\
         fn endQ(t: Two) -> () {{\n  ()\n}}\n\n\
         fn pa[U: Q](a: Two, b: U) -> Int {{\n  a.n\n}}\n\n\
         fn qa[U: P](a: Two, b: U) -> Int {{\n  a.n\n}}\n"
    );
    for found in diagnose_apart("asks-again", &[source]) {
        match found {
            Ok(codes) => assert!(codes.iter().all(|code| code == "E0668"), "{codes:?}"),
            Err(why) => panic!("{why}"),
        }
    }
}

// ---- What a `where` clause requires, it requires of a type parameter
// (ruling 42; E0525, "Diagnostic code of ruling 42" in
// `docs/agents/decisions.md`) ----

/// What the declarations of the two tests below name. Every type has the
/// functions of the forms, so that no requirement fails for want of one.
const FORMS: &str = r#"form Looks[T] {
  look(t: T) -> Int
}

form Turn[A, B] {
  turn(a: A) -> B
}

type Two(n: Int)

type Box[T](x: T)

fn look[T](t: T) -> Int { 1 }

fn turn[T](t: T) -> Int { 1 }

"#;

/// Checks each declaration after `FORMS`, in a process of its own, and asserts
/// that its codes, each once, are exactly `expected`.
fn declarations_give(name: &str, declarations: &[&str], expected: &[&str]) {
    let sources: Vec<String> = declarations
        .iter()
        .map(|declaration| format!("{FORMS}{declaration}\n"))
        .collect();
    let mut wrong = Vec::new();
    for (declaration, found) in declarations.iter().zip(diagnose_apart(name, &sources)) {
        match found {
            Ok(mut codes) => {
                codes.sort_unstable();
                codes.dedup();
                if codes != expected {
                    wrong.push(format!("{declaration}\n  gives {codes:?}"));
                }
            }
            Err(why) => wrong.push(format!("{declaration}\n  {why}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} declarations, expected {expected:?}:\n{}",
        wrong.len(),
        declarations.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_requirement_on_a_specific_type_is_e0525() {
    // Ruling 42: "a requirement names a type parameter of the declaration, never
    // a specific type." For a form this is its first type; §4.2: "A `where`
    // clause can require a type parameter to carry markers that describe types".
    // A type built from a parameter, as `Box[U]`, is no parameter either.
    let declarations = [
        // Functions, generic or not.
        "fn f[U](x: U) -> Int where Looks[Two] { 1 }",
        "fn f(x: Two) -> Int where Looks[Two] { 1 }",
        "fn f[U](x: U) -> Int where Looks[Int] { 1 }",
        "fn f[U](x: Box[U]) -> Int where Looks[Box[U]] { 1 }",
        "fn f[U](x: List[U]) -> Int where Looks[List[U]] { 1 }",
        "fn f[U](x: U) -> Int where Looks[Two | U] { 1 }",
        "fn f[U](x: U) -> Int where Looks[(a: U)] { 1 }",
        "fn f[U](x: U) -> Int where Looks[(U) -> Int] { 1 }",
        "fn f[U](x: U) -> Int where Turn[Int, U] { 1 }",
        "fn f[U](x: U) -> Int where Looks[U], Looks[Two] { 1 }",
        // Types.
        "type W[U](x: U) where Looks[Two]",
        "type W(x: Two) where Looks[Two]",
        "type W[U](x: U) where Looks[List[U]]",
        "type W[U](x: U) where Turn[Int, U]",
        // Forms, one of which asks for itself without an end.
        "form W[U] where Looks[Two] {\n  w(u: U) -> Int\n}",
        "form W[U] where Looks[Two] {}",
        "form W[U] where Looks[List[U]] {\n  w(u: U) -> Int\n}",
        "form W[U] where Turn[Int, U] {\n  w(u: U) -> Int\n}",
        "form P[T] where P[List[T]] {\n  pa(t: T) -> Int\n}",
        "form P[T] where P[List[T]] {\n  pa(t: T) -> Int\n}\n\n\
         fn f[T: P](x: T) -> Int { x.pa() }",
        // Markers, whose subject is what stands before `is`.
        "fn f[U](x: U) -> Int where Two is Solid { 1 }",
        "fn f(x: Two) -> Int where Two is Solid { 1 }",
        "fn f[U](x: U) -> Int where Two is not Secret { 1 }",
        "fn f[U](x: U) -> Int where Two is { Solid, not Secret } { 1 }",
        "fn f[U](x: U) -> Int where Int is Solid { 1 }",
        "fn f[U](x: U) -> Int where List[U] is Solid { 1 }",
        "type W[U](x: U) where Two is Solid",
        "type W[U](x: U) where Two is { Solid, not Secret }",
        "type W[U](x: U) where List[U] is Solid",
        "form W[U] where Two is Solid {\n  w(u: U) -> Int\n}",
        "form W[U] where List[U] is Solid {}",
    ];
    declarations_give("specific-type", &declarations, &["E0525"]);
}

#[test]
fn a_requirement_on_a_type_parameter_is_allowed() {
    // Ruling 42: "a requirement names a type parameter of the declaration".
    // §4.4: "Requirements that span several type parameters go in a `where`
    // clause"; only the first type of the form is the one it is asked of, so the
    // others may be any type. §4.2: a bound in brackets is that of its parameter.
    // §3.10: value conditions, which ask nothing of a type parameter, stay.
    let declarations = [
        "fn f[U](x: U) -> Int where Looks[U] { 1 }",
        "fn f[U](x: U) -> Int where Turn[U, Int] { 1 }",
        "fn f[U](x: U) -> Int where Turn[U, Two] { 1 }",
        "fn f[U](x: U) -> Int where Turn[U, List[U]] { 1 }",
        "fn f[U, V](x: U, y: V) -> Int where Turn[U, V], Looks[V] { 1 }",
        "fn f[U: Turn[Int]](x: U) -> Int { 1 }",
        "fn f[U](x: U) -> Int where U is { Solid, not Secret } { 1 }",
        "type W[U](x: U) where Looks[U]",
        "type W[U](x: U) where Turn[U, List[U]]",
        "type W[U](x: U) where U is Solid",
        "form W[U] where Looks[U] {\n  w(u: U) -> Int\n}",
        "form W[U] where Turn[U, List[U]] {}",
        "form W[U] where U is Solid {}",
        "type W(x: Int | Two) where x is Two",
    ];
    declarations_give("type-parameter", &declarations, &[]);
}

// ---- A function that returns less than the form says (ruling 48) ----

/// A function that gives `narrow` where the form says `wide`.
struct Narrower {
    name: &'static str,
    wide: &'static str,
    narrow: &'static str,
    /// What the function gives for the `t` it takes, whose `n` is 1.
    value: &'static str,
    /// Makes a text of a `v` of the type `narrow`.
    direct: &'static str,
    /// Makes a text of a `w` of the type `wide`.
    shown: &'static str,
    /// The two texts.
    prints: [&'static str; 2],
}

/// Where no other sentence is quoted, "every member of a union `S` fits some
/// member of `T`" (§3.13.3).
const NARROWER: [Narrower; 13] = [
    Narrower {
        name: "Nothing",
        wide: "() | Bad",
        narrow: "()",
        value: r#"()"#,
        direct: r#"if v == () { "unit" } else { "no unit" }"#,
        shown: r#"case w {
    Bad(n:) -> "bad {n}"
    _ -> "unit"
  }"#,
        prints: ["unit", "unit"],
    },
    Narrower {
        name: "Number",
        wide: "Int | Str",
        narrow: "Int",
        value: r#"t.n + 40"#,
        direct: r#""{v + 1}""#,
        shown: r#"case w {
    n: Int -> "int {n}"
    s: Str -> "str {s}"
  }"#,
        prints: ["42", "int 41"],
    },
    Narrower {
        name: "Text",
        wide: "Int | Str",
        narrow: "Str",
        value: r#""the text number {t.n}""#,
        direct: r#""{v}, {v.byteCount()} bytes""#,
        shown: r#"case w {
    n: Int -> "int {n}"
    s: Str -> "str {s}"
  }"#,
        prints: ["the text number 1, 17 bytes", "str the text number 1"],
    },
    Narrower {
        name: "Fewer",
        wide: "Int | Str | Bad",
        narrow: "Int | Str",
        value: r#"if t.n > 0 { "the text number {t.n}" } else { t.n }"#,
        direct: r#"if v is Str { v } else { "no text" }"#,
        shown: r#"case w {
    n: Int -> "int {n}"
    s: Str -> "str {s}"
    Bad(n:) -> "bad {n}"
  }"#,
        prints: ["the text number 1", "str the text number 1"],
    },
    Narrower {
        name: "Maybe",
        wide: "Option[Int]",
        narrow: "Int",
        value: r#"t.n + 40"#,
        direct: r#""{v + 1}""#,
        shown: r#"case w {
    n: Int -> "int {n}"
    Empty -> "empty"
  }"#,
        prints: ["42", "int 41"],
    },
    // §3.13.3: "`S` spreads `T`, directly or through a chain of parents".
    Narrower {
        name: "Child",
        wide: "Animal",
        narrow: "Dog",
        value: r#"Dog(name: "dog number {t.n}", age: 7)"#,
        direct: r#""{v.name}, {v.age}""#,
        shown: r#"case w {
    Dog(name:, age:) -> "Dog {name}, {age}"
    a: Animal -> "Animal {a.name}"
  }"#,
        prints: ["dog number 1, 7", "Dog dog number 1, 7"],
    },
    Narrower {
        name: "ChildInUnion",
        wide: "Animal | Int",
        narrow: "Dog",
        value: r#"Dog(name: "dog number {t.n}", age: 7)"#,
        direct: r#""{v.name}, {v.age}""#,
        shown: r#"case w {
    Dog(name:, age:) -> "Dog {name}, {age}"
    a: Animal -> "Animal {a.name}"
    n: Int -> "int {n}"
  }"#,
        prints: ["dog number 1, 7", "Dog dog number 1, 7"],
    },
    Narrower {
        name: "Record",
        wide: "Pair | Int",
        narrow: "Pair",
        value: r#"Pair(x: t.n, s: "the part {t.n}")"#,
        direct: r#""{v.x}, {v.s}""#,
        shown: r#"case w {
    Pair(x:, s:) -> "Pair {x}, {s}"
    n: Int -> "int {n}"
  }"#,
        prints: ["1, the part 1", "Pair 1, the part 1"],
    },
    // §3.13.3: "both are records with the same fields and each field of
    // `S` fits the one of `T`".
    Narrower {
        name: "Field",
        wide: "(x: Int | Str, s: Str)",
        narrow: "(x: Int, s: Str)",
        value: r#"(x: t.n, s: "the part {t.n}")"#,
        direct: r#""{v.x + 1}, {v.s}""#,
        shown: r#"let x = if w.x is Int { "int" } else { "str" }
  "{x}, {w.s}""#,
        prints: ["2, the part 1", "int, the part 1"],
    },
    Narrower {
        name: "Listed",
        wide: "List[Int] | Str",
        narrow: "List[Int]",
        value: r#"[t.n, 2, 3]"#,
        direct: r#""{v.count()}, {v[0]}""#,
        shown: r#"case w {
    l: List[Int] -> "list {l.count()}, {l[0]}"
    s: Str -> "str {s}"
  }"#,
        prints: ["3, 1", "list 3, 1"],
    },
    // §3.13.3: "`List[Int]` fits `List[Int | Str]`".
    Narrower {
        name: "Elements",
        wide: "List[Int | Str]",
        narrow: "List[Int]",
        value: r#"[t.n, 2, 3]"#,
        direct: r#""{v.count()}, {v[0] + v[2]}""#,
        shown: r#"let first = if w[0] is Int { "int" } else { "str" }
  "{first}, {w.count()}""#,
        prints: ["3, 4", "int, 3"],
    },
    // The value has a dispose handler, which runs once for each (§13.3).
    Narrower {
        name: "Disposed",
        wide: "Loud | Str",
        narrow: "Loud",
        value: r#"Loud(name: "loud number {t.n}")"#,
        direct: r#"v.name"#,
        shown: r#"case w {
    l: Loud -> "Loud {l.name}"
    s: Str -> "str {s}"
  }"#,
        prints: ["loud number 1", "Loud loud number 1"],
    },
    // §3.13.3: "both are function types, `T`'s parameters fit `S`'s and
    // `S`'s result fits `T`'s".
    Narrower {
        name: "Function",
        wide: "(Int) -> Int | Str",
        narrow: "(Int) -> Int",
        value: r#"{ k -> k + t.n }"#,
        direct: r#""{v(1) + 1}""#,
        shown: r#"case w(1) {
    n: Int -> "int {n}"
    s: Str -> "str {s}"
  }"#,
        prints: ["3", "int 2"],
    },
];

/// The types of the cases, `narrow` and `wide`, which make the texts, and the
/// generic callers. `$R` and `$W` are the two types of the case.
const NARROWER_TYPES: &str = r#"import std.io

type Bad(..Error, n: Int)
type Animal(name: Str)
type Dog(..Animal, age: Int)
type Pair(x: Int, s: Str)

opaque type Loud(name: Str) is Immediate on Dispose loud
fn loud(l: Loud) -> () { printLine("disposed {l.name}") }

fn narrow(v: $R) -> Str {
  $D
}

fn wide(w: $W) -> Str {
  $B
}

fn once[T: Gives](t: T) -> Str { wide(t.give()) }

fn twice[T: Gives](t: T) -> Str { once(t) }

fn value[T: Gives](t: T) -> Str {
  let f: (T) -> $W = give
  wide(f(t))
}
"#;

const NARROWER_ORDINARY: &str = r#"
form Gives[T] {
  give(t: T) -> $W
}

type Own(n: Int)

fn give(t: Own) -> $R {
  $V
}

fn closure[T: Gives](t: T) -> Str {
  let texts = [t].map({ x -> wide(x.give()) })
  texts[0]
}

fn main() -> () {
  let t = Own(n: 1)
  let v: $R = t.give()
  printLine("direct {narrow(v)}")
  printLine("once {once(t)}")
  printLine("twice {twice(t)}")
  printLine("closure {closure(t)}")
  printLine("value {value(t)}")
}
"#;

const NARROWER_RESOURCE: &str = r#"
form Gives[T] {
  consume end(t: T) -> $W
  give(t: T) -> $W
}

opaque type Own(n: Int) is Gives

fn own() -> Own { Own(n: 1) }

fn end(t: Own) -> $R {
  $V
}

fn give(t: Own) -> $R {
  $V
}

fn hold[T: Gives](make: () -> T) -> () {
  ext t = make()
  let u = t.use { h -> h.give() }
  printLine("closure {wide(u)}")
  printLine("once {t.use { h -> once(h) }}")
  printLine("twice {t.use { h -> twice(h) }}")
  printLine("value {t.use { h -> value(h) }}")
  let e = t.end()
  printLine("end {wide(e)}")
}

fn holds[T: Gives](make: () -> T) -> () { hold(make) }

fn main() -> () {
  ext t = own()
  let v: $R = t.use { h -> h.give() }
  printLine("direct {narrow(v)}")
  let e: $R = t.end()
  printLine("direct end {narrow(e)}")
  holds(own)
}
"#;

/// Runs each case in the program of `code` in all four modes. `direct` and
/// `through` name the lines with the narrower result and with that of the form.
///
/// The cases of one mode run in one process, since each pays for the check of
/// `std`: every case is a module, whose `main` the program calls after a
/// heading. If they don't all print what they should, each runs alone in all
/// modes, to tell which goes wrong.
fn narrower_results(
    kind: &str,
    code: &str,
    cases: &[&Narrower],
    direct: &[&str],
    through: &[&str],
) {
    let programs: Vec<(&str, String, Vec<String>)> = cases
        .iter()
        .map(|case| {
            let app = format!("{NARROWER_TYPES}{code}")
                .replace("$R", case.narrow)
                .replace("$W", case.wide)
                .replace("$V", case.value)
                .replace("$D", case.direct)
                .replace("$B", case.shown);
            let [narrow, wide] = case.prints;
            let mut expected: Vec<String> = Vec::new();
            expected.extend(direct.iter().map(|line| format!("{line} {narrow}")));
            expected.extend(through.iter().map(|line| format!("{line} {wide}")));
            if case.name == "Disposed" {
                let each = format!("disposed {narrow}");
                expected.extend(expected.clone().iter().map(|_| each.clone()));
            }
            expected.sort_unstable();
            (case.name, app, expected)
        })
        .collect();
    // The modes run beside each other.
    let together: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = MODES
            .iter()
            .enumerate()
            .map(|(at, set)| {
                let name = format!("narrower-{kind}-{at}");
                let programs = &programs;
                scope.spawn(move || wrong_together(&name, programs, set))
            })
            .collect();
        runs.into_iter().filter_map(|r| r.join().unwrap()).collect()
    });
    if together.is_empty() {
        return;
    }
    let alone: Vec<String> = programs
        .iter()
        .flat_map(|(name, app, expected)| {
            let name = format!("narrower-{kind}-{name}");
            wrong_runs(&name, &[("app.crag", app)], expected, true)
        })
        .collect();
    panic!(
        "alone, {} of {} runs go wrong:\n{}\ntogether:\n{}",
        alone.len(),
        programs.len() * MODES.len(),
        alone.join("\n"),
        together.join("\n")
    );
}

/// What goes wrong when the programs, each with its name and the sorted lines
/// it prints, run one after the other in one process in the mode `set`.
fn wrong_together(
    name: &str,
    programs: &[(&str, String, Vec<String>)],
    set: &[&str],
) -> Option<String> {
    let mut main = "import std.io\n".to_string();
    let mut calls = String::new();
    let mut files = Vec::new();
    for (at, (case, app, _)) in programs.iter().enumerate() {
        main += &format!("import demo.case{at}.{{main as main{at}}}\n");
        calls += &format!("  printLine(\"== {case}\")\n  main{at}()\n");
        let module = app.replace("\nfn main()", "\npub fn main()");
        files.push((format!("case{at}.crag"), module));
    }
    main += &format!("\nfn main() -> () {{\n{calls}}}\n");
    files.push(("app.crag".into(), main));
    let modules: Vec<_> = files.iter().map(|(p, t)| (&**p, &**t)).collect();
    let output = run_modules(name, &modules, set);
    let printed = stdout(&output);
    // What each program printed, by its heading; nothing comes before the first.
    let mut found: Vec<(&str, Vec<String>)> = Vec::new();
    for line in printed.lines() {
        match (line.strip_prefix("== "), found.last_mut()) {
            (Some(case), _) => found.push((case, Vec::new())),
            (None, Some((_, lines))) => lines.push(line.to_string()),
            (None, None) => found.push(("no heading", vec![line.to_string()])),
        }
    }
    for (_, lines) in &mut found {
        lines.sort_unstable();
    }
    let expected: Vec<(&str, Vec<String>)> = programs
        .iter()
        .map(|(case, _, lines)| (*case, lines.clone()))
        .collect();
    (!output.status.success() || found != expected)
        .then(|| format!("{name} {set:?}: {}\n{}", output.status, all_of(&output)))
}

#[test]
fn a_function_that_returns_less_than_an_ordinary_form_says_fits_it() {
    // §4 item 3: "A type fits a form when matching functions are visible in
    // scope. A function may return less than the form says, as a function value
    // may (§3.13.3)." Ruling 48: "The call through the form converts the result; a
    // direct call has the narrower one."
    let cases: Vec<_> = NARROWER.iter().collect();
    narrower_results(
        "ordinary",
        NARROWER_ORDINARY,
        &cases,
        &["direct"],
        &["once", "twice", "closure", "value"],
    );
}

#[test]
fn a_function_that_returns_less_than_a_resource_form_says_fits_it() {
    // §4 item 3 and ruling 48 as above, "for ordinary and resource forms": the
    // function that borrows and the one that consumes. Without the case of a
    // function: one that is called inside `use` may access another `ext`.
    let cases: Vec<_> = NARROWER.iter().filter(|c| c.name != "Function").collect();
    narrower_results(
        "resource",
        NARROWER_RESOURCE,
        &cases,
        &["direct", "direct end"],
        &["once", "twice", "closure", "value", "end"],
    );
}

#[test]
fn a_generic_function_that_returns_less_than_the_form_says_fits_it() {
    // §4 item 3 and ruling 48 as above. A generic function fills the slot of an
    // ordinary form, and the `close` of `Box[T]`, which never fails, that of
    // `Closable` (§23.2: `consume close(r: T) -> () | CloseError`).
    let app = r#"import std.io
import std.resource

form Gives[T] {
  give(t: T) -> Int | Str
}

fn give[U: Show](x: U) -> Str { "the text of {x}" }

fn once[T: Gives](t: T) -> Str {
  case t.give() {
    n: Int -> "int {n}"
    s: Str -> "str {s}"
  }
}

opaque type Box[T](x: T) is Closable

fn close[T](b: Box[T]) -> () { printLine("closing") }

fn boxed() -> Box[Str] { Box(x: "x") }

fn hold[T: Closable](make: () -> T) -> Str {
  ext x = make()
  let done = x.close()
  if done is CloseError { "failed" } else { "closed" }
}

fn main() -> () {
  printLine(once(7))
  printLine(hold(boxed))
}
"#;
    prints(
        "narrower-generic",
        &[("app.crag", app)],
        &["str the text of 7", "closing", "closed"],
    );
}

#[test]
fn an_unstated_close_error_reaches_the_caller_through_closable() {
    // §4 item 3: only an error "that neither the signature states nor the form
    // allows" is wrong at the use, and `Closable` has `consume close(r: T) -> () |
    // CloseError` (§23.2). So the caller through the form gets the `CloseError` and
    // handles it by `case` (§8.2). "A consume function ends the resource whatever it
    // returns", so its `Dispose` handler never runs (§23.2 rule 5).
    let app = r#"import std.io
import std.resource

opaque type Conn(n: Int) is { Closable, Immediate } on Dispose abandon

fn abandon(c: Conn) -> () { printLine("abandoned") }

fn close(c: Conn) -> () {
  printLine("closing {c.n}")
  if c.n == 0 { return CloseError(message: "broken") }
  ()
}

fn good() -> Conn { Conn(n: 1) }

fn broken() -> Conn { Conn(n: 0) }

fn hold[T: Closable](make: () -> T) -> Str {
  ext c = make()
  case c.close() {
    CloseError(message:) -> "failed: {message}"
    _ -> "closed"
  }
}

fn main() -> () {
  printLine(hold(good))
  printLine(hold(broken))
}
"#;
    prints(
        "unstated-close",
        &[("app.crag", app)],
        &["closing 1", "closed", "closing 0", "failed: broken"],
    );
}

#[test]
fn a_function_that_returns_more_than_an_ordinary_form_says_does_not_fit_it() {
    // §4 item 3: "A function may return less than the form says, as a function
    // value may (§3.13.3)", where "`S`'s result fits `T`'s". Here the result of
    // the function is the wider one. The table has the rows for resource forms.
    for (name, form, function, value) in [
        ("member", "Int", "Int | Str", "1"),
        ("error", "Int | Bad", "Int | Bad | Worse", "1"),
        ("parent", "Dog", "Animal", "Animal(name: \"a\")"),
        ("elements", "List[Int]", "List[Int | Str]", "[1]"),
    ] {
        let source = format!(
            "type Bad(..Error, n: Int)\ntype Worse(..Error, n: Int)\n\
             type Animal(name: Str)\ntype Dog(..Animal, age: Int)\n\n\
             form Gives[T] {{\n  give(t: T) -> {form}\n}}\n\n\
             type Own(n: Int)\n\n\
             fn give(t: Own) -> {function} {{\n  {value}\n}}\n\n\
             fn once[T: Gives](t: T) -> {form} {{\n  t.give()\n}}\n\n\
             fn f() -> () {{\n  let v = once(Own(n: 1))\n}}\n"
        );
        let name = format!("wider-{name}");
        refused_with_exactly(&name, &diagnose(&name, &source), &["E0502"]);
    }
}

// ---- Checking programs in a process of their own ----

/// Names, for the child process, the directory of the programs to check.
const APART: &str = "CRAG_RESOURCES_APART";

/// How long the check of one program may take. It takes about a second in a
/// debug build, so a program that reaches this has made the compiler hang.
const ONE_PROGRAM: Duration = Duration::from_secs(60);

/// The codes of the diagnostics of each program, in the order given, or why
/// there are none: the compiler crashed on the program or did not end. The
/// programs are checked one after the other in a child process, since a
/// stack overflow ends the process it happens in; after one, a new child goes
/// on with the program that follows. `name` is unique among the tests.
fn diagnose_apart(name: &str, programs: &[String]) -> Vec<Result<Vec<String>, String>> {
    common::watchdog(WATCHDOG_SECS, "the resource checks hung");
    let dir = common::project(&format!("res-apart-{name}"), &[]);
    for (at, source) in programs.iter().enumerate() {
        std::fs::write(dir.join(format!("{at:04}.crag")), source).unwrap();
    }
    let mut results = Vec::new();
    while results.len() < programs.len() {
        let ended = check_in_child(&dir, results.len());
        while let Ok(codes) = std::fs::read_to_string(codes_file(&dir, results.len())) {
            results.push(Ok(codes.lines().map(str::to_owned).collect()));
        }
        if results.len() < programs.len() {
            let stderr = std::fs::read_to_string(dir.join("stderr")).unwrap();
            let why = match ended {
                Some(status) => format!("the compiler crashed ({status}): {}", stderr.trim()),
                None => format!("the compiler took longer than {ONE_PROGRAM:?}"),
            };
            results.push(Err(why));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    results
}

/// Where the child writes the codes of the program `at`, one per line.
fn codes_file(dir: &Path, at: usize) -> PathBuf {
    dir.join(format!("{at:04}.codes"))
}

/// Starts a child that checks the programs of `dir` from `first` on, and
/// waits until it ends. Gives `None` if one program took too long, so that
/// the child was stopped.
fn check_in_child(dir: &Path, first: usize) -> Option<ExitStatus> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "programs_checked_apart", "--nocapture"])
        .env(APART, dir)
        // What a crash leaves behind goes with `dir`.
        .env("TMPDIR", dir)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(dir.join("stderr")).unwrap())
        .spawn()
        .unwrap();
    let mut next = first;
    let mut since = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        while codes_file(dir, next).exists() {
            next += 1;
            since = Instant::now();
        }
        if since.elapsed() > ONE_PROGRAM {
            child.kill().unwrap();
            child.wait().unwrap();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn programs_checked_apart() {
    // The child's side of `diagnose_apart`, no test of its own: started
    // without the variable, it has nothing to check. A program that an
    // earlier child has started is not checked again.
    let Some(dir) = std::env::var_os(APART) else {
        return;
    };
    let dir = Path::new(&dir);
    for at in 0.. {
        let Ok(source) = std::fs::read_to_string(dir.join(format!("{at:04}.crag"))) else {
            return;
        };
        let started = dir.join(format!("{at:04}.started"));
        if started.exists() {
            continue;
        }
        std::fs::write(&started, "").unwrap();
        let found = diagnose(&format!("apart-{at}"), &source);
        // Renamed when complete, since the parent looks while it is written.
        let written = dir.join(format!("{at:04}.writing"));
        std::fs::write(&written, codes(&found).join("\n")).unwrap();
        std::fs::rename(&written, codes_file(dir, at)).unwrap();
    }
}

// ---- The must-refuse table (`tests/resources/`) ----

/// The programs of one group of the table, by file name: each is written
/// after the shared resource type `RES`.
fn table(group: &str) -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/resources")
        .join(group);
    let mut programs = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "crag") {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            programs.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    programs.sort();
    programs
}

/// What the check of each program of a group found, as `diagnose_apart`.
fn check_table(group: &str, programs: &[(String, String)]) -> Vec<Result<Vec<String>, String>> {
    let sources: Vec<_> = programs
        .iter()
        .map(|(_, program)| format!("{RES}{program}"))
        .collect();
    diagnose_apart(&format!("table-{group}"), &sources)
}

/// The leading comment of a table program: the rule that decides it.
fn rule(program: &str) -> String {
    program
        .lines()
        .take_while(|line| line.starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_code(text: &str) -> bool {
    text.len() == 5 && text.starts_with('E') && text[1..].bytes().all(|b| b.is_ascii_digit())
}

/// The codes a rule states in brackets, as `[E0664]` or `[E0664, E0603]`,
/// sorted, each once. Other brackets of the comment, as in `Ext[T]`, are
/// not codes.
fn stated_codes(rule: &str) -> Vec<&str> {
    let mut stated = Vec::new();
    for group in rule.split('[').skip(1) {
        if let Some((inside, _)) = group.split_once(']') {
            let parts: Vec<&str> = inside.split(", ").collect();
            if parts.iter().all(|part| is_code(part)) {
                stated.extend(parts);
            }
        }
    }
    stated.sort_unstable();
    stated.dedup();
    stated
}

/// A code of Chapter 23: E0660 to E0687.
fn of_chapter_23(code: &str) -> bool {
    is_code(code) && ("E0660"..="E0687").contains(&code)
}

/// The codes of other chapters that a rule of the table may state: a
/// value of another type than the one expected (E0301), a call no
/// function takes (E0303), a marker requirement that is not met (E0507),
/// an effect where it is forbidden (E0601), a binding that escapes
/// (E0603), a type that must be Solid (E0607), a module-level binding
/// that is not Solid (E0608), a requirement on a specific type (E0525) and a
/// use of a form whose function can give an unstated error (E0526).
const OTHER_CODES: [&str; 9] = [
    "E0301", "E0303", "E0507", "E0525", "E0526", "E0601", "E0603", "E0607", "E0608",
];

/// Why a table program does not cite its rule as the table asks, if so.
fn miscited(rule: &str) -> Option<String> {
    if !rule.contains('§') && !rule.contains("Ruling") {
        return Some("the leading comment cites no section and no ruling".into());
    }
    stated_codes(rule)
        .into_iter()
        .find(|code| !of_chapter_23(code) && !OTHER_CODES.contains(code))
        .map(|code| format!("the leading comment states {code}, which the table does not take"))
}

#[test]
fn every_refused_program_of_the_table_is_refused() {
    // Each program of `tests/resources/refused/` breaks the rule its
    // leading comment quotes and no other, and the comment states in
    // brackets the codes it is refused with: one code, or the codes of
    // the rules its one fault breaks, with the sentence of each. The
    // codes reported are exactly the codes stated: a program refused by
    // another code, or by a code more, fails, since then it is refused
    // for a reason it does not cite. How often a code is reported is not
    // compared. Every failing file is reported with the codes found, or
    // with how the compiler crashed on it.
    let programs = table("refused");
    assert!(!programs.is_empty());
    let mut failures = Vec::new();
    for ((name, program), found) in programs.iter().zip(check_table("refused", &programs)) {
        let rule = rule(program);
        if let Some(why) = miscited(&rule) {
            failures.push(format!("{name}: {why}"));
            continue;
        }
        let stated = stated_codes(&rule);
        if stated.is_empty() {
            failures.push(format!("{name}: the leading comment states no code"));
            continue;
        }
        let mut found = match found {
            Ok(codes) => codes,
            Err(why) => {
                failures.push(format!("{name}: {why}, stated {stated:?}"));
                continue;
            }
        };
        found.sort_unstable();
        found.dedup();
        if found.is_empty() {
            failures.push(format!("{name}: accepted, stated {stated:?}"));
        } else if found != stated {
            failures.push(format!("{name}: refused with {found:?}, stated {stated:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} refused programs fail:\n{}",
        failures.len(),
        programs.len(),
        failures.join("\n")
    );
}

#[test]
fn every_accepted_program_of_the_table_checks_clean() {
    // Each program of `tests/resources/accepted/` is one the sentence in
    // its leading comment allows: it has no diagnostic at all. These are
    // the counterparts of the refused group, so that a rule is not met
    // by refusing too much. Every failing file is reported with the
    // codes found, or with how the compiler crashed on it.
    let programs = table("accepted");
    assert!(!programs.is_empty());
    let mut failures = Vec::new();
    for ((name, program), found) in programs.iter().zip(check_table("accepted", &programs)) {
        if let Some(why) = miscited(&rule(program)) {
            failures.push(format!("{name}: {why}"));
            continue;
        }
        match found {
            Ok(codes) if codes.is_empty() => {}
            Ok(codes) => failures.push(format!("{name}: {codes:?}")),
            Err(why) => failures.push(format!("{name}: {why}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} accepted programs fail:\n{}",
        failures.len(),
        programs.len(),
        failures.join("\n")
    );
}
