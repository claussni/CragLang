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
//! and one that states more than the form says does not fit (§4 item 3). One
//! whose body gives an error that its signature does not state is still the one
//! chosen, and every use that needs the form is an error, E0526 (ruling 52;
//! `forms.rs` tests the rule itself).
//! Interpolation is held to the same rules: "an interpolated value must fit
//! `Show`" (§19.11, ruling 50).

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
    /// What `Locked` may define that serves no use of the form: nothing, a
    /// function with an error left to inference, and one that states the error.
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

/// The code of a use that needs a form of what holds a `Locked` with `what` of
/// `Own::unfit`: E0526 where the function is chosen by its signature and can
/// give another error, else `code`, that of a form nothing fills.
fn unserved(what: &str, code: &'static str) -> &'static str {
    if what == "an inferred error" {
        "E0526"
    } else {
        code
    }
}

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

/// What `crag run` on the two modules prints, in the baseline tier and in the
/// optimizing one. Both runs must succeed.
fn printed(name: &str, lib: &str, app: &str) -> [String; 2] {
    let dir = common::project(&format!("opaque-run-{name}"), &files(lib, app));
    let outputs = [None, Some(("CRAG_OPT", "1"))].map(|mode| {
        let output = Command::new(env!("CARGO_BIN_EXE_crag"))
            .arg("run")
            .current_dir(&dir)
            .env("CRAG_HOME", dir.join("home"))
            .env_remove("CRAG_OPT")
            .envs(mode)
            .output()
            .unwrap();
        (mode, output)
    });
    let _ = std::fs::remove_dir_all(&dir);
    outputs.map(|(mode, output)| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{name} {mode:?}: {stderr}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    })
}

