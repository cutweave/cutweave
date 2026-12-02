#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Vitest alias lint (#333): a package's suites must resolve when Vitest runs inside the package.

Vite and Vitest read their config from the directory they are started in and never walk up, so
the root `vitest.config.ts` does not apply to `vitest run` inside `packages/<name>`. A package
whose suites import another workspace package as source (`@cutweave/protocol/wasm`, ...) needs
its own config carrying the aliases -- and it must take them from the single list in
`vite-shared.ts`, not a copy of its own, because copies drift.

For every workspace package under `packages/*` and `apps/*` that has `*.test.ts` files, this
walks the relative-import graph from each suite, collects the bare `@cutweave/...` specifiers it
reaches through *runtime* imports (`import type` is erased by esbuild and cannot fail at run
time), and reports:

  * no-config            suites need an alias and the package has no Vite/Vitest config at all
  * aliases-not-shared   the package has a config, needs aliases, but does not import
                         `workspaceAliases` from vite-shared.ts
  * copied-aliases       a config spells out `@cutweave/...` alias entries of its own
  * alias-missing        a reached specifier matches no rule in the shared list
  * alias-target-missing a reached specifier resolves through the shared list to a path that
                         does not exist on disk

Usage:
  python scripts/check-vitest-aliases.py              # scan the repository
  python scripts/check-vitest-aliases.py --self-test  # prove the rules fire on planted fixtures
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = Path(__file__).resolve().parent / "check-vitest-aliases" / "fixtures"
PACKAGE_GLOBS = ("packages/*", "apps/*")
SHARED = "vite-shared.ts"
SHARED_EXPORT = "workspaceAliases"
SOURCE_EXTS = {".ts", ".tsx", ".mts"}
CONFIG_NAMES = [
    f"{kind}.config.{ext}"
    for kind in ("vitest", "vite")
    for ext in ("ts", "mts", "cts", "js", "mjs", "cjs")
]

# `import x from "s"` / `export { x } from "s"` / `import "s"`, but not `import type ... from "s"`.
# A type-only import is erased before the module is ever loaded, so it needs no alias.
STATIC_IMPORT = re.compile(
    r"""^[ \t]*(?:import|export)[ \t]+(?!type[ \t])(?:[^;'"]*?[ \t]from[ \t]+)?["']([^"']+)["']""",
    re.M,
)
DYNAMIC_IMPORT = re.compile(r"""import\([ \t\n]*["']([^"']+)["']""")
# `const protocolSrc = src("protocol");` in vite-shared.ts.
SRC_BINDING = re.compile(r"""const[ \t]+(\w+)[ \t]*=[ \t]*src\([ \t]*["']([\w.-]+)["'][ \t]*\)""")
# `{ find: /^@cutweave\/protocol\/(.*)$/, replacement: `${protocolSrc}/$1` },`
ALIAS_ENTRY = re.compile(
    r"""\{\s*find:\s*/(?P<find>.+?)/,\s*replacement:\s*`\$\{(?P<var>\w+)\}(?P<tail>[^`]*)`\s*,?\s*\}"""
)
# A config that spells out its own `@cutweave/...` alias entry instead of importing the list.
OWN_ALIAS_ENTRY = re.compile(r"""find:\s*/\^@cutweave""")
WORKSPACE_SCOPE = "@cutweave/"


def source_files(root: Path) -> dict[str, Path]:
    """Every TS source file under the workspace package globs, keyed by repo-relative posix path."""
    found: dict[str, Path] = {}
    for pattern in PACKAGE_GLOBS:
        for pkg in sorted(root.glob(pattern)):
            if not pkg.is_dir():
                continue
            for p in sorted(pkg.rglob("*")):
                if p.suffix not in SOURCE_EXTS or not p.is_file():
                    continue
                if "node_modules" in p.parts or "dist" in p.parts:
                    continue
                found[p.relative_to(root).as_posix()] = p
    return found


def specifiers(text: str) -> set[str]:
    return set(STATIC_IMPORT.findall(text)) | set(DYNAMIC_IMPORT.findall(text))


