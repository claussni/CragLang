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

//! The `else` part of a binding has one form, `else name { … }`
//! (Specification §7.1.1, §21.2, Appendix D.2; plan `else-binding`).

mod common;

use crag_driver::{Project, check};

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\n";

const TYPES: &str = "type NotFound\ntype DbError(code: Int)\ntype User(name: Str)\n\
fn lookup(id: Int) -> User | NotFound | DbError {\n  \
if id == 1 { return User(name: \"ada\") }\n  \
if id == 2 { NotFound } else { DbError(code: 7) }\n}\n";

/// The codes and messages of the diagnostics of a one-module project.
fn diagnose(name: &str, source: &str) -> Vec<(String, String)> {
    common::watchdog(600, "the else-binding checks hung");
    let dir = common::project(name, &[("package.crag", MANIFEST), ("app.crag", source)]);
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

#[test]
fn the_named_else_part_checks_clean_on_let() {
    // §7.1.1: "`else rest { … }` binds `rest`, narrowed to the members
    // the pattern did not match"; the example
    // `let u: User = lookup(id) else rest { return rest }  // rest: NotFound | DbError`.
    // The `case` has no arm for `User`: `rest` has no such member.
    let source = format!(
        "{TYPES}fn find(id: Int) -> User | NotFound | DbError {{\n  \
         let u: User = lookup(id) else rest {{ return rest }}\n  u\n}}\n\
         fn code(id: Int) -> Int {{\n  \
         let u: User = lookup(id) else rest {{\n    \
         return case rest {{\n      NotFound -> 0\n      d: DbError -> d.code\n    }}\n  }}\n  1\n}}\n"
    );
    assert_eq!(diagnose("else-let-named", &source), []);
}

#[test]
fn the_named_else_part_checks_clean_on_dur() {
    // §21.2: "The `else` part follows §7.1.1: it runs when the value is
    // not the `Slot[T]` member, receives the remainder and must leave";
    // the example `dur users: … = db.slot(UsersKey, [:]) else e { return e }`.
    let source = "fn f(s: Slot[Int] | StoreError) -> () | StoreError {\n  \
                  dur n: Int = s else e { return e }\n}\n";
    assert_eq!(diagnose("else-dur-named", source), []);
}

#[test]
fn the_closure_form_on_let_is_e0215() {
    // §7.1.1: "The `else` part is not a closure"; decision 2026-11-18:
    // the closure form is error E0215, whose message shows the new form
    // with the user's name.
    let source = format!(
        "{TYPES}fn find(id: Int) -> User | NotFound | DbError {{\n  \
         let u: User = lookup(id) else {{ rest -> return rest }}\n  u\n}}\n"
    );
    let found = diagnose("else-let-closure", &source);
    assert!(!codes(&found).contains(&"E0001"), "{found:?}");
    let message = found
        .iter()
        .find(|(code, _)| code == "E0215")
        .map(|(_, message)| message.as_str());
    assert!(
        message.is_some_and(|m| m.contains("else rest {")),
        "{found:?}"
    );
}

#[test]
fn the_closure_form_on_dur_is_e0215() {
    // §21.2: "The `else` part follows §7.1.1", so the same error.
    let source = "fn f(s: Slot[Int] | StoreError) -> () | StoreError {\n  \
                  dur n: Int = s else { e -> return e }\n}\n";
    let found = diagnose("else-dur-closure", source);
    assert!(!codes(&found).contains(&"E0001"), "{found:?}");
    let message = found
        .iter()
        .find(|(code, _)| code == "E0215")
        .map(|(_, message)| message.as_str());
    assert!(message.is_some_and(|m| m.contains("else e {")), "{found:?}");
}

/// The message of the E0215 among `found`, for a closure without
/// parameters: it shows the plain form `else {`.
fn shows_the_plain_form(found: &[(String, String)]) {
    assert!(!codes(found).contains(&"E0001"), "{found:?}");
    let message = found
        .iter()
        .find(|(code, _)| code == "E0215")
        .map(|(_, message)| message.as_str());
    assert!(message.is_some_and(|m| m.contains("else {")), "{found:?}");
}

#[test]
fn a_parameterless_closure_on_let_is_e0215() {
    // Appendix D.2: `("else" name? block)?`; §7.1: "The return targets
    // are exactly the blocks whose opening shows a marker: a `fn` body, a
    // closure (the arrow inside its braces: `{ x -> … }`, `{ -> … }`)";
    // §7.1.1: "The `else` part is not a closure, so a `return` in it ends
    // the enclosing return target". Decision 2026-11-20: any closure
    // literal after `else` is E0215; without a parameter the fix shows
    // `else {`.
    let source = format!(
        "{TYPES}fn find(id: Int) -> Int {{\n  \
         let u: User = lookup(id) else {{ -> return 0 }}\n  1\n}}\n"
    );
    shows_the_plain_form(&diagnose("else-let-bare-closure", &source));
}

#[test]
fn a_parameterless_closure_on_dur_is_e0215() {
    // §21.2: "The `else` part follows §7.1.1", so the same error.
    let source = "fn f(s: Slot[Int] | StoreError) -> Int {\n  \
                  dur n: Int = s else { -> return 0 }\n  0\n}\n";
    shows_the_plain_form(&diagnose("else-dur-bare-closure", source));
}

#[test]
fn a_named_else_part_on_var_or_ref_is_still_e0806() {
    // Appendix D.2: `varDecl = "var" name (":" type)? "=" expr` has no
    // `else` part, and on `refDecl`: "else: ext and dur only". Only the
    // form of the `else` part changed, not which bindings take one.
    for binding in ["var", "ref"] {
        let source =
            format!("fn f() -> Int {{\n  {binding} x = 1 else e {{ return 1 }}\n  0\n}}\n");
        let found = diagnose(&format!("else-{binding}-named"), &source);
        assert_eq!(codes(&found), ["E0806"], "{binding}: {found:?}");
    }
}

#[test]
fn an_else_part_that_is_not_a_name_and_a_block_is_a_syntax_error() {
    // Appendix D.2: `("else" name? block)?`.
    let cases = [
        ("literal", "let u: User = lookup(id) else 1 { return 0 }"),
        ("no-block", "let u: User = lookup(id) else rest"),
    ];
    for (name, statement) in cases {
        let source = format!("{TYPES}fn f(id: Int) -> Int {{\n  {statement}\n  1\n}}\n");
        let found = diagnose(&format!("else-syntax-{name}"), &source);
        assert!(codes(&found).contains(&"E0001"), "{statement}: {found:?}");
    }
}
