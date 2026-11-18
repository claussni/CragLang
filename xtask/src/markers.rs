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

//! Two gates on markers in the code: placeholders must name the milestone
//! that resolves them, and a change may not add lint or test escapes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::lex::{Tok, lex};
use crate::rust_files;

/// Whether a comment is a milestone tag: `// M5: …`.
fn milestone_tag(text: &str) -> bool {
    let t = text.trim_start_matches('/').trim_start();
    let Some(rest) = t.strip_prefix('M') else {
        return false;
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && rest[digits..].starts_with(':')
}

/// Every placeholder macro (`todo!`, `unimplemented!`) in the source with
/// no milestone tag on its line or the line before.
pub fn placeholders(src: &str) -> Vec<usize> {
    let lexed = lex(src);
    let tagged: Vec<usize> = lexed
        .comments
        .iter()
        .filter(|c| milestone_tag(&c.text))
        .map(|c| c.line)
        .collect();
    let mut lines = Vec::new();
    for pair in lexed.tokens.windows(2) {
        let named = matches!(&pair[0].tok, Tok::Ident(id) if id == "todo" || id == "unimplemented");
        if named && pair[1].tok == Tok::Punct('!') {
            let line = pair[0].line;
            if !tagged.iter().any(|&t| t == line || t + 1 == line) {
                lines.push(line);
            }
        }
    }
    lines
}

pub fn check_placeholders(root: &Path) -> Vec<String> {
    let mut errors = Vec::new();
    for dir in ["crates", "xtask"] {
        for path in rust_files(&root.join(dir)) {
            let Ok(src) = fs::read_to_string(&path) else {
                continue;
            };
            for line in placeholders(&src) {
                let shown = path.strip_prefix(root).unwrap_or(&path);
                errors.push(format!(
                    "{}:{line}: a placeholder macro needs a milestone tag, e.g. `// M8: slots (§11.11.7)`",
                    shown.display()
                ));
            }
        }
    }
    errors
}

/// The lint or test escapes the attribute names: `allow`, `expect` and
/// `ignore`, also inside `cfg_attr`.
const ESCAPES: [&str; 3] = ["allow", "expect", "ignore"];

/// The lines of every escape attribute (`#[allow(…)]`, `#![expect(…)]`,
/// `#[ignore]`, `#[cfg_attr(…, allow(…))]`) in the source.
pub fn escape_lines(src: &str) -> Vec<(usize, String)> {
    let tokens = lex(src).tokens;
    let mut found = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].tok != Tok::Punct('#') {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        if tokens.get(j).is_some_and(|t| t.tok == Tok::Punct('!')) {
            j += 1;
        }
        if !tokens.get(j).is_some_and(|t| t.tok == Tok::Punct('[')) {
            i += 1;
            continue;
        }
        let mut depth = 0;
        let mut k = j;
        while k < tokens.len() {
            match &tokens[k].tok {
                Tok::Punct('[') => depth += 1,
                Tok::Punct(']') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Ident(id) if ESCAPES.contains(&id.as_str()) => {
                    found.push((tokens[i].line, id.clone()));
                }
                _ => {}
            }
            k += 1;
        }
        i = k + 1;
    }
    found
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The revision a change is measured from: `XTASK_BASE`, or where the
/// branch left `main`.
fn base(root: &Path) -> Result<String, String> {
    if let Ok(base) = std::env::var("XTASK_BASE")
        && !base.is_empty()
        && !base.chars().all(|c| c == '0')
    {
        return Ok(base);
    }
    Ok(git(root, &["merge-base", "HEAD", "main"])?
        .trim()
        .to_owned())
}

/// Every lint or test escape (`#[allow]`, `#[expect]`, `#[ignore]`) that
/// the working tree adds to Rust files since the base. The ones already in
/// the code stay; new ones are refused.
pub fn check_escapes(root: &Path) -> Result<Vec<String>, String> {
    let base = base(root)?;
    let diff = git(root, &["diff", "-U0", "--no-color", &base, "--", "*.rs"])?;
    let untracked = git(
        root,
        &["ls-files", "--others", "--exclude-standard", "--", "*.rs"],
    )?;
    // The lines the change adds, per file.
    let mut added: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut file = String::new();
    for line in diff.lines() {
        if let Some(path) = line.strip_prefix("+++ ") {
            file = path.trim_start_matches("b/").to_owned();
        } else if let Some(hunk) = line.strip_prefix("@@ ") {
            // `@@ -a,b +c,d @@`: d lines from c (d absent means one).
            let new = hunk.split(' ').find_map(|p| p.strip_prefix('+'));
            if let Some(new) = new {
                let mut parts = new.split(',');
                let start: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let count: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                added
                    .entry(file.clone())
                    .or_default()
                    .extend(start..start + count);
            }
        }
    }
    let mut errors = Vec::new();
    let mut report = |path: &str, lines: Option<&BTreeSet<usize>>| {
        let Ok(src) = fs::read_to_string(root.join(path)) else {
            return;
        };
        for (line, what) in escape_lines(&src) {
            if lines.is_none_or(|l| l.contains(&line)) {
                errors.push(format!(
                    "{path}:{line}: adds an `{what}` attribute; fix the cause instead of silencing it"
                ));
            }
        }
    };
    for (path, lines) in &added {
        report(path, Some(lines));
    }
    for path in untracked.lines() {
        report(path, None);
    }
    Ok(errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_need_a_tag() {
        let bare = format!("fn f() {{ {}!() }}", "todo");
        assert_eq!(placeholders(&bare), [1]);
        let tagged = format!(
            "fn f() {{\n    // M8: slots (§11.11.7)\n    {}!()\n}}",
            "todo"
        );
        assert!(placeholders(&tagged).is_empty());
        let same_line = format!("fn f() {{ {}!() }} // M9: later", "unimplemented");
        assert!(placeholders(&same_line).is_empty());
        let in_string = format!("let s = \"{}!()\";", "todo");
        assert!(placeholders(&in_string).is_empty());
    }

    #[test]
    fn escapes_are_attributes_not_words() {
        let attr = |name: &str| format!("#[{name}(dead_code)]\nfn f() {{}}");
        assert_eq!(escape_lines(&attr("allow")), [(1, "allow".to_owned())]);
        assert_eq!(escape_lines(&attr("expect")).len(), 1);
        let inner = format!("#![{}(unused)]", "allow");
        assert_eq!(escape_lines(&inner).len(), 1);
        let ignored = format!("#[test]\n#[{}]\nfn t() {{}}", "ignore");
        assert_eq!(escape_lines(&ignored), [(2, "ignore".to_owned())]);
        let cfg = format!("#[cfg_attr(test, {}(unused))]", "allow");
        assert_eq!(escape_lines(&cfg).len(), 1);
        let prose = format!(
            "/// never `#[{}]`\nlet s = \"#[{}(x)]\";",
            "ignore", "allow"
        );
        assert!(escape_lines(&prose).is_empty());
        assert!(escape_lines("#[derive(Debug)]\n#[test]").is_empty());
    }

    #[test]
    fn tags_name_a_milestone() {
        assert!(milestone_tag(" M5: later"));
        assert!(!milestone_tag(" M: later"));
        assert!(!milestone_tag(" Mind the gap:"));
    }
}
