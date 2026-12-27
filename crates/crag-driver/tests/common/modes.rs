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
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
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

/// How long a program may run that still computes: many times what one takes on a
/// machine that is busy with other work.
const SLOW: Duration = Duration::from_secs(240);

/// How long no thread of a program may do anything before the program is stuck. None of
/// the tests' programs sleeps that long in all its tasks at once.
const IDLE: Duration = Duration::from_secs(15);

/// How a program ended.
#[derive(Debug)]
pub enum Ended {
    Exited(ExitStatus),
    /// It was killed, for this reason: it was stuck, or slow.
    Killed(String),
}

/// How a program ran, with all that it wrote, also when it was killed.
pub struct Ran {
    pub ended: Ended,
    pub out: String,
    pub err: String,
}

/// A thread of a process: its name, its state, and the CPU time it used, in ticks.
struct Thread {
    id: String,
    name: String,
    state: String,
    cpu: u64,
}

/// The threads of process `pid`, as `/proc` tells (proc(5)); none where there is no
/// `/proc`.
fn threads(pid: u32) -> Vec<Thread> {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    let thread = |id: String| {
        let stat = fs::read_to_string(format!("/proc/{pid}/task/{id}/stat")).ok()?;
        let (name, rest) = stat.split_once('(')?.1.rsplit_once(')')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let ticks = |i: usize| fields.get(i)?.parse::<u64>().ok();
        Some(Thread {
            name: name.into(),
            state: fields.first()?.to_string(),
            cpu: ticks(11)? + ticks(12)?,
            id,
        })
    };
    tasks
        .flatten()
        .filter_map(|task| thread(task.file_name().into_string().ok()?))
        .collect()
}

/// What each thread of process `pid` does: its state, the CPU time it used, the kernel
/// function it waits in and its system call with the arguments.
fn state_of(pid: u32) -> String {
    let lines: Vec<String> = threads(pid)
        .iter()
        .map(|t| {
            let read = |file: &str| {
                let text = fs::read_to_string(format!("/proc/{pid}/task/{}/{file}", t.id));
                text.unwrap_or_else(|e| e.to_string()).trim().to_string()
            };
            format!(
                "  thread {} {}: state {}, {} ticks, waits in {}, system call {}",
                t.id,
                t.name,
                t.state,
                t.cpu,
                read("wchan"),
                read("syscall")
            )
        })
        .collect();
    lines.join("\n")
}

/// Runs the command in `root` to its end. A program that is stuck is killed as soon as
/// that is certain: none of its threads computed or was ready to run for `IDLE`.
/// Time that passes tells nothing on a busy machine, so one that still computes has
/// until `SLOW`.
pub fn run_to_end(mut command: Command, root: &Path) -> Ran {
    // Files, as a pipe that nobody reads holds up a program that writes much.
    let [out, err] = ["stdout", "stderr"].map(|name| root.join(name));
    let mut child = command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let (mut sampled, mut active, mut used) = (start, start, 0);
    let ended = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Ended::Exited(status);
        }
        let now = Instant::now();
        if now - sampled >= Duration::from_secs(1) {
            sampled = now;
            let threads = threads(child.id());
            let cpu = threads.iter().map(|t| t.cpu).sum();
            // A few ticks are those of threads that only look whether there is work. One
            // that waits for a CPU is ready to run ("R").
            if threads.is_empty() || cpu > used + 5 || threads.iter().any(|t| t.state != "S") {
                active = now;
            }
            used = cpu;
        }
        let after = (now - start).as_secs();
        let reason = if now - active >= IDLE {
            format!(
                "stuck: no thread did anything for {} seconds, killed after {after}",
                IDLE.as_secs()
            )
        } else if now - start >= SLOW {
            format!("slow or in an endless loop: still computing after {after} seconds, killed")
        } else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let state = state_of(child.id());
        let _ = child.kill();
        let _ = child.wait();
        break Ended::Killed(format!("{reason}\n{state}"));
    };
    let read = |path| String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
    Ran {
        ended,
        out: read(&out),
        err: read(&err),
    }
}

/// Runs the project's `main` in a child process: what it wrote to its
/// output and its error output, or what is wrong if it doesn't end with
/// exit status 0, with all it wrote.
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
    let Ran { ended, out, err } = run_to_end(mode.command(), &root);
    let _ = fs::remove_dir_all(&root);
    let how = match ended {
        Ended::Exited(status) if status.code() == Some(0) => return Ok((out, err)),
        Ended::Exited(status) => status.to_string(),
        Ended::Killed(reason) => reason,
    };
    Err(format!("{name} ({mode:?}): {how}\n{out}{err}"))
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
/// which none expects. `enough` gives the time or amount that was enough.
pub const REPEATED: &str = r#"
fn repeated(name: Str, start: Int, met: (Int) -> Bool) -> () {
  let n = enough(name, start, 8, met)
}

fn enough(name: Str, start: Int, times: Int, met: (Int) -> Bool) -> Int {
  var n = start
  for i in 1..times {
    if met(n) { return n }
    printLine("{name}: not met with {n}")
    n = n * 2
  }
  printLine("{name}: never met")
  start
}
"#;
