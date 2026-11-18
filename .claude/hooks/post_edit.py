#!/usr/bin/env python3
# This file is part of Crag. GPL-3.0-or-later; see LICENSE.
#
# PostToolUse: after an edit to a Rust file, formats its crate and runs
# clippy on it (docs/agents/README.md, "Hooks"). Failures go back to
# Claude through exit 2. Runs in the edited file's worktree, so an agent
# in its own worktree checks its own code. Every run is capped, and the
# toolchain containers a timeout leaves are killed.
import json
import os
import subprocess
import sys

data = json.load(sys.stdin)
inp = data.get("tool_input") or {}
cwd = data.get("cwd") or os.getcwd()
path = os.path.realpath(os.path.join(cwd, inp.get("file_path", "")))
if not path.endswith(".rs") or not os.path.exists(path):
    sys.exit(0)

top = subprocess.run(["git", "-C", os.path.dirname(path), "rev-parse", "--show-toplevel"],
                     capture_output=True, text=True).stdout.strip()
if not top or not os.path.exists(os.path.join(top, "cargo")):
    sys.exit(0)
rel = os.path.relpath(path, top).split(os.sep)
if len(rel) >= 2 and rel[0] == "crates":
    package = rel[1]
elif rel[0] == "xtask":
    package = "xtask"
else:
    sys.exit(0)


def run(args, limit):
    try:
        out = subprocess.run(["./cargo"] + args, cwd=top, capture_output=True, text=True, timeout=limit)
        return out.returncode, out.stdout + out.stderr
    except subprocess.TimeoutExpired:
        subprocess.run("docker ps -q --filter ancestor=crag-dev | xargs -r docker kill",
                       shell=True, capture_output=True)
        return None, f"./cargo {' '.join(args)} took longer than {limit}s"


code, out = run(["fmt", "-p", package], 300)
if code != 0:
    print(f"cargo fmt -p {package} failed:\n{out[-4000:]}", file=sys.stderr)
    sys.exit(2)
code, out = run(["clippy", "--quiet", "-p", package, "--all-targets", "--", "-D", "warnings"], 900)
if code != 0:
    lines = out.strip().splitlines()
    print(f"cargo clippy -p {package} failed (fmt was applied):\n" + "\n".join(lines[-80:]), file=sys.stderr)
    sys.exit(2)
sys.exit(0)
