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

//! Functions of one program that each print in a known order, checked in every mode.

use super::modes::{ALL_MODES, Mode, child, since_met};

/// A function `name() -> ()` with what it declares, and what it prints after its name
/// and a colon: `lines` in this order, and `loose` once each at any place.
pub struct Case {
    pub name: String,
    pub code: String,
    pub lines: Vec<String>,
    pub loose: Vec<String>,
}

pub fn case(name: &str, code: &str, lines: &[&str], loose: &[&str]) -> Case {
    let owned = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect();
    Case {
        name: name.into(),
        code: code.into(),
        lines: owned(lines),
        loose: owned(loose),
    }
}

/// Runs the cases, which use `shared`, one after the other in one program, in every
/// mode: which are wrong.
/// If the program breaks off, each runs in one of its own instead of in the other
/// modes, to tell which it was.
pub fn wrong_cases(name: &str, shared: &str, cases: &[Case]) -> Vec<String> {
    super::watchdog(900, "the cases hung");
    let run = |cases: &[Case], mode: Mode| -> Result<Vec<String>, String> {
        let codes: String = cases.iter().map(|case| case.code.as_str()).collect();
        let calls: String = cases.iter().map(|c| format!("  {}()\n", c.name)).collect();
        let app = format!("{shared}{codes}\nfn main() {{\n{calls}}}\n");
        let (out, err) = child(name, &app, mode)?;
        let mut wrong = Vec::new();
        for case in cases {
            let printed = since_met(&out, &case.name);
            let is_loose = |line: &&str| case.loose.iter().any(|l| l == line);
            let (mut loose, found): (Vec<&str>, Vec<&str>) =
                printed.into_iter().partition(is_loose);
            loose.sort_unstable();
            let mut expected: Vec<&str> = case.loose.iter().map(String::as_str).collect();
            expected.sort_unstable();
            if found != case.lines || loose != expected {
                wrong.push(format!(
                    "{} ({mode:?})\n  expected {:?}, anywhere {expected:?}\n  \
                     found    {found:?}, anywhere {loose:?}\n{err}",
                    case.name, case.lines,
                ));
            }
        }
        Ok(wrong)
    };
    let mut wrong = Vec::new();
    for mode in ALL_MODES {
        match run(cases, mode) {
            Ok(found) => wrong.extend(found),
            Err(message) => {
                wrong.push(message.lines().take(12).collect::<Vec<_>>().join("\n"));
                for case in cases {
                    let found = run(std::slice::from_ref(case), mode);
                    wrong
                        .extend(found.unwrap_or_else(|m| vec![format!("only {}: {m}", case.name)]));
                }
                break;
            }
        }
    }
    wrong
}

pub fn assert_none(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
