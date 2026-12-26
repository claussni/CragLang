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

//! Where a frame keeps the values that stack maps list: which tracked
//! registers live across which calls.
//!
//! A tracked register that is alive after a call it is not a result of has a
//! slot of its own in the frame, its home, from its definitions on. So a
//! register is one entry of a stack map, whatever other registers hold the
//! same box: each owns a reference. The homes lie in the order of the
//! registers' numbers, which is that in which the values were created, so
//! that the slots of a stack map tell the order in which a frame that is
//! left gives its values up (Specification §13.1). Cranelift's own spilling
//! for stack maps keeps neither: it goes by SSA values, which two registers
//! may share, and takes any free slot.

use crate::lir::{Block, BlockId, Inst, LirFunction, VReg};

/// Which tracked registers are alive, by their place in `Homes::regs`.
#[derive(Clone, PartialEq, Eq)]
struct Set(Vec<u64>);

impl Set {
    fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    fn remove(&mut self, i: usize) {
        self.0[i / 64] &= !(1 << (i % 64));
    }

    fn extend(&mut self, other: &Set) {
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &word)| {
            (0..64)
                .filter(move |b| word >> b & 1 != 0)
                .map(move |b| w * 64 + b)
        })
    }
}

/// The registers with a home, and what lives across the calls.
pub(crate) struct Homes {
    /// The tracked registers.
    regs: Vec<VReg>,
    /// The place of each register in `regs`.
    index: Vec<Option<u32>>,
    /// Whether each register has a home: the tracked ones that live across
    /// a call, and those `Inst::Leave` names.
    home: Vec<bool>,
    /// Alive at the start of each block.
    live_in: Vec<Set>,
    /// How many instructions of the first block come before the entry's
    /// checks (`lead`), and what lives across those.
    lead: usize,
    at_checks: Set,
}

