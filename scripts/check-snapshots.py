#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Pending-snapshot lint (#322): no insta scratch state in the repository.

Rejects, among tracked files:
  * any `*.snap.new`: insta's pending snapshot, written when a snapshot test fails
  * any `*.snap` whose header carries an `assertion_line:` line: that metadata only appears in
    pending snapshots, so it means a `.snap.new` was renamed or copied over the real snapshot

Usage:
  python scripts/check-snapshots.py          # scan every tracked file (git ls-files)
  python scripts/check-snapshots.py PATH...  # scan specific files
"""
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

NEW_HELP = (
    "a `.snap.new` is insta's pending snapshot: it exists because a snapshot test is FAILING "
    "and the difference was never resolved. Do not commit it, and do not just delete it. "
    "Review the difference (`cargo insta review`, or `INSTA_UPDATE=always` then `git diff` "
    "on the `.snap`). If the new output is right, accept it into the `.snap`; if not, fix "
    "the code. Then delete the `.snap.new`."
)
HEADER_HELP = (
    "an `assertion_line:` header belongs to pending snapshots only; a committed `.snap` must "
    "not carry one. This usually means a `.snap.new` was renamed over the `.snap` without "
    "review. Re-run the test, review and accept the snapshot properly (or delete that "
    "header line if the content is already correct)."
)


def has_pending_header(text: str) -> bool:
    """True if the YAML front matter (between the first two `---` lines) has `assertion_line:`."""
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return False
    for line in lines[1:]:
        if line.strip() == "---":
            return False
        if line.startswith("assertion_line:"):
            return True
    return False


def scan(root: Path, rels: list[str]) -> list[tuple[str, str]]:
    """Return (path, message) for each offending file in `rels` (posix paths under `root`)."""
    found = []
    for rel in rels:
        if rel.endswith(".snap.new"):
            found.append((rel, "pending snapshot (.snap.new) is tracked"))
        elif rel.endswith(".snap"):
            try:
                text = (root / rel).read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue  # tracked but deleted in the working tree
            if has_pending_header(text):
                found.append((rel, "snapshot carries an `assertion_line:` header"))
    return found


def tracked_files() -> list[str]:
    out = subprocess.run(
        ["git", "ls-files"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout
    return out.splitlines()


def main(argv: list[str]) -> int:
    rels = [Path(a).as_posix() for a in argv] if argv else tracked_files()
    root = Path.cwd() if argv else ROOT
    found = scan(root, rels)
    for rel, msg in found:
        print(f"{rel}: {msg}")
    if found:
        print(file=sys.stderr)
        if any(r.endswith(".snap.new") for r, _ in found):
            print(f"check-snapshots: {NEW_HELP}", file=sys.stderr)
        if any(r.endswith(".snap") for r, _ in found):
            print(f"check-snapshots: {HEADER_HELP}", file=sys.stderr)
        print(f"check-snapshots: {len(found)} problem(s)", file=sys.stderr)
        return 1
    print(f"check-snapshots: ok ({len(rels)} files scanned)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
