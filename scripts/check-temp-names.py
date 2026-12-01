#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fixed-temp-name lint (#318): the first name joined onto the system temp dir must be unique.

Since #317 every checkout on this machine shares one temp folder, and CI may put two matrix jobs
on one runner. A test that builds `<system temp>/some-fixed-name` therefore names the same path
in every run at once: two runs create, read and delete each other's file, and the failure lands
in code nobody touched. Worse, an export target with `overwrite: true` is silently replaced
rather than failing, which is a wrong pass.

The repository's convention is to put the process id in the name --
`env::temp_dir().join(format!("cutweave-thing-{}", std::process::id()))` -- or to let the OS pick
a random one (`mkdtemp`, `TempDir`). This lint fails when neither is in sight.

**What it checks.** Only the FIRST component joined onto the system temp dir, reached as:

* Rust: `env::temp_dir().join("lit")` / `.join(format!("lit..."))`, and `x.join("lit")` where `x`
  was bound by `let x = env::temp_dir();` (nothing else) in the same file.
* TS: `tmpdir()` / `os.tmpdir()` as an argument, followed by a string literal
  (`path.join(tmpdir(), "lit")`).
* Python: `gettempdir()` followed by `, "lit"` or `) / "lit"`.

A name is accepted when the four lines starting at the match hold evidence of uniqueness: the
process id (`process::id()`, `process.pid`, `getpid()`, `{pid}`), or an OS-chosen name
(`mkdtemp`, `mkstemp`, `TempDir`, `NamedTempFile`), or a random/clock component (`Uuid`, `uuid`,
`random`, `nanos`, `SystemTime`).

**What it deliberately does NOT check**, because these cannot collide between processes:

* anything joined onto a path that is already unique -- `dir.join("fonts")` under a per-process
  `dir`, and every `TempDir`/`mkdtemp` leaf. A constant leaf name inside a per-test temp folder is
  correct code, and flagging it would bury the real findings; only the first component off the
  system temp dir is in scope, so those are never looked at.
* repo-local scratch (`target/tmp/...`): the target dir is per-checkout, and cargo's own lock
  serializes two runs in one checkout.

**What it cannot catch.** The temp dir reached through a helper (`let p = in_temp("name")`, a
function returning a path) is invisible: the lint follows one `let` binding, not call graphs. A
`process::id()` on an unrelated nearby line silences it for that site. And it judges the name, not
whether the file is ever written: a fixed name no process creates is reported all the same, so say
why with `temp-names: allow` on the line or the line above it.

The samples that prove all of the above live in `scripts/check-temp-names/fixtures/`, which the
walk skips, because `scripts/` is itself scanned: a fixed name written in this folder would be
reported like any other. `scripts/test_check_temp_names.py` reads them, and also runs the scan
over the whole repository and asserts it is clean -- the one check that catches a lint which
passes its unit tests while failing `just check`.

Usage:
  python scripts/check-temp-names.py          # scan the repository
  python scripts/check-temp-names.py PATH...  # scan specific files (same rules)
Exit 0 clean, 1 on any fixed name.
"""
import importlib.util
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# This lint's planted material, in its own folder beside it the way `check-no-literals`'s is.
# `scripts/` IS scanned (a script can create a temp file too), so the samples must live where the
# walk skips them -- the folder name is in `SKIP_DIRS` -- or the lint reports its own fixtures.
FIXTURES = Path(__file__).resolve().parent / "check-temp-names" / "fixtures"
ROOTS = ("crates", "xtask", "spikes", "apps", "packages", "scripts")
EXTS = {".rs", ".ts", ".tsx", ".py"}
SKIP_DIRS = {
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
    ".tmp",
    "storybook-static",
    "check-temp-names",  # this lint's own planted fixtures (see FIXTURES)
}
ALLOW_MARKER = "temp-names: allow"
WINDOW = 4  # the matched line and the three after it: a multi-line `format!(…)` fits

# How the system temp dir is named, per language.
TEMP_RX = {
    ".rs": re.compile(r"(?:std::)?env::temp_dir\(\)"),
    ".ts": re.compile(r"(?:os\.)?tmpdir\(\)"),
    ".py": re.compile(r"(?:tempfile\.)?gettempdir\(\)"),
}
# The first component joined onto it, in the text that follows the match (whitespace collapsed).
LEAF_RX = {
    ".rs": re.compile(r"""^\s*\.join\(\s*(?:format!\(\s*)?r?#*"([^"]*)"""),
    ".ts": re.compile(r"""^\s*,\s*["'`]([^"'`]*)"""),
    ".py": re.compile(r"""^\s*(?:,|\)\s*/)\s*[A-Za-z]{0,2}["']([^"']*)"""),
}
# Rust bindings. A name bound to a BARE `env::temp_dir()` is a temp root, so `x.join("lit")` is
# checked too; any other `let x = …` takes the name back, so a shadowing `let dir = tmp.path()`
# does not make the constant leaves under it findings.
LET_RX = re.compile(r"\blet\s+(?:mut\s+)?(\w+)\s*=(.*)$")
BARE_RX = re.compile(r"^\s*(?:std::)?env::temp_dir\(\)\s*;")
UNIQUE = (
    "process::id()",
    "process.pid",
    "getpid()",
    "{pid}",
    "mkdtemp",
    "mkstemp",
    "TempDir",
    "NamedTempFile",
    "Uuid",
    "uuid",
    "random",
    "nanos",
    "SystemTime",
)

_spec = importlib.util.spec_from_file_location(
    "check_no_literals", Path(__file__).resolve().parent / "check-no-literals.py"
)
_nl = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_nl)  # reuse the string-aware comment stripper (Rust and TS)


