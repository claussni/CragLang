#!/usr/bin/env python3
# This file is part of Crag. GPL-3.0-or-later; see LICENSE.
#
# PreToolUse guard (docs/agents/README.md, "Hooks"). Exit 2 refuses the
# tool call and tells Claude why on stderr.
#
# - Gates and agent config are the maintainer's: nobody edits xtask/,
#   layers.toml, .claude/, CLAUDE.md, CI config, .cargo/config.toml or
#   .mcp.json, by edit tool or by shell.
# - Each agent writes only where its role allows.
# - decisions.md and mcp-gaps.md accept appends only.
# - No --no-verify commits (test-author excepted, for red tests).
import json
import os
import re
import subprocess
import sys

data = json.load(sys.stdin)
tool = data.get("tool_name", "")
inp = data.get("tool_input") or {}
agent = data.get("agent_type") or ""
cwd = data.get("cwd") or os.getcwd()
project = os.environ.get("CLAUDE_PROJECT_DIR", cwd)

PROTECTED = [
    r"^xtask/", r"(^|/)layers\.toml$", r"^\.claude/", r"(^|/)CLAUDE\.md$",
    r"^\.github/", r"^\.githooks/", r"^\.cargo/config\.toml$", r"^\.mcp\.json$",
]
TESTS = [r"^crates/[^/]+/tests/", r"^tests/"]
LOGS = ["docs/agents/decisions.md", "docs/agents/mcp-gaps.md"]
ONLY = {
    "planner": [r"^docs/agents/plans/[^/]+\.md$"] + ["^" + re.escape(l) + "$" for l in LOGS],
    "test-author": TESTS[:1] + [r"^tests/spec/"] + ["^" + re.escape(l) + "$" for l in LOGS],
    "architect-reviewer": [],
}
NO_TESTS = {"implementer", "janitor"}


def deny(msg):
    print(f"Refused by .claude/hooks/guard.py: {msg}", file=sys.stderr)
    sys.exit(2)


def git(args, where):
    try:
        out = subprocess.run(["git", "-C", where] + args, capture_output=True, text=True, timeout=20)
        return out.stdout.strip() if out.returncode == 0 else None
    except Exception:
        return None


def common_dir(where):
    d = git(["rev-parse", "--path-format=absolute", "--git-common-dir"], where)
    return os.path.realpath(d) if d else None


OURS = common_dir(project)


def repo_rel(path):
    """The path relative to its worktree root, if it is in this repository
    (the main checkout or one of its worktrees); else None."""
    path = os.path.realpath(os.path.join(cwd, path))
    d = path
    while d and not os.path.isdir(d):
        d = os.path.dirname(d)
    top = git(["rev-parse", "--show-toplevel"], d)
    if not top or common_dir(d) != OURS:
        return None
    top = os.path.realpath(top)
    if path != top and not path.startswith(top + os.sep):
        return None
    return os.path.relpath(path, top)


def any_match(patterns, rel):
    return any(re.search(p, rel) for p in patterns)


def check_write(rel):
    if any_match(PROTECTED, rel):
        deny(f"{rel} is a gate or agent config file; only the maintainer changes it. "
             "If it looks wrong, stop and report.")
    if agent in ONLY and not any_match(ONLY[agent], rel):
        deny(f"the {agent} agent may not write {rel}.")
    if agent in NO_TESTS and any_match(TESTS, rel):
        deny(f"the {agent} agent may not touch tests ({rel}). If a test looks wrong, stop and report.")


def check_append_only(rel, path):
    if rel not in LOGS or not os.path.exists(path):
        return
    old = open(path, encoding="utf-8").read()
    if tool == "Write":
        if not inp.get("content", "").startswith(old):
            deny(f"{rel} is append-only: keep every earlier line and add at the end.")
    else:
        edits = inp.get("edits") or [inp]
        for e in edits:
            o, n = e.get("old_string", ""), e.get("new_string", "")
            if e.get("replace_all") or not n.startswith(o):
                deny(f"{rel} is append-only: an edit may only add text after what it quotes.")


