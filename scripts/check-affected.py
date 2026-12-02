#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Runs only the gate steps that the changed files can affect (`just check-affected`).

`just check` runs everything. This script diffs against a base commit, maps the changed files
to workspace crates and packages, adds every crate that depends on a changed crate (normal,
dev and build edges, transitively, from `cargo metadata`), and runs the same steps as
`just check` restricted to that set. Changes to shared configuration (root Cargo.toml,
Cargo.lock, toolchain, justfile, this script) fall back to the full gate. When the desktop app,
the editor (or a package it is built from, the UI kit among them), the engine or the CLI is
affected, the user-flow suite runs last (`just e2e-flows`, ADR-0018); the full gate runs it too.
When the render, media, engine or CLI crate changes, or the golden data or its runner, the
golden frames run before it (`just golden`, WP-1O.01); the full gate runs them too.

Base commit:
  * on `main`: the first parent of HEAD (the pre-merge main after a merge commit);
  * on any other branch: the merge base with `main`;
  * `--base <rev>` overrides both. Uncommitted changes are always included.

GPU lock (optional, for a machine that runs several gates at once): with `CUTWEAVE_GPU_LOCK_FILE`
set to a lock file, the steps that can use the graphics card (the user flows, the golden frames,
the full gate and tests of crates that can open a GPU) run one at a time across every gate that
uses the same file; everything else runs at once. Test steps are built first, outside the lock,
so only the test run itself waits. `CUTWEAVE_GPU_LOCK_HELD=1` means a caller already holds the
lock. Unset, nothing is locked.

