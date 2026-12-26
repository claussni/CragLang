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

//! Words that hold a reference for some values of a type and a number for
//! others, as the payload of an `Int | Str` does.
//!
//! A stack map lists slots that hold a reference or nothing, so it cannot
//! list such a word. The word gets an owner: a tracked register that holds
//! the reference when the word is one, and zero otherwise. It is computed
//! where the word is assigned and kept as long as the word is, so that a
//! trap or a cancellation gives the value up (Specification §13.3).

use crag_codegen::VReg;

use super::*;

/// When a word of a value holds a reference.
enum Holds {
    /// A reference or nothing, always.
    Always,
    Never,
    /// Unless the word `tag` is one of the `numbers`.
    Unless {
        tag: usize,
        numbers: Vec<i64>,
    },
    /// As the case says whose type index the word `tag` is, and else never.
    ByMember {
        tag: usize,
        members: Vec<(i64, Holds)>,
    },
}

/// A word with an owner.
pub(super) struct Owned {
    /// The registers of the value the word is in, and which of them it is.
    regs: Vec<VReg>,
    word: usize,
    owner: VReg,
    holds: Holds,
}

impl<'a, 'db> Lower<'a, 'db> {
    /// Tracks the words of a local's registers that may hold references, in
    /// their order.
    pub(super) fn track(&mut self, form: &Form<'db>, ty: Ty<'db>, regs: &[VReg]) {
        for word in 0..regs.len() {
            match self.holds(form, ty, 0, word) {
                Holds::Never => {}
                Holds::Always => self.tracked.push(regs[word]),
                holds => {
                    let owner = self.reg();
                    self.tracked.push(owner);
                    self.owners.push(Owned {
                        regs: regs.to_vec(),
                        word,
                        owner,
                        holds,
                    });
                }
            }
        }
    }

    /// The words of the values tracked from place `from` on that may hold
    /// references.
    pub(super) fn references(&self, from: usize) -> Vec<VReg> {
        let word = |&reg: &VReg| {
            let owned = self.owners.iter().rev().find(|o| o.owner == reg);
            owned.map_or(reg, |o| o.regs[o.word])
        };
        self.tracked[from..].iter().map(word).collect()
    }

    /// Whether a parameter that is not split has a word with an owner.
    pub(super) fn has_owner(&self, decl: &LocalDecl<'db>) -> bool {
        let words = layout(self.db, self.program, decl.ty).map(Form::Words);
        !decl.borrowed
            && words.is_some_and(|form| {
                (0..form.words()).any(|word| {
                    let holds = self.holds(&form, decl.ty, 0, word);
                    !matches!(holds, Holds::Always | Holds::Never)
                })
            })
    }

    /// When the register at `word` holds a reference, of a value whose
    /// registers start at `at`.
    fn holds(&self, form: &Form<'db>, ty: Ty<'db>, at: usize, word: usize) -> Holds {
        match form {
            Form::Words(Layout::Box | Layout::Pair) if word == at => Holds::Always,
            Form::Words(Layout::Closure) if word == at + 1 => Holds::Always,
            Form::Words(Layout::Union) if word == at + 1 => {
                let number = |&m: &Ty<'db>| {
                    let layout = layout(self.db, self.program, m);
                    matches!(layout, Some(Layout::Imm(_)))
                };
                let numbers = ty.members(self.db).into_iter().filter(number);
                let numbers: Vec<i64> = numbers.map(|m| self.index(m)).collect();
                match boxed_indices(self.db, self.program, ty) {
                    Some(boxed) if boxed.is_empty() => Holds::Never,
                    None => Holds::Never,
                    Some(_) if numbers.is_empty() => Holds::Always,
                    Some(_) => Holds::Unless { tag: at, numbers },
                }
            }
            Form::Words(_) => Holds::Never,
            Form::Fields(fields) => {
                let mut at = at;
                for (_, t, f) in fields {
                    if word < at + f.words() {
                        return self.holds(f, *t, at, word);
                    }
                    at += f.words();
                }
                Holds::Never
            }
            Form::Union(members) => {
                if word == at {
                    return Holds::Never;
                }
                // A member of fewer words leaves the others zero.
                let members: Vec<(i64, Holds)> = members
                    .iter()
                    .filter(|(_, f)| word < at + 1 + f.words())
                    .map(|(m, f)| (self.index(*m), self.holds(f, *m, at + 1, word)))
                    .collect();
                if members.iter().all(|(_, h)| matches!(h, Holds::Never)) {
                    Holds::Never
                } else if members.iter().all(|(_, h)| matches!(h, Holds::Always)) {
                    Holds::Always
                } else {
                    Holds::ByMember { tag: at, members }
                }
            }
        }
    }
}