def strip_python_comments(text: str) -> str:
    """Blanks `#` comments line by line, keeping line count. Quote-aware within a line."""
    out: list[str] = []
    for line in text.splitlines():
        quote, kept = "", []
        for c in line:
            if quote:
                if c == quote:
                    quote = ""
            elif c in "'\"":
                quote = c
            elif c == "#":
                break
            kept.append(c)
        out.append("".join(kept))
    return "\n".join(out)


def dialect(ext: str) -> str:
    return {".tsx": ".ts"}.get(ext, ext)


def code_lines(text: str, ext: str) -> list[str]:
    stripped = strip_python_comments(text) if ext == ".py" else _nl.strip_comments(text, ext)
    return stripped.splitlines()


def scan_text(text: str, ext: str) -> list[tuple[int, str]]:
    """(line, name) for each fixed first component under the system temp dir."""
    lang = dialect(ext)
    temp_rx, leaf_rx = TEMP_RX.get(lang), LEAF_RX.get(lang)
    if temp_rx is None:
        return []
    raw, lines = text.splitlines(), code_lines(text, ext)
    roots: set[str] = set()
    starts: list[tuple[int, int]] = []  # (line index, column after the temp-dir expression)
    for i, line in enumerate(lines):
        for m in temp_rx.finditer(line):
            starts.append((i, m.end()))
        for name in sorted(roots):
            for m in re.finditer(rf"\b{re.escape(name)}(?=\s*\.join\()", line):
                starts.append((i, m.end()))
        if lang == ".rs":
            for m in LET_RX.finditer(line):
                name, rhs = m.group(1), m.group(2)
                if BARE_RX.match(rhs):
                    roots.add(name)
                else:
                    roots.discard(name)
    out = []
    for i, col in sorted(set(starts)):
        window = lines[i : i + WINDOW]
        tail = re.sub(r"\s+", " ", " ".join([lines[i][col:]] + window[1:]))
        leaf = leaf_rx.match(tail)
        if leaf is None or not leaf.group(1):
            continue
        if any(u in " ".join(window) for u in UNIQUE):
            continue
        if any(ALLOW_MARKER in r for r in raw[max(0, i - 1) : i + 1]):
            continue
        out.append((i + 1, leaf.group(1)))
    return out


def repo_files(root: Path = ROOT) -> list[Path]:
    """The scanned files. Skipped folders are pruned, not walked: `node_modules` and a spike's
    own `target/` hold far more files than the repository itself."""
    files = []
    for top in ROOTS:
        base = root / top
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            files += [
                Path(dirpath) / name for name in sorted(filenames) if Path(name).suffix in EXTS
            ]
    return files


def check_files(paths: list[Path], root: Path = ROOT) -> list[str]:
    problems = []
    for p in paths:
        for lineno, name in scan_text(p.read_text(encoding="utf-8"), p.suffix):
            try:
                rel = p.resolve().relative_to(root).as_posix()
            except ValueError:
                rel = p.as_posix()
            problems.append(
                f"{rel}:{lineno}: `{name}` under the system temp dir is the same path in every "
                "run; add a per-process component (the process id, or mkdtemp/TempDir)"
            )
    return problems


def main(argv: list[str]) -> int:
    files = [Path(a) for a in argv] if argv else repo_files()
    problems = check_files(files)
    if problems:
        print("\n".join(problems), file=sys.stderr)
        print(
            f"\ncheck-temp-names: {len(problems)} fixed temp name(s). Every checkout on this "
            "machine shares one temp folder (#317), so a fixed name lets two runs meet (#318). "
            "Name it for the process, or write `temp-names: allow` with the reason it cannot "
            "collide.",
            file=sys.stderr,
        )
        return 1
    print(f"check-temp-names: ok ({len(files)} files scanned)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
