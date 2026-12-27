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

//! The derived `equals`, `compare`, `hash` and `show` and `opaque` types
//! (Specification §3.9, §18.2, §19.11). Outside its module an opaque type
//! exposes no fields, so there it fits a form only by a function of its own,
//! and one that returns more than the form says does not fit (§4 item 3).

mod common;

use std::process::Command;

use crag_driver::{Project, check};

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\nmain demo.app\n";

/// The opaque type `Locked`, and an error for its functions to return.
const LOCKED: &str = "pub type Bad(..Error, n: Int)\n\n\
                      pub opaque type Locked(pin: Int)\n\n\
                      pub fn locked() -> Locked { Locked(pin: 1234) }\n\n";

/// One function for each derived form, which asks for that form of its type
/// parameter. None has the name of a function of the prelude.
const GENERIC: &str = "type Wrap(l: Locked)\n\n\
                       fn shown[T: Show](x: T) -> Str { x.show() }\n\n\
                       fn same[T: Eq](a: T, b: T) -> Bool { a.equals(b) }\n\n\
                       fn order[T: Ordered](a: T, b: T) -> Ordering { a.compare(b) }\n\n\
                       fn digest[T: Hash](x: T) -> Int { x.hash() }\n\n";

/// A derived function, as a type may define it itself.
struct Own {
    form: &'static str,
    /// The function that asks for the form in `GENERIC`, and how many values
    /// it takes.
    asks: (&'static str, usize),
    /// Everything before the result.
    head: &'static str,
    result: &'static str,
    value: &'static str,
}

const OWN: [Own; 4] = [
    Own {
        form: "Show",
        asks: ("shown", 1),
        head: "pub fn show(l: Locked) ->",
        result: "Str",
        value: "\"locked\"",
    },
    Own {
        form: "Eq",
        asks: ("same", 2),
        head: "pub fn equals(l: Locked, m: Locked) ->",
        result: "Bool",
        value: "l.pin == m.pin",
    },
    Own {
        form: "Ordered",
        asks: ("order", 2),
        head: "pub fn compare(l: Locked, m: Locked) ->",
        result: "Ordering",
        value: "compare(l.pin, m.pin)",
    },
    Own {
        form: "Hash",
        asks: ("digest", 1),
        head: "pub fn hash(l: Locked) ->",
        result: "Int",
        value: "hash(l.pin)",
    },
];

impl Own {
    /// What `Locked` may define that does not fit the form: nothing, a function
    /// with an error left to inference, and one that states the error.
    fn unfit(&self) -> [(&'static str, String); 3] {
        let Own {
            head,
            result,
            value,
            ..
        } = self;
        let fails = "if l.pin == 0 { return Bad(n: 1) }";
        [
            ("no function", String::new()),
            (
                "an inferred error",
                format!("{head} {result} {{\n  {fails}\n  {value}\n}}\n"),
            ),
            (
                "a stated error",
                format!("{head} {result} | Bad {{\n  {fails}\n  {value}\n}}\n"),
            ),
        ]
    }

    /// The function that fits.
    fn fitting(&self) -> String {
        format!("{} {} {{ {} }}\n", self.head, self.result, self.value)
    }

    /// A function of the app that asks for the form of `value`.
    fn asked_of(&self, at: usize, value: &str) -> String {
        let (asks, arity) = self.asks;
        let args = vec!["x"; arity].join(", ");
        format!("fn f{at}() -> () {{\n  let x{value}\n  let y = {asks}({args})\n}}\n\n")
    }
}

/// The values with a `Locked` in them, each after the `let x`: itself, a
/// field of a declared and of an anonymous record, an element, a member of a
/// union, and two of these at once.
const VALUES: [&str; 6] = [
    " = locked()",
    " = Wrap(l: locked())",
    " = (l: locked(), n: 1)",
    " = [locked()]",
    ": Locked | Int = locked()",
    ": List[Wrap | Int] = [Wrap(l: locked())]",
];

fn files<'a>(lib: &'a str, app: &'a str) -> Vec<(&'static str, &'a str)> {
    common::watchdog(900, "the checks of opaque types hung");
    vec![
        ("package.crag", MANIFEST),
        ("lib.crag", lib),
        ("app.crag", app),
    ]
}

/// The codes and messages of the diagnostics of the modules `demo.lib` and
/// `demo.app`.
fn diagnose(name: &str, lib: &str, app: &str) -> Vec<(String, String)> {
    let dir = common::project(&format!("opaque-{name}"), &files(lib, app));
    let project = Project::load(&dir).unwrap();
    let found = check(&project)
        .iter()
        .map(|d| (d.code.to_string(), d.message.clone()))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    found
}

/// Asserts that `crag run` on the two modules succeeds and prints `expected`.
fn prints(name: &str, lib: &str, app: &str, expected: &str) {
    let dir = common::project(&format!("opaque-run-{name}"), &files(lib, app));
    let output = Command::new(env!("CARGO_BIN_EXE_crag"))
        .arg("run")
        .current_dir(&dir)
        .env("CRAG_HOME", dir.join("home"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{name}: {stderr}"
    );
}

fn codes(found: &[(String, String)]) -> Vec<&str> {
    found.iter().map(|(code, _)| code.as_str()).collect()
}

#[test]
fn a_derived_form_does_not_hold_for_what_holds_an_opaque_type_of_another_module() {
    // §3.9: "`opaque` hides the whole type (its fields and constructor) outside
    // its module." §18.2: "Outside its module, an `opaque` type exposes no
    // fields, so `Fields` never holds for it there." So only a function of its
    // own makes `Locked` fit, and §4 item 3: "A function may return less than
    // the form says", not more. §19.11: "A union fits a derived form when each of
    // its members does", and a list "whenever `T` does". E0502 is the code of a
    // bound that does not hold for want of a function. Each value is asked for
    // the form in a function of its own, so there is one diagnostic for each.
    let mut wrong = Vec::new();
    for own in &OWN {
        for (what, function) in own.unfit() {
            let app: String = VALUES
                .iter()
                .enumerate()
                .map(|(at, value)| own.asked_of(at, value))
                .collect();
            let found = diagnose(
                "bound",
                &format!("{LOCKED}{function}"),
                &format!("import demo.lib\n\n{GENERIC}{app}"),
            );
            if codes(&found) != ["E0502"; VALUES.len()] {
                wrong.push(format!("{} with {what}: {found:?}", own.form));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_direct_call_does_not_open_an_opaque_type_of_another_module() {
    // The sentences of the test above; §6.2: every operator calls a function.
    // E0303 is the code of a call that no function takes, and E0505 that of the
    // derived function used as a value for a type that does not derive the form.
    // `text` is a function of the prelude too, so no function of the name takes
    // the `Wrap`.
    let text = "fn text[T: Show](x: T) -> Str { x.show() }\n\n";
    let cases = [
        (0, "", "Wrap(l: locked()).show()", "E0303"),
        (0, text, "text(Wrap(l: locked()))", "E0303"),
        (0, "", "[Wrap(l: locked())].map(show)", "E0505"),
        (1, "", "Wrap(l: locked()) == Wrap(l: locked())", "E0303"),
        (2, "", "Wrap(l: locked()) < Wrap(l: locked())", "E0303"),
        (2, "", "[Wrap(l: locked())].sort()", "E0502"),
        (3, "", "Wrap(l: locked()).hash()", "E0303"),
    ];
    let mut wrong = Vec::new();
    for (own, before, value, code) in cases {
        for (what, function) in OWN[own].unfit() {
            let found = diagnose(
                "call",
                &format!("{LOCKED}{function}"),
                &format!(
                    "import demo.lib\n\ntype Wrap(l: Locked)\n\n{before}\
                     fn f() -> () {{\n  let y = {value}\n}}\n"
                ),
            );
            if codes(&found) != [code] {
                wrong.push(format!("{value} with {what}, not {code}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn interpolation_does_not_open_an_opaque_type_of_another_module() {
    // §19.11: "Interpolation writes a `Str` or a `CodePoint` as it is … and every
    // other value through `show`". Outside its module there is no derived `show`
    // for an opaque type (§18.2), and one that may fail does not give the `Str`
    // that is written. Neither the specification nor the catalogue says whether
    // this is a call that no function takes (E0303) or a type that does not
    // derive `Show` (E0505), so either is taken.
    let mut wrong = Vec::new();
    for (what, function) in OWN[0].unfit() {
        for value in VALUES {
            let found = diagnose(
                "interpolated",
                &format!("{LOCKED}{function}"),
                &format!(
                    "import demo.lib\n\ntype Wrap(l: Locked)\n\n\
                     fn f() -> Str {{\n  let x{value}\n  \"{{x}}\"\n}}\n"
                ),
            );
            let codes = codes(&found);
            if codes.is_empty() || codes.iter().any(|c| !["E0303", "E0505"].contains(c)) {
                wrong.push(format!("`let x{value}` with {what}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_fitting_function_of_an_opaque_type_serves_what_holds_it() {
    // §19.11: "A type's own `equals`, `hash`, `show` or `compare` is more
    // specific than the derived one, so it is chosen". Each returns what its
    // form says, so the values that hold a `Locked` fit in every module.
    for own in &OWN {
        let app: String = VALUES
            .iter()
            .enumerate()
            .map(|(at, value)| own.asked_of(at, value))
            .collect();
        let found = diagnose(
            "fitting",
            &format!("{LOCKED}{}", own.fitting()),
            &format!("import demo.lib\n\n{GENERIC}{app}"),
        );
        assert!(found.is_empty(), "{}: {found:?}", own.form);
    }
    prints(
        "fitting",
        &format!("{LOCKED}{}", OWN[0].fitting()),
        &format!(
            "import std.io\nimport demo.lib\n\n{GENERIC}\
             fn main() -> () {{\n  printLine(shown(Wrap(l: locked())))\n  \
             printLine(shown([locked()]))\n  printLine(\"{{locked()}}\")\n}}\n"
        ),
        "Wrap(l: locked)\n[locked]\nlocked\n",
    );
}

#[test]
fn an_opaque_type_derives_the_forms_in_its_own_module() {
    // §3.9 hides the fields "outside its module", so in it `Fields` holds and
    // §19.11 applies: "Records and unions fit `Eq`, `Hash`, `Show` and `Ordered`
    // by their structure". The function that may fail returns more than the form
    // says, so it is none that makes the type fit (§4 item 3) and does not take
    // the place of the derived one: "The return type never ranks; it only filters
    // candidates by the expected type" (§5.6.1).
    for own in &OWN {
        for (what, function) in own.unfit() {
            let uses: String = VALUES
                .iter()
                .enumerate()
                .map(|(at, value)| own.asked_of(at, value))
                .collect();
            let found = diagnose(
                "inside",
                &format!("{LOCKED}{function}{GENERIC}{uses}"),
                "fn main() -> () { () }\n",
            );
            assert!(found.is_empty(), "{} with {what}: {found:?}", own.form);
        }
    }
    let (_, failing) = &OWN[0].unfit()[1];
    prints(
        "inside",
        &format!(
            "{LOCKED}{failing}\n{GENERIC}\
             pub fn texts() -> List[Str] {{\n  \
             [shown(locked()), shown(Wrap(l: locked())), shown([locked()])]\n}}\n"
        ),
        "import std.io\nimport demo.lib.texts\n\n\
         fn main() -> () {\n  for t in texts() { printLine(t) }\n}\n",
        "Locked(pin: 1234)\nWrap(l: Locked(pin: 1234))\n[Locked(pin: 1234)]\n",
    );
}
