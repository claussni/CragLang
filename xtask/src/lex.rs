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

//! A small Rust lexer: enough to tell code from comments and literals, so
//! the gates never match words inside strings or prose.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tok {
    Ident(String),
    /// A string, char or number literal, as written.
    Lit(String),
    Lifetime,
    Punct(char),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

/// A comment, with the line it starts on and its text after `//` or `/*`.
#[derive(Clone, Debug)]
pub struct Comment {
    pub line: usize,
    pub text: String,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
}

fn ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn lex(src: &str) -> Lexed {
    let s: Vec<char> = src.chars().collect();
    let mut tokens = Vec::new();
    let mut comments = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let at = |i: usize| s.get(i).copied().unwrap_or('\0');
    while i < s.len() {
        let c = s[i];
        let start = i;
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '/' && at(i + 1) == '/' {
            let start = i + 2;
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            comments.push(Comment {
                line,
                text: s[start..i].iter().collect(),
            });
        } else if c == '/' && at(i + 1) == '*' {
            let first = line;
            let start = i + 2;
            let mut depth = 1;
            i += 2;
            while i < s.len() && depth > 0 {
                if s[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if s[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if s[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            comments.push(Comment {
                line: first,
                text: s[start..i.saturating_sub(2).max(start)].iter().collect(),
            });
        } else if let Some(end) = raw_string(&s, i) {
            tokens.push(Token {
                tok: Tok::Lit(s[start..end].iter().collect()),
                line,
            });
            line += s[i..end].iter().filter(|&&c| c == '\n').count();
            i = end;
        } else if c == '"' || ((c == 'b' || c == 'c') && at(i + 1) == '"') {
            let first = line;
            i += if c == '"' { 1 } else { 2 };
            while i < s.len() && s[i] != '"' {
                if s[i] == '\\' {
                    i += 1;
                }
                if at(i) == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 1;
            tokens.push(Token {
                tok: Tok::Lit(s[start..i.min(s.len())].iter().collect()),
                line: first,
            });
        } else if c == '\'' || (c == 'b' && at(i + 1) == '\'') {
            let q = if c == '\'' { i } else { i + 1 };
            if at(q + 1) == '\\' {
                // An escaped char: up to the closing quote.
                i = q + 2;
                while i < s.len() && s[i] != '\'' {
                    i += 1;
                }
                i += 1;
                tokens.push(Token {
                    tok: Tok::Lit(s[start..i.min(s.len())].iter().collect()),
                    line,
                });
            } else if at(q + 2) == '\'' {
                i = q + 3;
                tokens.push(Token {
                    tok: Tok::Lit(s[start..i.min(s.len())].iter().collect()),
                    line,
                });
            } else if c == '\'' && ident_start(at(i + 1)) {
                i += 1;
                while ident_char(at(i)) {
                    i += 1;
                }
                tokens.push(Token {
                    tok: Tok::Lifetime,
                    line,
                });
            } else {
                tokens.push(Token {
                    tok: Tok::Punct(c),
                    line,
                });
                i += 1;
            }
        } else if c == 'r' && at(i + 1) == '#' && ident_start(at(i + 2)) {
            let start = i + 2;
            i += 2;
            while ident_char(at(i)) {
                i += 1;
            }
            tokens.push(Token {
                tok: Tok::Ident(s[start..i].iter().collect()),
                line,
            });
        } else if ident_start(c) {
            let start = i;
            while ident_char(at(i)) {
                i += 1;
            }
            tokens.push(Token {
                tok: Tok::Ident(s[start..i].iter().collect()),
                line,
            });
        } else if c.is_ascii_digit() {
            while ident_char(at(i)) || (at(i) == '.' && at(i + 1).is_ascii_digit()) {
                i += 1;
            }
            tokens.push(Token {
                tok: Tok::Lit(s[start..i.min(s.len())].iter().collect()),
                line,
            });
        } else {
            tokens.push(Token {
                tok: Tok::Punct(c),
                line,
            });
            i += 1;
        }
    }
    Lexed { tokens, comments }
}

/// The end of a raw string (`r"…"`, `r#"…"#`, `br#"…"#`, `cr"…"`) starting
/// at `i`, if one starts there.
fn raw_string(s: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    if matches!(s.get(j), Some('b' | 'c')) {
        j += 1;
    }
    if s.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0;
    while s.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if s.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < s.len() {
        if s[j] == '"' && (0..hashes).all(|k| s.get(j + 1 + k) == Some(&'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idents(src: &str) -> Vec<String> {
        lex(src)
            .tokens
            .into_iter()
            .filter_map(|t| match t.tok {
                Tok::Ident(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn strings_and_comments_hide_their_words() {
        let src =
            "let a = \"salsa::x\"; // salsa::y\n/* salsa:: /* nested */ */ let b = r#\"salsa::\"#;";
        assert_eq!(idents(src), ["let", "a", "let", "b"]);
    }

    #[test]
    fn lifetimes_are_not_chars() {
        let lexed = lex("fn f<'a>(x: &'a str) -> char { 'x' }");
        let lits = lexed
            .tokens
            .iter()
            .filter(|t| matches!(t.tok, Tok::Lit(_)))
            .count();
        let lifetimes = lexed
            .tokens
            .iter()
            .filter(|t| t.tok == Tok::Lifetime)
            .count();
        assert_eq!((lits, lifetimes), (1, 2));
    }

    #[test]
    fn lines_count_through_strings() {
        let lexed = lex("\"a\nb\"\nx");
        assert_eq!(lexed.tokens.last().unwrap().line, 3);
    }
}
