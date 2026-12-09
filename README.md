# Crag

Compiler, host and runtime for the Crag language, written in Rust.

- [The Crag Language Specification](https://claude.ai/artifact/F6igCJwVvKV8YEpCjbAeYt)
  defines the language; its second tab, Compiler architecture, records how
  the toolchain is built.
- [The Crag Implementation Plan](https://claude.ai/artifact/8pd9u6ieT65wez3S2hiU5N)
  lists the milestones and components.

The documents live as Claude Docs documents and are edited there.

## Layout

| Crate | Components |
| --- | --- |
| `crates/crag-runtime` | Fiber runtime, stack growth, side stack, sentinel, stress harness, allocator, reference counting and the queue of disposals, lists and maps, the scheduler, the I/O poller and timers, scopes and cancellation, streams and hubs, refs, transactions, ext locks, signals of blocks, lazy cells and deferred teardown, strings and bytes, traps |
| `crates/crag-abi` | Constants shared by generated code and the runtime, the messages between host and images, and the table a release executable starts from |
| `crates/crag-codegen` | Cranelift facade |
| `crates/crag-loader` | Code loader |
| `crates/crag-db` | Salsa facade |
| `crates/crag-store` | Artifact store: content-hashed artifacts, the file lock, project roots and garbage collection (M6) |
| `crates/crag-dur` | Durable stores: the storage facade of persistence, its LMDB backend through heed, the memory backend of `Store.memory()` and fault injection (M8) |
| `crates/crag-syntax` | Lexer, parser and syntax tree (M1) |
| `crates/crag-hir` | Item trees, names and imports, and HIR lowering (M1) |
| `crates/crag-types` | Types and core inference (M1) |
| `crates/crag-mir` | MIR builder (M1) |
| `crates/crag-backend` | Code generation from MIR (M1); code trees, the code an `Expr` carries as data (M7) |
| `crates/crag-aot` | Release builds: the AOT object writer, which puts release code in an ELF object file, finding the runtime archive, and linking with lld (M7) |
| `crates/crag-rt` | The runtime archive: the runtime and the start of a release executable, as a static library for musl (M7) |
| `crates/crag-rt-receive` | The runtime archive with the receiver of code, for release executables that run received code (M7) |
| `crates/crag-receive` | Receiving code: checking a tree again, compiling it metered against the program's own types and cells, and running it under the policy's limits and its sender's budget (M7) |
| `crates/crag-budget` | Budgets of code transport: budget documents, tokens and token files, the bytes of code on the wire, and the process's budgets with what each has taken (M7) |
| `crates/crag-driver` | The `crag` command: `run`, `test` and `fmt`, diagnostics (M1); `build`, the release executable, and `lmt new`, the salt and token files of a budget document (M7); the UI with the built-in editor, the app image, hot reload, the debugger, the language server `crag lsp` and the debug adapter `crag dap` (M5); the agent server `crag mcp` and its tools (M9) |
| `crates/crag-diag` | The registry of diagnostic codes: one entry per code in `diagnostics/`, with its rule, why, a refused program and its fix, and its section of the specification (M9) |
| `crates/crag-mcp` | The facade over the Model Context Protocol SDK, on which the agent server speaks to coding agents (M9) |
| `crates/crag-session` | Session manager: image processes and their supervision (M3) |
| `crates/crag-eval` | Compile-time evaluation of constants, `embed`s among them, in the metered tier (M3) |
| `crates/crag-fmt` | The formatter: the canonical layout of source files (M5) |
| `crates/crag-package` | Packages: manifests, versions, folder registries, resolution and the SBOM (M6) |
| `std` | The standard library: the prelude `std.core` with its functions on text, bytes and collections, `std.time`, `std.task`, `std.stream`, `std.io`, `std.env`, `std.test` and `std.transport`, which declares `Expr`, sends code to a peer with `send`, takes it back with `decode`, runs received code with `run`, and manages the process's budgets |
| `examples` | Small programs to run and explore: hello world, reading a file, loading a web page |

## Build

The toolchain is pinned in `rust-toolchain.toml` (Rust 1.100.1 with rustfmt,
clippy and the `x86_64-unknown-linux-musl` target); rustup installs it on the
first cargo run. The runtime archive holds C code, so the host also needs a
musl C compiler, `musl-gcc` (Debian and Ubuntu: `apt install musl-tools`).

    cargo build
    cargo test
    cargo clippy --all-targets
    cargo fmt

Three settings stress the runtime: `CRAG_TORTURE=1` moves a fiber's stack
at every stack check, `CRAG_JITTER=<seed>` adds random delays at every
suspension point and wake, and the loom models check the lock-free parts
under every interleaving that matters:

    CRAG_TORTURE=1 cargo test
    CRAG_JITTER=7 cargo test
    RUSTFLAGS="--cfg loom" CARGO_TARGET_DIR=target/loom \
        cargo test -p crag-runtime --release --lib loom_model

The eval fuzz run feeds random programs — loops, deep recursion, large
allocations, trapping arithmetic — through the agent server's `eval`;
each must end in a structured outcome and leave the session answering.
It runs 24 programs with the suite; more, or another sequence:

    CRAG_FUZZ=200 CRAG_FUZZ_SEED=7 cargo test -p crag-driver --test eval_fuzz

`CRAG_OPT=1` compiles in the optimizing tier, with the MIR optimizer's
passes and Cranelift's speed setting:

    CRAG_OPT=1 cargo test

Otherwise `crag run`, `crag test`, the REPL and the app the UI runs
compile in the baseline tier and swap a function for optimized code once
it counted 10,000 calls and loop iterations; a breakpoint sends it back.
`CRAG_HOT` sets that count; `CRAG_HOT=1` optimizes nearly everything that
runs for more than a few milliseconds, and `CRAG_HOT=0` never optimizes:

    CRAG_HOT=1 cargo test

Release executables link the program's object with the runtime archive,
`crag-rt` built for `x86_64-unknown-linux-musl`, statically and with the
Rust toolchain's lld. The tests of `crag-aot` build the archive first;
by hand:

    cargo build -p crag-rt --release --target x86_64-unknown-linux-musl

A program that runs received code with `run` of `std.transport` links
with the archive that also holds the receiver, the compiler's front end
and code generator, built by itself so that its features stay its own:

    cargo build -p crag-rt-receive --release --target x86_64-unknown-linux-musl

The `crag` command works on the project in the current directory, a
directory with a `package.crag` naming the package and its `main` module:

    cargo build -p crag-driver
    cd my-project
    /path/to/target/debug/crag run [argument...]
    /path/to/target/debug/crag test [filter]
    /path/to/target/debug/crag fmt [--check] [all | - | file...]
    /path/to/target/debug/crag build [--skip-tests]

`crag run` passes what follows it to the program, which reads it with
`args()` of `std.env`. A test checks with the assertions of `std.test`;
`crag test` reports every one that failed, at its line, and the test goes
on after it.

`crag build` runs the project's tests and, when they pass, writes its
release executable to `dist/<package>`, linked statically with the runtime
archive built above; `--skip-tests` builds without running them. The REPL's
`:build` does the same, `:build skip-tests` without the tests.

`crag fmt` formats every module of the project in place, or the files
named; `-` formats standard input to standard output, and `--check` only
lists the files that are not formatted.

`examples/` holds small projects to start from: `hello`, `files`, which
prints a text file, and `web`, which loads a web page. Its README tells
how to run them and explore them in the editor and the REPL.

Packages come from folder registries, which `registries.crag` in the
settings directory (`$CRAG_HOME`, else `~/.crag`) lists:

    registry team "/srv/crag"

`crag registry new <name> <folder>` makes an empty registry and adds it
there; `crag registry add <name> <folder>` adds one that exists, such as a
team's shared folder. `crag registry list` and `crag registry remove
<name>` show and edit the list; removing leaves the folder as it is.

`build`, `run`, `test` and `fmt` are short; the other commands come after the name
of their area, `package` or `registry`. `crag package new <name> [--lib]`
creates a project; `crag package add <package> [version]`, `remove`,
`upgrade <package> [--version=V] | all`, `outdated` and `deps` manage its
imports. Each major of a package settles on the highest version any
manifest requires; the committed `sbom.crag` pins the content hash of
every package, and a build refuses a mismatch until `crag package sbom
regenerate` accepts it on purpose. `crag package sbom diff` shows the
change.

`crag package publish <registry>` checks a library and places it into a
registry: its tests pass, it has no type holes, and its `api.crag`, the
public declarations with their inferred errors, effects and escaping
parameters, needs no larger version step than the one taken since the
previous version of its major. `crag package pack` builds the same folder
in `target/package/` without publishing it. In the REPL, `:package add`
and the others do the same, as `:registry` does for the registries, and
the session can use an added package at once.

Compiled code is kept in the settings directory's `cache/`, so a second
run, `crag test` or a new session compiles only what changed;
`CRAG_CACHE_STATS=1` prints how much was reused.

Every diagnostic has a code, such as `error[E0301]`, the same in `crag`,
the REPL, the language server and the agent server. Its entry in
`crates/crag-diag/diagnostics/` says what the rule is, why, and shows a
refused program and its fix; the agent server serves it as
`crag://diagnostic/E0301`. A code never changes meaning. A new diagnostic
needs an entry, and the test `diagnostic_codes` checks that every entry's
refused program reports its code and the fixed one checks clean;
`CRAG_DIAG=E0301` checks one.

`crag lsp` is the language server, for editors that speak the Language
Server Protocol: diagnostics as you type, hover, go to definition,
references, rename, completion, formatting and the outline. An editor
starts it in the project's directory, or names the project as its root.

With `CRAG_MIR=1`, `crag` also writes the MIR of what it compiles to
standard error, with what code generation does not support yet.

Without arguments on a terminal, `crag` opens the UI: the editor over the
REPL, buffers and files on the left, problems, tasks and watches on the
right. Ctrl+P switches files, Ctrl+K lists commands, F1, F12 and Shift+F12
tell about, go to and find a name, Ctrl+E evaluates the line in the
scratch image, F9 sets a breakpoint, Alt+R reloads the app and Ctrl+Q
quits. The line at the bottom shows the keys that matter where the focus
is, and the command palette names the key of each command. Without a
terminal, `crag` is the plain REPL.

`:help` lists the REPL's commands. `:cd <directory>` takes the session
to another directory and opens the project there, so `:cd examples/hello`
loads that example; alone, `:cd` tells where the session is. In a project,
`:start` runs the app in an image of its own; after editing its files,
`:reload` swaps the changed code into the running app, which keeps its
state and connections, and `:stop` ends it. `:break file:line` stops the
app's tasks at a line; `:paused`, `:locals`, `:step`, `:next`, `:out` and
`:continue` inspect and drive them.

`crag dap` is the debug adapter, for editors that speak the Debug Adapter
Protocol: `launch` with `"project"` naming the project's directory runs
the app, with line breakpoints, stepping and locals.

`crag mcp` is the agent server, for coding agents that speak the Model
Context Protocol: `check` type-checks a snippet, a file or the project,
`typeOf` gives an expression's type and effects, `members` and `searchStd`
find functions, `eval` runs code in the scratch image under a time limit,
`test` runs the project's tests, and `explain` tells what a diagnostic
code means. Each tool takes an optional `project` directory; without it
the server works in the project it was started in, or with `std` alone.
Three tools change state, and each asks the user first, through the
client (MCP elicitation), with an answer that can cover the whole
session: `fmt` formats modules in place, `refactor` renames a name
everywhere it is used, and `reload` starts the project's app in the
server's image or swaps changed code into it. `eval` refuses code with
the `io` effect until the user grants it, by answering the server's
question or by starting it with `--allow-io`; a client that cannot ask
needs the flag. The prompts `crag-principles`, `crag-write-module` and
`crag-fix-diagnostics` carry the working instructions, and `crag package
new` writes an `AGENTS.md` that points agents at the server and the
primer. With `CRAG_AGENT_STATS=1`, the diagnostic codes agents hit are
counted per code and day in `agent-stats` under the Crag home, and the
REPL's `:agent-stats` shows the most frequent; nothing leaves the
machine. The server also serves resources: `crag://primer`
says where Crag differs from the languages agents know,
`crag://principles` gives the design principles, `crag://spec/<section>`
one section of the specification, `crag://std/<module>` a module's
public declarations with their documentation, and `crag://project/api`
and `crag://project/manifest` the project's surface and manifest. The
primer and the specification come from `crates/crag-knowledge`; the
spec there is an export of the working draft, refreshed at release.
This repository's `.mcp.json` registers `target/debug/crag mcp`, so
agent sessions here use the toolchain as built.

    /path/to/target/debug/crag

## Use of Claude Code

Crag is designed and implemented with the help of
[Claude Code](https://claude.com/claude-code), Anthropic's coding agent. This
covers the specification documents as well as the code in `crates/`. Ralf
Claussnitzer directs the work, reviews the results and is responsible for
them.

## License

Copyright (C) 2026 Ralf Claussnitzer

Crag is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. Crag is distributed without any warranty. See [LICENSE](LICENSE) for
the full text.
