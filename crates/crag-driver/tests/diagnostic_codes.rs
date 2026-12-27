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

//! The diagnostic registry's examples (Implementation Plan §11.12.2): every
//! entry's failing program reports its code, and its fixed program checks
//! clean. `CRAG_DIAG=E0301,E0302` checks only those entries.

mod common;

use crag_diag::{DiagEntry, ENTRIES};

const MANIFEST: &str = "package demo 0.1\nruntime 0.0\n";

/// The codes and messages of a program's diagnostics, or why it would not
/// load.
fn diagnose(name: &str, example: &str) -> Result<Vec<(String, String)>, String> {
    let mut files = DiagEntry::files(example);
    if !files.iter().any(|(path, _)| path == "package.crag") {
        files.push(("package.crag".into(), MANIFEST.into()));
    }
    common::diagnose(name, &files)
}

#[test]
fn every_entry_links_the_specification() {
    let mut problems = Vec::new();
    for entry in ENTRIES {
        if crag_knowledge::section(entry.spec).is_none() {
            problems.push(format!(
                "{}: `spec: {}` names no section",
                entry.code, entry.spec
            ));
        }
        for text in [entry.rule, entry.rationale] {
            for broken in crag_knowledge::broken_references(text) {
                problems.push(format!("{}: §{broken} names no section", entry.code));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_entry_has_examples_that_hold() {
    common::watchdog(240, "the diagnostic examples hung");
    let only: Option<Vec<String>> = std::env::var("CRAG_DIAG")
        .ok()
        .map(|v| v.split(',').map(|c| c.trim().to_uppercase()).collect());
    let entries: Vec<&DiagEntry> = ENTRIES
        .iter()
        .filter(|entry| {
            let code = entry.code.as_str();
            only.as_ref().is_none_or(|o| o.iter().any(|c| c == code))
        })
        .collect();
    // The parts run beside each other, each with a database of its own: part
    // `p` has the entries `p`, `p + PARTS`, and so on.
    let mut results: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
        let parts: Vec<_> = (0..PARTS)
            .map(|part| {
                let entries = entries.iter().enumerate().skip(part).step_by(PARTS);
                scope.spawn(|| {
                    entries
                        .map(|(at, entry)| (at, problems_of(entry)))
                        .collect()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| -> Vec<_> { part.join().unwrap() })
            .collect()
    });
    results.sort();
    let checked: Vec<usize> = results.iter().map(|(at, _)| *at).collect();
    let all: Vec<usize> = (0..entries.len()).collect();
    assert_eq!(checked, all, "the parts check each entry once");
    let problems: Vec<String> = results.into_iter().flat_map(|(_, p)| p).collect();
    assert!(
        problems.is_empty(),
        "{} entries fail:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// How many parts of the registry are checked at a time.
const PARTS: usize = 4;

/// What does not hold of the entry's examples.
fn problems_of(entry: &DiagEntry) -> Vec<String> {
    let code = entry.code.as_str();
    let text = [
        entry.title,
        entry.spec,
        entry.rule,
        entry.rationale,
        entry.failing,
        entry.fixed,
    ];
    if text.iter().any(|t| t.contains("TODO")) {
        return vec![format!("{code}: not written yet")];
    }
    if entry.retired.is_some() {
        return Vec::new();
    }
    let mut problems = Vec::new();
    match diagnose(&format!("diag-{code}-failing"), entry.failing) {
        Err(why) => problems.push(format!("{code}: the failing example does not load: {why}")),
        Ok(found) if !found.iter().any(|(c, _)| c == code) => problems.push(format!(
            "{code}: the failing example does not report it, but {found:?}"
        )),
        Ok(_) => {}
    }
    match diagnose(&format!("diag-{code}-fixed"), entry.fixed) {
        Err(why) => problems.push(format!("{code}: the fixed example does not load: {why}")),
        Ok(found) if !found.is_empty() => {
            problems.push(format!("{code}: the fixed example reports {found:?}"))
        }
        Ok(_) => {}
    }
    problems
}