def build_graph(files: dict[str, Path]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    """Resolve each file's relative imports to other scanned files; keep the bare ones aside."""
    local: dict[str, set[str]] = {}
    bare: dict[str, set[str]] = {}
    for rel, path in files.items():
        here, there = set(), set()
        for spec in specifiers(path.read_text(encoding="utf-8")):
            if not spec.startswith("."):
                there.add(spec)
                continue
            base = _normalize((Path(rel).parent / spec).as_posix())
            candidates = [base]
            if base.endswith(".js"):
                candidates.append(base[:-3] + ".ts")
            candidates += [base + ".ts", base + ".tsx", base + "/index.ts"]
            for cand in candidates:
                if cand in files:
                    here.add(cand)
                    break
        local[rel] = here
        bare[rel] = there
    return local, bare


def _normalize(rel: str) -> str:
    parts: list[str] = []
    for part in rel.split("/"):
        if part in ("", "."):
            continue
        if part == ".." and parts and parts[-1] != "..":
            parts.pop()
        else:
            parts.append(part)
    return "/".join(parts)


def reached(start: str, local: dict[str, set[str]], bare: dict[str, set[str]]) -> set[str]:
    seen, stack, out = {start}, [start], set()
    while stack:
        cur = stack.pop()
        out |= bare.get(cur, set())
        for nxt in local.get(cur, ()):
            if nxt not in seen:
                seen.add(nxt)
                stack.append(nxt)
    return out


def alias_rules(root: Path) -> list[tuple[re.Pattern[str], str]]:
    """The shared list, as (compiled find pattern, replacement template) with $1 -> \\1."""
    text = (root / SHARED).read_text(encoding="utf-8")
    dirs = {name: f"packages/{pkg}/src" for name, pkg in SRC_BINDING.findall(text)}
    rules = []
    for m in ALIAS_ENTRY.finditer(text):
        base = dirs.get(m.group("var"))
        if base is None:
            continue
        tail = m.group("tail").replace("$1", r"\1")
        rules.append((re.compile(m.group("find")), base + tail))
    return rules


def resolve(spec: str, rules: list[tuple[re.Pattern[str], str]]) -> str | None:
    for pattern, template in rules:
        if pattern.match(spec):
            return _normalize(pattern.sub(template, spec))
    return None


def target_exists(root: Path, rel: str) -> bool:
    p = root / rel
    return p.is_file() or (p / "index.ts").is_file() or p.with_suffix(".ts").is_file()


def config_for(pkg: Path) -> Path | None:
    for name in CONFIG_NAMES:
        candidate = pkg / name
        if candidate.is_file():
            return candidate
    return None


def scan(root: Path) -> list[str]:
    files = source_files(root)
    local, bare = build_graph(files)
    rules = alias_rules(root)
    findings: list[str] = []

    for pattern in PACKAGE_GLOBS:
        for pkg in sorted(root.glob(pattern)):
            if not pkg.is_dir():
                continue
            prefix = pkg.relative_to(root).as_posix() + "/"
            suites = sorted(r for r in files if r.startswith(prefix) and r.endswith(".test.ts"))
            if not suites:
                continue
            needed: dict[str, str] = {}
            for suite in suites:
                for spec in reached(suite, local, bare):
                    if spec.startswith(WORKSPACE_SCOPE):
                        needed.setdefault(spec, suite)
            config = config_for(pkg)
            rel_pkg = prefix.rstrip("/")

            if config is not None:
                src = config.read_text(encoding="utf-8")
                rel_cfg = config.relative_to(root).as_posix()
                if OWN_ALIAS_ENTRY.search(src):
                    findings.append(
                        f"{rel_cfg}: [copied-aliases] spells out its own @cutweave aliases; "
                        f"import {{ {SHARED_EXPORT} }} from {SHARED} instead"
                    )
                if needed and SHARED_EXPORT not in src:
                    findings.append(
                        f"{rel_cfg}: [aliases-not-shared] suites import "
                        f"{', '.join(sorted(needed))} but the config does not import "
                        f"{{ {SHARED_EXPORT} }} from {SHARED}"
                    )
            elif needed:
                findings.append(
                    f"{rel_pkg}: [no-config] suites import {', '.join(sorted(needed))} but the "
                    f"package has no Vitest config, so `vitest run` inside it cannot load them; "
                    f"add {rel_pkg}/vitest.config.ts taking {{ {SHARED_EXPORT} }} from {SHARED}"
                )

            for spec, suite in sorted(needed.items()):
                target = resolve(spec, rules)
                if target is None:
                    findings.append(f"{suite}: [alias-missing] no rule in {SHARED} matches {spec}")
                elif not target_exists(root, target):
                    findings.append(
                        f"{suite}: [alias-target-missing] {spec} resolves to {target}, "
                        "which does not exist"
                    )
    return findings


def self_test() -> int:
    expected = {
        "packages/alpha: [no-config]",
        "packages/bravo/vitest.config.ts: [copied-aliases]",
        "packages/bravo/vitest.config.ts: [aliases-not-shared]",
        "packages/charlie/src/c.test.ts: [alias-missing]",
        "packages/foxtrot/src/f.test.ts: [alias-target-missing]",
    }
    if not (FIXTURES / "repo" / SHARED).is_file():
        print("self-test: fixtures missing", file=sys.stderr)
        return 1
    findings = scan(FIXTURES / "repo")
    heads = {f.split("] ")[0] + "]" for f in findings}
    failures = [f"expected {e} was NOT reported" for e in sorted(expected - heads)]
    failures += [f"unexpected finding: {u}" for u in sorted(heads - expected)]
    # The two clean packages must stay silent: delta shares the list, echo needs no alias.
    for clean in ("packages/delta", "packages/echo"):
        for f in findings:
            if f.startswith(clean):
                failures.append(f"false positive on {clean}: {f}")
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print(f"check-vitest-aliases self-test ok ({len(findings)} planted findings)")
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()
    findings = scan(ROOT)
    if findings:
        print("\n".join(findings))
        print(
            f"\ncheck-vitest-aliases: {len(findings)} problem(s). A suite that only loads from "
            "the repository root is a trap, not a test (#333).",
            file=sys.stderr,
        )
        return 1
    print("check-vitest-aliases: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
