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

//! What a store records of a slot's value type, and its byte format
//! (Plan §11.11.7, Specification §21.8). The backend computes a schema
//! for each `slot`; the runtime compares it with the stored one and
//! writes it with the slot's first commit.

use crate::wire::{Malformed, Reader, Writer};

/// The format byte a stored schema begins with.
const FORMAT: u8 = 1;

/// What a store records of a slot's value type (Plan §11.11.7, the
/// stored "TypeDescriptor"; Specification §21.8): the hash of its
/// complete type, the fingerprint of the value conditions reachable from
/// it, and its name as the REPL shows it, for errors and `slots`. Written
/// by the backend, read by the runtime; stored once per store under a
/// descriptor id.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct SlotSchema {
    pub ty: [u8; 16],
    pub conditions: [u8; 32],
    pub name: String,
}

impl SlotSchema {
    /// A format byte, then `ty`, `conditions`, the name's length (u32
    /// LE) and bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(Vec::with_capacity(1 + 16 + 32 + 4 + self.name.len()));
        w.u8(FORMAT);
        w.raw(&self.ty);
        w.raw(&self.conditions);
        w.text(&self.name);
        w.0
    }

    /// Reads what `encode` wrote, from bytes that may be anything: bytes
    /// of another format, or with more behind the name, are refused.
    pub fn decode(bytes: &[u8]) -> Result<SlotSchema, Malformed> {
        let mut r: Reader = Reader::new(bytes);
        if r.u8()? != FORMAT {
            return Err(Malformed::Format);
        }
        let schema = SlotSchema {
            ty: r.array()?,
            conditions: r.array()?,
            name: r.text()?,
        };
        match r.is_empty() {
            true => Ok(schema),
            false => Err(Malformed::Format),
        }
    }
}
