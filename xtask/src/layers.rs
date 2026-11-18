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

//! The layers gate: the workspace's dependency graph, as `cargo metadata`
//! reports it, against the approved graph in `xtask/layers.toml`, and the
//! facades' internals named in source outside their crates.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::lex::{Tok, lex};
use crate::rust_files;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layers {
    crates: BTreeMap<String, CrateRule>,
    #[serde(default)]
    exclusive: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    forbid: Vec<Forbid>,
    #[serde(default)]
    source: Vec<SourceRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrateRule {
    layer: u32,
    #[serde(default)]
    deps: Vec<String>,
    #[serde(default)]
    dev: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Forbid {
    rule: String,
    from: Vec<String>,
    to: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRule {
    path: String,
    owners: Vec<String>,
}

/// One workspace package as `cargo metadata` describes it.
struct Package {
    name: String,
    dir: PathBuf,
    /// Dependency name and kind: "normal", "dev" or "build".
    deps: Vec<(String, String)>,
}

fn metadata(root: &Path) -> Result<Vec<Package>, String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let mut packages = Vec::new();
    for p in json["packages"].as_array().into_iter().flatten() {
        let manifest = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
        let deps = p["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                let kind = d["kind"].as_str().unwrap_or("normal").to_owned();
                (d["name"].as_str().unwrap_or_default().to_owned(), kind)
            })
            .collect();
        packages.push(Package {
            name: p["name"].as_str().unwrap_or_default().to_owned(),
            dir: manifest.parent().map(Path::to_path_buf).unwrap_or_default(),
            deps,
        });
    }
    Ok(packages)
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

/// Every violation of the approved graph; empty when the workspace keeps it.
pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let file = root.join("xtask/layers.toml");
    let text =
        fs::read_to_string(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let layers: Layers = toml::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let packages = metadata(root)?;
    let workspace: BTreeSet<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    let mut errors = Vec::new();

    for (name, rule) in &layers.crates {
        if !workspace.contains(name.as_str()) {
            errors.push(format!(
                "layers.toml lists `{name}`, which is not in the workspace"
            ));
        }
        for dep in &rule.deps {
            match layers.crates.get(dep) {
                Some(d) if d.layer >= rule.layer => errors.push(format!(
                    "layers.toml: `{name}` (layer {}) may not depend on `{dep}` (layer {})",
                    rule.layer, d.layer
                )),
                None => errors.push(format!("layers.toml: `{name}` names unknown `{dep}`")),
                _ => {}
            }
        }
    }

    // The graph of normal and build edges between workspace crates.
    let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for p in &packages {
        let Some(rule) = layers.crates.get(&p.name) else {
            errors.push(format!(
                "`{}` is not in xtask/layers.toml; a new crate needs an approved row",
                p.name
            ));
            continue;
        };
        for (dep, kind) in &p.deps {
            if workspace.contains(dep.as_str()) {
                let allowed = rule.deps.contains(dep) || (kind == "dev" && rule.dev.contains(dep));
                if !allowed {
                    errors.push(format!(
                        "`{}` has a {kind} dependency on `{dep}`, which layers.toml does not allow",
                        p.name
                    ));
                }
                if kind != "dev" {
                    graph.entry(&p.name).or_default().insert(dep);
                }
            } else {
                for (pattern, owners) in &layers.exclusive {
                    if matches(pattern, dep) && !owners.contains(&p.name) {
                        errors.push(format!(
                            "`{}` depends on `{dep}`; only {} may (facade rule)",
                            p.name,
                            owners.join(", ")
                        ));
                    }
                }
            }
        }
    }

    for forbid in &layers.forbid {
        for from in &forbid.from {
            if let Some(path) = reach(&graph, from, &forbid.to) {
                errors.push(format!("{}: {}", forbid.rule, path.join(" -> ")));
            }
        }
    }

    for p in &packages {
        for path in rust_files(&p.dir) {
            let Ok(src) = fs::read_to_string(&path) else {
                continue;
            };
            let tokens = lex(&src).tokens;
            for rule in &layers.source {
                if rule.owners.contains(&p.name) {
                    continue;
                }
                for line in find_path(&tokens, &rule.path) {
                    let shown = path.strip_prefix(root).unwrap_or(&path);
                    errors.push(format!(
                        "{}:{line}: names `{}`, which only {} may name",
                        shown.display(),
                        rule.path,
                        rule.owners.join(", ")
                    ));
                }
            }
        }
    }
    Ok(errors)
}

/// The first path through `graph` from `from` to one of `to`.
fn reach<'a>(
    graph: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    from: &'a str,
    to: &[String],
) -> Option<Vec<&'a str>> {
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(node) = queue.pop_front() {
        for &next in graph.get(node).into_iter().flatten() {
            if next == from || parent.contains_key(next) {
                continue;
            }
            parent.insert(next, node);
            if to.iter().any(|t| t == next) {
                let mut path = vec![next];
                let mut at = next;
                while let Some(&p) = parent.get(at) {
                    path.push(p);
                    at = p;
                }
                path.reverse();
                return Some(path);
            }
            queue.push_back(next);
        }
    }
    None
}

/// The lines where the code names `pattern`: `a::b` is a path, `a::` a
/// path starting at `a`, and a pattern ending in `_` any identifier with
/// that prefix.
fn find_path(tokens: &[crate::lex::Token], pattern: &str) -> Vec<usize> {
    let segments: Vec<&str> = pattern.split("::").collect();
    let mut lines = Vec::new();
    for start in 0..tokens.len() {
        let mut i = start;
        let mut ok = true;
        for (n, seg) in segments.iter().enumerate() {
            if n > 0 {
                let colons = matches!(tokens.get(i), Some(t) if t.tok == Tok::Punct(':'))
                    && matches!(tokens.get(i + 1), Some(t) if t.tok == Tok::Punct(':'));
                if !colons {
                    ok = false;
                    break;
                }
                i += 2;
                if seg.is_empty() {
                    break;
                }
            }
            let hit = match tokens.get(i).map(|t| &t.tok) {
                Some(Tok::Ident(id)) if segments.len() == 1 && seg.ends_with('_') => {
                    id.starts_with(seg)
                }
                Some(Tok::Ident(id)) => id == seg,
                _ => false,
            };
            if !hit {
                ok = false;
                break;
            }
            i += 1;
        }
        // A match must start a path, not continue one (`x::salsa::`).
        let continues = start >= 2
            && tokens[start - 1].tok == Tok::Punct(':')
            && tokens[start - 2].tok == Tok::Punct(':');
        if ok && !continues {
            lines.push(tokens[start].line);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(src: &str, pattern: &str) -> usize {
        find_path(&lex(src).tokens, pattern).len()
    }

    #[test]
    fn paths_match_by_segments() {
        assert_eq!(hits("use salsa::Db;", "salsa::"), 1);
        assert_eq!(hits("extern crate crag_db as salsa;", "salsa::"), 0);
        assert_eq!(hits("use crag_db::plumbing::AsId;", "crag_db::plumbing"), 1);
        assert_eq!(hits("use crag_db::Db;", "crag_db::plumbing"), 0);
        assert_eq!(hits("cranelift_codegen::ir::Function", "cranelift_"), 1);
        assert_eq!(hits("// salsa::Db", "salsa::"), 0);
    }

    #[test]
    fn reach_finds_transitive_paths() {
        let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        graph.entry("a").or_default().insert("b");
        graph.entry("b").or_default().insert("c");
        assert_eq!(reach(&graph, "a", &["c".into()]), Some(vec!["a", "b", "c"]));
        assert_eq!(reach(&graph, "c", &["a".into()]), None);
    }
}
