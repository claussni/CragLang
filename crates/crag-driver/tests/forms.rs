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

//! Which function fills a form (Specification §4 item 3, §4.6, §5.6.1, §19.11;
//! ruling 52 and "An unstated error that the form allows fits"): "It is chosen by
//! its written signature. If its body can also give an error that neither the
//! signature states nor the form allows, it stays chosen, and the use that needs the
//! form is an error that names it; no other function takes its place."
//!
//! That error is E0526 ("Diagnostic code of ruling 52" in
//! `docs/agents/decisions.md`). A program says itself where it is refused: a line
//! that ends in `// !E0526` has that one diagnostic, and no other line has any.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::modes::{ALL_MODES, child};

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\nmain demo.app\n";

/// The error that the functions give and do not state.
const ODD: &str = "type Odd(..Error, n: Int)\n\n";

/// One function for each way to ask for the form `$F` of `x`.
const ASKS: &str = "form Alias[T] where $F[T] {}\n\n\
                    fn bounded[T: $F](x: T) -> Int { 1 }\n\n\
                    fn required[T](x: T) -> Int where $F[T] { 1 }\n\n\
                    fn aliased[T: Alias](x: T) -> Int { 1 }\n\n\
                    fn passed[T: $F](x: T) -> Int { bounded(x) }\n\n";

/// A form and the function a type may define for it.
struct Slot {
    form: &'static str,
    function: &'static str,
    /// Of the function for `Point`: its parameters, the result its form says,
    /// and a value of it.
    params: &'static str,
    result: &'static str,
    value: &'static str,
}

/// The four derived forms, and the form `Named` of `NAMED`.
const SLOTS: [Slot; 5] = [
    Slot {
        form: "Show",
        function: "show",
        params: "p: Point",
        result: "Str",
        value: "\"own\"",
    },
    Slot {
        form: "Eq",
        function: "equals",
        params: "p: Point, q: Point",
        result: "Bool",
        value: "p.n == q.n",
    },
    Slot {
        form: "Ordered",
        function: "compare",
        params: "p: Point, q: Point",
        result: "Ordering",
        value: "compare(p.n, q.n)",
    },
    Slot {
        form: "Hash",
        function: "hash",
        params: "p: Point",
        result: "Int",
        value: "p.n",
    },
    Slot {
        form: "Named",
        function: "name",
        params: "p: Point",
        result: "Str",
        value: "\"own\"",
    },
];

/// A form of one's own, with a function for every type.
const NAMED: &str = "form Named[T] {\n  name(x: T) -> Str\n}\n\n\
                     fn name[T](x: T) -> Str { \"any\" }\n\n";

impl Slot {
    /// The form if it is the program's own, `Odd`, `Point` and the function of
    /// `Point`, whose signature states `result` and whose body can give `Odd`.
    fn declarations(&self, result: &str) -> String {
        let Slot {
            form,
            function,
            params,
            value,
            ..
        } = self;
        let named = if *form == "Named" { NAMED } else { "" };
        format!(
            "{named}{ODD}type Point(n: Int)\n\n\
             fn {function}({params}) -> {result} {{\n  \
             if p.n == 0 {{ return Odd(n: 1) }}\n  {value}\n}}\n\n"
        )
    }

    /// The function with an error its signature does not state.
    fn unstated(&self) -> String {
        self.declarations(self.result)
    }

    /// The function with a result that is written and wider than the form's.
    fn wider(&self) -> String {
        self.declarations(&format!("{} | Odd", self.result))
    }

    fn asks(&self) -> String {
        ASKS.replace("$F", self.form)
    }
}

fn files<'a>(modules: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    common::watchdog(900, "the tests of what fills a form hung");
    let mut files = vec![("package.crag", MANIFEST)];
    files.retain(|(path, _)| modules.iter().all(|(own, _)| own != path));
    files.extend_from_slice(modules);
    files
}

/// The lines that say they are refused, with the code: path, line and code.
fn stated(modules: &[(&str, &str)]) -> Vec<(String, usize, String)> {
    let mut stated = Vec::new();
    for (path, text) in modules {
        for (at, line) in text.lines().enumerate() {
            if let Some((_, code)) = line.split_once("// !") {
                stated.push((path.to_string(), at + 1, code.to_string()));
            }
        }
    }
    stated.sort();
    stated
}

/// The diagnostics of the modules: path, line, code and message. If the compiler
/// panics, its message, so that a table goes on with its other programs. No program
/// here is ahead of the compiler, so E0901 ("Something the compiler does not support
/// yet") is wrong in each, whatever else the test looks for.
fn places(
    name: &str,
    modules: &[(&str, &str)],
) -> Result<Vec<(String, usize, String, String)>, String> {
    let files = files(modules);
    let found =
        std::panic::catch_unwind(|| common::diagnose_places(&format!("forms-{name}"), &files));
    let found =
        found.map_err(|panic| format!("{name}: the compiler panicked: {}", message_of(&*panic)))?;
    match found.iter().any(|(_, _, code, _)| code == "E0901") {
        true => Err(format!("{name}: E0901 in {found:?}")),
        false => Ok(found),
    }
}

/// What is wrong with the diagnostics of the modules: they should be those the
/// lines state, and the message of each E0526 should have all of `names` in it.
fn wrong_places(name: &str, modules: &[(&str, &str)], names: &[&str]) -> Option<String> {
    let found = match places(name, modules) {
        Ok(found) => found,
        Err(message) => return Some(message),
    };
    let mut places: Vec<_> = found
        .iter()
        .map(|(path, line, code, _)| (path.clone(), *line, code.clone()))
        .collect();
    places.sort();
    let stated = stated(modules);
    if places != stated {
        return Some(format!("{name}: stated {stated:?}\n  found {found:?}"));
    }
    let unnamed = found.iter().find(|(_, _, code, message)| {
        code == "E0526" && !names.iter().all(|name| message.contains(name))
    });
    unnamed.map(|at| format!("{name}: the message does not name all of {names:?}: {at:?}"))
}

fn refused_where_stated(name: &str, modules: &[(&str, &str)], names: &[&str]) {
    let wrong = wrong_places(name, modules, names);
    assert!(wrong.is_none(), "{}", wrong.unwrap());
}

/// Asserts that `crag run` succeeds and prints `expected`, in the baseline tier
/// and in the optimizing one.
fn prints(name: &str, modules: &[(&str, &str)], expected: &str) {
    let dir = common::project(&format!("forms-run-{name}"), &files(modules));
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
    for (mode, output) in outputs {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{name} {mode:?}: {stderr}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected,
            "{name} {mode:?}: {stderr}"
        );
    }
}

