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

//! What the integration tests share: a watchdog, the scratch image's
//! command, a bare REPL, fresh project directories and the check of a
//! program in a database that has checked `std` already.

#![allow(dead_code)]

pub mod cases;
pub mod client;
pub mod modes;

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, Once};
use std::time::Duration;

use crag_driver::{Project, Repl, Scratch, check};
use crag_session::ImageCommand;

/// Ends the test process, printing `what`, if its tests take longer than
/// `secs` seconds. Only the first call of a test binary starts the timer.
pub fn watchdog(secs: u64, what: &str) {
    static START: Once = Once::new();
    START.call_once(|| {
        let what = what.to_owned();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            eprintln!("{what}");
            std::process::abort();
        });
    });
}

/// The command that starts the scratch image: the `crag` binary under test.
pub fn image_command() -> ImageCommand {
    ImageCommand {
        program: env!("CARGO_BIN_EXE_crag").into(),
        args: vec!["__image".into()],
    }
}

/// A REPL on a bare project, with a scratch image of its own.
pub fn repl() -> Repl {
    let scratch = Scratch::start(image_command()).unwrap();
    Repl::new(Project::bare(), scratch)
}

/// A fresh directory `crag-{name}-{pid}` under the temporary directory,
/// holding the files; what was there before is removed.
pub fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("crag-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

/// A loaded project that checked a program, and the files it was loaded
/// with: the text of the manifest, and the paths of the modules.
struct Checked {
    files: Vec<(String, Option<String>)>,
    project: Project,
}

/// The projects no test is using.
static CHECKED: Mutex<Vec<Checked>> = Mutex::new(Vec::new());

/// The codes and messages of the diagnostics of the project with the files
/// given, or why it does not load.
///
/// Nearly all of the time a check takes in a new database goes into `std`. So
/// a project that differs from an earlier one only in the text of its modules
/// is checked in the database of that one, as after an edit of its files. A
/// check that panics takes its database with it. A program with an `embed`,
/// which reads files, or with files of other kinds has a database of its own.
pub fn diagnose(name: &str, files: &[(String, Vec<u8>)]) -> Result<Vec<(String, String)>, String> {
    checked(name, files, found)
}

/// A diagnostic: the path of its module, its line, counted from 1, its code
/// and its message.
pub type Placed = (String, usize, String, String);

/// As `diagnose`, with the place of each diagnostic. It takes text only.
pub fn diagnose_places(name: &str, files: &[(&str, &str)]) -> Vec<Placed> {
    let bytes: Vec<_> = files
        .iter()
        .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
        .collect();
    let places = |project: &Project| {
        check(project)
            .iter()
            .map(|d| {
                let path = &project.file(d.module).shown;
                let text = files.iter().find(|(p, _)| p == path);
                let line = text.map_or(0, |(_, text)| {
                    text[..d.range.start as usize].matches('\n').count() + 1
                });
                (path.clone(), line, d.code.to_string(), d.message.clone())
            })
            .collect()
    };
    checked(name, &bytes, places).unwrap()
}

/// What `read` finds in the project with the files given, in a database that
/// may have checked `std` before, or why the project does not load.
fn checked<R>(
    name: &str,
    files: &[(String, Vec<u8>)],
    read: impl Fn(&Project) -> R,
) -> Result<R, String> {
    let texts: Option<Vec<(&str, &str)>> = files
        .iter()
        .map(|(path, bytes)| Some((path.as_str(), std::str::from_utf8(bytes).ok()?)))
        .collect();
    let shared = texts.filter(|texts| {
        texts.iter().all(|(path, text)| {
            *path == "package.crag"
                || (path.ends_with(".crag")
                    && !path.starts_with('.')
                    && *path != "sbom.crag"
                    && !text.contains("embed"))
        })
    });
    let Some(texts) = shared else {
        let dir = project_of_bytes(name, files);
        let found = Project::load(&dir).map(|project| read(&project));
        let _ = fs::remove_dir_all(&dir);
        return found;
    };
    let mut files_of: Vec<(String, Option<String>)> = texts
        .iter()
        .map(|(path, text)| {
            let manifest = *path == "package.crag";
            (path.to_string(), manifest.then(|| text.to_string()))
        })
        .collect();
    files_of.sort();
    let earlier = {
        let mut unused = CHECKED.lock().unwrap();
        let at = unused.iter().position(|c| c.files == files_of);
        at.map(|at| unused.swap_remove(at))
    };
    let checked = match earlier {
        Some(mut checked) => {
            let modules: Vec<_> = checked
                .project
                .own()
                .iter()
                .map(|file| (file.module, file.shown.clone()))
                .collect();
            assert_eq!(modules.len() + 1, texts.len(), "{name}: {modules:?}");
            for (module, shown) in modules {
                let (_, text) = texts.iter().find(|(path, _)| *path == shown).unwrap();
                checked.project.set_source(module, text.to_string());
            }
            checked
        }
        None => {
            let dir = project_of_bytes(name, files);
            let project = Project::load(&dir);
            let _ = fs::remove_dir_all(&dir);
            Checked {
                files: files_of,
                project: project?,
            }
        }
    };
    let found = read(&checked.project);
    CHECKED.lock().unwrap().push(checked);
    Ok(found)
}

fn found(project: &Project) -> Vec<(String, String)> {
    check(project)
        .iter()
        .map(|d| (d.code.to_string(), d.message.clone()))
        .collect()
}

/// As `project`, for files that need not be text.
fn project_of_bytes(name: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
    let root = project(name, &[]);
    for (path, bytes) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    root
}