Usage: python scripts/check-affected.py [--base REV] [--dry-run] [--keep-going]
"""

import argparse
import json
import os
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import PurePosixPath

# Crates that must compile to wasm32 (keep in sync with xtask/src/main.rs WASM_CRATES).
WASM_CRATES = {"cutweave-model", "cutweave-commands", "cutweave-render", "cutweave-text", "cutweave-tokens"}
# Crates whose registry, types or events feed `cargo xtask gen` (schema/, packages/protocol/src/generated).
GEN_INPUT_CRATES = {
    "cutweave-model", "cutweave-commands", "cutweave-commands-derive", "cutweave-ops",
    "cutweave-jobs", "cutweave-engine", "xtask",
}
# Crates the Electron bridge fixture build depends on.
BRIDGE_CRATES = {"cutweave-bridge", "cutweave-playback", "cutweave-model"}
# The UI's shared math module (WP-2C.06): `cutweave-wasm` (affected whenever a crate it re-exports
# changes) or its TypeScript side builds it, checks its typings snapshot and size budget, and runs
# its parity tests in Node.
WASM_MODULE_CRATE = "cutweave-wasm"
WASM_MODULE_PATHS = ("packages/protocol/wasm/", "packages/protocol/src/wasm/")
WASM_MODULE_STEP = "just wasm --check"
WASM_MODULE_TESTS = "pnpm exec vitest run packages/protocol/src/wasm"
# The user-flow suite (ADR-0018) runs the app against the engine and the CLI; a change to either
# (or to any crate they depend on, through `affected`) runs it.
FLOW_CRATES = {"cutweave-engine", "cutweave-cli"}
# The desktop app, the editor and the packages it is built from (the UI kit among them).
FLOW_PATHS = (
    "apps/desktop/", "packages/editor/", "packages/ui/", "packages/timeline/",
    "packages/protocol/", "packages/tokens/", "packages/preferences/", "design/",
)
FLOW_STEP = "just e2e-flows"
# Golden frames (WP-1O.01, testdata/golden/README.md): `cutweave render` draws them with the
# engine's media, render and export code. A change to one of these crates (not to everything
# upstream of the engine), to the references or to their runner runs them.
GOLDEN_CRATES = {"cutweave-render", "cutweave-media", "cutweave-engine", "cutweave-cli"}
GOLDEN_PATHS = ("testdata/golden/", "xtask/src/golden/")
GOLDEN_STEP = "just golden"

# Crates whose tests can open the GPU or a hardware decoder (wgpu, the engine's GPU thread, the
# preview path, `cutweave render`). Their test steps take the GPU lock when one is configured.
GPU_TEST_CRATES = {
    "cutweave-render", "cutweave-engine", "cutweave-media", "cutweave-playback",
    "cutweave-bridge", "cutweave-cli",
}
GPU_LOCK_ENV = "CUTWEAVE_GPU_LOCK_FILE"
GPU_LOCK_HELD_ENV = "CUTWEAVE_GPU_LOCK_HELD"

# Any change here can affect everything: run the full gate.
FULL_GATE_FILES = {
    "Cargo.toml", "rust-toolchain.toml", "rust-toolchain", "justfile",
    "deny.toml", "clippy.toml", "rustfmt.toml", ".cargo/config.toml",
    "scripts/check-affected.py",
}
JS_ROOT_FILES = {
    "package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", "biome.json", "biome.jsonc",
    "tsconfig.json", "tsconfig.base.json", "vitest.config.ts", "vite-shared.ts",
    "scripts/run-vitest.py",
}
JS_EXTS = {".ts", ".tsx", ".js", ".mjs", ".cjs", ".css", ".json", ".html"}


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True,
                          encoding="utf-8").stdout.strip()


def base_rev(explicit: str | None) -> str:
    if explicit:
        return explicit
    branch = git("rev-parse", "--abbrev-ref", "HEAD")
    if branch == "main":
        return "HEAD~1"
    return git("merge-base", "HEAD", "main")


def changed_files(base: str, committed_only: bool = False) -> list[str]:
    committed = git("diff", "--name-only", f"{base}", "HEAD").splitlines()
    worktree = [] if committed_only else git("diff", "--name-only", "HEAD").splitlines()
    untracked = [] if committed_only else git("ls-files", "--others", "--exclude-standard").splitlines()
    return sorted({p.replace("\\", "/") for p in committed + worktree + untracked if p})


def workspace_graph() -> tuple[dict[str, str], dict[str, set[str]], set[str]]:
    """Returns (crate dir → package name, package name → workspace packages that depend on it,
    packages with a library target)."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--offline"],
        check=True, capture_output=True, text=True, encoding="utf-8").stdout)
    root = PurePosixPath(meta["workspace_root"].replace("\\", "/"))
    members = set(meta["workspace_members"])
    by_id = {p["id"]: p for p in meta["packages"] if p["id"] in members}
    dirs = {}
    for p in by_id.values():
        manifest = PurePosixPath(p["manifest_path"].replace("\\", "/"))
        dirs[str(manifest.parent.relative_to(root))] = p["name"]
    libs = {p["name"] for p in by_id.values()
            if any(k in ("lib", "rlib", "proc-macro") for t in p["targets"] for k in t["kind"])}
    rdeps: dict[str, set[str]] = {p["name"]: set() for p in by_id.values()}
    for node in meta["resolve"]["nodes"]:
        if node["id"] not in by_id:
            continue
        dependent = by_id[node["id"]]["name"]
        for dep in node["deps"]:
            if dep["pkg"] in by_id:
                rdeps[by_id[dep["pkg"]]["name"]].add(dependent)
    return dirs, rdeps, libs


def crate_of(path: str, dirs: dict[str, str]) -> str | None:
    best = None
    for d, name in dirs.items():
        if d != "." and (path == d or path.startswith(d + "/")):
            if best is None or len(d) > len(best[0]):
                best = (d, name)
    return best[1] if best else None