/// Computes the owners after the instructions that assign their values, and
/// keeps each up to every read of its word.
pub(super) fn keep_owners(owned: &[Owned], vregs: &mut u32, blocks: &mut [LirBlock]) {
    if owned.is_empty() {
        return;
    }
    // By register, the words a write of it changes and that a read needs.
    let mut written: Vec<Vec<usize>> = vec![Vec::new(); *vregs as usize];
    let mut read: Vec<Option<usize>> = vec![None; *vregs as usize];
    for (i, o) in owned.iter().enumerate() {
        for tag in tags(&o.holds).into_iter().chain([o.word]) {
            written[o.regs[tag].0 as usize].push(i);
        }
        read[o.regs[o.word].0 as usize] = Some(i);
    }
    for block in blocks {
        let mut out = Vec::with_capacity(block.insts.len());
        // The owners to compute once the instructions that assign their
        // values, which follow each other, are through.
        let mut due: Vec<usize> = Vec::new();
        for inst in block.insts.drain(..) {
            let changed: Vec<usize> = inst
                .writes()
                .iter()
                .flat_map(|r| written[r.0 as usize].iter().copied())
                .collect();
            due.retain(|&i| {
                let more = changed.contains(&i);
                if !more {
                    compute(&owned[i], vregs, &mut out);
                }
                more
            });
            keep(owned, &read, inst.reads(), &mut out);
            out.push(inst);
            for i in changed {
                if !due.contains(&i) {
                    due.push(i);
                }
            }
        }
        for i in due {
            compute(&owned[i], vregs, &mut out);
        }
        keep(owned, &read, block.term.reads(), &mut out);
        block.insts = out;
    }
}

/// The words that tell when the reference is one.
fn tags(holds: &Holds) -> Vec<usize> {
    match holds {
        Holds::Always | Holds::Never => Vec::new(),
        Holds::Unless { tag, .. } => vec![*tag],
        Holds::ByMember { tag, members } => {
            let inner = members.iter().flat_map(|(_, h)| tags(h));
            inner.chain([*tag]).collect()
        }
    }
}

fn keep(owned: &[Owned], read: &[Option<usize>], reads: Vec<VReg>, out: &mut Vec<Inst>) {
    let mut kept = Vec::new();
    for r in reads {
        if let Some(Some(i)) = read.get(r.0 as usize)
            && !kept.contains(i)
        {
            kept.push(*i);
            let reg = owned[*i].owner;
            out.push(Inst::Keep { reg });
        }
    }
}

fn compute(owned: &Owned, vregs: &mut u32, out: &mut Vec<Inst>) {
    let zero = constant(0, vregs, out);
    let word = owned.regs[owned.word];
    let src = reference(&owned.holds, &owned.regs, word, zero, vregs, out);
    let dst = owned.owner;
    out.push(Inst::Move { dst, src });
}

/// The reference in the word, or zero.
fn reference(
    holds: &Holds,
    regs: &[VReg],
    word: VReg,
    zero: VReg,
    vregs: &mut u32,
    out: &mut Vec<Inst>,
) -> VReg {
    let (tag, cases, mut found) = match holds {
        Holds::Always => return word,
        Holds::Never => return zero,
        Holds::Unless { tag, numbers } => {
            let cases = numbers.iter().map(|&n| (n, zero)).collect();
            (*tag, cases, word)
        }
        Holds::ByMember { tag, members } => {
            let mut cases: Vec<(i64, VReg)> = Vec::new();
            for (index, holds) in members {
                if !matches!(holds, Holds::Never) {
                    let found = reference(holds, regs, word, zero, vregs, out);
                    cases.push((*index, found));
                }
            }
            (*tag, cases, zero)
        }
    };
    for (index, a) in cases {
        let b = constant(index, vregs, out);
        let (cond, dst) = (fresh(vregs), fresh(vregs));
        out.push(Inst::Cmp {
            cond: Cond::Eq,
            dst: cond,
            a: regs[tag],
            b,
        });
        let b = found;
        out.push(Inst::Select { dst, cond, a, b });
        found = dst;
    }
    found
}

fn fresh(vregs: &mut u32) -> VReg {
    *vregs += 1;
    VReg(*vregs - 1)
}

fn constant(value: i64, vregs: &mut u32, out: &mut Vec<Inst>) -> VReg {
    let dst = fresh(vregs);
    out.push(Inst::Const { dst, value });
    dst
}
