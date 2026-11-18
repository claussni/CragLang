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

//! The workspace's gates (`docs/agents/README.md` lists what each catches).
//!
//!     cargo xtask check          every gate, the test suite included
//!     cargo xtask check --fast   every gate but the test suite (pre-commit)
//!     cargo xtask layers | placeholders | escapes | dups
//!
//! In this repository cargo runs through `./cargo`, the Docker wrapper:
//! `./cargo xtask check`.

mod dups;
mod layers;
mod lex;
mod markers;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

/// Every `.rs` file under `dir`, sorted, skipping `target` directories.
pub fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "target") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}

/// What one gate found: nothing, or the reasons it fails.
enum Outcome {
    Pass,
    Fail(Vec<String>),
}

fn cargo(root: &Path, args: &[&str]) -> Outcome {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    eprintln!("$ cargo {}", args.join(" "));
    match Command::new(cargo).args(args).current_dir(root).status() {
        Ok(s) if s.success() => Outcome::Pass,
        Ok(s) => Outcome::Fail(vec![format!("cargo {} exited with {s}", args.join(" "))]),
        Err(e) => Outcome::Fail(vec![format!("cannot run cargo: {e}")]),
    }
}

fn of(result: Result<Vec<String>, String>) -> Outcome {
    match result {
        Ok(errors) if errors.is_empty() => Outcome::Pass,
        Ok(errors) => Outcome::Fail(errors),
        Err(e) => Outcome::Fail(vec![e]),
    }
}

fn layers(root: &Path) -> Outcome {
    of(layers::check(root))
}

fn placeholders(root: &Path) -> Outcome {
    of(Ok(markers::check_placeholders(root)))
}

fn escapes(root: &Path) -> Outcome {
    of(markers::check_escapes(root))
}

/// The duplication report never fails; it prints what it found.
fn dups(root: &Path) -> Outcome {
    let found = dups::report(root);
    if found.is_empty() {
        eprintln!("no near-duplicate functions");
    } else {
        eprintln!("near-duplicate functions (report only):");
        for line in &found {
            eprintln!("  {line}");
        }
    }
    Outcome::Pass
}

type Gate = (&'static str, fn(&Path) -> Outcome);

fn run(root: &Path, gates: &[Gate]) -> bool {
    let mut failed = Vec::new();
    for (name, gate) in gates {
        // The suite is slow; it runs only when everything before it passed.
        if *name == "test" && !failed.is_empty() {
            eprintln!("== test: skipped, earlier gates failed");
            failed.push("test (skipped)");
            continue;
        }
        eprintln!("== {name}");
        let started = Instant::now();
        match gate(root) {
            Outcome::Pass => eprintln!("== {name}: ok ({:.0?})", started.elapsed()),
            Outcome::Fail(errors) => {
                for e in &errors {
                    eprintln!("  {e}");
                }
                eprintln!("== {name}: FAILED");
                failed.push(name);
            }
        }
    }
    if failed.is_empty() {
        eprintln!("all gates passed");
        true
    } else {
        eprintln!("failed: {}", failed.join(", "));
        false
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let root = root();
    let fmt: Gate = ("fmt", |r| cargo(r, &["fmt", "--all", "--check"]));
    let clippy: Gate = ("clippy", |r| {
        cargo(
            r,
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        )
    });
    let test: Gate = ("test", |r| cargo(r, &["test", "--workspace"]));
    let statics: [Gate; 4] = [
        ("layers", layers),
        ("placeholders", placeholders),
        ("escapes", escapes),
        ("dups", dups),
    ];
    let gates: Vec<Gate> = match args.as_slice() {
        ["check"] => [&statics[..], &[fmt, clippy, test]].concat(),
        ["check", "--fast"] => [&statics[..], &[fmt, clippy]].concat(),
        [one] if statics.iter().any(|(n, _)| n == one) => {
            statics.iter().filter(|(n, _)| n == one).copied().collect()
        }
        _ => {
            eprintln!("usage: cargo xtask check [--fast] | layers | placeholders | escapes | dups");
            return ExitCode::from(2);
        }
    };
    if run(&root, &gates) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