def plan(files: list[str]) -> tuple[list[tuple[str, str]], str]:
    """Returns the steps to run as (command, reason) and a summary line."""
    if not files:
        return [], "no changes"
    full = sorted(f for f in files if f in FULL_GATE_FILES or f.startswith(".cargo/"))
    # A lockfile change without any crate manifest change (e.g. `cargo update`) can move any
    # third-party version under any crate: full gate. With a manifest change, the crate that
    # added the dependency is in the changed set and deny/check-deps run below.
    if "Cargo.lock" in files and not any(f.endswith("/Cargo.toml") for f in files):
        full.append("Cargo.lock (without a crate manifest change)")
    if full:
        return [
            ("just check", f"shared config changed: {', '.join(full)}"),
            (GOLDEN_STEP, "full gate: the render pipeline is affected"),
            (FLOW_STEP, "full gate: the app, the editor and the engine are all affected"),
        ], "full gate"

    dirs, rdeps, libs = workspace_graph()
    changed_crates = {c for f in files if (c := crate_of(f, dirs))}
    affected = set(changed_crates)
    stack = list(changed_crates)
    while stack:
        for dependent in rdeps.get(stack.pop(), ()):
            if dependent not in affected:
                affected.add(dependent)
                stack.append(dependent)

    manifests = any(f.endswith("Cargo.toml") or f == "Cargo.lock" for f in files)
    js = any(
        f in JS_ROOT_FILES
        or ((f.startswith("packages/") or f.startswith("apps/")) and PurePosixPath(f).suffix in JS_EXTS)
        for f in files
    )
    md = any(f.endswith(".md") for f in files)
    wbs = any(f.startswith("docs/wbs/") or f.startswith("scripts/wbs-to-issues/") for f in files)
    # The benchmark gate (WP-2J.04): its configuration and schema under bench/, its comparison tool,
    # and the crate whose results it reads.
    bench_gate = "cutweave-bench" in affected or any(
        f.startswith(("bench/", "tools/bench-compare/")) for f in files
    )
    tokens = any(f.startswith("design/") or f.startswith("packages/tokens/") for f in files) \
        or "cutweave-tokens" in affected
    literals = any(
        (f.startswith("packages/") or f.startswith("apps/") or f == "scripts/check-no-literals.py")
        and PurePosixPath(f).suffix in JS_EXTS | {".py"}
        for f in files
    )
    # A new suite, a new cross-package import or any Vite/Vitest config can break `vitest` run
    # inside a package without touching the root run (#333).
    vitest_aliases = js or any(f.startswith("scripts/check-vitest-aliases") for f in files)
    # Fixed temp file names collide between concurrent runs (#318): any source that can name a
    # temp path is scanned. A pure-Python scan with no build, so it is cheap to run on most changes.
    temp_names = any(
        f.startswith(("crates/", "xtask/", "spikes/", "apps/", "packages/", "scripts/"))
        and PurePosixPath(f).suffix in {".rs", ".ts", ".tsx", ".py"}
        for f in files
    )
    # Command-error messages must not quote a path or a name from outside the engine (#347): every
    # CmdError lives under crates/*/src, so any Rust change is scanned (about 2.7 s, no build).
    error_text = any(
        (f.startswith("crates/") and f.endswith(".rs"))
        or f.startswith(("scripts/check-error-text", "scripts/test_check_error_text"))
        for f in files
    )
    gen = bool(affected & GEN_INPUT_CRATES) or any(
        f.startswith("schema/") or f.startswith("packages/protocol/") or f == "docs/reference/commands.md"
        for f in files
    )
    bridge = bool(affected & BRIDGE_CRATES) or any(f.startswith("apps/desktop/") for f in files)
    wasm_module = WASM_MODULE_CRATE in affected or any(f.startswith(WASM_MODULE_PATHS) for f in files)

    steps: list[tuple[str, str]] = []
    if affected:
        pkgs = " ".join(f"-p {c}" for c in sorted(affected))
        why = f"changed {', '.join(sorted(changed_crates))} (+{len(affected) - len(changed_crates)} dependents)"
        steps += [
            ("cargo fmt --all --check", "Rust sources changed"),
            # Workspace-wide, not just the affected set (#304): code that compiles or constructs what
            # a change touched (a derive crate, xtask, a parity test's literals) breaks without being
            # in that set. Lints and compilation are cheap next to the test suites.
            ("cargo clippy --workspace --all-targets -- -D warnings", f"{why}; every crate, for the code that consumes it"),
            (f"cargo nextest run {pkgs} --no-tests=pass", why),
        ]
        doc_pkgs = sorted(affected & libs)
        if doc_pkgs:
            steps.append((f"cargo test {' '.join(f'-p {c}' for c in doc_pkgs)} --doc", why))
        if affected & WASM_CRATES:
            steps.append(("cargo xtask check-wasm", f"wasm-safe crate affected: {', '.join(sorted(affected & WASM_CRATES))}"))
        if manifests:
            steps.append(("cargo xtask check-deps", "a Cargo.toml changed"))
            steps.append(("cargo deny check", "a Cargo.toml changed"))
    if any(not f.endswith((".md", ".json", ".snap", ".lock", ".yaml", ".yml", ".txt")) for f in files):
        steps.append(("cargo xtask license-headers --check", "source files changed"))
    if tokens:
        steps.append(("cargo xtask tokens --check", "design tokens or their generator affected"))
    if wbs:
        steps.append(("just wbs-lint", "WBS docs or scripts changed"))
    if bench_gate:
        steps.append(("just bench-gate-check", "benchmark gate config, its tool or cutweave-bench changed"))
    if literals:
        steps.append(("just lint-literals", "UI sources changed"))
    if temp_names:
        steps.append(("just lint-temp-names", "sources that can name a temp path changed"))
    if error_text:
        steps.append(("just lint-error-text", "Rust sources or the error-text lint changed"))
    if md:
        steps.append(("python scripts/check-md-links.py", "Markdown changed"))
    # Cheap and whole-tree (#322): a committed `.snap.new` or a pending-header `.snap` fails here,
    # not only in `just check`.
    steps.append(("just lint-snapshots", "no pending insta snapshots committed"))
    # The executable specs (WP-2A.01, WP-2C.01): their checkers run whenever a spec, its fixtures
    # or vectors change (`just check` runs them through the xtask tests and `just spec-check`).
    if any(f.startswith("docs/spec/") or f.startswith("xtask/src/fixtures") for f in files):
        steps.append(("just spec-check", "executable specs changed"))
    if vitest_aliases:
        steps.append(("just lint-vitest-aliases", "TS/JS sources, a Vite/Vitest config or the lint changed"))
    if js:
        steps += [
            ("pnpm lint", "TS/JS sources or config changed"),
            ("pnpm lint:i18n", "TS/JS sources or config changed"),
            ("pnpm i18n:extract --check", "TS/JS sources or config changed"),
            ("pnpm format:check", "TS/JS sources or config changed"),
            ("pnpm typecheck", "TS/JS sources or config changed"),
        ]
    if bridge:
        steps.append(("just bridge --fixture", "bridge, playback or desktop app affected"))
    if wasm_module:
        steps.append((WASM_MODULE_STEP, "math wasm module affected"))
    if js:
        steps.append(("python scripts/run-vitest.py", "TS/JS sources or config changed"))
    elif wasm_module:
        steps.append((WASM_MODULE_TESTS, "math wasm module affected: its parity tests"))
    if gen:
        steps.append(("cargo xtask gen --check", "schema/codegen inputs affected"))
    golden_paths = sorted({f for f in files if f.startswith(GOLDEN_PATHS) and not f.endswith(".md")})
    if changed_crates & GOLDEN_CRATES or golden_paths:
        why = ", ".join(sorted(changed_crates & GOLDEN_CRATES) + golden_paths[:3]
                        + ([f"+{len(golden_paths) - 3} more"] if len(golden_paths) > 3 else []))
        steps.append((GOLDEN_STEP, f"golden frames affected: {why}"))
    flow_paths =sorted({f.split("/")[0] + "/" + f.split("/")[1] for f in files
                         if f.startswith(FLOW_PATHS) and not f.endswith(".md")})
    if affected & FLOW_CRATES or flow_paths:
        why = ", ".join(sorted(affected & FLOW_CRATES) + flow_paths)
        steps.append((FLOW_STEP, f"user flows affected: {why}"))
    return steps, f"{len(affected)} crate(s) affected"


