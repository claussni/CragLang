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

//! Runs every chapter of `tests/spec/` through `crag test`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Every chapter directory: one holding a `package.crag`.
fn chapters() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/spec");
    let mut found: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", root.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("package.crag").is_file())
        .collect();
    found.sort();
    found
}

#[test]
fn every_chapter_conforms() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(600));
        eprintln!("the conformance suite hung");
        std::process::abort();
    });
    let mut failures = Vec::new();
    for chapter in chapters() {
        let mut out = Vec::new();
        let report = crag_driver::crag_test(&chapter, None, &mut out);
        let out = String::from_utf8_lossy(&out);
        print!("{}:\n{out}", chapter.display());
        if report.errors || !report.success() {
            failures.push(format!("{}:\n{out}", chapter.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
