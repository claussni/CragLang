# Decisions

Append-only. Add an entry for any structural choice the specification
and the architecture tab don't settle: a new module boundary, a data
representation, an API shape, a test convention. Never edit or remove an
earlier entry. Correct one with a new entry that names it.

Format:

    ## YYYY-MM-DD: <choice, in a few words>
    - Context: <task or plan, spec refs>
    - Decision: <what was chosen>
    - Alternatives: <what was not, and why>
    - By: <agent or maintainer>

## 2026-11-18: Conformance programs are per-chapter Crag projects
- Context: agent workflow setup; the spec has no test layout.
- Decision: `tests/spec/<chNN>/` holds one Crag project per chapter,
  with `test` blocks labelled by section, run by the `crag-conformance`
  crate through `crag test`.
- Alternatives: one project for every chapter (one compile error would
  hide every chapter's results); `.crag` files with expected-output
  files (`std.test` assertions already state the expected value).
- By: maintainer (approved in setup review)

## 2026-11-18: `AsId` is part of the Salsa facade
- Context: layers gate, A2 (Salsa behind a facade).
- Decision: `crag-db` re-exports `AsId` at its root. `crag_db::plumbing`
  is for macro expansions only, and the layers gate refuses it elsewhere.
- Alternatives: our own id accessor in `crag-db`. That is more code for
  the same coupling, since the ids are Salsa's either way.
- By: setup