def uses_gpu(cmd: str) -> bool:
    """Whether a step can open the GPU or a hardware decoder (and so takes the GPU lock)."""
    if cmd.startswith(FLOW_STEP) or cmd in (GOLDEN_STEP, "just check"):
        return True
    if cmd.startswith("cargo nextest run"):
        words = cmd.split()
        return "--workspace" in words or any(
            words[i] == "-p" and words[i + 1] in GPU_TEST_CRATES for i in range(len(words) - 1)
        )
    return False


def prebuild(cmd: str) -> str | None:
    """The build part of a GPU step, run outside the lock so only the test run waits for it."""
    if cmd.startswith("cargo nextest run"):
        return cmd.replace("--no-tests=pass", "").strip() + " --no-run"
    if cmd.startswith(FLOW_STEP):
        return "just e2e-build"
    if cmd == "just check":
        return "cargo nextest run --workspace --no-run"
    return None


@contextmanager
def gpu_lock(path: str, what: str):
    """Holds the machine's GPU lock (a byte lock on `path`) for the duration of the block;
    `<path>.holder` names the holder for anyone waiting."""
    with open(path, "a+") as fh:
        start = time.monotonic()
        said = -1
        while True:
            try:
                fh.seek(0)
                if os.name == "nt":
                    import msvcrt
                    msvcrt.locking(fh.fileno(), msvcrt.LK_NBLCK, 1)
                else:
                    import fcntl
                    fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except OSError:
                waited = int(time.monotonic() - start)
                if waited // 60 != said:
                    said = waited // 60
                    print(f"[gpu-lock] waiting for the GPU ({waited}s)", flush=True)
                time.sleep(5)
        print(f"[gpu-lock] acquired after {int(time.monotonic() - start)}s", flush=True)
        try:
            with open(f"{path}.holder", "w", encoding="utf-8") as info:
                info.write(f"pid {os.getpid()} since {time.strftime('%H:%M:%S')} in {os.getcwd()}: {what}")
        except OSError:
            pass
        try:
            yield
        finally:
            fh.seek(0)
            if os.name == "nt":
                import msvcrt
                msvcrt.locking(fh.fileno(), msvcrt.LK_UNLCK, 1)
            else:
                import fcntl
                fcntl.flock(fh.fileno(), fcntl.LOCK_UN)


