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

/// What is wrong with the diagnostics of the modules: they should be those the
/// lines state, and the message of each E0526 should have all of `names` in it.
fn wrong_places(name: &str, modules: &[(&str, &str)], names: &[&str]) -> Option<String> {
    let found = common::diagnose_places(&format!("forms-{name}"), &files(modules));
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
    let found = common::diagnose_places("forms-two", &files(&[("app.crag", &app)]));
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
    let found = common::diagnose_places(&format!("forms-{name}"), &files(&modules));
    let right = match &found[..] {
        [(path, line, code, message)] => {
            let text = app.lines().nth(line.saturating_sub(1)).unwrap_or("");
            // "…, so `a` and `b` must state their success types"
            let after = message.rsplit(", so ").next().unwrap_or("");
            path == "app.crag"
                && code == "E0472"
                && (text.contains("// @link") || text.contains("// @close"))
                && ["show", "equals", "compare", "close", "told"]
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
    let found = common::diagnose_places("forms-handler-two", &files(&[("app.crag", &app)]));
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
