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

//! Runs a program with `crag run` in a process of its own, in both tiers, each
//! with torture and without.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How a child process runs a program.
#[derive(Clone, Copy, Debug)]
pub struct Mode {
    /// Whether `CRAG_TORTURE` is set, which varies the reuse of memory.
    pub torture: bool,
    /// Whether the optimizing tier compiles the program.
    pub optimize: bool,
}

/// The baseline tier, with torture and without.
pub const BASELINE: [Mode; 2] = [
    Mode {
        torture: true,
        optimize: false,
    },
    Mode {
        torture: false,
        optimize: false,
    },
];

/// Both tiers, each with torture and without.
pub const ALL_MODES: [Mode; 4] = [
    BASELINE[0],
    BASELINE[1],
    Mode {
        torture: true,
        optimize: true,
    },
    Mode {
        torture: false,
        optimize: true,
    },
];

impl Mode {
    /// `crag run` in this mode.
    pub fn command(self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_crag"));
        command.arg("run");
        for (name, on) in [("CRAG_TORTURE", self.torture), ("CRAG_OPT", self.optimize)] {
            if on {
                command.env(name, "1");
            } else {
                command.env_remove(name);
            }
        }
        command
    }
}

/// Runs the project's `main` in a child process: what it wrote to its
/// output and its error output, or what is wrong if it doesn't end with
/// exit status 0 in time.
pub fn child(name: &str, app: &str, mode: Mode) -> Result<(String, String), String> {
    let root = super::project(
        &format!("conc-child-{name}"),
        &[
            (
                "package.crag",
                "package demo 0.1\nruntime 0.0\nmain demo.app\n",
            ),
            (
                "app.crag",
                &format!("import std.io\nimport std.task\nimport std.time\n\n{app}"),
            ),
        ],
    );
    let mut child = mode
        .command()
        .current_dir(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&root);
            return Err(format!(
                "{name} ({mode:?}) did not finish within 40 seconds"
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    let _ = fs::remove_dir_all(&root);
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let err = String::from_utf8_lossy(&output.stderr).into_owned();
    match output.status.code() {
        Some(0) => Ok((out, err)),
        _ => Err(format!("{name} ({mode:?}): {}\n{out}{err}", output.status)),
    }
}

/// For programs with `REPEATED`: what the case `name` printed the last time it ran, as
/// it was not met all the times before.
pub fn since_met<'a>(out: &'a str, name: &str) -> Vec<&'a str> {
    let start = format!("{name}: ");
    let lines: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix(&start)).collect();
    let unmet = lines.iter().rposition(|l| l.starts_with("not met with"));
    lines[unmet.map_or(0, |at| at + 1)..].to_vec()
}

/// Cases that need something to happen in time, which other work on the machine can
/// delay. `met` runs the case for a time or an amount of work, and gives whether it
/// happened. If not, it runs again with twice as much, and what it printed doesn't
/// count (`since_met`). After too many times the case prints that it was never met,
/// which none expects.
pub const REPEATED: &str = r#"
fn repeated(name: Str, start: Int, met: (Int) -> Bool) -> () {
  var n = start
  for i in 1..8 {
    if met(n) { return () }
    printLine("{name}: not met with {n}")
    n = n * 2
  }
  printLine("{name}: never met")
}
"#;