def run_step(cmd: str) -> bool:
    """Runs one step; a GPU step builds first and then waits for the GPU lock when one is set."""
    lock = os.environ.get(GPU_LOCK_ENV)
    if not lock or os.environ.get(GPU_LOCK_HELD_ENV) == "1" or not uses_gpu(cmd):
        return subprocess.run(cmd, shell=True).returncode == 0
    build = prebuild(cmd)
    if build is not None:
        print(f"[gpu-lock] building first, outside the lock: {build}", flush=True)
        if subprocess.run(build, shell=True).returncode != 0:
            return False
    with gpu_lock(lock, cmd):
        env = {**os.environ, GPU_LOCK_HELD_ENV: "1"}
        return subprocess.run(cmd, shell=True, env=env).returncode == 0


def main() -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", help="commit to diff against")
    ap.add_argument("--dry-run", action="store_true", help="print the plan without running it")
    ap.add_argument("--head", default="HEAD", help="commit to check instead of HEAD (implies --committed-only; with --dry-run, for planning past merges)")
    ap.add_argument("--committed-only", action="store_true", help="ignore uncommitted and untracked files")
    ap.add_argument("--keep-going", action="store_true", help="run every step and report all failures at the end")
    args = ap.parse_args()

    if args.head != "HEAD" and not args.dry_run:
        ap.error("--head only plans (use it with --dry-run); checks always run on the working tree")
    base = base_rev(args.base)
    if args.head != "HEAD":
        files = sorted(git("diff", "--name-only", base, args.head).splitlines())
    else:
        files = changed_files(base, args.committed_only)
    steps, summary = plan(files)
    print(f"check-affected: base {git('rev-parse', '--short', base)}, {len(files)} file(s) changed, {summary}")
    for cmd, why in steps:
        print(f"  - {cmd}    [{why}]")
    if not steps:
        print("check-affected: nothing to check")
        return 0
    if args.dry_run:
        return 0
    failed: list[str] = []
    for cmd, _ in steps:
        print(f"\n==> {cmd}", flush=True)
        if not run_step(cmd):
            if not args.keep_going:
                print(f"\ncheck-affected: FAILED at: {cmd}", flush=True)
                return 1
            print(f"\ncheck-affected: step failed, continuing: {cmd}", flush=True)
            failed.append(cmd)
    if failed:
        print("\ncheck-affected: FAILED steps:\n" + "\n".join(f"  - {c}" for c in failed), flush=True)
        return 1
    print("\ncheck-affected: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