#[test]
fn a_function_with_an_unstated_error_is_an_error_at_each_use_of_the_form() {
    // §4 item 3, quoted above, for every way to ask for a form: a bound in
    // brackets, one in a `where` clause (§4.4), an alias (§4.2), a type argument
    // that is written, and the function that asks used as a value. The error is
    // where the type argument is fixed (§4.6), so `passed`, which passes its own
    // `T` on, has none. A direct call needs no form: it has the inferred result.
    let uses = "fn uses(p: Point) -> () {\n  \
                let a = bounded(p) // !E0526\n  \
                let b = required(p) // !E0526\n  \
                let c = aliased(p) // !E0526\n  \
                let d = passed(p) // !E0526\n  \
                let e = bounded[Point](p) // !E0526\n  \
                let f = [p].map(bounded) // !E0526\n}\n\n";
    let mut wrong = Vec::new();
    for slot in &SLOTS {
        let args = if slot.params.contains("q:") {
            "p, p"
        } else {
            "p"
        };
        let direct = format!(
            "fn direct(p: Point) -> {} | Odd {{ {}({args}) }}\n",
            slot.result, slot.function
        );
        let app = format!("{}{}{uses}{direct}", slot.unstated(), slot.asks());
        wrong.extend(wrong_places(
            slot.form,
            &[("app.crag", &app)],
            &[slot.function, "Point", "Odd"],
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_part_whose_function_has_an_unstated_error_is_an_error_at_the_use() {
    // §19.11: records, unions and lists fit the derived forms through their
    // parts, and "A type's own `equals`, `hash`, `show` or `compare` is more
    // specific than the derived one, so it is chosen". So it is chosen for the
    // part, and the use of the whole is the error, which names it.
    let uses = "type Wrap(p: Point)\n\ntype Deep(w: List[Wrap], n: Int)\n\n\
                type Box[T](item: T)\n\n\
                fn uses(p: Point) -> () {\n  \
                let a = bounded(Wrap(p: p)) // !E0526\n  \
                let b = bounded((p: p, n: 1)) // !E0526\n  \
                let c = bounded([p]) // !E0526\n  \
                let u: Point | Int = p\n  \
                let d = bounded(u) // !E0526\n  \
                let o: Option[Point] = p\n  \
                let e = bounded(o) // !E0526\n  \
                let f = bounded(Deep(w: [Wrap(p: p)], n: 1)) // !E0526\n  \
                let g = bounded(Box(item: p)) // !E0526\n  \
                let h = [Wrap(p: p)].map(bounded) // !E0526\n}\n";
    let mut wrong = Vec::new();
    for slot in SLOTS.iter().filter(|slot| slot.form != "Named") {
        let app = format!("{}{}{uses}", slot.unstated(), slot.asks());
        wrong.extend(wrong_places(
            &format!("part-{}", slot.form),
            &[("app.crag", &app)],
            &[slot.function, "Point", "Odd"],
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_call_of_a_derived_function_on_what_holds_the_part_is_an_error() {
    // §18.2: the derived functions ask the form of every field (`Fields[R,
    // Show]`), and §6.2: every operator calls a function. So a direct call of the
    // derived function needs the form of the parts, also as a value, and `sort`
    // asks for `Ordered`.
    let cases = [
        (0, "Wrap(p: p).show()"),
        (0, "[p].show()"),
        (0, "[Wrap(p: p)].map(show)"),
        (0, "[[p]].map(show)"),
        (1, "Wrap(p: p) == Wrap(p: p)"),
        (1, "[p] == [p]"),
        (2, "Wrap(p: p) < Wrap(p: p)"),
        (2, "[p].sort()"),
        (2, "[Wrap(p: p)].sort()"),
        (3, "Wrap(p: p).hash()"),
    ];
    let mut wrong = Vec::new();
    for (at, slot) in SLOTS.iter().enumerate() {
        let lines: String = cases
            .iter()
            .enumerate()
            .filter(|(_, (of, _))| *of == at)
            .map(|(n, (_, call))| format!("  let x{n} = {call} // !E0526\n"))
            .collect();
        if lines.is_empty() {
            continue;
        }
        let app = format!(
            "{}type Wrap(p: Point)\n\nfn uses(p: Point) -> () {{\n{lines}}}\n",
            slot.unstated()
        );
        wrong.extend(wrong_places(
            &format!("derived-{}", slot.form),
            &[("app.crag", &app)],
            &[slot.function, "Point", "Odd"],
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_interpolated_value_whose_show_has_an_unstated_error_is_an_error() {
    // §19.11: "So an interpolated value must fit `Show`", so an interpolation is
    // a use that needs the form. The error may come from a `return`, or from a
    // call by `pass`, by which the "inferred return type grows" (§8.2).
    let returned = SLOTS[0].unstated();
    let passed = format!(
        "{ODD}type Point(n: Int)\n\n\
         fn risky(p: Point) -> Str | Odd {{ \"own\" }}\n\n\
         fn show(p: Point) -> Str {{\n  case risky(p) {{\n    s: Str -> s\n    pass\n  }}\n}}\n\n"
    );
    let uses = "type Wrap(p: Point)\n\n\
                fn uses(p: Point) -> () {\n  \
                let a = \"{p}\" // !E0526\n  \
                let b = \"{[p]}\" // !E0526\n  \
                let c = \"{Wrap(p: p)}\" // !E0526\n  \
                let u: Point | Str = p\n  \
                let d = \"{u}\" // !E0526\n  \
                let e = \"a {\"b {p}\"}\" // !E0526\n  \
                let f = [1].map({ n -> \"{n}{p}\" }) // !E0526\n}\n";
    for (name, declarations) in [("returned", returned), ("passed", passed)] {
        let app = format!("{declarations}{uses}");
        refused_where_stated(name, &[("app.crag", &app)], &["show", "Point", "Odd"]);
    }
}

#[test]
fn a_function_used_as_a_value_has_the_error_its_body_gives() {
    // §5.6.1: "An overloaded name used as a value rather than called is resolved
    // against the expected type", and the type's own function is the more
    // specific. No form is asked for here, so it is used with the result §8.1
    // infers: `Str | Odd`.
    let app = format!(
        "{}fn texts(ps: List[Point]) -> List[Str | Odd] {{ ps.map(show) }}\n\n\
         fn closure(ps: List[Point]) -> List[Str | Odd] {{ ps.map({{ p -> show(p) }}) }}\n",
        SLOTS[0].unstated()
    );
    refused_where_stated("value", &[("app.crag", &app)], &[]);
}

/// The type of the sixth review, with a function in it, so that nothing is
/// derived for it, and one for which `show` is derived.
const FIELDS: [&str; 2] = ["n: Int, f: (Int) -> Int", "n: Int"];

fn point_with(fields: &str) -> String {
    format!(
        "{ODD}type Point({fields})\n\n\
         fn show(p: Point) -> Str {{\n  if p.n == 0 {{ return Odd(n: 1) }}\n  \"own\"\n}}\n\n\
         fn tell[T: Show](x: T) -> Str {{ \"shown\" }}\n\n"
    )
}

#[test]
fn no_other_overload_takes_the_place_of_the_chosen_one() {
    // §4 item 3: "no other function takes its place". The overload with the
    // bound is the more specific one (§5.6.1 rule 3), and `Point` has a `show` by
    // its written signature. So `tell[T]` is not chosen, whatever its result, its
    // errors or its effects, and the call is the one error: neither the `+` on
    // its result, nor the caller, nor the `is Pure` function has another.
    let others = [
        (
            "result",
            "fn tell[T](x: T) -> Int { 7 }\n\n\
             fn uses(p: Point) -> () {\n  \
             let n = tell(p) + 1 // !E0526\n}\n",
        ),
        (
            "effect",
            "fn tell[T](x: T) -> Str {\n  printLine(\"told\")\n  \"told\"\n}\n\n\
             fn mid(p: Point) -> Str {\n  \
             tell(p) // !E0526\n}\n\n\
             fn top(p: Point) -> Str is Pure { mid(p) }\n",
        ),
        (
            "error",
            "fn tell[T](x: T) -> Str {\n  if 1 == 2 { return Odd(n: 2) }\n  \"told\"\n}\n\n\
             fn mid(p: Point) -> Str {\n  \
             tell(p) // !E0526\n}\n\n\
             fn named(p: Point) -> Str {\n  \
             tell[Point](p) // !E0526\n}\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (at, fields) in FIELDS.iter().enumerate() {
        for (what, rest) in others {
            let app = format!("import std.io\n\n{}{rest}", point_with(fields));
            wrong.extend(wrong_places(
                &format!("{what}-{at}"),
                &[("app.crag", &app)],
                &["show", "Point", "Odd"],
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_function_and_its_use_may_call_each_other() {
    // §4 item 3: the error is at the use, also where the function's own body
    // reaches it, directly or through others, and where its error comes from the
    // function with the use.
    let itself = "fn show(p: Point) -> Str {\n  \
                  if p.n == 0 { return Odd(n: 1) }\n  \
                  \"{Point(n: p.n - 1)}\" // !E0526\n}\n";
    let mutual = "fn show(p: Point) -> Str {\n  \
                  if p.n == 0 { return Odd(n: 1) }\n  \
                  told(p)\n}\n\n\
                  fn told(p: Point) -> Str {\n  \
                  \"{Point(n: p.n - 1)}\" // !E0526\n}\n";
    let from_use = "fn show(p: Point) -> Str {\n  \
                    case told(p) {\n    s: Str -> s\n    pass\n  }\n}\n\n\
                    fn told(p: Point) -> Str {\n  \
                    if p.n == 0 { return Odd(n: 1) }\n  \
                    shown(Point(n: p.n - 1)) // !E0526\n}\n\n\
                    fn shown[T: Show](x: T) -> Str { x.show() }\n";
    for (name, functions) in [
        ("itself", itself),
        ("mutual", mutual),
        ("from-use", from_use),
    ] {
        let app = format!("{ODD}type Point(n: Int)\n\n{functions}");
        refused_where_stated(name, &[("app.crag", &app)], &["show", "Point", "Odd"]);
    }
    // Without the error the same circle is a correct program.
    let app = format!(
        "import std.io\n\ntype Point(n: Int)\n\n{}\n\
         fn main() -> () {{ printLine(\"{{Point(n: 2)}}\") }}\n",
        mutual
            .replace("return Odd(n: 1)", "return \"end\"")
            .replace(" // !E0526", "")
    );
    prints("circle", &[("app.crag", &app)], "end\n");
}

#[test]
fn the_use_is_the_error_and_not_the_module_of_the_function() {
    // §4.6: "A form's functions are looked up where the call that fixes the type
    // argument is written". So a use is an error in the module that sees the
    // function, and a library is not changed by what its caller defines.
    let lib = "pub type Odd(..Error, n: Int)\n\npub type Point(n: Int)\n\n\
               pub type Plain(n: Int)\n\n\
               pub fn show(p: Point) -> Str {\n  \
               if p.n == 0 { return Odd(n: 1) }\n  \"own\"\n}\n\n\
               pub fn tell[T: Show](x: T) -> Str { \"<{x}>\" }\n\n\
               pub fn plain() -> Str { \"{Plain(n: 1)} {tell(Plain(n: 1))}\" }\n\n\
               pub fn inside() -> () {\n  \
               let a = \"{Point(n: 1)}\" // !E0526\n  \
               let b = tell(Point(n: 1)) // !E0526\n}\n";
    let app = "import demo.lib\n\n\
               fn show(p: Plain) -> Str {\n  \
               if p.n == 0 { return Odd(n: 1) }\n  \"own\"\n}\n\n\
               fn uses() -> () {\n  \
               let a = \"{Point(n: 1)}\" // !E0526\n  \
               let b = tell([Point(n: 1)]) // !E0526\n  \
               let c = \"{Plain(n: 1)}\" // !E0526\n  \
               let d = tell(Plain(n: 1)) // !E0526\n  \
               let e = plain()\n}\n";
    refused_where_stated(
        "modules",
        &[("lib.crag", lib), ("app.crag", app)],
        &["show", "P", "Odd"],
    );
}

#[test]
fn the_next_function_counts_where_the_result_is_written_and_wider() {
    // Ruling 52: "A result that is written and wider than the form's still
    // doesn't fit." §4 item 3: "A function may return less than the form says",
    // not more. So that function is none for the form, and the next one that
    // matches fills it: the derived one, or the one for every type.
    let mut wrong = Vec::new();
    for slot in &SLOTS {
        let app = format!(
            "{}{}fn uses(p: Point) -> () {{\n  let a = bounded(p)\n  let b = required(p)\n  \
             let c = bounded[Point](p)\n}}\n",
            slot.wider(),
            slot.asks()
        );
        wrong.extend(wrong_places(
            &format!("wider-{}", slot.form),
            &[("app.crag", &app)],
            &[],
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let app = format!(
        "import std.io\n\n{}{}\n\
         fn shown[T: Show](x: T) -> Str {{ x.show() }}\n\n\
         fn main() -> () {{\n  printLine(shown(Point(n: 1)))\n  \
         printLine(shown([Point(n: 1)]))\n}}\n",
        SLOTS[0].wider(),
        "type Job(n: Int, f: (Int) -> Int)\n\n\
         fn show(j: Job) -> Str | Odd { \"job\" }\n"
    );
    prints(
        "wider-show",
        &[("app.crag", &app)],
        "Point(n: 1)\n[Point(n: 1)]\n",
    );
    let app = format!(
        "import std.io\n\n{}\
         fn named[T: Named](x: T) -> Str {{ x.name() }}\n\n\
         fn main() -> () {{ printLine(named(Point(n: 1))) }}\n",
        SLOTS[4].wider()
    );
    prints("wider-named", &[("app.crag", &app)], "any\n");
}

#[test]
fn an_overload_without_the_bound_is_chosen_where_the_result_is_wider() {
    // As above: `Point` holds a function, so nothing is derived (§19.11), and
    // with a `show` that states its error it does not fit `Show`. `tell[T]` is
    // then the only viable candidate (§5.6.1).
    let app = format!(
        "import std.io\n\n{}fn tell[T](x: T) -> Int {{ 7 }}\n\n\
         fn main() -> () {{\n  \
         let n = tell(Point(n: 1, f: {{ n -> n }})) + 1\n  printLine(\"{{n}}\")\n}}\n",
        point_with(FIELDS[0]).replace("(p: Point) -> Str", "(p: Point) -> Str | Odd")
    );
    prints("wider-tell", &[("app.crag", &app)], "8\n");
}

/// A form that allows an error, and functions that write only the `Int`.
/// `Under` gives an error that spreads the allowed one.
const RISKY: &str = r#"type Odd(..Error, n: Int)
type Odder(..Odd, m: Int)
type Worse(..Error, n: Int)

form Risky[T] {
  risk(x: T) -> Int | Odd
}

type Point(n: Int)

fn risk(p: Point) -> Int {
  if p.n == 0 { return Odd(n: 5) }
  p.n
}

type Under(n: Int)

fn risk(u: Under) -> Int {
  if u.n == 0 { return Odder(n: 6, m: 7) }
  u.n
}

fn told[T: Risky](x: T) -> Str {
  case x.risk() {
    n: Int -> "gave {n}"
    Odd(n:) -> "odd {n}"
  }
}

fn passed[T](x: T) -> Str where Risky[T] { told(x) }

fn value[T: Risky](x: T) -> Str {
  let f: (T) -> Int | Odd = risk
  case f(x) {
    n: Int -> "gave {n}"
    Odd(n:) -> "odd {n}"
  }
}
"#;

#[test]
fn an_unstated_error_that_the_form_allows_fits() {
    // §4 item 3: the use is an error where the body gives an error "that neither the
    // signature states nor the form allows". Here the form allows it, also by a parent
    // (§3.13.3: "`S` spreads `T`"), so the call through the form gives it, and "a
    // result must be handled exhaustively, by `case`" (§8.2), as any other.
    let app = format!(
        r#"{RISKY}
fn main() -> () {{
  printLine("{{told(Point(n: 1))}}, {{told(Point(n: 0))}}")
  printLine("{{passed(Point(n: 1))}}, {{passed(Point(n: 0))}}")
  printLine("{{value(Point(n: 1))}}, {{value(Point(n: 0))}}")
  printLine("{{told(Under(n: 2))}}, {{told(Under(n: 0))}}")
  printLine([Point(n: 3), Point(n: 0)].map(told).join(", "))
}}
"#
    );
    common::watchdog(900, "the tests of what fills a form hung");
    for mode in ALL_MODES {
        let (out, err) = child("forms-allowed", &app, mode).unwrap();
        assert_eq!(
            out, "gave 1, odd 5\ngave 1, odd 5\ngave 1, odd 5\ngave 2, odd 6\ngave 3, odd 5\n",
            "{mode:?}: {err}"
        );
    }
}

#[test]
fn of_two_unstated_errors_only_the_one_the_form_does_not_allow_is_named() {
    // §4 item 3, as above. `Two` can give `Odd`, which `Risky` allows, and `Worse`,
    // which it doesn't. `Over` gives an `Odd` where the form allows only `Odder`, which
    // spreads it: a parent does not fit its subtype (§3.13.3).
    let app = format!(
        r#"{RISKY}
type Two(n: Int)

fn risk(t: Two) -> Int {{
  if t.n == 0 {{ return Odd(n: 1) }}
  if t.n == 1 {{ return Worse(n: 1) }}
  t.n
}}

fn uses(t: Two) -> () {{
  let a = told(t) // !E0526
  let b = passed(t) // !E0526
  let c = value(t) // !E0526
}}
"#
    );
    refused_where_stated("two", &[("app.crag", &app)], &["risk", "Two", "Worse"]);
    let found = places("two", &[("app.crag", &app)]).unwrap();
    for (_, _, _, message) in &found {
        assert!(!message.contains("Odd"), "{message}");
    }

    let app = format!(
        r#"{RISKY}
form Narrow[T] {{
  slim(x: T) -> Int | Odder
}}

type Over(n: Int)

fn slim(o: Over) -> Int {{
  if o.n == 0 {{ return Odd(n: 1) }}
  o.n
}}

fn narrow[T: Narrow](x: T) -> Int | Odder {{ x.slim() }}

fn uses(o: Over) -> () {{
  let a = narrow(o) // !E0526
}}
"#
    );
    refused_where_stated("over", &[("app.crag", &app)], &["slim", "Over", "Odd"]);
}

/// A cycle of two functions: `function` fills a form for `P`, and calls `told`,
/// which reaches it again only through the form. In the texts, `@F` and `@T` are
/// the results of the two, `@E` and `@G` a place for a first statement, and the
/// comments `@link`, `@close`, `@f`, `@t` and `@pure` name their lines.
struct Cycle {
    name: &'static str,
    function: &'static str,
    /// The type of what the function takes.
    of: &'static str,
    result: &'static str,
    text: &'static str,
    /// What `told` does to reach the function, in the place of `$C`.
    close: &'static str,
    told: &'static str,
    uses: &'static str,
    /// The numbers the first statements of the two ask.
    asked: [&'static str; 2],
    /// What `told` gives for 2, as a program prints it.
    main: &'static str,
    prints: &'static str,
}

const TOLD: &str = "fn told(p: P)@T {\n@G  $C\n}\n\n";

const SHOWS: Cycle = Cycle {
    name: "interpolation",
    function: "show",
    of: "P",
    result: "Str",
    text: "fn show(p: P)@F {\n@E  if p.n == 0 { \"end\" } else {\n    told(p) // @link\n  }\n}\n\n",
    close: "\"{P(n: p.n - 1)}\" // @close",
    told: TOLD,
    uses: "fn uses(p: P) -> () {\n  let s: Str = show(p) // @f\n  let t: Str = told(p) // @t\n}\n\n",
    asked: ["p.n", "p.n"],
    main: "printLine(told(P(n: 2)))",
    prints: "end\n",
};

const EQUALS: Cycle = Cycle {
    name: "==",
    function: "equals",
    result: "Bool",
    // `p.n == 0` would call `equals` too, and compare its overloads (§3.13.1).
    text: "fn equals(p: P, q: P)@F {\n@E  if p.n < 1 { True } else {\n    told(p) // @link\n  }\n}\n\n",
    close: "Wrap(p: P(n: p.n - 1)) == Wrap(p: P(n: p.n - 1)) // @close",
    uses: "fn uses(p: P) -> () {\n  let s: Bool = equals(p, p) // @f\n  \
           let t: Bool = told(p) // @t\n}\n\n",
    main: "printLine(\"{told(P(n: 2))}\")",
    prints: "True\n",
    ..SHOWS
};

const COMPARES: Cycle = Cycle {
    name: "<",
    function: "compare",
    result: "Ordering",
    text: "fn compare(p: P, q: P)@F {\n@E  if p.n == 0 { Less } else {\n    \
           told(p) // @link\n  }\n}\n\n",
    close: "if Wrap(p: P(n: p.n - 1)) < Wrap(p: P(n: p.n - 1)) { // @close\n    Less\n  \
            } else { Greater }",
    uses: "fn uses(p: P) -> () {\n  let s: Ordering = compare(p, p) // @f\n  \
           let t: Ordering = told(p) // @t\n}\n\n",
    main: "printLine(\"{told(P(n: 2))}\")",
    prints: "Less\n",
    ..SHOWS
};

/// The ways to close the cycle.
const CYCLES: [Cycle; 10] = [
    SHOWS,
    Cycle {
        name: "bound",
        close: "shown(P(n: p.n - 1)) // @close",
        ..SHOWS
    },
    Cycle {
        name: "part",
        close: "Wrap(p: P(n: p.n - 1)).show() // @close",
        prints: "Wrap(p: Wrap(p: end))\n",
        ..SHOWS
    },
    Cycle {
        name: "value",
        close: "[P(n: p.n - 1)].map(shown).join(\"\") // @close",
        ..SHOWS
    },
    Cycle {
        name: "module",
        close: "shownThere(P(n: p.n - 1)) // @close",
        ..SHOWS
    },
    EQUALS,
    Cycle {
        name: "== of lists",
        close: "[P(n: p.n - 1)] == [P(n: p.n - 1)] // @close",
        ..EQUALS
    },
    COMPARES,
    Cycle {
        name: "min",
        close: "case [P(n: p.n - 1)].min() { // @close\n    least: P -> Less\n    Empty -> Greater\n  }",
        ..COMPARES
    },
    // A resource form (§23.2). What `hold` does with its `ext` is I/O (§3.14).
    Cycle {
        name: "resource",
        function: "close",
        of: "Conn",
        result: "()",
        text: "opaque type Conn(n: Int) is Closable\n\n\
               fn hold[T: Closable](make: () -> T) -> () | CloseError {\n  \
               ext c = make()\n  c.close()\n}\n\n\
               fn close(c: Conn)@F {\n@E  if c.n == 0 { () } else {\n    \
               told(c.n - 1) // @link\n  }\n}\n\n",
        close: "let x = hold({ -> Conn(n: n) }) // @close\n  printLine(\"closed {n}\")",
        told: "fn told(n: Int)@T {\n@G  $C\n}\n\n",
        uses: "fn uses() -> () {\n  let t: () = told(3) // @t\n}\n\n",
        asked: ["c.n", "n"],
        main: "told(2)",
        prints: "closed 0\nclosed 1\nclosed 2\n",
    },
];

/// What the functions of the cycles share, and the module `lib`.
const SHARED: &str = "import std.io\nimport std.resource\nimport demo.lib\n\n\
                      type Odd(..Error, n: Int)\n\ntype P(n: Int)\n\ntype Wrap(p: P)\n\n\
                      fn shown[T: Show](x: T) -> Str { x.show() }\n\n";
const LIB: &str = "pub fn shownThere[T: Show](x: T) -> Str { x.show() }\n";

impl Cycle {
    /// The two functions with the results that are `written`, and with the
    /// statements `firsts` at their starts.
    fn functions(&self, written: [bool; 2], firsts: [&str; 2]) -> [String; 2] {
        let result = format!(" -> {}", self.result);
        let results = written.map(|written| if written { result.as_str() } else { "" });
        [
            self.text.replace("@F", results[0]).replace("@E", firsts[0]),
            self.told
                .replace("$C", self.close)
                .replace("@T", results[1])
                .replace("@G", firsts[1]),
        ]
    }

    /// The first statement of the function `at`, by which it gives an `Odd`.
    fn gives(&self, at: usize) -> String {
        format!("  if {} == 5 {{ return Odd(n: {at}) }}\n", self.asked[at])
    }

    fn name(&self, what: &str) -> String {
        let name: String = self.name.chars().filter(|c| c.is_alphabetic()).collect();
        let at = CYCLES.iter().position(|c| c.name == self.name);
        format!("cycle-{}-{name}-{what}", at.unwrap_or_default())
    }
}

/// The program with the functions in both orders of declaration, and the
/// lines named in `marks` stating their codes.
fn both_orders(functions: &[String; 2], rest: &str, marks: &[(&str, &str)]) -> [String; 2] {
    let [f, told] = functions;
    [[f, told], [told, f]].map(|[first, second]| {
        let mut app = format!("{SHARED}{first}{second}{rest}");
        for (mark, code) in marks {
            app = app.replace(&format!("// @{mark}\n"), &format!("// !{code}\n"));
        }
        app
    })
}

/// What is wrong with a program that has one error, that the functions
/// `missing` state no result, at the line named `link` or the one named `close`.
fn wrong_group(name: &str, app: &str, missing: &[&str]) -> Option<String> {
    let modules = [("app.crag", app), ("lib.crag", LIB)];
    let found = match places(name, &modules) {
        Ok(found) => found,
        Err(message) => return Some(message),
    };
    let right = match &found[..] {
        [(path, line, code, message)] => {
            let text = app.lines().nth(line.saturating_sub(1)).unwrap_or("");
            // "…, so `a` and `b` must state their success types"
            let after = message.rsplit(", so ").next().unwrap_or("");
            path == "app.crag"
                && code == "E0472"
                && (text.contains("// @link") || text.contains("// @close"))
                && [
                    "show", "equals", "compare", "close", "told", "convert", "step", "size", "pick",
                ]
                .iter()
                .all(|name| after.contains(&format!("`{name}`")) == missing.contains(name))
        }
        _ => false,
    };
    (!right).then(|| format!("{name}: missing {missing:?}, found {found:?}"))
}

#[test]
fn a_cycle_through_a_form_with_written_results_is_a_correct_program() {
    // §3.13.1: "A recursive function, and each member of a group of mutually
    // recursive functions, states its success type." Here each does, so nothing is
    // to be inferred, however the cycle is closed.
    let mut wrong = Vec::new();
    let mut correct = Vec::new();
    for cycle in &CYCLES {
        let rest = format!("fn main() -> () {{ {} }}\n", cycle.main);
        let functions = cycle.functions([true, true], ["", ""]);
        for (at, app) in both_orders(&functions, &rest, &[]).into_iter().enumerate() {
            let name = cycle.name(&format!("written-{at}"));
            let modules = [("app.crag", app.as_str()), ("lib.crag", LIB)];
            match wrong_places(&name, &modules, &[]) {
                None => correct.push((name, app, cycle.prints)),
                refused => wrong.extend(refused),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for (name, app, expected) in correct {
        prints(&name, &[("app.crag", &app), ("lib.crag", LIB)], expected);
    }
}

#[test]
fn each_member_of_a_cycle_through_a_form_states_its_success_type() {
    // §3.13.1, as above: "each member states its success type, even where one
    // written type would already break the cycle; the diagnostic names every member
    // missing one and the call that links them." The catalogue: "Call cycles between
    // functions are E0472." A form's function is called through the form, and an
    // interpolation writes a value "through `show`" (§19.11). Which call of the
    // cycle is named is not said.
    let mut wrong = Vec::new();
    for cycle in &CYCLES {
        for written in [[false, false], [false, true], [true, false]] {
            let missing: Vec<&str> = [cycle.function, "told"]
                .into_iter()
                .zip(written)
                .filter_map(|(name, written)| (!written).then_some(name))
                .collect();
            let functions = cycle.functions(written, ["", ""]);
            for (at, app) in both_orders(&functions, "", &[]).iter().enumerate() {
                let name = cycle.name(&format!("{}-{at}", missing.join("-")));
                wrong.extend(wrong_group(&name, app, &missing));
            }
        }
        // The function that reaches itself, with nothing between.
        if cycle.of == "P" {
            let [text, _] = cycle.functions([false, true], ["", ""]);
            let app = format!("{SHARED}{}", text.replace("told(p) // @link", cycle.close));
            let name = cycle.name("itself");
            wrong.extend(wrong_group(&name, &app, &[cycle.function]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_unstated_error_in_a_cycle_reaches_every_member_that_passes_it_on() {
    // §3.13.2: the error unions of a recursive group "start empty and grow by the
    // errors the bodies produce until nothing changes". The form's function returns
    // what `told` gives, so it has the errors of both, and the use of the form in
    // `told` is an error (§4 item 3) whichever has one. `told` has only its own:
    // the call through the form gives what the form says.
    let mut wrong = Vec::new();
    for cycle in &CYCLES {
        for (what, gives) in [
            ("function", [true, false]),
            ("told", [false, true]),
            ("both", [true, true]),
        ] {
            let firsts: [String; 2] = [0, 1].map(|at| {
                if gives[at] {
                    cycle.gives(at)
                } else {
                    String::new()
                }
            });
            let functions = cycle.functions([true, true], [&firsts[0], &firsts[1]]);
            let mut marks = vec![("close", "E0526"), ("f", "E0301")];
            if gives[1] {
                marks.push(("t", "E0301"));
            }
            for (at, app) in both_orders(&functions, cycle.uses, &marks)
                .iter()
                .enumerate()
            {
                wrong.extend(wrong_places(
                    &cycle.name(&format!("error-{what}-{at}")),
                    &[("app.crag", app), ("lib.crag", LIB)],
                    &[cycle.function, cycle.of, "Odd"],
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_effect_in_a_cycle_reaches_a_pure_function() {
    // §3.14: "A function's effects are the union of its body's effects, including
    // those of everything it calls", and §3.13.2: "The effects of a recursive group
    // are inferred the same way". Only the form's function prints, and `told`
    // reaches it only through the form. The resource closes with I/O of its own, so
    // it is not among these.
    let mut wrong = Vec::new();
    for cycle in CYCLES.iter().filter(|cycle| cycle.of == "P") {
        let rest = format!(
            "fn pure(p: P) -> {} is Pure {{\n  told(p) // @pure\n}}\n",
            cycle.result
        );
        for (what, first, marks) in [
            ("silent", "", &[][..]),
            ("prints", "  printLine(\"x\")\n", &[("pure", "E0601")][..]),
        ] {
            let functions = cycle.functions([true, true], [first, ""]);
            for (at, app) in both_orders(&functions, &rest, marks).iter().enumerate() {
                wrong.extend(wrong_places(
                    &cycle.name(&format!("{what}-{at}")),
                    &[("app.crag", app), ("lib.crag", LIB)],
                    &[],
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What is wrong with the programs, as `wrong_prints`, where only the first is run: for
/// the same declarations in several orders, as the order changes only what is refused.
fn wrong_orders(programs: &[(String, String)], expected: &str) -> Vec<String> {
    let (first, others) = programs.split_at(1);
    let refused = others
        .iter()
        .filter_map(|(name, app)| wrong_places(name, &[("app.crag", app)], &[]));
    let mut wrong = wrong_prints(first, expected);
    wrong.extend(refused);
    wrong
}

/// The program with its declarations in every order, each with its number.
fn orders(name: &str, parts: [&str; 3], rest: &str) -> Vec<(String, String)> {
    orders_after(&format!("import std.io\n\n{ODD}"), name, parts, rest)
}

/// As `orders`, with `head` in front: the imports.
fn orders_after(head: &str, name: &str, parts: [&str; 3], rest: &str) -> Vec<(String, String)> {
    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    ORDERS
        .iter()
        .enumerate()
        .map(|(at, order)| {
            let parts = order.map(|k| format!("{}\n", parts[k])).concat();
            (format!("{name}-{at}"), format!("{head}{parts}{rest}"))
        })
        .collect()
}

/// The message of a panic.
fn message_of(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}

/// What is wrong when a program that nothing refuses runs: it should print `expected`.
fn runs_wrong(name: &str, app: &str, expected: &str) -> Option<String> {
    modules_run_wrong(name, &[("app.crag", app)], expected)
}

/// As `runs_wrong`, for the modules given.
fn modules_run_wrong(name: &str, modules: &[(&str, &str)], expected: &str) -> Option<String> {
    let ran = std::panic::catch_unwind(|| prints(name, modules, expected));
    ran.err()
        .map(|panic| format!("{name}: it ran wrong: {}", message_of(&*panic)))
}

/// What is wrong with the programs: nothing should refuse them, and each should print
/// `expected`.
fn wrong_prints(programs: &[(String, String)], expected: &str) -> Vec<String> {
    programs
        .iter()
        .filter_map(|(name, app)| {
            wrong_places(name, &[("app.crag", app)], &[])
                .or_else(|| runs_wrong(name, app, expected))
        })
        .collect()
}

/// Asserts of each program that nothing refuses it and that it prints `expected`.
fn all_print(programs: &[(String, String)], expected: &str) {
    let wrong = wrong_prints(programs, expected);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Asserts of each program that it is refused where it says, as `wrong_places`.
fn all_refused(programs: &[(String, String)], names: &[&str]) {
    let wrong: Vec<String> = programs
        .iter()
        .filter_map(|(name, app)| wrong_places(name, &[("app.crag", app)], names))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const CEL: &str = "type Cel(d: Int)\n";

/// `convert` and `step`, which call each other, `step` by `call`. In place of `@C` and
/// `@S` are their results, and of `@E` and `@G` their first statements.
const CONVERT: &str = "fn convert(n: Int)@C {\n@E  if n <= 0 { Cel(d: 7) } else {\n    \
                       step(n) // @link\n  }\n}\n";
const STEP: &str = "fn step(n: Int)@S {\n@G  $C // @close\n}\n";

/// §5.6: "`T(x)` calls the `convert` that takes `x` and whose success type is `T`, as
/// `T.convert(x)` would". So both ways to write the call mean the same.
const CONVERSIONS: [(&str, &str); 2] = [("type", "Cel(n - 1)"), ("name", "Cel.convert(n - 1)")];

fn conversion(call: &str, written: [bool; 2], firsts: [&str; 2]) -> [String; 2] {
    let results = written.map(|written| if written { " -> Cel" } else { "" });
    [
        CONVERT.replace("@C", results[0]).replace("@E", firsts[0]),
        STEP.replace("$C", call)
            .replace("@S", results[1])
            .replace("@G", firsts[1]),
    ]
}

#[test]
fn a_circle_through_a_conversion_with_written_results_is_a_correct_program() {
    // §3.13.1: a recursive function "states its success type". Both do, and §5.6, as
    // above, says which function `Cel(n - 1)` calls. So nothing is to be inferred.
    for (name, call) in CONVERSIONS {
        let [convert, step] = conversion(call, [true, true], ["", ""]);
        let main = "fn main() -> () { printLine(\"{step(3).d} {Cel(4).d}\") }\n";
        let programs = orders(&format!("convert-{name}"), [CEL, &convert, &step], main);
        all_print(&programs, "7 7\n");
    }
}

#[test]
fn each_member_of_a_circle_through_a_conversion_states_its_success_type() {
    // §3.13.1: "each member states its success type, even where one written type would
    // already break the cycle; the diagnostic names every member missing one". A
    // conversion needs the success type of `convert` (§5.6, as above).
    let mut wrong = Vec::new();
    for (name, call) in CONVERSIONS {
        for (written, missing) in [
            ([false, false], &["convert", "step"][..]),
            ([false, true], &["convert"]),
            ([true, false], &["step"]),
        ] {
            let functions = conversion(call, written, ["", ""]);
            for (at, app) in both_orders(&functions, CEL, &[]).iter().enumerate() {
                let name = format!("convert-{name}-{}-{at}", missing.join("-"));
                wrong.extend(wrong_group(&name, app, missing));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_unstated_error_or_effect_in_a_circle_through_a_conversion_is_not_lost() {
    // §8.1: "The error part of a return type is inferred from the function body", and
    // §3.13.2: the errors of a group "grow by the errors the bodies produce until
    // nothing changes", "The effects of a recursive group are inferred the same way".
    // Each function returns what the other gives, so both have the error of either.
    // These are direct calls, which need no form (E0301, not E0526).
    let uses = "fn uses() -> () {\n  let a: Cel = convert(1) // @odd\n  \
                let b: Cel = step(1) // @odd\n  let c: Cel = Cel(1) // @odd\n  \
                let d: Cel = Cel.convert(1) // @odd\n}\n\n\
                fn pure(n: Int) -> Cel is Pure {\n  step(n) // @io\n}\n\n\
                fn pureToo(n: Int) -> Cel is Pure {\n  Cel(n) // @io\n}\n\n";
    let odd = "  if n == 5 { return Odd(n: 1) }\n";
    let print = "  printLine(\"x\")\n";
    let mut wrong = Vec::new();
    for (name, call) in CONVERSIONS {
        for (what, firsts, marks) in [
            ("none", ["", ""], &[][..]),
            ("odd-convert", [odd, ""], &[("odd", "E0301")]),
            ("odd-step", ["", odd], &[("odd", "E0301")]),
            ("io-convert", [print, ""], &[("io", "E0601")]),
            ("io-step", ["", print], &[("io", "E0601")]),
        ] {
            let functions = conversion(call, [true, true], firsts);
            // `pure` states only `Cel`, which its errors are not part of (§8.1).
            let rest = format!("{CEL}\n{uses}");
            for (at, app) in both_orders(&functions, &rest, marks).iter().enumerate() {
                wrong.extend(wrong_places(
                    &format!("convert-{name}-{what}-{at}"),
                    &[("app.crag", app), ("lib.crag", LIB)],
                    &[],
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A type whose condition writes the value, with a `show` that holds the value in a
/// closure. `@E` and `@G` are places for first statements.
const CONDITION: [&str; 3] = [
    "type P(n: Int) where valid(this) // @type\n",
    "fn valid(p: P) -> Bool {\n@G  \"{p}\" != \"5\" // @use\n}\n",
    "fn show(p: P) -> Str {\n@E  [1].map({ x -> \"{p.n}\" }).join(\"\")\n}\n",
];

/// The declarations with `firsts` in place of `@E` and `@G`, and the lines named in
/// `marks` stating their codes.
fn with_firsts(
    parts: [&str; 3],
    firsts: [&str; 2],
    marks: &[(&str, &str)],
    rest: &str,
) -> ([String; 3], String) {
    let mark = |text: &str| {
        let mut text = text.replace("@E", firsts[0]).replace("@G", firsts[1]);
        for (mark, code) in marks {
            text = text.replace(&format!("// @{mark}\n"), &format!("// !{code}\n"));
        }
        text
    };
    (parts.map(mark), mark(rest))
}

#[test]
fn a_circle_through_a_condition_with_written_results_is_a_correct_program() {
    // §3.13.1, as above: every function here states its result. §3.10.1: "Constructing
    // a value that fails its `where` condition at runtime traps with
    // `ConditionFailed`", and §3.10: a condition without a name "reports […] its source
    // text". So 4 is written, and 5 is refused.
    let main = "fn made(n: Int) -> Str {\n  \
                on ConditionFailed { t -> \"refused by {t.condition}\" }\n  \
                \"{P(n: n)}\"\n}\n\n\
                fn main() -> () {\n  let zero = \"\".byteCount()\n  let p = P(n: 4)\n  \
                printLine(\"{p}\")\n  printLine(made(6 + zero))\n  printLine(made(5 + zero))\n}\n";
    let (parts, main) = with_firsts(CONDITION, ["", ""], &[], main);
    let programs = orders("condition", parts.each_ref().map(String::as_str), &main);
    all_print(&programs, "4\n6\nrefused by valid(this)\n");
}

#[test]
fn an_unstated_error_or_effect_in_a_circle_through_a_condition_is_not_lost() {
    // §4 item 3: an interpolation whose `show` gives an unstated error is an error, in
    // the function of the condition too. An error of `valid` itself makes the condition
    // no `Bool`, and that of a direct call is in its inferred result (§8.1).
    let uses = "fn uses(p: P) -> () {\n  let a = \"{p}\" // @use\n  \
                let b: Str = show(p) // @show\n  let c: Bool = valid(p) // @valid\n}\n\n\
                fn pure(p: P) -> Str is Pure {\n  \"{p}\" // @io\n}\n\n\
                fn pureToo(p: P) -> Bool is Pure {\n  valid(p) // @io\n}\n";
    let odd = "  if p.n == 1 { return Odd(n: 1) }\n";
    let print = "  printLine(\"x\")\n";
    let odd_show = &[("use", "E0526"), ("show", "E0301"), ("io", "E0526")][..];
    let cases = [
        ("none", ["", ""], &[][..]),
        ("odd-show", [odd, ""], odd_show),
        (
            "odd-valid",
            ["", odd],
            &[("type", "E0301"), ("valid", "E0301")],
        ),
        ("io", [print, ""], &[("io", "E0601")]),
    ];
    let mut programs = Vec::new();
    for (what, firsts, marks) in cases {
        let uses = match what {
            // `pureToo` calls `valid`, which has the one error, at its own line.
            "odd-show" => uses.replace("valid(p) // @io", "valid(p)"),
            _ => uses.to_string(),
        };
        let (parts, uses) = with_firsts(CONDITION, firsts, marks, &uses);
        let parts = parts.each_ref().map(String::as_str);
        programs.extend(orders(&format!("condition-{what}"), parts, &uses));
    }
    all_refused(&programs, &["show", "P", "Odd"]);
}

/// A type whose condition asks whether the type is `Solid`.
const SOLID: [&str; 3] = [
    "type P(n: Int) where good(n)\n",
    "fn solid[T](n: Int) -> Bool where T is Solid { n > 0 }\n",
    "fn good(n: Int) -> Bool {\n@E  solid[P](n) // @solid\n}\n",
];

#[test]
fn a_condition_may_ask_whether_its_type_is_solid() {
    // §3.11: "A declared type is Solid when its fields are, its `where` conditions are
    // Pure, and it has no `on Dispose` handler." The effects of `good` "start from
    // none" (§3.13.2) and stay so, hence `P` is Solid. If `good` prints, it is not.
    let main = "fn main() -> () { printLine(\"{P(n: 4).n}\") }\n";
    let (parts, _) = with_firsts(SOLID, ["", ""], &[], "");
    let programs = orders("solid", parts.each_ref().map(String::as_str), main);
    all_print(&programs, "4\n");

    let marks = [("solid", "E0506")];
    let (parts, _) = with_firsts(SOLID, ["  printLine(\"x\")\n", ""], &marks, "");
    let programs = orders("solid-io", parts.each_ref().map(String::as_str), main);
    all_refused(&programs, &[]);
}

/// A type with a default whose function makes a value of the type.
const DEFAULT: [&str; 3] = [
    "type Cfg(n: Int, label: Str = labelOf(1)) // @type\n",
    "fn labelOf(n: Int) -> Str {\n@G  describe(Cfg(n: n, label: \"x\"))\n}\n",
    "fn describe(c: Cfg) -> Str {\n@E  [1].map({ x -> c.label }).join(\"\")\n}\n",
];

#[test]
fn a_circle_through_a_field_default_with_written_results_is_a_correct_program() {
    // §3.13.1, as above.
    let main =
        "fn main() -> () { printLine(\"{Cfg(n: 1).label} {Cfg(n: 1, label: \"y\").label}\") }\n";
    let (parts, _) = with_firsts(DEFAULT, ["", ""], &[], "");
    let programs = orders("default", parts.each_ref().map(String::as_str), main);
    all_print(&programs, "x y\n");
}

#[test]
fn an_unstated_error_or_effect_in_a_circle_through_a_field_default_is_not_lost() {
    // §8.1 and §3.13.2, as above: `labelOf` has the errors and effects of `describe`,
    // so the default is no `Str`. The catalogue on §3.14: "An `is Pure` function,
    // compile-time code and a field default allow no effects."
    let uses = "fn uses() -> () {\n  let a: Str = labelOf(2) // @odd\n}\n\n\
                fn pure(n: Int) -> Str is Pure {\n  labelOf(n) // @io\n}\n";
    let odd = "  if 1 == 2 { return Odd(n: 1) }\n";
    let print = "  printLine(\"x\")\n";
    let mut programs = Vec::new();
    for (what, firsts, marks) in [
        ("none", ["", ""], &[][..]),
        (
            "odd-describe",
            [odd, ""],
            &[("type", "E0301"), ("odd", "E0301")],
        ),
        (
            "odd-label",
            ["", odd],
            &[("type", "E0301"), ("odd", "E0301")],
        ),
        ("io", [print, ""], &[("type", "E0601"), ("io", "E0601")]),
    ] {
        let (parts, uses) = with_firsts(DEFAULT, firsts, marks, uses);
        let parts = parts.each_ref().map(String::as_str);
        programs.extend(orders(&format!("default-{what}"), parts, &uses));
    }
    all_refused(&programs, &[]);
}

/// The functions that a diagnostic of recursion asks to state their success types.
fn asked_to_state(message: &str) -> Vec<&str> {
    // "this call makes `a` and `b` recursive, so `b` must state its success type", and
    // "`a` is recursive, so it must state its success type".
    let quoted = |text| str::split(text, '`').skip(1).step_by(2).collect::<Vec<_>>();
    match message.rsplit_once(", so ") {
        Some((_, after)) if after.contains('`') => quoted(after),
        Some((before, _)) => quoted(before),
        None => Vec::new(),
    }
}

#[test]
fn an_error_for_recursion_names_only_functions_without_a_written_result() {
    // §3.13.1: "the diagnostic names every member missing one". So it names none that
    // states its result. Whether a circle that inference needs only for a marker or an
    // effect is a recursive group is not said, so a program that is not refused is
    // right too, if it runs.
    let circles: [(&str, [&str; 3], &str, &str); 3] = [
        (
            "condition",
            CONDITION,
            "fn main() -> () { printLine(\"{P(n: 4)}\") }\n",
            "4\n",
        ),
        (
            "solid",
            SOLID,
            "fn main() -> () { printLine(\"{P(n: 4).n}\") }\n",
            "4\n",
        ),
        (
            "default",
            DEFAULT,
            "fn main() -> () { printLine(Cfg(n: 1).label) }\n",
            "x\n",
        ),
    ];
    let functions = ["valid", "show", "good", "labelOf", "describe"];
    let mut wrong = Vec::new();
    for (circle, parts, main, expected) in circles {
        let (parts, _) = with_firsts(parts, ["", ""], &[], "");
        let own: Vec<&str> = functions
            .into_iter()
            .filter(|f| parts.iter().any(|p| p.starts_with(&format!("fn {f}("))))
            .collect();
        for unwritten in 1..1 << own.len() {
            let missing: Vec<&str> = (0..own.len())
                .filter(|k| unwritten >> k & 1 == 1)
                .map(|k| own[k])
                .collect();
            let parts = parts.each_ref().map(|part| {
                let bare = missing
                    .iter()
                    .any(|f| part.starts_with(&format!("fn {f}(")));
                match part.split_once(" -> ") {
                    Some((head, tail)) if bare => {
                        format!("{head} {}", &tail[tail.find('{').unwrap()..])
                    }
                    _ => part.clone(),
                }
            });
            let name = format!("unwritten-{circle}-{}", missing.join("-"));
            for (name, app) in orders(&name, parts.each_ref().map(String::as_str), main) {
                let found = match places(&name, &[("app.crag", &app)]) {
                    Ok(found) => found,
                    Err(message) => {
                        wrong.push(message);
                        continue;
                    }
                };
                let right = found.iter().all(|(_, _, code, message)| {
                    let asked = asked_to_state(message);
                    ["E0471", "E0472"].contains(&code.as_str())
                        && !asked.is_empty()
                        && asked.iter().all(|f| missing.contains(f))
                });
                if !right {
                    wrong.push(format!("{name}: missing {missing:?}, found {found:?}"));
                } else if found.is_empty() {
                    wrong.extend(runs_wrong(&name, &app, expected));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const TRANSPORT: &str = "import std.io\nimport std.transport\n\n";

#[test]
fn an_expr_literal_that_reads_a_module_value_is_a_correct_program() {
    // §18.6 item 3: "a module-level binding the body reads (§5.5) is a capture too
    // […] Its value is read when the closure literal makes the `Expr`, which computes
    // it if nothing has yet", and "Locally, an `Expr[F]` is usable anywhere an `F` is
    // expected". `limit` writes only an `Int`, so it needs neither `P` nor `show`,
    // and all results are written (§3.13.1).
    let mut wrong = Vec::new();
    let limit = "let limit: Int = \"{1}\".byteCount()\n";
    let main = "fn main() -> () { printLine(\"{P(n: 1)} {limit}\") }\n";
    for (name, value, expected) in [("made", "P", "P 1\n"), ("run", "P{e(p.n)}", "P2 1\n")] {
        let show = format!(
            "fn show(p: P) -> Str {{\n  \
             let e: Expr[((Int) -> Int is Pure)] = {{ n: Int -> n + limit }}\n  \"{value}\"\n}}\n"
        );
        let parts = ["type P(n: Int)\n", limit, &show];
        let name = format!("expr-{name}");
        wrong.extend(wrong_prints(
            &orders_after(TRANSPORT, &name, parts, main),
            expected,
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_value_that_depends_on_itself_through_an_expr_literal_is_an_error() {
    // §18.6 item 3, as above, and §5.5: module-level values "are evaluated at compile
    // time or once on first use". So `limit` needs `f`, which needs `limit`. It is
    // reported where `limit` is read, as without the `Expr`.
    for (name, ty) in [
        ("expr", "Expr[((Int) -> Int is Pure)]"),
        ("closure", "((Int) -> Int is Pure)"),
    ] {
        let f = format!(
            "fn f() -> Int {{\n  let e: {ty} = {{ n: Int -> n + limit }} // !E0473\n  e(1)\n}}\n"
        );
        let parts = ["let limit = f()\n", &f, "fn main() -> () { }\n"];
        let name = format!("value-circle-{name}");
        all_refused(&orders_after(TRANSPORT, &name, parts, ""), &[]);
    }
}

#[test]
fn a_dispose_closure_beside_a_default_that_borrows_is_a_correct_program() {
    // §11.5: "A type declares its cleanup with an `on Dispose` clause that names a
    // function or a closure." §23.3.3: a closure's parameter of the type is a borrow,
    // and "Passing it on to another borrowing parameter is fine". §23.2 rule 5: after
    // a consume function the "`Dispose` handler does not run", and §23.6: a trap "runs
    // the `Dispose` handler of every live resource it drops", at once for an
    // `Immediate` type.
    let mut wrong = Vec::new();
    let head = "import std.io\nimport std.resource\n\n";
    let peek = "fn peek(r: Res) -> Int { r.n }\n";
    let close = "fn close(r: Res) -> () { printLine(\"closed {r.n}\") }\n";
    let released = "fn main() -> () {\n  ext r = Res(n: 1)\n  r.close()\n}\n";
    let dropped = "fn risky(n: Int) -> Int {\n  on Trap { t -> 0 }\n  ext r = Res(n: 1)\n  \
                   let part = 10 / n\n  r.close()\n  part\n}\n\n\
                   fn main() -> () {\n  printLine(\"{risky(\"\".byteCount())}\")\n  \
                   printLine(\"{risky(5)}\")\n}\n";
    for (name, markers, handler, main, expected) in [
        (
            "released",
            "Closable",
            "\"dropped\"",
            released,
            "closed 1\n",
        ),
        (
            "dropped",
            "{ Closable, Immediate }",
            "\"dropped {peek(r)}\"",
            dropped,
            "dropped 1\n0\nclosed 1\n2\n",
        ),
    ] {
        let res = format!(
            "opaque type Res(n: Int, look: (Res) -> Int = {{ r -> peek(r) }}) is {markers}\n  \
             on Dispose {{ r -> printLine({handler}) }}\n"
        );
        let programs = orders_after(head, &format!("dispose-{name}"), [&res, peek, close], main);
        wrong.extend(wrong_prints(&programs, expected));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_error_the_language_adds_may_have_a_subtype_whose_condition_calls_the_function() {
    // Three constructs give an error type that the function does not name. §3.10.1:
    // `Percent(n)` "returns `Percent | Invalid`". §21.7: "The result type of `update`,
    // `swap`, `empty` and `atomic` on a `dur` includes `StoreError`"; `use` does not
    // name it. §16.1: "An import may also write a `char*` result as `Str`: the call
    // […] gives `Str | NotUtf8`". Each function states its result (§3.13.1), and
    // nothing here needs a value of `Odd` to make one. No store can be opened yet, so
    // the function with the `dur` parameter (§21.2) is not called.
    let fine = |body: &str| format!("fn fine(n: Int) -> Bool {{\n{body}}}\n");
    let odd = |parent: &str| format!("type Odd(..{parent}, n: Int) where fine(n)\n");
    let main = "fn main() -> () { printLine(\"{fine(3)} {Odd(n: 2).n}\") }\n";

    let small = "type Small = Int where this < 10\n";
    let body = "  let r = Small(n)\n  [1].map({ x -> r }).count() > 0\n";
    let parts = [small, &odd("Invalid"), &fine(body)];
    // `Odd` has the fields of `Invalid` too, among them an `Origin`.
    let only = "fn main() -> () { printLine(\"{fine(3)}\") }\n";
    let invalid = orders_after("import std.io\n\n", "adds-invalid", parts, only);

    let body = "  fn stored(d: Dur[Int]) -> Int {\n    let r = atomic { d.use() + n }\n    \
                [1].map({ x -> r }).count()\n  }\n  n > 0\n";
    let parts = [&odd("StoreError"), &fine(body), main];
    let store = orders_after("import std.io\n\n", "adds-store", parts, "");

    let head = "import std.io\nimport std.c\nimport cLib(\"c\").{ strerror(n: CInt) -> Str }\n\n";
    let body = "  let r = strerror(0)\n  [1].map({ x -> r }).count() > 0\n";
    let parts = [&odd("NotUtf8"), &fine(body), main];
    let utf8 = orders_after(head, "adds-utf8", parts, "");

    // §14.5.1: a package's manifest declares its native libraries.
    let manifest = format!("{MANIFEST}native c \"libc.so.6\"\n");
    let sbom = "native demo c \"libc.so.6\"\n";
    let mut wrong = Vec::new();
    for (programs, native, expected) in [
        (invalid, false, "True\n"),
        (store, false, "True 2\n"),
        (utf8, true, "True 2\n"),
    ] {
        for (name, app) in &programs {
            let mut modules = vec![("app.crag", app.as_str())];
            if native {
                modules.extend([("package.crag", manifest.as_str()), ("sbom.crag", sbom)]);
            }
            wrong.extend(
                wrong_places(name, &modules, &[])
                    .or_else(|| modules_run_wrong(name, &modules, expected)),
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_default_or_handler_that_does_not_run_for_a_value_does_not_refuse_it() {
    // §5.5: a module-level value is "evaluated at compile time or once on first use".
    // `origin` states its `next`, so making it reads no default, and `base` is made by
    // its constructor, not by the handler, which is for a resource (§18.4.1 item 4).
    // So neither value needs itself.
    let mut wrong = Vec::new();
    let main = "fn main() -> () { printLine(\"{P(n: 5).next} {origin.next}\") }\n";
    let parts = [
        "type P(n: Int, next: Int = origin.n + 1)\n",
        "let origin = P(n: 1, next: 2)\n",
        main,
    ];
    wrong.extend(wrong_prints(&orders("default-unused", parts, ""), "2 2\n"));

    let parts = [
        "distinct type Level(n: Int)\n  on Embed { text: Str -> Level(n: base.n) }\n",
        "let base = Level(n: 1)\n",
        "fn main() -> () { printLine(\"{base.n}\") }\n",
    ];
    wrong.extend(wrong_prints(&orders("handler-unused", parts, ""), "1\n"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_default_or_condition_that_runs_for_a_value_and_reads_it_is_an_error() {
    // The other side of the test above: here the default is the value of `next`, and
    // §3.10.1 checks the condition of every value that is made. Both read `origin`.
    for (name, ty) in [
        ("default", "type P(n: Int, next: Int = origin.n + 1)"),
        ("condition", "type P(n: Int) where n >= origin.n"),
    ] {
        let ty = format!("{ty} // !E0473\n");
        let parts = [&ty, "let origin = P(n: 1)\n", "fn main() -> () { }\n"];
        all_refused(&orders(&format!("{name}-read"), parts, ""), &[]);
    }
}

#[test]
fn an_overload_that_cannot_take_the_argument_makes_no_function_recursive() {
    // §3.13.1: functions form a group "when inferring their success types depends on
    // each other, including through every overload the return-type filter must compare
    // (§5.6.1)". §5.6: "`T(x)` calls the `convert` that takes `x`", and §5.6.1: "When
    // several candidates are viable". The overload that calls `step` takes no such
    // argument, so there is nothing to compare, and §3.13.1: "A function that is not
    // `pub` may leave its whole return type to inference."
    let mut wrong = Vec::new();
    let k = "type K(n: Int)\n";
    let convert = "fn convert(k: K) { step(k.n) }\n";
    let main = "fn main() -> () { printLine(\"{K(n: 1).n} {step(3)} {convert(K(n: 4))}\") }\n";
    for (name, call) in [("type", "Int8(n)"), ("name", "Int8.convert(n)")] {
        let step = format!("fn step(n: Int) {{ {call} }}\n");
        let programs = orders(&format!("cannot-{name}"), [k, convert, &step], main);
        wrong.extend(wrong_prints(&programs, "1 3 4\n"));
    }

    let text = "fn size(s: Str) -> Int { s.byteCount() }\n";
    let int = "fn size(n: Int) -> Int { n }\n";
    let of_k = "fn size(k: K) { step(k.n) }\n";
    let of_two = "fn size(a: Int, b: Int) { step(a + b) }\n";
    for (name, other, own, call, value) in [
        ("plain", text, of_k, "size(\"ab\")", "size(K(n: 1))"),
        ("qualified", text, of_k, "Int.size(\"ab\")", "size(K(n: 1))"),
        ("count", int, of_two, "size(n)", "size(0, 2)"),
    ] {
        let step = format!("fn step(n: Int) {{ {call} + 1 }}\n");
        let rest = format!("{k}fn main() -> () {{ printLine(\"{{{value}}}\") }}\n");
        let programs = orders(&format!("cannot-size-{name}"), [other, own, &step], &rest);
        wrong.extend(wrong_prints(&programs, "3\n"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_overload_the_return_type_filter_must_compare_makes_its_functions_recursive() {
    // §3.13.1, as above: "even one the call does not choose […] each member states its
    // success type […]; the diagnostic names every member missing one". Here the
    // overload takes the argument, so whether its success type is the one asked for
    // (§6.3: "choosing among the overloads of `f` those whose success type is `T`") is
    // a question about `step`.
    let int = "fn size(n: Int) -> Int { n }\n";
    let mut wrong = Vec::new();
    for (name, function, own, call, other) in [
        (
            "type",
            "convert",
            "fn convert(n: Int) { step(n) }",
            "Int8(n)",
            "",
        ),
        (
            "name",
            "convert",
            "fn convert(n: Int) { step(n) }",
            "Int8.convert(n)",
            "",
        ),
        (
            "size",
            "size",
            "fn size(n: Int) { step(n) }",
            "Int.size(n)",
            int,
        ),
        (
            "generic",
            "size",
            "fn size[T](x: T) { step(1) }",
            "Int.size(n)",
            int,
        ),
    ] {
        let own = format!("{own} // @link\n");
        let step = format!("fn step(n: Int) {{ {call} }} // @close\n");
        for (name, app) in orders(&format!("must-{name}"), [&own, &step, other], "") {
            wrong.extend(wrong_group(&name, &app, &[function, "step"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_effect_of_a_function_of_a_form_reaches_a_pure_function() {
    // §3.14, as above, without a cycle.
    let mut wrong = Vec::new();
    for (at, slot) in SLOTS.iter().filter(|slot| slot.form != "Named").enumerate() {
        let calls: &[&str] = match slot.form {
            "Show" => &["\"{p}\"", "\"{[p]}\"", "Wrap(p: p).show()", "bounded(p)"],
            "Eq" => &["Wrap(p: p) == Wrap(p: p)", "[p] == [p]", "bounded(p)"],
            "Ordered" => &["Wrap(p: p) < Wrap(p: p)", "[p, p].sort()", "bounded(p)"],
            _ => &["Wrap(p: p).hash()", "bounded(p)"],
        };
        let args = if slot.params.contains("q:") {
            "x, x"
        } else {
            "x"
        };
        for (what, first, mark) in [
            ("silent", "", ""),
            ("prints", "  printLine(\"x\")\n", " // !E0601"),
        ] {
            let mut app = format!(
                "import std.io\n\ntype Point(n: Int)\n\ntype Wrap(p: Point)\n\n\
                 fn {function}({}) -> {} {{\n{first}  {}\n}}\n\n\
                 fn bounded[T: {}](x: T) -> Int {{\n  let r = {function}({args})\n  1\n}}\n\n",
                slot.params,
                slot.result,
                slot.value,
                slot.form,
                function = slot.function,
            );
            for (n, call) in calls.iter().enumerate() {
                app.push_str(&format!(
                    "fn pure{n}(p: Point) -> () is Pure {{\n  let r = {call}{mark}\n  ()\n}}\n\n"
                ));
            }
            wrong.extend(wrong_places(
                &format!("effect-{at}-{what}"),
                &[("app.crag", &app)],
                &[],
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn two_types_whose_functions_reach_each_other_through_a_form() {
    // §4 item 3 and §3.13.2, as above. The two functions call each other only
    // through `min`, which passes no error of theirs on. So a use is an error if the
    // function of its own type gives one, and that function's result has it.
    let compare = |this: &str, other: &str, odd: bool| {
        let first = if odd {
            "  if a.n == 0 { return Odd(n: 1) }\n"
        } else {
            ""
        };
        format!(
            "fn compare(a: {this}, b: {this}) -> Ordering {{\n{first}  \
             if a.n < 1 {{ return Less }}\n  \
             let m = [{other}(n: a.n - 1), {other}(n: a.n - 1)].min() // @{other}\n  \
             Less\n}}\n\n"
        )
    };
    let uses = "fn uses(a: A, b: B) -> () {\n  \
                let m = [a, a].min() // @A\n  \
                let n = [b, b].min() // @B\n  \
                let o: Ordering = compare(a, a) // @A-type\n  \
                let p: Ordering = compare(b, b) // @B-type\n}\n\n";
    let main = "fn main() -> () {\n  \
                let m = [A(n: 3), A(n: 3)].min() // @A\n  printLine(\"ok\")\n}\n";
    let mut wrong = Vec::new();
    for (what, odd) in [
        ("none", [false, false]),
        ("one", [true, false]),
        ("other", [false, true]),
        ("both", [true, true]),
    ] {
        let functions = [compare("A", "B", odd[0]), compare("B", "A", odd[1])];
        let mut marks = Vec::new();
        for (at, name) in ["A", "B"].into_iter().enumerate() {
            if odd[at] {
                marks.push((name, "E0526"));
                marks.push((if at == 0 { "A-type" } else { "B-type" }, "E0301"));
            }
        }
        let types = "type A(n: Int)\n\ntype B(n: Int)\n\n";
        for (at, app) in both_orders(&functions, &format!("{types}{uses}{main}"), &marks)
            .iter()
            .enumerate()
        {
            let modules = [("app.crag", app.as_str()), ("lib.crag", LIB)];
            wrong.extend(wrong_places(
                &format!("two-types-{what}-{at}"),
                &modules,
                &["compare", "Odd"],
            ));
            if what == "none" && wrong.is_empty() {
                prints(&format!("two-types-{at}"), &modules, "ok\n");
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A union of forms, and a type that derives none of them, whose `show` gives an
/// error it does not state.
const EITHER: &str = "import std.io\n\ntype Odd(..Error, n: Int)\n\n\
                      form Either[T] = Show[T] | Hash[T]\n\n\
                      type Q(n: Int, f: (Int) -> Int)\n\n\
                      fn show(q: Q) -> Str {\n  if q.n == 0 { return Odd(n: 1) }\n  \"q\"\n}\n\n\
                      fn either[T: Either](x: T) -> Int { 1 }\n\n\
                      fn inline[T: Show | Hash](x: T) -> Int { 2 }\n\n";

#[test]
fn a_union_of_forms_asks_for_one_function_without_an_unstated_error() {
    // §4.7: "A union of forms is satisfied by fitting **at least one** member".
    // `Q` could fit only by a `show` that §4 item 3 makes an error at the use.
    let uses = "fn uses(q: Q) -> () {\n  let a = either(q) // !E0526\n  \
                let b = inline(q) // !E0526\n}\n";
    let app = format!("{EITHER}{uses}");
    refused_where_stated("either", &[("app.crag", &app)], &["Q", "Odd"]);
    // The same where the other form's function has one too.
    let app = format!(
        "{EITHER}fn hash(q: Q) -> Int {{\n  if q.n == 0 {{ return Odd(n: 1) }}\n  q.n\n}}\n\n\
         fn equals(a: Q, b: Q) -> Bool {{ a.n == b.n }}\n\n{uses}"
    );
    refused_where_stated("either-both", &[("app.crag", &app)], &["Q", "Odd"]);

    // With a good `hash` it fits `Hash`, which is enough, whether that `hash` is
    // its own or derived (§19.11).
    let main = "fn main() -> () { printLine(\"{either($Q)} {inline($Q)}\") }\n";
    let own = format!(
        "{EITHER}fn hash(q: Q) -> Int {{ q.n }}\n\n\
         fn equals(a: Q, b: Q) -> Bool {{ a.n == b.n }}\n\n{}",
        main.replace("$Q", "Q(n: 0, f: { k -> k })")
    );
    let derived = format!(
        "{}{}",
        EITHER.replace("type Q(n: Int, f: (Int) -> Int)", "type Q(n: Int)"),
        main.replace("$Q", "Q(n: 0)")
    );
    prints("either-own", &[("app.crag", &own)], "1 2\n");
    prints("either-derived", &[("app.crag", &derived)], "1 2\n");
}

#[test]
fn a_range_needs_a_next_and_a_compare_without_an_unstated_error() {
    // §7.4: "Both ends must have the same type `T`, and `T` must fit `Discrete`",
    // whose form is `next`, `where Ordered[T]`. So each range is a use (§4 item 3).
    // The loop asks for nothing the range has not asked for already.
    let next = "fn next(p: P) -> P {\n@  P(n: p.n + 1)\n}\n\n";
    let compare = "fn compare(p: P, q: P) -> Ordering {\n@  compare(p.n, q.n)\n}\n\n";
    let odd = "  if p.n == 0 { return Odd(n: 1) }\n";
    let uses = "fn uses(p: P) -> () {\n  \
                let r = p..P(n: 3) // !E0526\n  \
                let s = (p..) // !E0526\n  \
                for x in p..P(n: 3) { () } // !E0526\n}\n";
    let mut wrong = Vec::new();
    for (name, next_first, compare_first) in [("next", odd, ""), ("compare", "", odd)] {
        let app = format!(
            "{ODD}type P(n: Int)\n\n{}{}{uses}",
            next.replace('@', next_first),
            compare.replace('@', compare_first),
        );
        wrong.extend(wrong_places(
            &format!("range-{name}"),
            &[("app.crag", &app)],
            &[name, "P", "Odd"],
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn show_over_a_union_has_the_effects_of_its_members() {
    // §3.14: "`xs.map(f)` has the effects of `f`, and mapping a pure closure is
    // pure." §19.11: a union fits `Show` "when each of its members does", so `show`
    // of `P | Int` calls the `show` of `P` and that of `Int`. An `atomic` block
    // allows no `io` either. A list writes its texts quoted: `["a"]` (§19.11).
    let program = |first: &str| {
        format!(
            r#"import std.io

type P(n: Int)

fn show(p: P) -> Str {{
{first}  "p"
}}

fn texts(us: List[P | Int]) -> List[Str] is Pure {{
  us.map(show) // @
}}

fn direct(u: P | Int) -> Str is Pure {{
  show(u) // @
}}

fn main() -> () {{
  let us: List[P | Int] = [P(n: 1), 3]
  let inside = atomic {{
    us.map(show) // @
  }}
  printLine("{{inside}}")
"#
        )
    };
    let pure = format!(
        "{}  printLine(\"{{texts(us)}}\")\n  printLine(direct(3))\n}}\n",
        program("")
    );
    prints(
        "union-map",
        &[("app.crag", &pure)],
        "[\"p\", \"3\"]\n[\"p\", \"3\"]\n3\n",
    );
    let refused = format!("{}}}\n", program("  printLine(\"x\")\n")).replace("// @", "// !E0601");
    refused_where_stated("union-map-io", &[("app.crag", &refused)], &[]);
}

#[test]
fn an_error_beside_the_use_of_a_form_is_reported_too() {
    // §4 item 3 for the argument, and §5.6: the call around it has an argument too
    // many, whatever that argument is. Neither error follows from the other.
    let app = format!(
        "{}fn tell[T: Show](x: T) -> Str {{ x.show() }}\n\n\
         fn two(a: Str, b: Str) -> Str {{ a }}\n\n\
         fn uses(p: Point) -> () {{\n  \
         let s = two( // !E0306\n    tell(p), // !E0526\n    \"a\",\n    \"b\"\n  )\n}}\n",
        SLOTS[0].unstated()
    );
    refused_where_stated("beside", &[("app.crag", &app)], &["show", "Point", "Odd"]);
}

#[test]
fn a_lifecycle_handler_is_chosen_by_its_signature() {
    // §11.4 rule 2: the constraint of a kind "prescribes the form its handler must
    // have, including the return type", so an `on` clause is a use of a form (§4
    // item 3), and "no other function takes its place": not the one for every type,
    // which is less specific (§5.6.1).
    let end = "fn end(l: Level) -> () {\n  if l.n == 0 { return Odd(n: 1) }\n  ()\n}\n\n";
    let any = "fn end[S](s: S) -> () { () }\n\n";
    let load = "distinct type Level(n: Int)\n  on Embed load // !E0526\n\n\
                fn load(text: Str) -> Level {\n  \
                if text == \"\" { return Odd(n: 1) }\n  Level(n: 1)\n}\n";
    let dispose = "opaque type Level(n: Int)\n  on Dispose end // !E0526\n\n";
    let mut wrong = Vec::new();
    for (name, function, rest) in [
        ("dispose", "end", format!("{dispose}{end}")),
        ("dispose-any-last", "end", format!("{dispose}{end}{any}")),
        ("dispose-any-first", "end", format!("{dispose}{any}{end}")),
        ("embed", "load", load.to_string()),
    ] {
        wrong.extend(wrong_places(
            &format!("handler-{name}"),
            &[("app.crag", &format!("{ODD}{rest}"))],
            &[function, "Level", "Odd"],
        ));
    }
    // Two functions that each fit a member of the form break rule 4 too ("an
    // overloaded handler name fitting several members is a compile error"). Which of
    // the two errors is reported is not said, but the clause is refused.
    let bytes = "\nfn load(data: Bytes) -> Level { Level(n: 2) }\n";
    let app = format!("{ODD}{}{bytes}", load.replace(" // !E0526", ""));
    let found = places("handler-two", &[("app.crag", &app)]).unwrap();
    let clause = app
        .lines()
        .position(|line| line.contains("on Embed"))
        .unwrap()
        + 1;
    if found.is_empty()
        || !found
            .iter()
            .all(|(_, line, code, _)| *line == clause && (code == "E0526" || code == "E0305"))
    {
        wrong.push(format!("handler-two: {found:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_lifecycle_handler_may_give_the_error_its_form_allows() {
    // §4 item 3: only an error that the form does not allow is one at the use. The
    // form of `Embed` allows an `EmbedError` (§11.4), which is then "a compile error
    // at the `embed` line" (§18.4.1 rule 5).
    let app = "import std.io\n\ndistinct type Level(n: Int)\n  on Embed load\n\n\
               fn load(text: Str) -> Level {\n  \
               if text == \"\" { return EmbedError(message: \"empty\", line: 1, column: 1) }\n  \
               Level(n: 4)\n}\n\n\
               embed level: Level from \"level.txt\"\n\n\
               fn main() -> () { printLine(\"{level.n}\") }\n";
    prints(
        "embed-allowed",
        &[("app.crag", app), ("level.txt", "low\n")],
        "4\n",
    );
    let refused = app.replace("\"level.txt\"\n", "\"level.txt\" // !E0804\n");
    refused_where_stated(
        "embed-gives",
        &[("app.crag", &refused), ("level.txt", "")],
        &[],
    );
}

/// Two overloads of `risk`, two of `f`, and `make`, whose result is not written. Which
/// `risk` the call in `f` means is known once the type of `make` is. In place of `@E` is
/// a first statement of the `risk` that the call does not mean, and of `$C` the call.
const CHOSEN: [&str; 3] = [
    "fn risk(s: Sub) -> Int {\n@E  s.m\n}\n\nfn risk(b: Base) -> Int { b.n }\n",
    "fn f(s: Str) -> Int { s.byteCount() }\n\n\
     fn f(n: Int) -> Int {\n  if n > 0 { f(n - 1) } else {\n    $C\n  }\n}\n",
    "fn make(s: Str) { Base(n: f(s)) }\n",
];

const BASES: &str = "type Base(n: Int)\n\ntype Sub(..Base, m: Int)\n\n";

/// What `risk(s: Sub)` has of its own: nothing, an error or an effect.
const FIRSTS: [(&str, &str); 3] = [
    ("none", ""),
    ("odd", "  if s.m == 0 { return Odd(n: 1) }\n"),
    ("io", "  printLine(\"sub\")\n"),
];

/// The ways to write the call of `risk`.
const RISKS: [(&str, &str); 4] = [
    ("call", "risk(make(\"ab\"))"),
    ("method", "make(\"ab\").risk()"),
    ("type", "Int.risk(make(\"ab\"))"),
    ("bound", "let b = make(\"ab\")\n    risk(b)"),
];

const CLEAN: &str = "fn clean(n: Int) -> Int is Pure { f(n) }\n\n\
                     fn main() -> () {\n  let x: Int = f(2)\n  \
                     printLine(\"{x} {clean(2)}\")\n}\n";

/// `CHOSEN` with its statement and call in place, also with each pair of overloads the
/// other way round.
fn chosen(first: &str, call: &str) -> [[String; 3]; 2] {
    let parts = CHOSEN.map(|part| part.replace("@E", first).replace("$C", call));
    let turned = parts.each_ref().map(|part| match part.split_once("\n\n") {
        Some((one, two)) => format!("{two}\n{one}\n"),
        None => part.clone(),
    });
    [parts, turned]
}

#[test]
fn an_overload_that_is_not_chosen_adds_nothing_to_a_recursive_group() {
    // §3.13.2: the error unions of a recursive group "start empty and grow by the errors
    // the bodies produce until nothing changes", and "The effects of a recursive group
    // are inferred the same way, starting from none". §3.14: "A function's effects are
    // the union of its body's effects, including those of everything it calls." §5.6.1:
    // "A call is resolved statically from argument types". `make` gives a `Base`, which
    // is no `Sub`, so no body of the group produces what `risk(s: Sub)` has. `f("ab")`
    // is 2, and so is all that is made of it.
    let mut wrong = Vec::new();
    for (what, first) in FIRSTS {
        for (way, call) in RISKS {
            let mut programs = Vec::new();
            for (turn, parts) in chosen(first, call).iter().enumerate() {
                let parts = parts.each_ref().map(String::as_str);
                let name = format!("unchosen-{what}-{way}-{turn}");
                let mut all = orders(&name, parts, &format!("{BASES}{CLEAN}"));
                if way != "call" {
                    all.truncate(1);
                }
                programs.extend(all);
            }
            wrong.extend(wrong_orders(&programs, "2 2\n"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_overload_of_another_module_that_is_not_chosen_adds_nothing_either() {
    // As above. §5.6.1: "the most specific wins, wherever each is declared: in the
    // module, in an imported module or in the prelude."
    let head = "import std.io\n\n";
    let app_head = "import std.io\nimport demo.lib\n\n";
    let public = |text: &str| {
        let text = text.replace("\nfn ", "\npub fn ");
        text.replace("\ntype ", "\npub type ")
    };
    let types = public(&format!("\n{ODD}{BASES}"));
    let mut wrong = Vec::new();
    for (what, first) in FIRSTS {
        for (turn, [risk, f, make]) in chosen(first, RISKS[0].1).iter().enumerate() {
            let (pub_risk, pub_f) = (public(&format!("\n{risk}")), public(&format!("\n{f}")));
            let (of_text, of_int) = {
                let (one, two) = f.split_once("\n\n").unwrap();
                if turn == 0 { (one, two) } else { (two, one) }
            };
            let of_text = public(&format!("\n{of_text}\n"));
            for (split, lib, app) in [
                // The functions of the group are in `app`.
                ("risk", pub_risk.clone(), format!("{f}\n{make}\n{CLEAN}")),
                // One overload of `f` is in each module.
                (
                    "both",
                    format!("{pub_risk}{of_text}"),
                    format!("{make}\n{of_int}\n{CLEAN}"),
                ),
                // `app` only uses the group.
                ("all", format!("{pub_risk}{make}{pub_f}"), CLEAN.to_string()),
            ] {
                let name = format!("unchosen-modules-{what}-{split}-{turn}");
                let lib = format!("{head}{types}{lib}");
                let app = format!("{app_head}{app}");
                let modules = [("app.crag", app.as_str()), ("lib.crag", lib.as_str())];
                wrong.extend(
                    wrong_places(&name, &modules, &[])
                        .or_else(|| modules_run_wrong(&name, &modules, "2 2\n")),
                );
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_recursive_group_has_nothing_of_another_one() {
    // As above, beside two functions that have an error and an effect, and call only
    // each other.
    let other = "fn ping(n: Int) -> Int {\n  if n == 0 { return Odd(n: 1) }\n  pong(n - 1)\n}\n\n\
                 fn pong(n: Int) -> Int {\n  printLine(\"pong\")\n  ping(n)\n}\n";
    let mut wrong = Vec::new();
    for (what, first) in FIRSTS {
        for (turn, [risk, f, make]) in chosen(first, RISKS[0].1).iter().enumerate() {
            let group = format!("{f}\n{make}");
            let rest = format!("{BASES}{CLEAN}");
            let name = format!("unchosen-beside-{what}-{turn}");
            let programs = orders(&name, [risk, &group, other], &rest);
            wrong.extend(wrong_orders(&programs, "2 2\n"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_overload_that_is_chosen_adds_what_it_has_to_a_recursive_group() {
    // The other side of the tests above: here `make` gives a `Sub`, and §5.6.1: "A member
    // beats its set". So the body of `f` produces the error, which the result it states
    // does not have (§8.1), and the effect.
    let uses = "fn uses() -> () {\n  let x: Int = f(2) // @odd\n}\n\n\
                fn clean(n: Int) -> Int is Pure {\n  f(n) // @io\n}\n";
    let mut programs = Vec::new();
    for (what, first) in FIRSTS {
        let code = match what {
            "odd" => "E0301",
            _ => "E0601",
        };
        let uses = uses.replace(&format!("// @{what}\n"), &format!("// !{code}\n"));
        for (way, call) in RISKS {
            for (turn, [risk, f, _]) in chosen(first, call).iter().enumerate() {
                let parts = [risk, f, "fn make(s: Str) { Sub(n: f(s), m: 1) }\n"];
                let name = format!("chosen-{what}-{way}-{turn}");
                let mut all = orders(&name, parts, &format!("{BASES}{uses}"));
                if way != "call" {
                    all.truncate(1);
                }
                programs.extend(all);
            }
        }
    }
    all_refused(&programs, &[]);
}

/// `links` functions that call each other in a circle. One of them gives the first of
/// `errors` error types, and passes what comes back to `up`, which makes each error type
/// into the next. So the errors of the group grow once for every time around.
fn growing(errors: usize, links: usize, turned: bool) -> String {
    let mut functions = vec!["fn up(n: Int) -> Int { n }\n".to_string()];
    for at in 1..errors {
        let next = at + 1;
        functions.push(format!(
            "fn up(e: E{at}) -> Int {{\n  if e.n == 9 {{ return E{next}(n: 0) }}\n  e.n\n}}\n"
        ));
    }
    functions.push(format!("fn up(e: E{errors}) -> Int {{ e.n }}\n"));
    functions.push(
        "fn r1(n: Int) -> Int {\n  if n == 0 { return E1(n: 7) }\n  up(r2(n - 1))\n}\n".into(),
    );
    for at in 2..=links {
        let next = at % links + 1;
        functions.push(format!("fn r{at}(n: Int) -> Int {{ r{next}(n) }}\n"));
    }
    if turned {
        functions.reverse();
    }
    let types: Vec<String> = (1..=errors)
        .map(|at| format!("type E{at}(..Error, n: Int)\n"))
        .collect();
    format!(
        "import std.io\n\n{}\n{}\nfn main() -> () {{\n  case r1(1) {{\n    \
         v: Int -> printLine(\"{{v}}\")\n    _ -> printLine(\"failed\")\n  }}\n}}\n",
        types.concat(),
        functions.join("\n")
    )
}

#[test]
fn a_recursive_group_settles_however_many_errors_it_gathers() {
    // §3.13.2: the error unions "grow by the errors the bodies produce until nothing
    // changes. Members only accumulate from a finite set of declared types, so this
    // terminates." No number of steps is named. Every function states its success type
    // (§3.13.1). `r1(0)` gives `E1(n: 7)`, of which `up` makes 7: §4.6, "When a function
    // is called with a union value and an overload exists for every member, the call
    // dispatches on the value's tag."
    let mut programs = Vec::new();
    for (errors, links) in [(5, 12), (14, 12), (14, 3), (5, 40), (24, 16)] {
        for turned in [false, true] {
            let name = format!("growing-{errors}-{links}-{turned}");
            programs.push((name, growing(errors, links, turned)));
        }
    }
    all_print(&programs, "7\n");
}

/// A type without fields that reads `limit` when a value is made, by its condition, or
/// goes, by its handler.
const MARKS: [(&str, &str); 2] = [
    ("condition", "type Mark() where limit > 0 // !E0473\n"),
    (
        "handler",
        "opaque type Mark()\n  on Dispose { m -> printLine(\"gone {limit}\") } // !E0473\n",
    ),
];

#[test]
fn a_value_that_makes_a_record_without_fields_depends_on_what_that_runs() {
    // §3.2: such a type has "exactly one value, written by its name", so `Mark` is a
    // value of it, as `Mark()` is where that may be written. §3.10.1: a value that is
    // constructed is checked by its `where` condition. §11.5: "When a value is removed,
    // the runtime runs its `Dispose[T]` handler". §5.5: module-level values "are
    // evaluated at compile time or once on first use". So `limit` needs `made`, which
    // needs `limit`. It is reported where `limit` is read. Only a check is asked for: a
    // program that is accepted here calls itself without end.
    let mut wrong = Vec::new();
    for (what, mark) in MARKS {
        for (way, statement, rest) in [
            ("binding", "let m = $M", ""),
            (
                "argument",
                "let m = take($M)",
                "fn take(m: Mark) -> Int { 1 }\n",
            ),
            ("field", "let m = Box(m: $M)", "type Box(m: Mark)\n"),
            (
                "default",
                "let m = Box(n: 1)",
                "type Box(n: Int, m: Mark = $M)\n",
            ),
            ("list", "let m = [$M]", ""),
            ("result", "let m = give()", "fn give() -> Mark { $M }\n"),
            (
                "branch",
                "let m: Int | Mark = if 1 == 1 { $M } else { 1 }",
                "",
            ),
        ] {
            for (written, value) in [("name", "Mark"), ("call", "Mark()")] {
                let made = format!("fn made() -> Int {{\n  {statement}\n  1\n}}\n");
                let made = made.replace("$M", value);
                let rest = format!("{}\nfn main() -> () {{ }}\n", rest.replace("$M", value));
                let name = format!("fieldless-{what}-{way}-{written}");
                let mut programs = orders(&name, [mark, "let limit = made()\n", &made], &rest);
                if way != "binding" {
                    programs.truncate(1);
                }
                for (name, app) in programs {
                    wrong.extend(wrong_places(&name, &[("app.crag", &app)], &[]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_record_without_fields_that_is_only_named_as_a_type_runs_nothing() {
    // §5.5, as above: nothing here makes a `Mark`, so `limit` does not need itself. In a
    // type and in a pattern (§7.2) the name is no value.
    let mut wrong = Vec::new();
    for (what, mark) in MARKS {
        let mark = mark.replace(" // !E0473", "");
        let made = "fn made() -> Int {\n  let x: Int | Mark = 1\n  \
                    case x {\n    n: Int -> n\n    Mark -> 2\n  }\n}\n";
        let main = "fn main() -> () { printLine(\"{limit}\") }\n";
        let parts = [&mark, "let limit = made()\n", made];
        let programs = orders(&format!("fieldless-type-{what}"), parts, main);
        wrong.extend(wrong_orders(&programs, "1\n"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Two overloads of `size`, of which the one for `K` calls `step`.
const SIZES: &str = "type K(n: Int)\n\nfn size(s: Str) -> Int { s.byteCount() }\n\n\
                     fn size(k: K) { step(k.n) }\n";

/// The ways `step` gives `size` a value: `$V`.
const GIVEN: [(&str, &str); 5] = [
    ("plain", "size($V) // @close"),
    ("argument", "Int.size($V) // @close"),
    ("bound", "let v = $V // @close\n  Int.size(v) // @close"),
    (
        "arm",
        "Int.size(case n { // @close\n    0 -> $V // @close\n    _ -> \"cd\"\n  })",
    ),
    (
        "pattern",
        "case $V { // @close\n    v: Str -> Int.size(v) // @close\n  }",
    ),
];

#[test]
fn a_recursive_group_has_only_the_functions_whose_types_depend_on_each_other() {
    // §3.13.1: "Functions form a recursive group when inferring their success types
    // depends on each other, including through every overload the return-type filter must
    // compare", and "the diagnostic names every member missing one and the call that links
    // them". `pick` and `step` call each other. `pick` gives a `Str`, which `size(k: K)`
    // does not take (§5.6.1: "A call is resolved statically from argument types"), so
    // `step` does not depend on it, and the other `size` states its type.
    let mut wrong = Vec::new();
    for (way, body) in GIVEN {
        for written in [[false, false], [false, true], [true, false], [true, true]] {
            let missing: Vec<&str> = ["pick", "step"]
                .into_iter()
                .zip(written)
                .filter_map(|(name, written)| (!written).then_some(name))
                .collect();
            let results = [" -> Str", " -> Int"];
            let [of_pick, of_step] = [0, 1].map(|at| if written[at] { results[at] } else { "" });
            let pick = format!(
                "fn pick(n: Int){of_pick} {{\n  \
                 if n > 0 {{ let m = step(n - 1) }} // @link\n  \"ab\"\n}}\n"
            );
            let body = body.replace("$V", "pick(n)");
            let step = format!("fn step(n: Int){of_step} {{\n  {body}\n}}\n");
            let main = "fn main() -> () { printLine(\"{size(K(n: 2)) > 0}\") }\n";
            let name = format!("depends-{way}-{}", missing.join("-"));
            let mut programs = orders(&name, [SIZES, &pick, &step], main);
            if way != "argument" {
                programs.truncate(1);
            }
            if missing.is_empty() {
                wrong.extend(wrong_orders(&programs, "True\n"));
                continue;
            }
            for (name, app) in &programs {
                wrong.extend(wrong_group(name, app, &missing));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_argument_that_is_not_defined_makes_no_function_recursive() {
    // §3.13.1, as above: whether `step` is in a group with `size(k: K)` depends on
    // whether that overload takes the argument (§5.6.1, as above). With a `Str` it does
    // not, and the program is correct. An undefined name has no type, so nothing says
    // that the functions are recursive, and the only error is the name.
    let mut wrong = Vec::new();
    let main = "fn main() -> () { }\n";
    let mut programs = Vec::new();
    for (way, body) in GIVEN {
        for (value, code) in [("\"ab\"", ""), ("nope", " // !E0201")] {
            // The name is refused on the line that has it.
            let lines = body.lines().map(|line| match line.contains("$V") {
                true => line.replace("$V", value).replace(" // @close", code),
                false => line.to_string(),
            });
            let body = lines.collect::<Vec<_>>().join("\n");
            let step = format!("fn step(n: Int) {{\n  {body}\n}}\n");
            programs.push((format!("undefined-{way}-{}", value.trim_matches('"')), step));
        }
    }
    for (way, step) in [
        ("type", "fn step(n: Nope) { // !E0202\n  Int.size(n)\n}\n"),
        (
            "arm-type",
            "fn step(n: Int) {\n  case n {\n    v: Nope -> Int.size(v) // !E0202\n    \
             _ -> 1\n  }\n}\n",
        ),
    ] {
        programs.push((format!("undefined-{way}"), step.to_string()));
    }
    for (name, step) in &programs {
        for (name, app) in orders(name, [SIZES, step, main], "") {
            wrong.extend(wrong_places(&name, &[("app.crag", &app)], &[]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_circle_is_not_reported_beside_the_mistake_that_hides_the_argument() {
    // Ruling 25: "one mistake gives one error". §3.13.1 makes two functions a recursive
    // group where inference must compare an overload, and §5.6.1 resolves a call "from
    // argument types", so nothing says that `step` needs the `size` of a `K` while the
    // type of the argument is not known. With a `Str` it does not. The same programs in
    // one module each, as `each_mistake_beside_an_overload_set_gives_its_one_error` has
    // many cases in one.
    let k = "type K(n: Int)\n\nfn size(s: Str) -> Int { s.byteCount() }\n\n";
    let mut wrong = Vec::new();
    for (name, circle, step) in [
        (
            "control",
            " -> Int",
            "fn step(n: Int) { Int.size(\"ab\") }\n",
        ),
        (
            "qualified",
            " -> Int",
            "fn step(n: Int) { Int.size(nope) } // !E0201\n",
        ),
        (
            "expected",
            " -> Int",
            "fn step(n: Int) {\n  let r: Int = size(nope) // !E0201\n  r\n}\n",
        ),
        (
            "value",
            "",
            "fn step(n: Int) {\n  let f: (Nope) -> Int = size // !E0202\n  1\n}\n",
        ),
    ] {
        let app = format!("{k}fn size(k: K){circle} {{ step(k.n) }}\n\n{step}");
        let name = format!("hidden-{name}");
        wrong.extend(wrong_places(&name, &[("app.crag", &app)], &[]));
    }

    // `pick` is recursive and states no result: its own error, which names only it.
    let app = format!(
        "{k}fn size(k: K) -> Int {{ step(k.n) }}\n\n\
         fn pick(n: Int) {{ if n > 0 {{ pick(n - 1) }} else {{ \"ab\" }} }} // @link\n\n\
         fn step(n: Int) {{ Int.size(pick(n)) }}\n"
    );
    wrong.extend(wrong_group("hidden-failed", &app, &["pick"]));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_named_argument_hides_no_more_than_a_positional_one() {
    // §6.6 names the arguments of an ordinary function ("clamp(_, min: 0, max: 100)"),
    // which says nothing else than their order does. So both calls have the same errors.
    // `nope` is the one mistake (ruling 25), also where `size` is overloaded: that the
    // `T` of `apply` is not known follows from it, and is not reported with one `size`.
    let head = "type K(n: Int)\n\nfn apply[T](v: T, f: (T) -> Int) -> Int { f(v) }\n\n\
                fn size(s: Str) -> Int { s.byteCount() }\n\n";
    let circle = "fn size(k: K) { step(k.n) }\n";
    let none = "fn other(k: K) { step(k.n) }\n";
    let codes = |name: &str, other: &str, call: &str| {
        let app = format!("{head}{other}\nfn step(n: Int) {{ {call} }}\n");
        let found = places(&format!("naming-{name}"), &[("app.crag", &app)]).unwrap();
        let mut codes: Vec<_> = found
            .into_iter()
            .map(|(_, at, code, _)| (at, code))
            .collect();
        codes.sort();
        codes
    };
    let mut wrong = Vec::new();
    for (value, expected) in [("\"ab\"", &[][..]), ("nope", &[(9, "E0201".to_string())])] {
        let positional = format!("apply({value}, size)");
        let named = format!("apply(v: {value}, f: size)");
        for (name, other, call) in [
            ("single", none, &positional),
            ("single-named", none, &named),
            ("overloaded", circle, &positional),
            ("overloaded-named", circle, &named),
        ] {
            let found = codes(name, other, call);
            if found != expected {
                wrong.push(format!("{name}: {call}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The ways `step` uses the overloaded `size`. In place of `$V` is the argument, and the
/// mark of its line is at its end.
const USES: [(&str, &str); 11] = [
    ("positional", "size#($V)"),
    ("named", "size#(x: $V)"),
    ("method", "$V.size#()"),
    ("qualified", "Int.size#($V)"),
    ("qualified named", "Int.size#(x: $V)"),
    ("expected", "let r: Int = size#($V)"),
    ("expected named", "let r: Int = size#(x: $V)"),
    ("expected method", "let r: Int = $V.size#()"),
    ("bound", "let v = $V$M\n  Int.size#(v)"),
    ("passed on", "apply($V, size#)"),
    ("value", "let f: ($V) -> Int = size#"),
];

/// What `size` is given.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Given {
    /// What the overload that ends the circle takes.
    Text,
    /// What the overload on the circle takes.
    Own,
    UndefinedName,
    UnknownType,
    /// The result of a function that is recursive and states none.
    Recursive,
    /// The result of a function whose body has the mistake.
    Failed,
}

/// The functions of one case, their names ending in `at`, and the names E0472 asks to
/// state their types, if `step` and `size` are a circle. `written` are the results of the
/// two `size`, the one on the circle second. None where there is no such case.
fn overload_case(
    at: usize,
    (way, call): (&str, &str),
    given: Given,
    written: [bool; 2],
    circle_first: bool,
) -> Option<(String, Vec<String>)> {
    // `mark` is that of the line with the argument.
    let (value, mark, before, function) = match given {
        Given::Text => ("\"ab\"", "", "", ""),
        Given::Own => ("K(n: n)", "", "", ""),
        Given::UndefinedName => ("nope", " // !E0201", "", ""),
        Given::UnknownType => ("u", "", "  let u: Nope = n // !E0202\n", ""),
        Given::Recursive => (
            "pick#(n)",
            "",
            "",
            "fn pick#(n: Int) { if n > 0 { pick#(n - 1) } else { \"ab\" } } // !E0472\n",
        ),
        Given::Failed => (
            "bad#(n)",
            "",
            "",
            "fn bad#(n: Int) {\n  nope // !E0201\n}\n",
        ),
    };
    let (value, mark, before) = match (way, given) {
        // A type is named here. Whether `step` is in a circle with a function that is only
        // named, with the type of the value written, is not said.
        ("value", Given::Text) => ("Str", "", ""),
        ("value", Given::UnknownType) => ("Nope", " // !E0202", ""),
        ("value", _) => return None,
        // `apply` takes a `Str`.
        ("passed on", Given::Own) => return None,
        _ => (value, mark, before),
    };
    let body = call.replace("$V", value);
    let body = match body.contains("$M") {
        true => body.replace("$M", mark),
        false => format!("{body}{mark}"),
    };
    let last = match call.split_whitespace().nth(1) {
        Some("r:") => "\n  r",
        Some("f:") => "\n  1",
        _ => "",
    };
    let results = written.map(|written| if written { " -> Int" } else { "" });
    let text = format!("fn size#(x: Str){} {{ x.byteCount() }}\n", results[0]);
    let own = format!("fn size#(x: K){} {{ step#(x.n) }}\n", results[1]);
    let sizes = match circle_first {
        true => [own, text],
        false => [text, own],
    };
    let case = format!(
        "{}{function}fn step#(n: Int) {{\n{before}  {body}{last}\n}}\n\n",
        sizes.concat()
    );
    let mut missing = Vec::new();
    if given == Given::Own {
        missing.push(format!("step{at}"));
        if !written[1] {
            missing.push(format!("size{at}"));
        }
    }
    if given == Given::Recursive {
        missing.push(format!("pick{at}"));
    }
    Some((case.replace('#', &at.to_string()), missing))
}

#[test]
fn each_mistake_beside_an_overload_set_gives_its_one_error() {
    // Ruling 25, §3.13.1 and §5.6.1, as in the single programs above, over what an
    // overload set can look like and how a function of it can be used. `size(x: K)` and
    // `step` call each other. With a `K` they are a recursive group, and "each member
    // states its success type, even where one written type would already break the cycle;
    // the diagnostic names every member missing one". With a `Str` they are none, and the
    // program is correct. With an argument whose type a mistake hides, the mistake is the
    // one error. The cases of a module share nothing but `K` and `apply`.
    let head = "type K(n: Int)\n\nfn apply(v: Str, f: (Str) -> Int) -> Int { f(v) }\n\n";
    let mut wrong = Vec::new();
    for given in [
        Given::Text,
        Given::Own,
        Given::UndefinedName,
        Given::UnknownType,
        Given::Recursive,
        Given::Failed,
    ] {
        let mut app = head.to_string();
        // Of each case: what it is, its lines, and whom E0472 should name.
        let mut cases = Vec::new();
        for way in USES {
            for written in [[true, true], [true, false], [false, true], [false, false]] {
                for circle_first in [false, true] {
                    let at = cases.len();
                    let Some((text, missing)) =
                        overload_case(at, way, given, written, circle_first)
                    else {
                        continue;
                    };
                    let start = app.lines().count() + 1;
                    app.push_str(&text);
                    let lines = start..app.lines().count() + 1;
                    let what = format!("{given:?}, {}, {written:?}, {circle_first}", way.0);
                    cases.push((what, lines, missing, text));
                }
            }
        }
        let found = match places(&format!("sets-{given:?}"), &[("app.crag", &app)]) {
            Ok(found) => found,
            Err(message) => {
                wrong.push(message);
                continue;
            }
        };
        let marked = stated(&[("app.crag", &app)]);
        let mut placed = 0;
        for (what, lines, missing, text) in cases {
            let own: Vec<_> = found.iter().filter(|d| lines.contains(&d.1)).collect();
            placed += own.len();
            let codes: Vec<_> = own.iter().map(|d| (d.1, d.2.as_str())).collect();
            let expected: Vec<_> = marked
                .iter()
                .filter(|(_, line, _)| lines.contains(line))
                .map(|(_, line, code)| (*line, code.as_str()))
                .collect();
            // Which call of a circle is named is not said.
            let right = match given {
                Given::Own => codes.len() == 1 && codes[0].1 == "E0472",
                _ => codes == expected,
            };
            let named = own.iter().filter(|d| d.2 == "E0472").all(|d| {
                let mut asked = asked_to_state(&d.3);
                let mut missing: Vec<_> = missing.iter().map(String::as_str).collect();
                asked.sort();
                missing.sort();
                asked == missing
            });
            if !right || !named {
                wrong.push(format!("{what}:\n{text}  found {own:?}"));
            }
        }
        assert_eq!(
            placed,
            found.len(),
            "{given:?}: beside the cases: {found:?}"
        );
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn errors_that_nest_settle_at_the_depth_the_program_stops_them() {
    // §3.13.2: the errors "grow by the errors the bodies produce until nothing changes".
    // `up[T]` gives an `E` of what it takes, so each time around nests one `E` more, until
    // `x` is a `U` of the last size. Then the other `up` takes it, and "a concrete type
    // beats a type parameter" (§5.6.1, specificity, item 1), and it gives back only what
    // it got. Before that it takes neither `x` nor `f` (§3.13.3). `r(0)` gives an `E`.
    let mut programs = Vec::new();
    for size in [3, 12, 20, 30] {
        let mut app = String::from("import std.io\n\ntype E[T](..Error, v: T)\n");
        for at in 1..=size {
            let held = match at {
                1 => "Int".to_string(),
                _ => format!("U{}", at - 1),
            };
            app.push_str(&format!("type U{at} = Int | E[{held}]\n"));
        }
        app.push_str(&format!(
            "\nfn skip[T](x: T) -> (T) -> Int {{ {{ y -> 0 }} }}\n\n\
             fn up[T](x: T, f: (T) -> Int) -> Int {{ return E(v: x) }}\n\n\
             fn up(x: U{size}, f: (U{size}) -> Int) -> Int {{\n  \
             let v = x else e {{ return e }}\n  v\n}}\n\n\
             fn r(n: Int) -> Int {{\n  if n == 0 {{ return E(v: 1) }}\n  \
             let x = r(n - 1)\n  up(x, skip(x))\n}}\n\n\
             fn main() -> () {{\n  case r(0) {{\n    v: Int -> printLine(\"{{v}}\")\n    \
             _ -> printLine(\"failed\")\n  }}\n}}\n"
        ));
        programs.push((format!("nested-{size}"), app));
    }
    all_print(&programs, "failed\n");
}

#[test]
fn errors_that_nest_without_end_are_refused_soon() {
    // §3.13.2: what the errors of a group gather comes "from a finite set of declared
    // types, so this terminates". Here each function gives an `E` or an `F` of what the
    // next one gives, so no finite union holds the errors of `r0`, and the program can't
    // be accepted. Which error it is, is not said. It runs in a process of its own, as it
    // may have to be killed. The time is many times what other programs of this size take.
    const LIMIT: Duration = Duration::from_secs(20);
    let mut app = String::from("type E[T](..Error, v: T)\n\ntype F[T](..Error, v: T)\n\n");
    for at in 0..8 {
        let next = (at + 1) % 8;
        let error = ["F", "E"][at % 2];
        app.push_str(&format!(
            "fn r{at}(n: Int) -> Int {{\n  let x = r{next}(n)\n  \
             if n == 3 {{ return {error}(v: x) }}\n  x\n}}\n\n"
        ));
    }
    app.push_str("fn main() -> () { }\n");
    let dir = common::project("forms-endless", &files(&[("app.crag", &app)]));
    let [out, err] = ["stdout", "stderr"].map(|name| dir.join(name));
    let mut child = Command::new(env!("CARGO_BIN_EXE_crag"))
        .arg("run")
        .current_dir(&dir)
        .env("CRAG_HOME", dir.join("home"))
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() >= LIMIT {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = [out, err].map(|path| std::fs::read_to_string(path).unwrap());
    let text = text.concat();
    let _ = std::fs::remove_dir_all(&dir);
    let status = status.unwrap_or_else(|| panic!("still checking after {LIMIT:?}"));
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(
        text.contains("error[E") && !text.contains("E0901") && !text.contains("panicked"),
        "{text}"
    );
}
