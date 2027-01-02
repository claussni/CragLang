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

//! What an `is` clause may name, on a type, after a `cLib` import and after a
//! C signature (Specification §3.10, §3.11, §16.3, §16.4, §23.2; plan
//! `unknown-markers`).
//!
//! The specification lists what may stand in each place. That any other name
//! is an error is ruling 59 (`docs/agents/decisions.md`): "any other name is a
//! compile error, on a type, on a `cLib` import and on a C signature. `is not`
//! takes forms and markers for types. A protocol (today a resource form) can't
//! be banned: a type has one only by naming it, so there is nothing to
//! forbid." The code is E0517.
//!
//! The programs write `Solid`, the name that the compiler has today for the
//! marker `Safe` (§3.11, B.2). No test here says what `is Safe` does.
//!
//! The last tests are about the rest of a C signature: its types (§16.1, §16.2)
//! and the names of its parameters (§5.4, §16.3; ruling 60).

mod common;

use std::fs;
use std::process::Command;

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\n";

/// The manifest of the programs that import C functions, and its `sbom.crag`.
const C_MANIFEST: &str = "package demo 0.1\nruntime 0.0\n\
                          native c \"libc.so.6\"\nnative m \"libm.so.6\"\n\
                          native p \"libpthread.so.0\"\nnative d \"libdl.so.2\"\n";
const C_SBOM: &str = "native demo c \"libc.so.6\"\nnative demo m \"libm.so.6\"\n\
                      native demo p \"libpthread.so.0\"\nnative demo d \"libdl.so.2\"\n";

/// An ordinary form in a module of its own, `demo.lib`.
const LIB: &str = "pub form Tagged[T] {\n  tag(x: T) -> Int\n}\n";