# Edit tools ----------------------------------------------------------------
if tool in ("Edit", "Write", "MultiEdit", "NotebookEdit"):
    if agent == "architect-reviewer":
        deny("the architect-reviewer is read-only.")
    path = inp.get("file_path") or inp.get("notebook_path") or ""
    rel = repo_rel(path)
    if rel is not None:
        check_write(rel)
        check_append_only(rel, os.path.realpath(os.path.join(cwd, path)))
    sys.exit(0)

if tool != "Bash":
    sys.exit(0)

# Shell ---------------------------------------------------------------------
cmd = inp.get("command", "")
# A path inside an agent's worktree is not the config dir it lives under.
scan = re.sub(r"\.claude/worktrees/[^/\s]+/?", "", cmd)

if re.search(r"--no-verify\b", cmd) or re.search(r"\bgit\b[^;&|]*\bcommit\b[^;&|]*\s-[a-zA-Z]*n", cmd):
    if agent != "test-author":
        deny("commits must pass the pre-commit gates; --no-verify is refused.")
if re.search(r"core\.hooksPath", cmd) and re.search(r"\bgit\b[^;&|]*\bconfig\b", cmd) \
        and not re.search(r"config\s+(--get\s+)?core\.hooksPath\s*($|[;&|])", cmd):
    deny("the hooks path is the maintainer's to change.")

WRITES = re.compile(
    r"(?<![0-9&])>(?!&)|\bsed\b[^;&|]*\s-i|\bperl\b[^;&|]*\s-i|\btee\b|\bmv\b|\bcp\b|\brm\b|\bchmod\b"
    r"|\bln\b|\btruncate\b|\btouch\b|\bdd\b|\binstall\b|\bpython3?\b|\bgit\s+(checkout|restore|rm|mv|apply|am|stash|reset)\b"
)
PROTECTED_WORDS = re.compile(
    r"(^|[\s'\"=/])(xtask/|layers\.toml|\.claude/|CLAUDE\.md|\.github/|\.githooks/|\.cargo/config|\.mcp\.json)"
)
if PROTECTED_WORDS.search(scan) and WRITES.search(scan):
    deny("the command looks like it writes a gate or agent config file; only the maintainer changes those.")

if agent == "architect-reviewer":
    allowed = re.compile(
        r"^(git\s+(diff|log|show|status|merge-base|rev-parse|branch|ls-files)\b"
        r"|(timeout\s+\d+\s+)?\./cargo\s+xtask\s+(layers|placeholders|escapes|dups)\b"
        r"|cat\b|ls\b|grep\b|rg\b|head\b|tail\b|wc\b|sed\s+-n\b|find\b(?!.*(-delete|-exec)))"
    )
    redirect = re.compile(r"(?<![0-9&])>(?!&|\s*/dev/null)")
    for part in re.split(r"&&|\|\||;|\|", cmd):
        part = part.strip()
        if part and not allowed.match(part):
            deny(f"the architect-reviewer's shell is read-only; `{part}` is not allowed.")
    if redirect.search(cmd):
        deny("the architect-reviewer may not redirect output into files.")

if agent in NO_TESTS:
    if re.search(r"(^|[\s'\"=/])(crates/[^/\s]+/)?tests/", scan) and WRITES.search(scan):
        deny(f"the {agent} agent may not touch tests.")
    if re.search(r"\bgit\b[^;&|]*\bcommit\b", cmd):
        staged = (git(["diff", "--cached", "--name-only"], cwd) or "").splitlines()
        if re.search(r"\s(-a|--all|-[a-zA-Z]*a[a-zA-Z]*)\b", cmd):
            staged += (git(["diff", "--name-only"], cwd) or "").splitlines()
        bad = [f for f in staged if any_match(TESTS, f) or any_match(PROTECTED, f)]
        if bad:
            deny(f"the {agent} agent may not commit changes to tests or gates: {', '.join(bad)}")
sys.exit(0)
