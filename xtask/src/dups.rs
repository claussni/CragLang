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

//! The duplication report: near-duplicate function bodies, compared as
//! token shapes (names blanked, literals kept, so tables that map names to
//! different strings stay apart) by their shared 6-token runs.
//! It reports; it does not fail the build.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;

use crate::lex::{Tok, lex};
use crate::rust_files;

/// Bodies shorter than this many tokens are too small to matter. Siblings
/// in one crate (`alloc_expr`, `alloc_pat`) are often short by design, so
/// within a crate only longer bodies count.
const MIN_TOKENS: usize = 30;
const MIN_TOKENS_SAME_CRATE: usize = 60;
const SHINGLE: usize = 6;
/// The similarity reported across crates, and within one crate.
const CROSS_CRATE: f64 = 0.75;
const SAME_CRATE: f64 = 0.9;
/// Runs shared by more bodies than this are idiom, not duplication.
const COMMON: usize = 50;

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "dyn", "else", "enum", "false", "fn", "for", "if",
    "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self",
    "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "Some", "None", "Ok", "Err",
];

struct Function {
    krate: String,
    file: String,
    line: usize,
    name: String,
    tokens: usize,
    shingles: BTreeSet<u64>,
}

fn shape(tok: &Tok) -> String {
    match tok {
        Tok::Ident(id) if KEYWORDS.contains(&id.as_str()) => id.clone(),
        Tok::Ident(_) => "I".into(),
        Tok::Lit(text) => text.clone(),
        Tok::Lifetime => "'".into(),
        Tok::Punct(c) => c.to_string(),
    }
}

/// The functions with bodies in one source file.
fn functions(krate: &str, file: &str, src: &str, out: &mut Vec<Function>) {
    let tokens = lex(src).tokens;
    let mut i = 0;
    while i + 1 < tokens.len() {
        let is_fn = tokens[i].tok == Tok::Ident("fn".into());
        let Tok::Ident(name) = &tokens[i + 1].tok else {
            i += 1;
            continue;
        };
        if !is_fn {
            i += 1;
            continue;
        }
        // The body starts at the first `{` outside parentheses and brackets.
        let mut j = i + 2;
        let mut depth = 0i32;
        while j < tokens.len() {
            match tokens[j].tok {
                Tok::Punct('(' | '[') => depth += 1,
                Tok::Punct(')' | ']') => depth -= 1,
                Tok::Punct('{' | ';') if depth == 0 => break,
                _ => {}
            }
            j += 1;
        }
        if j >= tokens.len() || tokens[j].tok == Tok::Punct(';') {
            i = j;
            continue;
        }
        let start = j + 1;
        let mut depth = 1;
        let mut k = start;
        while k < tokens.len() && depth > 0 {
            match tokens[k].tok {
                Tok::Punct('{') => depth += 1,
                Tok::Punct('}') => depth -= 1,
                _ => {}
            }
            k += 1;
        }
        let body: Vec<String> = tokens[start..k.saturating_sub(1)]
            .iter()
            .map(|t| shape(&t.tok))
            .collect();
        if body.len() >= MIN_TOKENS {
            let shingles = body
                .windows(SHINGLE)
                .map(|w| {
                    let mut h = DefaultHasher::new();
                    w.hash(&mut h);
                    h.finish()
                })
                .collect();
            out.push(Function {
                krate: krate.to_owned(),
                file: file.to_owned(),
                line: tokens[i].line,
                name: name.clone(),
                tokens: body.len(),
                shingles,
            });
        }
        // Nested functions are found on their own: go on inside the body.
        i += 2;
    }
}

/// The report's lines: one per near-duplicate pair, most similar first.
pub fn report(root: &Path) -> Vec<String> {
    let mut fns = Vec::new();
    let Ok(crates) = fs::read_dir(root.join("crates")) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = crates.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for dir in dirs {
        let krate = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        for path in rust_files(&dir.join("src")) {
            if let Ok(src) = fs::read_to_string(&path) {
                let shown = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                functions(&krate, &shown, &src, &mut fns);
            }
        }
    }
    // Pairs that share a run, through an index of runs to bodies.
    let mut index: HashMap<u64, Vec<usize>> = HashMap::new();
    for (n, f) in fns.iter().enumerate() {
        for &s in &f.shingles {
            index.entry(s).or_default().push(n);
        }
    }
    // Runs shared by few bodies propose candidate pairs; each candidate
    // is then measured over all its runs.
    let mut candidates: BTreeSet<(usize, usize)> = BTreeSet::new();
    for owners in index.values() {
        if owners.len() > COMMON {
            continue;
        }
        for (x, &a) in owners.iter().enumerate() {
            for &b in &owners[x + 1..] {
                candidates.insert((a, b));
            }
        }
    }
    let mut pairs: Vec<(f64, usize, usize)> = candidates
        .into_iter()
        .filter_map(|(a, b)| {
            let (fa, fb) = (&fns[a], &fns[b]);
            let common = fa.shingles.intersection(&fb.shingles).count();
            let union = fa.shingles.len() + fb.shingles.len() - common;
            let similarity = common as f64 / union.max(1) as f64;
            let same = fa.krate == fb.krate;
            if same && fa.tokens.min(fb.tokens) < MIN_TOKENS_SAME_CRATE {
                return None;
            }
            let threshold = if same { SAME_CRATE } else { CROSS_CRATE };
            (similarity >= threshold).then_some((similarity, a, b))
        })
        .collect();
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    pairs
        .into_iter()
        .map(|(s, a, b)| {
            let (fa, fb) = (&fns[a], &fns[b]);
            format!(
                "{:.2}  {}:{} {}  ~  {}:{} {}",
                s, fa.file, fa.line, fa.name, fb.file, fb.line, fb.name
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_copies_are_found() {
        let body = "{ let mut total = 0; for x in items { if x > 3 { total += x * 2; } else { total -= 1; } } \
                    let y = total + 7; if y > 100 { return y - 100; } match y { 0 => 1, 1 => 2, _ => y } }";
        let other = body.replace("total", "sum").replace("items", "xs");
        let mut fns = Vec::new();
        functions(
            "a",
            "a.rs",
            &format!("fn f(items: &[i32]) -> i32 {body}"),
            &mut fns,
        );
        functions(
            "b",
            "b.rs",
            &format!("fn g(xs: &[i32]) -> i32 {other}"),
            &mut fns,
        );
        assert_eq!(fns.len(), 2);
        assert_eq!(fns[0].shingles, fns[1].shingles);
    }
}