/// Asserts that `crag run` on the two modules succeeds and prints `expected`,
/// in both tiers.
fn prints(name: &str, lib: &str, app: &str, expected: &str) {
    let [baseline, optimized] = printed(name, lib, app);
    assert_eq!(baseline, expected, "{name}");
    assert_eq!(optimized, expected, "{name}, optimized");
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
    // bound that does not hold for want of a function. With an error left to
    // inference there is one, "and the use that needs the form is an error that
    // names it" (§4 item 3): E0526. Each value is asked for the form in a function
    // of its own, so there is one diagnostic for each.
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
            if codes(&found) != [unserved(what, "E0502"); VALUES.len()] {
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
    // the `Wrap`. The function with an error left to inference is chosen for the
    // `Locked` in it, so there the use is the error (§4 item 3): E0526.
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
            let code = unserved(what, code);
            if codes(&found) != [code] {
                wrong.push(format!("{value} with {what}, not {code}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The two ways to write a value `x` as text: an interpolation calls `show` on
/// it (§19.11), so what no `show` takes is refused in both.
const WRITTEN: [&str; 2] = ["\"{x}\"", "x.show()"];

#[test]
fn interpolation_does_not_open_an_opaque_type_of_another_module() {
    // §19.11: "Interpolation writes a `Str` or a `CodePoint` as it is … and every
    // other value through `show` … So an interpolated value must fit `Show`".
    // Outside its module there is no derived `show` for an opaque type (§18.2),
    // so no function takes what holds one: E0303, as for any call. A `show` that
    // may fail does take the `Locked` itself, and a union of it by lifting:
    // "The result type is the union of the chosen overloads' results" (§4.6.1).
    // That is `Bad | Str` where a `Str` is written: E0301. But an interpolated
    // value "must fit `Show`", so with an error that is not stated the
    // interpolation is a use that needs the form, and so is the derived `show` of
    // what holds the `Locked` (§4 item 3): E0526. A direct call needs no form.
    let mut wrong = Vec::new();
    for (what, function) in OWN[0].unfit() {
        for value in VALUES {
            let taken = !function.is_empty()
                && [" = locked()", ": Locked | Int = locked()"].contains(&value);
            for written in WRITTEN {
                let code = match unserved(what, "E0303") {
                    "E0526" if !taken || written == WRITTEN[0] => "E0526",
                    _ if taken => "E0301",
                    code => code,
                };
                let found = diagnose(
                    "interpolated",
                    &format!("{LOCKED}{function}"),
                    &format!(
                        "import demo.lib\n\ntype Wrap(l: Locked)\n\n\
                         fn f() -> Str {{\n  let x{value}\n  let s: Str = {written}\n  s\n}}\n"
                    ),
                );
                if codes(&found) != [code] {
                    wrong.push(format!(
                        "{written} of `let x{value}` with {what}, not {code}: {found:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn interpolation_asks_show_of_a_type_parameter() {
    // §19.11: "So an interpolated value must fit `Show`, and a type parameter
    // needs the bound (§4.2)." §4.2: "Bounds on type parameters must always be
    // written out; the compiler never infers a bound." Another bound is not
    // this one. What holds a `T` fits when the `T` does: "A union fits a derived
    // form when each of its members does", a record "by their structure", a list
    // "whenever `T` does". Without the bound no `show` takes the value (E0303),
    // once for each program; with it the same program is accepted.
    let cases = [
        ("[T]", "(x: T) -> Str { \"{x}\" }"),
        ("[T: Eq]", "(x: T) -> Str { \"{x}\" }"),
        ("[T]", "(x: List[T]) -> Str { \"{x}\" }"),
        ("[T]", "(x: Option[T]) -> Str { \"{x}\" }"),
        ("[T]", "(x: T | Str) -> Str { \"{x}\" }"),
        ("[T]", "(x: (a: T, n: Int)) -> Str { \"{x}\" }"),
        ("[T]", "(x: Box[T]) -> Str { \"{x}\" }"),
        // In a closure, over the parameter of the function and its own.
        (
            "[T]",
            "(x: T) -> List[Str] { [1].map({ n -> \"{n}{x}\" }) }",
        ),
        (
            "[T]",
            "(xs: List[T]) -> List[Str] { xs.map({ x -> \"{x}\" }) }",
        ),
        // In a nested string: the inner one is a `Str`, so only `x` is wrong.
        ("[T]", "(x: T) -> Str { \"a {\"b {x}\"}\" }"),
    ];
    let checked = |params: &str, rest: &str| {
        let app = format!("type Box[T](item: T)\n\nfn f{params}{rest}\n");
        diagnose("parameter", "", &app)
    };
    let mut wrong = Vec::new();
    for (params, rest) in cases {
        let found = checked(params, rest);
        if codes(&found) != ["E0303"] {
            wrong.push(format!("fn f{params}{rest}, not E0303: {found:?}"));
        }
        let found = checked("[T: Show]", rest);
        if !found.is_empty() {
            wrong.push(format!("fn f[T: Show]{rest}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn interpolation_refuses_what_does_not_fit_show() {
    // §3.11: "A negated marker, `is not F`, forbids a form. The type never fits
    // `F` … and subtypes inherit the ban." §19.11: "A type that is `not Show` …
    // never fits through a field that forbids it. A union fits a derived form
    // when each of its members does. Function types fit none of the four, so a
    // record holding one derives none of them". A `Str` beside such a member
    // does not make the union fit. So no `show` takes any of these: E0303, in a
    // string as in a call.
    let lib = format!("{LOCKED}pub type Hid(n: Int)\n  is not Show\n");
    let types = [
        "Hid",
        "Mine",
        "Sub",
        "HoldsHid",
        "List[Hid]",
        "Hid | Int",
        "Hid | Str",
        "(Int) -> Int",
        "Job",
        "(f: (Int) -> Int, n: Int)",
        "List[Job]",
        "Job | Int",
        "Job | Str",
        "Locked | Str",
    ];
    let mut wrong = Vec::new();
    for ty in types {
        for written in WRITTEN {
            let found = diagnose(
                "unfit",
                &lib,
                &format!(
                    "import demo.lib\n\ntype Mine(n: Int)\n  is not Show\n\n\
                     type Sub(..Hid, m: Int)\n\ntype HoldsHid(h: Hid)\n\n\
                     type Job(name: Str, run: (Int) -> Int)\n\n\
                     fn f(x: {ty}) -> Str {{\n  {written}\n}}\n"
                ),
            );
            if codes(&found) != ["E0303"] {
                wrong.push(format!("{written} of a `{ty}`, not E0303: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn interpolation_writes_a_value_through_the_show_that_makes_it_fit() {
    // §19.11: "A type's own … `show` … is more specific than the derived one, so
    // it is chosen", in the module of an opaque type and outside it; a record
    // that holds a function "can declare its own". The app gives `Plain`,
    // opaque in the library, a `show` that only the app sees, so there it fits
    // (§4 item 3), and in the library its structure is written.
    let lib = format!(
        "{LOCKED}{}\n\
         pub opaque type Plain(n: Int)\n\npub fn plain() -> Plain {{ Plain(n: 5) }}\n\n\
         pub fn inside() -> Str {{ \"{{locked()}} {{[locked()]}} {{plain()}}\" }}\n",
        OWN[0].fitting()
    );
    let app = "import std.io\nimport demo.lib\n\n\
               type Job(name: Str, run: (Int) -> Int)\n\n\
               fn show(j: Job) -> Str { \"job {j.name}\" }\n\n\
               fn show(p: Plain) -> Str { \"plain\" }\n\n\
               fn main() -> () {\n  \
               printLine(inside())\n  \
               printLine(\"{locked()} {[locked()]}\")\n  \
               let u: Locked | Str = locked()\n  \
               printLine(\"{u}\")\n  \
               let j = Job(name: \"a\", run: { n -> n })\n  \
               printLine(\"{j} {[j]}\")\n  \
               printLine(\"{plain()} {[plain()]}\")\n}\n";
    prints(
        "own",
        &lib,
        app,
        "locked [locked] Plain(n: 5)\nlocked [locked]\nlocked\njob a [job a]\nplain [plain]\n",
    );
}

#[test]
fn an_interpolated_type_parameter_is_written_by_the_caller_s_show() {
    // §4.6: "A form's functions are looked up where the call that fixes the type
    // argument is written, so a caller's own `show` for its type fills `Show[T]`
    // in a library's generic code. A library's other calls follow its own
    // imports". The bound may stand in brackets, in a `where` clause (§4.4) or
    // in an alias (§4.2), and holds in a closure and a nested string too.
    let lib = "pub type P(x: Int)\n\nform Text[T] where Show[T] {}\n\n\
               pub fn bounded[T: Show](x: T) -> Str { \"<{x}>\" }\n\n\
               pub fn required[T](x: T) -> Str where Show[T] { \"<{x}>\" }\n\n\
               pub fn aliased[T: Text](x: T) -> Str { \"<{x}>\" }\n\n\
               pub fn listed[T: Show](x: T) -> Str { \"{[x]}\" }\n\n\
               pub fn either[T: Show](x: T | Int) -> Str { \"<{x}>\" }\n\n\
               pub fn closure[T: Show](x: T) -> Str {\n  \
               [1, 2].map({ n -> \"{n}{x}\" }).join(\" \")\n}\n\n\
               pub fn nested[T: Show](x: T) -> Str { \"a {\"b {x}\"}\" }\n\n\
               pub fn own() -> Str { \"{P(x: 1)}\" }\n";
    let calls = [
        ("bounded(P(x: 2))", "<p2>"),
        ("required(P(x: 2))", "<p2>"),
        ("aliased(P(x: 2))", "<p2>"),
        ("listed(P(x: 2))", "[p2]"),
        ("either[P](P(x: 2))", "<p2>"),
        ("either[P](3)", "<3>"),
        ("closure(P(x: 2))", "1p2 2p2"),
        ("nested(P(x: 2))", "a b p2"),
        // A type that fits only by the caller's function.
        ("bounded(Job(run: { n -> n }))", "<job>"),
        ("listed(Job(run: { n -> n }))", "[job]"),
        ("own()", "P(x: 1)"),
    ];
    let lines: String = calls
        .iter()
        .map(|(call, _)| format!("  printLine({call})\n"))
        .collect();
    let expected: String = calls.iter().map(|(_, text)| format!("{text}\n")).collect();
    let app = format!(
        "import std.io\nimport demo.lib\n\ntype Job(run: (Int) -> Int)\n\n\
         fn show(p: P) -> Str {{ \"p{{p.x}}\" }}\n\n\
         fn show(j: Job) -> Str {{ \"job\" }}\n\n\
         fn main() -> () {{\n{lines}}}\n"
    );
    prints("caller", lib, &app, &expected);
}

#[test]
fn interpolation_writes_text_as_it_is() {
    // §19.11: "Interpolation writes a `Str` or a `CodePoint` as it is, also when
    // it is the member a union value holds, and every other value through `show`
    // … Only the value itself counts, not its parts: `\"{[\"a\"]}\"` writes
    // `[\"a\"]`." That the value has the type of a type parameter changes
    // nothing: "The compiler keeps concrete types through inference" (§4.6).
    let app = "import std.io\n\n\
               type P(x: Int)\n\n\
               fn show(p: P) -> Str { \"p{p.x}\" }\n\n\
               fn bounded[T: Show](x: T) -> Str { \"<{x}>\" }\n\n\
               fn listed[T: Show](x: T) -> Str { \"{[x]}\" }\n\n\
               fn main() -> () {\n  \
               let s = \"s\"\n  \
               let c: CodePoint = 'c'\n  \
               printLine(\"{s} {c}\")\n  \
               printLine(\"{[s]} {[c]}\")\n  \
               let us: List[P | Str | CodePoint] = [P(x: 1), s, c]\n  \
               for u in us { printLine(\"{u}\") }\n  \
               printLine(\"{us}\")\n  \
               printLine(bounded(s))\n  \
               printLine(bounded(c))\n  \
               printLine(listed(s))\n}\n";
    prints(
        "text",
        "",
        app,
        "s c\n[\"s\"] ['c']\np1\ns\nc\n[p1, \"s\", 'c']\n<s>\n<c>\n[\"s\"]\n",
    );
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
    // by their structure". The function that states its error returns more
    // than the form says, so it is none that makes the type fit (§4 item 3) and
    // does not take the place of the derived one: "The return type never ranks; it
    // only filters candidates by the expected type" (§5.6.1). The one with an
    // error left to inference is chosen, and "no other function takes its place"
    // (§4 item 3), so each use is an error: E0526.
    let mut wrong = Vec::new();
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
            let expected = if what == "an inferred error" {
                vec!["E0526"; VALUES.len()]
            } else {
                Vec::new()
            };
            if codes(&found) != expected {
                wrong.push(format!("{} with {what}: {found:?}", own.form));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let (_, failing) = &OWN[0].unfit()[2];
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

/// `Locked` with functions of its own that its structure would not give: all
/// values are equal and have one hash, and the greater `pin` comes first.
/// `Plain` has the same and is not `opaque`.
const OWN_WAY: &str = r#"pub opaque type Locked(pin: Int)

pub fn locked(n: Int) -> Locked { Locked(pin: n) }

pub fn show(l: Locked) -> Str { "locked" }

pub fn equals(a: Locked, b: Locked) -> Bool { True }

pub fn compare(a: Locked, b: Locked) -> Ordering { compare(b.pin, a.pin) }

pub fn hash(l: Locked) -> Int { 7 }

pub type Plain(pin: Int)

pub fn plain(n: Int) -> Plain { Plain(pin: n) }

pub fn show(p: Plain) -> Str { "plain" }

pub fn equals(a: Plain, b: Plain) -> Bool { True }

pub fn compare(a: Plain, b: Plain) -> Ordering { compare(b.pin, a.pin) }

pub fn hash(p: Plain) -> Int { 7 }
"#;

/// Four functions that ask for a form of `T` and use it on a value of the type
/// `$X`, which has a `T` in it. `$N` tells the cases apart.
const ASKED: &str = r#"fn shown$N[T: Show](x: $X) -> Str { "{x} {x.show()} {[x]}" }

fn same$N[T: Eq](a: $X, b: $X) -> Bool { a == b }

fn order$N[T: Ordered](a: $X, b: $X) -> Ordering { a.compare(b) }

fn digest$N[T: Hash](x: $X) -> Int { x.hash() }

"#;

#[test]
fn a_union_given_for_a_type_parameter_keeps_the_functions_of_its_members() {
    // §4.6: "The compiler keeps concrete types through inference and resolves
    // every call at compile time", so what stands for `T` is known, also where `T`
    // is a member of a union and is a union itself. §19.11: "A union fits a
    // derived form when each of its members does", and "A type's own `equals`,
    // `hash`, `show` or `compare` is more specific than the derived one, so it is
    // chosen". §18.2: "An `opaque` type exposes no fields to generic code". So the
    // `pin` is never written, compared or hashed: the two values, with a `pin` of
    // 5 and of 1234, are equal, have one hash, and the first is the greater.
    let cases = [
        // The type of the parameter, what is given for `T`, the value (`$V` is
        // the `Locked`) and what `show` writes for it.
        ("T", "$L | Int", "$V", "$S"),
        ("Option[T]", "$L | Int", "$V", "$S"),
        ("T | Str", "$L | Int", "$V", "$S"),
        ("Option[T]", "$L | Int | Str", "$V", "$S"),
        ("Option[T | Str]", "$L | Int", "$V", "$S"),
        ("Option[T]", "Option[$L]", "$V", "$S"),
        ("List[Option[T]]", "$L | Int", "[$V]", "[$S]"),
        ("Option[List[T]]", "$L | Int", "[$V]", "[$S]"),
        ("Option[T]", "List[$L | Int]", "[$V]", "[$S]"),
        ("Option[T]", "List[$L | Int] | Int", "[$V]", "[$S]"),
        (
            "Box[Option[T]]",
            "$L | Int",
            "Box(item: $V)",
            "Box(item: $S)",
        ),
        (
            "Option[Box[T]]",
            "$L | Int",
            "Box(item: $V)",
            "Box(item: $S)",
        ),
        (
            "Option[T]",
            "Wrap$L | Int",
            "Wrap$L(l: $V)",
            "Wrap$L(l: $S)",
        ),
        (
            "(a: Option[T], n: Int)",
            "$L | Int",
            "(a: $V, n: 1)",
            "(a: $S, n: 1)",
        ),
    ];
    let mut functions = String::new();
    let mut lines = String::new();
    let mut expected = String::new();
    let types = [("Locked", "locked"), ("Plain", "plain")];
    let all = types
        .iter()
        .flat_map(|of| cases.iter().map(move |c| (of, c)));
    for (n, ((of, text), (parameter, given, value, shown))) in all.enumerate() {
        let given = given.replace("$L", of);
        let made = |pin: u32| {
            let made = format!("{text}({pin})");
            value.replace("$L", of).replace("$V", &made)
        };
        let (a, b) = (made(5), made(1234));
        let shown = shown.replace("$L", of).replace("$S", text);
        functions += &ASKED.replace("$X", parameter).replace("$N", &n.to_string());
        lines += &format!(
            "  printLine(shown{n}[{given}]({a}))\n  \
             printLine(\"{{same{n}[{given}]({a}, {b})}} {{order{n}[{given}]({a}, {b})}} \
             {{digest{n}[{given}]({a}) == digest{n}[{given}]({b})}}\")\n"
        );
        expected += &format!("{shown} {shown} [{shown}]\nTrue Greater True\n");
    }
    let app = format!(
        "import std.io\nimport demo.lib\n\ntype Box[T](item: T)\n\n\
         type WrapLocked(l: Locked)\n\ntype WrapPlain(l: Plain)\n\n{functions}\
         fn main() -> () {{\n{lines}}}\n"
    );
    prints("union-argument", OWN_WAY, &app, &expected);
}

#[test]
fn a_union_inferred_for_a_type_parameter_keeps_the_functions_of_its_members() {
    // The sentences of the test above, with `T` inferred from a binding whose
    // type is the union (§3.13.2). The other members are written as before, and
    // text "as it is, also when it is the member a union value holds" (§19.11).
    let app = r#"import std.io
import demo.lib

fn maybe[T: Show](x: Option[T]) -> Str { "{x}" }

fn listed[T: Show](x: Option[T]) -> Str { "{[x]}" }

fn same[T: Eq](a: Option[T], b: Option[T]) -> Bool { a == b }

fn main() -> () {
  let u: Locked | Int | Str = locked(1234)
  let v: Locked | Int | Str = locked(5)
  printLine("{maybe(u)} {listed(u)} {same(u, v)}")
  let n: Locked | Int | Str = 3
  printLine("{maybe(n)} {listed(n)} {same(u, n)}")
  let s: Locked | Int | Str = "s"
  printLine("{maybe(s)} {listed(s)} {same(s, s)}")
  let e: Option[Locked | Int] = Empty
  printLine("{maybe(e)} {listed(e)}")
}
"#;
    prints(
        "union-inferred",
        OWN_WAY,
        app,
        "locked [locked] True\n3 [3] False\ns [\"s\"] True\nEmpty [Empty]\n",
    );
}

#[test]
fn a_subtype_with_a_function_writes_its_other_parts_by_their_own_show() {
    // §3.8: a value of a parent type may be one of a subtype. §19.11: "A type's
    // own … `show` … is more specific than the derived one, so it is chosen", for
    // the field `q` before a function as after it. How the function itself is
    // written the specification does not say, so only the text of `q` counts.
    // Each subtype has a program of its own, where nothing else holds a `Q`.
    let subtypes = [
        ("f: F, q: Q", "f: next, q: q", "q: own"),
        ("q: Q, f: F", "q: q, f: next", "q: own"),
        ("f: F, q: Q, g: F", "f: next, q: q, g: next", "q: own"),
        ("f: F, n: Int, q: Q", "f: next, n: 1, q: q", "q: own"),
        ("f: F, q: List[Q]", "f: next, q: [q]", "q: [own]"),
    ];
    let texts = subtypes.map(|(fields, values, part)| {
        let lib = format!(
            "type F = (Int) -> Int\n\npub type Base(b: Int)\n\ntype Q(k: Int)\n\n\
             type Sub(..Base, {fields})\n\n\
             fn show(q: Q) -> Str {{ \"own\" }}\n\n\
             fn next(n: Int) -> Int {{ n + 1 }}\n\n\
             pub fn texts() -> List[Str] {{\n  let q = Q(k: 7)\n  \
             let b: Base = Sub(b: 1, {values})\n  \
             [\"{{b}}\", b.show(), \"{{[b]}}\"]\n}}\n"
        );
        let app = "import std.io\nimport demo.lib.texts\n\n\
                   fn main() -> () {\n  for t in texts() { printLine(t) }\n}\n";
        (fields, part, printed("subtype", &lib, app))
    });
    let wrong: Vec<_> = texts
        .iter()
        .filter(|(_, part, runs)| {
            !runs
                .iter()
                .all(|text| text.lines().count() == 3 && text.lines().all(|l| l.contains(part)))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
