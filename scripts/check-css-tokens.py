#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unknown-token lint (#335): every `var(--name)` must name a custom property that exists.

A `var()` of an undefined property silently computes to nothing (an invisible border, a
transparent fill) and every visibility test still passes, so a renamed or removed design token
goes unnoticed. This scans CSS and TSX under packages/, apps/ and design/ and fails on a
`var(--name)` whose name is not defined by either:
  1. the generated token CSS (design/tokens.css, packages/ui/src/tokens/*.css), or
  2. the same unit: a `--name:` declaration (CSS, a TSX style object such as `{"--at": ...}`,
     `setProperty("--x", ...)`, a Tailwind `[--x:1px]`, an HTML preview's inline style) anywhere in
     the same package: the first two path segments (packages/ui, packages/editor, apps/desktop;
     design/ is one unit). A component's stylesheet and the TSX that sets its per-instance
     properties live in different files, so file scope would flag correct code; package scope still
     catches a token renamed in the token set, and does not let one package lean on another's.
Names the platform or a library provides (`--radix-*`) are accepted.

`var(--x, fallback)` counts as defined: a fallback is the author saying the property may be absent.
`var(--${name})` and other names built at runtime are skipped (they cannot be checked statically);
every other `var()` on the same line is still checked. Comments are ignored; a line carrying
`css-tokens: allow` is skipped (say why next to it).

Usage:
  python scripts/check-css-tokens.py          # scan the repository
  python scripts/check-css-tokens.py PATH...  # scan specific files (same rules)
Exit 0 clean, 1 on any unknown token.
"""
import difflib
import importlib.util
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXTS = {".css", ".tsx"}
ROOTS = ("packages", "apps", "design")
SKIP_DIRS = {"node_modules", "target", "dist", "build", ".git", "storybook-static"}
TOKEN_FILES = ("design/tokens.css", "packages/ui/src/tokens/*.css")
EXTERNAL_PREFIXES = ("--radix-",)
DEF_EXTS = {".css", ".ts", ".tsx", ".html"}
ALLOW_MARKER = "css-tokens: allow"

# `var(--name` then what follows decides: `)`/`,` = static name; anything else (`${`, a closing
# quote of a concatenation) = built at runtime.
VAR_RX = re.compile(r"\bvar\(\s*(--[\w-]*)([^\w\s-]|\s*[,)])?")
# Declarations: CSS `--x:`, TSX style objects `'--x':`, `setProperty('--x'`, Tailwind `[--x:1px]`.
DEF_RX = re.compile(r"(?<![\w-])(--[\w-]+)['\"`]?\s*:|setProperty\(\s*['\"`](--[\w-]+)|@property\s+(--[\w-]+)")

_spec = importlib.util.spec_from_file_location(
    "check_no_literals", Path(__file__).resolve().parent / "check-no-literals.py"
)
_nl = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_nl)  # reuse the string-aware comment stripper


def definitions(text: str) -> set[str]:
    return {next(g for g in m.groups() if g) for m in DEF_RX.finditer(text)}


def generated_tokens(root: Path = ROOT) -> set[str]:
    names: set[str] = set()
    for pattern in TOKEN_FILES:
        for f in root.glob(pattern):
            names |= definitions(f.read_text(encoding="utf-8"))
    return names


_unit_cache: dict[Path, set[str]] = {}


def unit_root(path: Path, root: Path = ROOT) -> Path:
    try:
        parts = path.resolve().relative_to(root).parts
    except ValueError:
        return path.resolve().parent
    return root.joinpath(*parts[:2]) if parts[0] in ("packages", "apps") else root / parts[0]


def component_defs(path: Path, root: Path = ROOT) -> set[str]:
    """Custom properties declared anywhere in the package containing `path` (see module doc)."""
    base = unit_root(path, root)
    if base not in _unit_cache:
        names: set[str] = set()
        for f in base.rglob("*") if base.is_dir() else [base]:
            if f.suffix in DEF_EXTS and f.is_file() and not SKIP_DIRS & set(f.parts):
                text = f.read_text(encoding="utf-8")
                if f.suffix != ".html":
                    text = _nl.strip_comments(text, f.suffix)
                names |= definitions(text)
        _unit_cache[base] = names
    return _unit_cache[base]


def scan_text(text: str, ext: str, known: set[str]) -> list[tuple[int, str]]:
    """(line, token) for each unknown static `var(--token)` with no fallback."""
    raw = text.splitlines()
    out = []
    for lineno, line in enumerate(_nl.strip_comments(text, ext).splitlines(), 1):
        if ALLOW_MARKER in (raw[lineno - 1] if lineno <= len(raw) else ""):
            continue
        for m in VAR_RX.finditer(line):
            name, tail = m.group(1), m.group(2) or ""
            if name.endswith("-") and tail:  # `var(--foo-${x})`
                continue
            if tail and tail.strip() not in (",", ")"):  # dynamic: `var(--${x})`, `var(--a" + b`
                continue
            if not tail and not re.match(r"\s*[,)]", line[m.end(1) :]):
                continue
            if tail.strip() == "," or re.match(r"\s*,", line[m.end(1) :]):
                continue  # fallback given: author says it may be absent
            if name not in known and not name.startswith(EXTERNAL_PREFIXES):
                out.append((lineno, name))
    return out


def suggest(name: str, known: set[str]) -> list[str]:
    return difflib.get_close_matches(name, sorted(known), n=3, cutoff=0.6)


def repo_files() -> list[Path]:
    files = []
    for top in ROOTS:
        base = ROOT / top
        if base.is_dir():
            for p in sorted(base.rglob("*")):
                if p.suffix in EXTS and p.is_file() and not SKIP_DIRS & set(p.parts):
                    files.append(p)
    return files


def check_files(paths: list[Path], root: Path = ROOT) -> list[str]:
    tokens = generated_tokens(root)
    problems = []
    for p in paths:
        local = component_defs(p, root)
        known = tokens | local
        for lineno, name in scan_text(p.read_text(encoding="utf-8"), p.suffix, known):
            try:
                rel = p.resolve().relative_to(root).as_posix()
            except ValueError:
                rel = p.as_posix()
            hint = suggest(name, known)
            tail = f" Did you mean {', '.join(hint)}?" if hint else ""
            problems.append(
                f"{rel}:{lineno}: var({name}) is not defined by the generated tokens "
                f"(design/tokens.json) or declared in this package.{tail}"
            )
    return problems


def main(argv: list[str]) -> int:
    files = [Path(a) for a in argv] if argv else repo_files()
    problems = check_files(files)
    if problems:
        print("\n".join(problems), file=sys.stderr)
        print(
            f"\ncheck-css-tokens: {len(problems)} unknown token(s). Fix the name, add the token to "
            "design/tokens.json, or define the property in the same package. "
            "var(--x, fallback) is accepted.",
            file=sys.stderr,
        )
        return 1
    print(f"check-css-tokens: ok ({len(files)} files scanned)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