impl Homes {
    pub(crate) fn of(lir: &LirFunction) -> Homes {
        let mut regs = lir.tracked.clone();
        regs.sort_unstable_by_key(|r| r.0);
        regs.dedup();
        let mut index = vec![None; lir.vregs as usize];
        for (i, r) in regs.iter().enumerate() {
            index[r.0 as usize] = Some(i as u32);
        }
        let mut homes = Homes {
            lead: lead(lir, &index),
            at_checks: Set(Vec::new()),
            live_in: vec![Set(vec![0; regs.len().div_ceil(64)]); lir.blocks.len()],
            regs,
            index,
            home: vec![false; lir.vregs as usize],
        };
        loop {
            let mut changed = false;
            for (b, block) in lir.blocks.iter().enumerate().rev() {
                let start = homes.walk(block, |_, _| {});
                if start != homes.live_in[b] {
                    homes.live_in[b] = start;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut at_checks = homes.live_in[0].clone();
        homes.walk_from(&lir.blocks[0], homes.lead, |live| at_checks = live.clone());
        homes.at_checks = at_checks;
        // The entry's checks are calls too.
        let mut crossing = homes.at_checks.clone();
        for block in &lir.blocks {
            homes.walk(block, |_, live| crossing.extend(live));
            for inst in &block.insts {
                if let Inst::Leave { reg } = inst {
                    homes.home[reg.0 as usize] = true;
                }
            }
        }
        for reg in homes.named(&crossing) {
            homes.home[reg.0 as usize] = true;
        }
        homes
    }

    /// Goes through a block backwards, giving `at_call` for each instruction
    /// that may call, and for the terminator, its place in the block and
    /// what lives across it. What is alive at the start.
    fn walk(&self, block: &Block, at_call: impl FnMut(usize, &Set)) -> Set {
        self.walk_with(block, at_call, |_, _| {})
    }

    /// Gives `at` what lives before the instruction at `place`.
    fn walk_from(&self, block: &Block, place: usize, mut at: impl FnMut(&Set)) {
        let before = |k, live: &Set| {
            if k == place {
                at(live);
            }
        };
        self.walk_with(block, |_, _| {}, before);
    }

    fn walk_with(
        &self,
        block: &Block,
        mut at_call: impl FnMut(usize, &Set),
        mut before: impl FnMut(usize, &Set),
    ) -> Set {
        let mut live = Set(vec![0; self.regs.len().div_ceil(64)]);
        for next in block.term.targets() {
            live.extend(&self.live_in[next.0 as usize]);
        }
        at_call(block.insts.len(), &live);
        for r in block.term.reads() {
            self.each(r, |i| live.insert(i));
        }
        before(block.insts.len(), &live);
        for (k, inst) in block.insts.iter().enumerate().rev() {
            for r in inst.writes() {
                self.each(*r, |i| live.remove(i));
            }
            // A handler sees the registers as they were before the call.
            for (_, handler) in inst.handlers() {
                live.extend(&self.live_in[handler.0 as usize]);
            }
            if inst.may_call() {
                at_call(k, &live);
            }
            for r in inst.reads() {
                self.each(r, |i| live.insert(i));
            }
            before(k, &live);
        }
        live
    }

    fn each(&self, reg: VReg, f: impl FnOnce(usize)) {
        if let Some(i) = self.index[reg.0 as usize] {
            f(i as usize);
        }
    }

    /// The registers with a home, in the order of their numbers.
    pub(crate) fn regs(&self) -> impl Iterator<Item = VReg> + '_ {
        let homes = self.home.iter().enumerate().filter(|(_, home)| **home);
        homes.map(|(i, _)| VReg(i as u32))
    }

    /// The tracked registers alive where the code starts.
    pub(crate) fn at_entry(&self) -> Vec<VReg> {
        self.named(&self.live_in[0])
    }

    /// How many instructions of the first block come before the entry's
    /// checks.
    pub(crate) fn lead(&self) -> usize {
        self.lead
    }

    /// The tracked registers alive where the entry's checks are.
    pub(crate) fn at_checks(&self) -> Vec<VReg> {
        self.named(&self.at_checks)
    }

    /// What lives across each instruction of a block that may call, and
    /// after them across the terminator, by its place in the block.
    pub(crate) fn across(&self, block: &Block) -> Vec<Vec<VReg>> {
        let mut out = vec![Vec::new(); block.insts.len() + 1];
        self.walk(block, |k, live| out[k] = self.named(live));
        out
    }

    fn named(&self, live: &Set) -> Vec<VReg> {
        live.iter().map(|i| self.regs[i]).collect()
    }
}

/// How many instructions of the first block come before the entry's checks:
/// those up to the last that computes a tracked register, as long as they
/// only compute. A check may stop the task, and what the code was given must
/// be in tracked registers then.
fn lead(lir: &LirFunction, index: &[Option<u32>]) -> usize {
    let entry = BlockId(0);
    let targeted = lir.blocks.iter().any(|block| {
        let mut handlers = block.insts.iter().flat_map(Inst::handlers);
        block.term.targets().contains(&entry) || handlers.any(|h| h.1 == entry)
    });
    if targeted {
        return 0;
    }
    let insts = lir.blocks[0].insts.iter().take_while(|i| i.computes());
    let tracked = |i: &Inst| i.writes().iter().any(|r| index[r.0 as usize].is_some());
    let last = insts.enumerate().filter(|(_, i)| tracked(i)).last();
    last.map_or(0, |(k, _)| k + 1)
}

impl Inst {
    /// Whether the instruction only computes registers from registers.
    fn computes(&self) -> bool {
        matches!(
            self,
            Inst::Un { .. }
                | Inst::Const { .. }
                | Inst::Move { .. }
                | Inst::Bin { .. }
                | Inst::Cmp { .. }
                | Inst::Overflow { .. }
                | Inst::Select { .. }
                | Inst::Keep { .. }
                | Inst::Inlined(_)
        )
    }

    /// Whether the code of the instruction calls, or may, so that what lives
    /// after it is listed. The call of `Inst::Leave` lists what it is about.
    fn may_call(&self) -> bool {
        match self {
            Inst::Call { .. }
            | Inst::CallIndirect { .. }
            | Inst::TryCall { .. }
            | Inst::TryCallIndirect { .. }
            | Inst::CallRuntime { .. }
            | Inst::SidePush { .. }
            | Inst::Poll
            | Inst::Step { .. } => true,
            Inst::Un { .. }
            | Inst::Const { .. }
            | Inst::Move { .. }
            | Inst::Bin { .. }
            | Inst::Cmp { .. }
            | Inst::Overflow { .. }
            | Inst::Select { .. }
            | Inst::FuncAddr { .. }
            | Inst::Context { .. }
            | Inst::CellAddr { .. }
            | Inst::DataAddr { .. }
            | Inst::NativeAddr { .. }
            | Inst::Load { .. }
            | Inst::LoadUnaligned { .. }
            | Inst::Store { .. }
            | Inst::AtomicAdd { .. }
            | Inst::Leave { .. }
            | Inst::Keep { .. }
            | Inst::Inlined(_) => false,
        }
    }
}
