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

//! The conformance suite of the specification. The programs live outside
//! this crate, in `tests/spec/<chapter>/` at the workspace root: each
//! chapter directory is a Crag project (a `package.crag` beside its
//! modules), and every `test` block in it states one rule of that chapter,
//! citing its section. `tests/spec.rs` runs each chapter through
//! `crag test` and fails on any failed test or compile error.
