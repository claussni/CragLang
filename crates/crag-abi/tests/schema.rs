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

//! The byte format of a stored slot schema (Plan §11.11.7; Specification
//! §21.8: "The store records a fingerprint of the value conditions with
//! each type"; plan `docs/agents/plans/slot-table.md`, test 14):
//! `SlotSchema::encode` and `decode`.

use crag_abi::schema::SlotSchema;
use crag_abi::wire::Malformed;

/// A schema whose type hash is sixteen `ty` bytes and whose condition
/// fingerprint is thirty-two `conditions` bytes.
fn schema(ty: u8, conditions: u8, name: &str) -> SlotSchema {
    SlotSchema {
        ty: [ty; 16],
        conditions: [conditions; 32],
        name: name.to_owned(),
    }
}

fn assert_same_schema(got: &SlotSchema, want: &SlotSchema) {
    assert_eq!(got.ty, want.ty, "the type hash");
    assert_eq!(got.conditions, want.conditions, "the condition fingerprint");
    assert_eq!(got.name, want.name, "the type's name");
}

/// Test 14, first half. Plan, `SlotSchema::encode`: "A format byte,
/// then `ty`, `conditions`, the name's length (u32 LE) and bytes."
/// §21.8: "The store records a fingerprint of the value conditions with
/// each type".
#[test]
fn a_schema_decodes_to_what_was_encoded() {
    for name in ["Int", "", "[Str: Grüße]"] {
        let mut declared = schema(0, 0, name);
        for (i, b) in declared.ty.iter_mut().enumerate() {
            *b = i as u8;
        }
        for (i, b) in declared.conditions.iter_mut().enumerate() {
            *b = 0x80 | i as u8;
        }
        let bytes = declared.encode();
        assert_eq!(bytes.len(), 1 + 16 + 32 + 4 + name.len());
        assert_eq!(bytes[1..17], declared.ty);
        assert_eq!(bytes[17..49], declared.conditions);
        assert_eq!(bytes[49..53], (name.len() as u32).to_le_bytes());
        assert_eq!(&bytes[53..], name.as_bytes());
        let decoded = SlotSchema::decode(&bytes).expect("what encode wrote decodes");
        assert_same_schema(&decoded, &declared);
    }
}

/// Test 14, second half. Plan: "truncated or bad-format bytes →
/// `Malformed`": `decode` reads what a store file holds, which may be
/// anything.
#[test]
fn malformed_schema_bytes_do_not_decode() {
    let bytes = schema(4, 9, "Port").encode();

    // Truncated: every proper prefix ends before the name does.
    for len in 0..bytes.len() {
        let cut: Result<SlotSchema, Malformed> = SlotSchema::decode(&bytes[..len]);
        assert!(cut.is_err(), "the first {len} bytes decoded as a schema");
    }

    // Another format byte.
    let mut other_format = bytes.clone();
    other_format[0] ^= 0xff;
    assert!(
        SlotSchema::decode(&other_format).is_err(),
        "an unknown format byte decoded"
    );

    // A name that is no text.
    let mut no_text = bytes.clone();
    *no_text.last_mut().unwrap() = 0xff;
    assert!(
        SlotSchema::decode(&no_text).is_err(),
        "a name that is not UTF-8 decoded"
    );

    // A name longer than the bytes left.
    let mut long = bytes;
    long[49..53].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(
        SlotSchema::decode(&long).is_err(),
        "a name's length past the end decoded"
    );
}