/// An error in `app.crag`: its line, and words that its message has.
type Refused = (usize, &'static str);

/// Whether the message has the words, and not only as a part of longer ones.
fn says(message: &str, words: &str) -> bool {
    let inside = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    message.match_indices(words).any(|(at, _)| {
        !inside(message[..at].chars().next_back())
            && !inside(message[at + words.len()..].chars().next())
    })
}

/// What is wrong with the diagnostics of a project, which are to be exactly
/// the errors given, each with the code `stated`.
fn wrong(name: &str, files: &[(&str, &str)], stated: &str, refused: &[Refused]) -> Option<String> {
    common::watchdog(600, "the marker checks hung");
    let mut found = common::diagnose_places(&format!("markers-{name}"), files);
    found.sort();
    let as_stated = found.len() == refused.len()
        && found
            .iter()
            .zip(refused)
            .all(|((path, line, code, message), (at, words))| {
                path == "app.crag" && code == stated && line == at && says(message, words)
            });
    (!as_stated).then(|| {
        let (_, app) = files.iter().find(|(path, _)| *path == "app.crag").unwrap();
        format!("{app}\n  expected {stated} at {refused:?}\n  found {found:?}\n")
    })
}

/// Asserts that each program, a module `app.crag` beside `LIB`, is refused
/// with exactly the errors given, or accepted if there are none.
fn assert_each(name: &str, programs: &[(&str, &[Refused])]) {
    let wrong: Vec<String> = programs
        .iter()
        .filter_map(|(app, refused)| {
            let files = [
                ("package.crag", MANIFEST),
                ("app.crag", *app),
                ("lib.crag", LIB),
            ];
            wrong(name, &files, "E0517", refused)
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} wrong:\n{}",
        wrong.len(),
        programs.len(),
        wrong.join("\n")
    );
}

/// Asserts the same of one program with C imports and the other modules given.
fn assert_c(name: &str, app: &str, others: &[(&str, &str)], refused: &[Refused]) {
    let mut files = vec![
        ("package.crag", C_MANIFEST),
        ("sbom.crag", C_SBOM),
        ("app.crag", app),
    ];
    files.extend_from_slice(others);
    if let Some(wrong) = wrong(name, &files, "E0517", refused) {
        panic!("{wrong}");
    }
}

/// Asserts that each program with C imports is refused with exactly the errors
/// given, each with the code `stated`.
fn assert_each_c(name: &str, stated: &str, programs: &[(&str, &[Refused])]) {
    let wrong: Vec<String> = programs
        .iter()
        .filter_map(|(app, refused)| {
            let files = [
                ("package.crag", C_MANIFEST),
                ("sbom.crag", C_SBOM),
                ("app.crag", *app),
            ];
            wrong(name, &files, stated, refused)
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Asserts that `main` of a program with C imports, a module `app.crag` beside
/// `lib`, runs to its end and prints the text given.
fn assert_prints(name: &str, app: &str, lib: &str, expected: &str) {
    common::watchdog(600, "the marker checks hung");
    let root = common::project(
        &format!("markers-{name}"),
        &[
            ("package.crag", &format!("{C_MANIFEST}main demo.app\n")),
            ("sbom.crag", C_SBOM),
            ("app.crag", app),
            ("lib.crag", lib),
        ],
    );
    let ran = Command::new(env!("CARGO_BIN_EXE_crag"))
        .arg("run")
        .current_dir(&root)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&root);
    let printed = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success() && printed == expected, "{ran:?}");
}

/// §3.10 item 4: an `is` clause takes "`is` markers and protocols (§3.11,
/// §23.2)". `Banana` is neither, so it is an error (ruling 59).
#[test]
fn an_unknown_marker_is_refused() {
    assert_each(
        "unknown",
        &[
            ("type P(x: Int) is Banana\n", &[(1, "Banana")]),
            // The error is at the marker, not at the declaration.
            ("type P(x: Int)\n  is Banana\n", &[(2, "Banana")]),
        ],
    );
}

/// §3.10: "Several forms, markers or conditions are grouped in braces,
/// `is { Safe, Secret }`, with items separated by commas, newlines or both."
/// Each item is one name, so each unknown one is an error of its own, and the
/// true marker beside it is none (ruling 59).
#[test]
fn each_unknown_marker_in_braces_is_refused() {
    assert_each(
        "braces",
        &[
            ("type P(x: Int) is { Solid, Banana }\n", &[(1, "Banana")]),
            ("type P(x: Int) is { Banana, Solid }\n", &[(1, "Banana")]),
            (
                "type P(x: Int) is {\n  Banana\n  Solid\n  Cherry\n}\n",
                &[(2, "Banana"), (4, "Cherry")],
            ),
        ],
    );
}

/// §3.11: "A negated marker, `is not F`, forbids a form." `Banana` is no form,
/// and `is not` takes only "forms and markers for types" (ruling 59).
#[test]
fn a_negated_unknown_marker_is_refused() {
    assert_each(
        "negated",
        &[
            ("type P(x: Int) is not Banana\n", &[(1, "Banana")]),
            (
                "distinct type P(x: Int) is { Secret, not Banana }\n",
                &[(1, "Banana")],
            ),
        ],
    );
}

/// §23.2: "`is` takes no form except to ban it (`is not F`)". The message
/// shows the ban, which is how the clause may name the form.
#[test]
fn an_ordinary_form_is_refused_unless_banned() {
    assert_each(
        "form",
        &[
            ("type P(x: Int) is Show\n", &[(1, "is not Show")]),
            (
                "form Sized[T] {\n  size(x: T) -> Int\n}\n\ntype P(x: Int) is Sized\n",
                &[(5, "is not Sized")],
            ),
        ],
    );
}

/// §3.11: "The markers that describe types — `Safe`, `Pure`, `Secret`,
/// `Storable`, `Immediate`, `Deferred` and `Resource`". A type or a type
/// parameter is none of them, and no form that `is not` could forbid
/// (ruling 59).
#[test]
fn a_type_is_no_marker() {
    assert_each(
        "type",
        &[
            ("type P(x: Int) is Int\n", &[(1, "Int")]),
            ("type P(x: Int) is not Int\n", &[(1, "Int")]),
            ("type P[T](x: T) is T\n", &[(1, "T")]),
            ("type P[T](x: T) is not T\n", &[(1, "T")]),
        ],
    );
}

/// §3.11, after the markers that describe types: "The others describe foreign
/// libraries and functions." §3.6.3, of `Never`: "It is a compiler-known
/// marker, like `Pure` (§3.14), stating that a function never returns
/// normally". So none of them has a meaning on a type (ruling 59).
#[test]
fn a_marker_of_libraries_or_functions_is_refused_on_a_type() {
    assert_each(
        "foreign",
        &[
            ("type P(x: Int) is Errno\n", &[(1, "Errno")]),
            ("type P(x: Int) is ThreadSafe\n", &[(1, "ThreadSafe")]),
            ("type P(x: Int) is not Errno\n", &[(1, "Errno")]),
            ("type P(x: Int) is Never\n", &[(1, "Never")]),
        ],
    );
}

/// §3.11: "A marker is a type constraint with no definition beyond its name."
/// So it takes no type arguments, and a type in parentheses is none.
#[test]
fn a_marker_is_a_plain_name() {
    assert_each(
        "plain",
        &[
            ("type P(x: Int) is Solid[Int]\n", &[(1, "Solid")]),
            ("type P(x: Int) is (Int)\n", &[(1, "Int")]),
        ],
    );
}

/// Ruling 59: "A protocol (today a resource form) can't be banned: a type has
/// one only by naming it, so there is nothing to forbid." §23.2's table has
/// the reason, under "A type gets it": "only by naming it with `is`".
#[test]
fn a_protocol_cannot_be_banned() {
    assert_each(
        "protocol",
        &[
            (
                "import std.resource\n\ntype P(x: Int) is not Closable\n",
                &[(3, "Closable")],
            ),
            (
                "form Ends[T] {\n  consume end(x: T) -> ()\n}\n\ntype P(x: Int) is not Ends\n",
                &[(5, "Ends")],
            ),
        ],
    );
}

/// §19.3: "No other module is implicit", and of `Closable` and its kind: "A
/// module imports them where it declares or uses them." Without the import the
/// name has no meaning (ruling 59); `names_in_scope_are_accepted` has the same
/// clauses with it.
#[test]
fn a_form_or_protocol_that_is_not_imported_is_refused() {
    assert_each(
        "import",
        &[
            ("opaque type P(x: Int) is Closable\n", &[(1, "Closable")]),
            ("type P(x: Int) is not Tagged\n", &[(1, "Tagged")]),
        ],
    );
}

/// "One mistake gives one error" (ruling 25). A misspelt protocol is not also
/// reported as a resource type that names none (§23.5.4, E0683) or as a false
/// `is Resource` (§3.11, E0687).
#[test]
fn a_misspelt_protocol_is_one_error() {
    // `Session` has no `close`: that of `Closable` is derived for a type that
    // holds a resource (§23.5.4).
    let holds = "import std.resource\n\n\
                 opaque type Res(n: Int) is Closable\n\n\
                 fn close(r: Res) -> () | CloseError { () }\n\n\
                 opaque type Session(r: Res, user: Str) is Closabel\n";
    let claims = "import std.resource\n\n\
                  opaque type Res(n: Int) is { Resource, Closabel }\n\n\
                  fn close(r: Res) -> () | CloseError { () }\n";
    assert_each(
        "misspelt",
        &[(holds, &[(7, "Closabel")]), (claims, &[(3, "Closabel")])],
    );
}

/// §16.4: "Each foreign library carries a thread-safety marker", and its table
/// has `ThreadUnsafe`, `ThreadSafe` and `ThreadBound`. Any other name after
/// the import, and any `not`, is an error (ruling 59). The message names the
/// markers that may stand there.
#[test]
fn only_a_thread_safety_marker_marks_a_c_library() {
    assert_c(
        "library",
        "import std.c\n\n\
         import cLib(\"c\").{ getpid() -> CInt } is ThreadSfae\n\
         import cLib(\"m\").{ cos(x: Float) -> Float } is Errno\n\
         import cLib(\"p\").{ pthread_self() -> CULong } is Solid\n\
         import cLib(\"d\").{ dlerror() -> Str } is not ThreadSafe\n",
        &[],
        &[
            (3, "ThreadSafe"),
            (4, "ThreadSafe"),
            (5, "ThreadSafe"),
            (6, "ThreadSafe"),
        ],
    );
}

/// "One mistake gives one error" (ruling 25). §16.4: "every import of the same
/// library must state the same marker, a missing one counting as
/// `ThreadUnsafe`" (E0752); a misspelt marker is not a missing one.
#[test]
fn a_misspelt_thread_safety_marker_is_one_error() {
    assert_c(
        "threading",
        "import std.c\n\nimport cLib(\"c\").{ getpid() -> CInt } is ThreadSfae\n",
        &[(
            "other.crag",
            "import std.c\n\nimport cLib(\"c\").{ getppid() -> CInt } is ThreadSafe\n",
        )],
        &[(3, "ThreadSafe")],
    );
}

/// §16.3: "`errno` capture is opt-in with the marker `is Errno` after a
/// function's signature in the import (§16.1)." No other marker has a meaning
/// there, `Pure` included, and nothing is negated there (ruling 59). The
/// message names the one that may stand there.
#[test]
fn only_errno_marks_a_c_function() {
    assert_c(
        "signature",
        "import std.c\n\n\
         import cLib(\"c\").{\n  \
           getpid() -> CInt is Erno,\n  \
           getppid() -> CInt is ThreadSafe,\n  \
           getuid() -> CUInt is Pure,\n  \
           geteuid() -> CUInt is not Errno,\n\
         } is ThreadSafe\n",
        &[],
        &[(4, "Errno"), (5, "Errno"), (6, "Errno"), (7, "Errno")],
    );
}

/// §3.11: "The markers that describe types — `Safe`, `Pure`, `Secret`,
/// `Storable`, `Immediate`, `Deferred` and `Resource`", each where it is true.
/// A11.4: "the marker `is Flat` asserts that a type is stored inline".
#[test]
fn every_marker_for_types_is_accepted() {
    assert_each(
        "markers",
        &[
            ("type P(x: Int) is Solid\n", &[]),
            ("type P(f: ((Int) -> Int is Pure)) is Pure\n", &[]),
            ("distinct type P(x: Int) is Secret\n", &[]),
            ("type P(x: Int) is Storable\n", &[]),
            (
                "opaque type P(x: Int) is Immediate on Dispose drops\n\n\
                 fn drops(p: P) -> () { () }\n",
                &[],
            ),
            (
                "opaque type P(x: Int) is Deferred on Dispose drops\n\n\
                 fn drops(p: P) -> () { () }\n",
                &[],
            ),
            (
                "import std.resource\n\n\
                 opaque type P(x: Int) is { Resource, Closable }\n\n\
                 fn close(p: P) -> () | CloseError { () }\n",
                &[],
            ),
            ("type P(x: Int) is Flat\n", &[]),
            ("type P(x: Int) is { Solid, Storable, Flat }\n", &[]),
        ],
    );
}

/// §3.11: "A negated marker, `is not F`, forbids a form", with the example
/// `is { Secret, not Show, not Hash }`; "`is not Storable` keeps a type out of
/// every store". "`is not` takes forms and markers for types" (ruling 59).
#[test]
fn banned_forms_and_negated_markers_are_accepted() {
    assert_each(
        "bans",
        &[
            ("type P(x: Int) is not Show\n", &[]),
            (
                "pub distinct type Password(raw: Bytes) is { Secret, not Show, not Hash }\n",
                &[],
            ),
            (
                "form Sized[T] {\n  size(x: T) -> Int\n}\n\ntype P(x: Int) is not Sized\n",
                &[],
            ),
            ("type P(x: Int) is not Solid\n", &[]),
            ("type P(x: Int) is not Storable\n", &[]),
            ("type P(x: Int) is not Resource\n", &[]),
        ],
    );
}

/// §23.2: "A type becomes a resource type by naming the protocol in its `is`
/// clause (§3.10)". §19.3: "A module imports them where it declares or uses
/// them."
#[test]
fn names_in_scope_are_accepted() {
    assert_each(
        "scope",
        &[
            (
                "import std.resource\n\nopaque type P(x: Int) is Closable\n\n\
                 fn close(p: P) -> () | CloseError { () }\n",
                &[],
            ),
            (
                "form Ends[T] {\n  consume end(x: T) -> ()\n}\n\n\
                 opaque type P(x: Int) is Ends\n\nfn end(p: P) -> () { () }\n",
                &[],
            ),
            ("import demo.lib\n\ntype P(x: Int) is not Tagged\n", &[]),
        ],
    );
}

/// §16.4 has the three thread-safety markers, and says: "The marker follows
/// the closing brace of the `cLib` import (§16.1); without one, the library is
/// `ThreadUnsafe`." §16.3: "the marker `is Errno` after a function's
/// signature".
#[test]
fn the_markers_of_c_imports_are_accepted() {
    assert_c(
        "foreign",
        "import std.c\n\n\
         import cLib(\"c\").{\n  \
           close(fd: CInt) -> CInt is Errno,\n  \
           getpid() -> CInt,\n\
         } is ThreadSafe\n\
         import cLib(\"m\").{ cos(x: Float) -> Float } is ThreadUnsafe\n\
         import cLib(\"p\").{ pthread_self() -> CULong } is ThreadBound\n\
         import cLib(\"d\").{ dlerror() -> Str }\n",
        &[],
        &[],
    );
}

/// §16.1: "The standard module `std.c` provides the C-level types", and §16.5
/// declares the struct behind a pointer: "`type DbHandle` // a tag type (§3.2)
/// standing for the C struct, used only behind CPtr". `Banana` is neither
/// provided nor declared, so it names no type (E0202), once in each place.
#[test]
fn an_unknown_type_in_a_c_signature_is_refused() {
    let programs: [(&str, &[Refused]); 3] = [
        (
            "import std.c\n\n\
             import cLib(\"c\").{\n  abs(\n    x: Banana,\n  ) -> CInt,\n}\n",
            &[(5, "Banana")],
        ),
        (
            "import std.c\n\nimport cLib(\"c\").{ abs(x: CInt) -> Banana }\n",
            &[(3, "Banana")],
        ),
        (
            "import std.c\n\nimport cLib(\"c\").{ free(p: CPtr[Banana]) -> () }\n",
            &[(3, "Banana")],
        ),
    ];
    assert_each_c("c-type", "E0202", &programs);
}

/// §16.2: "Plain `CPtr` is `void*`." So an import may take and give one. §16.1:
/// "Every library and symbol a program imports is loaded when it starts,
/// before `main`", so the program runs to its end without calling them.
#[test]
fn a_plain_pointer_in_a_c_signature_is_accepted() {
    let app = "import std.c\nimport std.io\n\n\
               import cLib(\"c\").{\n  \
                 free(p: CPtr) -> (),\n  \
                 malloc(size: CSize) -> CPtr,\n\
               }\n\n\
               fn main() { printLine(\"ok\") }\n";
    assert_prints("plain-pointer", app, LIB, "ok\n");
}

/// Ruling 60: "Two parameters of one signature may not have the same name: that
/// is a compile error, since `COut` parameters become the fields of the result
/// record." §16.3: they "come back as fields of a result record, named as the
/// parameters and in their order". Each parameter that declares the name again
/// is one error (E0110), at that parameter and not at the first.
#[test]
fn a_parameter_name_used_twice_in_a_c_signature_is_refused() {
    let programs: [(&str, &[Refused]); 5] = [
        (
            "import std.c\n\n\
             import cLib(\"m\").{\n  pow(\n    x: Float,\n    x: Float,\n  ) -> Float,\n}\n",
            &[(6, "x")],
        ),
        (
            "import std.c\n\n\
             import cLib(\"m\").{\n  frexp(\n    x: Float,\n    x: COut[CInt],\n  ) -> Float,\n}\n",
            &[(6, "x")],
        ),
        (
            "import std.c\n\n\
             import cLib(\"c\").{\n  wait(\n    x: COut[CInt],\n    x: CInt,\n  ) -> CInt,\n}\n",
            &[(6, "x")],
        ),
        (
            "import std.c\n\n\
             import cLib(\"m\").{\n  sincos(\n    a: Float,\n    x: COut[Float],\n    \
             x: COut[Float],\n  ) -> (),\n}\n",
            &[(7, "x")],
        ),
        (
            "import std.c\n\n\
             import cLib(\"m\").{\n  fma(\n    x: Float,\n    x: Float,\n    x: Float,\n  ) -> Float,\n}\n",
            &[(6, "x"), (7, "x")],
        ),
    ];
    assert_each_c("c-twice", "E0110", &programs);
}

/// Ruling 60 is about "two parameters of one signature", so two functions of an
/// import may each have a parameter of the same name.
#[test]
fn two_c_functions_may_have_a_parameter_of_one_name() {
    let app = "import std.c\nimport std.io\n\n\
               import cLib(\"c\").{\n  abs(n: CInt) -> CInt,\n  labs(n: CLong) -> CLong,\n}\n\n\
               fn main() { printLine(\"{abs(-7)} {labs(-12345678901)}\") }\n";
    assert_prints("c-each", app, LIB, "7 12345678901\n");
}

/// Ruling 60: "a parameter of a C signature may have a name that is already in
/// scope." Here it is that of a `let` before the import and of one after it, of
/// a function, and of two imported functions. They keep their meaning, and a
/// `COut` parameter still names its field (§16.3).
#[test]
fn a_c_parameter_may_have_a_name_in_scope() {
    let lib = "pub fn base() -> Int { 20 }\n\npub fn power(n: Int) -> Int { n + 30 }\n";
    let app = "import std.c\nimport std.io\nimport demo.lib\n\n\
               let before = 1\n\n\
               import cLib(\"c\").{\n  \
                 abs(before: CInt) -> CInt,\n  \
                 labs(after: CLong) -> CLong,\n\
               }\n\
               import cLib(\"m\").{\n  \
                 fabs(twice: Float) -> Float,\n  \
                 pow(base: Float, power: Float) -> Float,\n  \
                 frexp(x: Float, exponent: COut[CInt]) -> Float,\n\
               }\n\n\
               let after = 2\n\n\
               let exponent = 3\n\n\
               fn twice(n: Int) -> Int { n * 2 }\n\n\
               fn main() {\n  \
                 printLine(\"{abs(-7)} {labs(-8)}\")\n  \
                 printLine(\"{fabs(-1.5) == 1.5} {pow(2.0, 3.0) == 8.0}\")\n  \
                 let parts = frexp(8.0)\n  \
                 printLine(\"{parts.result == 0.5} {parts.exponent}\")\n  \
                 printLine(\"{before} {after} {exponent} {twice(5)} {base()} {power(1)}\")\n\
               }\n";
    let printed = "7 8\nTrue True\nTrue 4\n1 2 3 10 20 31\n";
    assert_prints("c-scope", app, lib, printed);
}
