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

//! The example programs in `examples/`: each runs with `crag run`, passes
//! its tests and is formatted, and what it prints reaches the REPL. The
//! web example's test serves its page from a local server, so no test
//! needs the network.

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn watchdog() {
    common::watchdog(120, "the example tests hung");
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

/// The settings directory of a test, so the persisted code stays apart.
fn home(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("crag-examples-{name}-{}", std::process::id()))
}

fn spawn(name: &str, args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_crag"))
        .args(args)
        .current_dir(example(name))
        .env("CRAG_HOME", home(name))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn crag(name: &str, args: &[&str], stdin: &str) -> Output {
    let mut child = spawn(name, args);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        stdout(output),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// `crag test` and `crag fmt --check` pass in the example.
fn tested_and_formatted(name: &str) {
    let out = crag(name, &["test"], "");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains(" 0 failed"), "{}", text(&out));
    let out = crag(name, &["fmt", "--check"], "");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

#[test]
fn hello_prints_its_greeting() {
    watchdog();
    let out = crag("hello", &["run"], "");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(stdout(&out), "Hello, world!\n");
    tested_and_formatted("hello");
}

#[test]
fn files_prints_the_poem() {
    watchdog();
    let out = crag("files", &["run"], "");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let poem = std::fs::read_to_string(example("files").join("poem.txt")).unwrap();
    let numbered: String = poem
        .lines()
        .enumerate()
        .map(|(i, l)| format!("{}  {l}\n", i + 1))
        .collect();
    assert_eq!(stdout(&out), numbered);
    // A file named on the command line.
    let out = crag("files", &["run", "../hello/package.crag"], "");
    assert_eq!(
        stdout(&out),
        "1  package hello 0.1\n2  runtime 0.0\n3  \n4  main hello.main\n"
    );
    let out = crag("files", &["run", "missing.txt"], "");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "cannot read missing.txt: error 2\n");
    tested_and_formatted("files");
}

#[test]
fn web_fetches_from_a_local_server() {
    watchdog();
    tested_and_formatted("web");
}

#[test]
fn the_repl_shows_what_programs_print_in_order() {
    watchdog();
    let mut child = spawn("hello", &[]);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let shown = Arc::new(Mutex::new(String::new()));
    let reader = {
        let shown = shown.clone();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = stdout.read(&mut buf) {
                *shown.lock().unwrap() += &String::from_utf8_lossy(&buf[..n]);
            }
        })
    };
    stdin
        .write_all(
            b"import std.io\nimport hello.main\nprintLine(greeting(\"Ada\"))\n1 + 2\n:start\n",
        )
        .unwrap();
    // The app prints when it gets to it, and the REPL shows that at its
    // next prompt: ask how the app is doing until it has finished.
    while !shown.lock().unwrap().contains("the app finished\n") {
        stdin.write_all(b":status\n").unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(stdin);
    let status = child.wait().unwrap();
    reader.join().unwrap();
    let shown = shown.lock().unwrap().clone();
    assert_eq!(status.code(), Some(0), "{shown}");
    let ada = shown.find("Hello, Ada!\n").expect(&shown);
    let three = shown.find("3\n").expect(&shown);
    let app = shown.find("Hello, world!\n").expect(&shown);
    assert!(ada < three && three < app, "{shown}");
}

#[test]
fn the_repl_goes_to_an_example_with_cd() {
    watchdog();
    // Outside a project only `std` is there; `:cd` opens the example, and
    // the scratch image reads files from there.
    let input = "import hello.main\n:cd hello\nimport hello.main\ngreeting(\"Ada\")\n\
                 import std.io\nreadText(\"package.crag\")\n:cd\n:cd ../nowhere\n:cd ..\n";
    let out = crag("", &[], input);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let shown = stdout(&out);
    let hello = example("hello").canonicalize().unwrap();
    let examples = example("").canonicalize().unwrap();
    for expected in [
        "error: ".to_string(),
        format!("in {}, project hello\n", hello.display()),
        "\"Hello, Ada!\"\n".to_string(),
        "\"package hello 0.1\\nruntime 0.0\\n\\nmain hello.main\\n\"\n".to_string(),
        format!("{}\n", hello.display()),
        "error: cannot go to ../nowhere: ".to_string(),
        format!("in {}, outside a project\n", examples.display()),
    ] {
        assert!(shown.contains(&expected), "{expected:?} in {shown}");
    }
}
