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
//! `resource-forms`). The codes E0660–E0677 are those of the decisions
//! "Diagnostic codes of Chapter 23" and "Diagnostic codes of Chapter
//! 23: the rulings" in `docs/agents/decisions.md`.

mod common;

use std::process::{Command, Output};

use crag_driver::{Project, Repl, Scratch, check};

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
    common::watchdog(900, "the resource checks hung");
    let dir = common::project(
        &format!("res-{name}"),
        &[("package.crag", MANIFEST), ("app.crag", source)],
    );
    let project = Project::load(&dir).unwrap();
    let found = check(&project)
        .iter()
        .map(|d| (d.code.to_string(), d.message.clone()))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    found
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

/// As `refused`, for a function written after the shared resource type.
fn refused_with_res(name: &str, body: &str, code: &str) -> String {
    refused(name, &format!("{RES}{body}"), code)
}

/// `crag run` on the shared resource type and `body`, which holds `main`.
fn run(name: &str, body: &str) -> Output {
    common::watchdog(900, "the resource checks hung");
    let dir = common::project(
        &format!("res-run-{name}"),
        &[
            (
                "package.crag",
                "package demo 0.1\nruntime 0.0\nmain demo.app\n",
            ),
            ("app.crag", &format!("{RES}{body}")),
        ],
    );
    let output = Command::new(env!("CARGO_BIN_EXE_crag"))
        .arg("run")
        .current_dir(&dir)
        .env("CRAG_HOME", dir.join("home"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    output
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
    // does not exist for it." Ruling 1: "A type parameter of a function
    // may be instantiated with a resource type only when it is bounded
    // by a resource form (as `Pool[T: Closable]`, §23.5.3) … This closes
    // `fn through[T](c: Ext[T]) -> T { use(c) }`". `through` would hand
    // the one resource of `r` to a second owner; the call `through(r)`
    // is the one rule broken (E0676).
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
    // §23.1 item 1: "A `let`, `var` or `ref` binding of a resource type
    // is a compile error". Ruling 4: "A type whose parent is a resource
    // type is a resource type, with its parent's resource forms." `Sub`
    // declares no form itself; its parent `Res` declares `Closable`.
    // As in `let r = fresh()` above, the test asks only for E0660.
    let body = "opaque type Sub(..Res, m: Int)\n\n\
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
    common::watchdog(900, "the resource checks hung");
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
    common::watchdog(900, "the resource checks hung");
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
