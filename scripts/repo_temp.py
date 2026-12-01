# SPDX-License-Identifier: GPL-3.0-or-later
"""Point the temp dir of a test run at one stable `.tmp` shared by every checkout, on Windows.

Test runs write thousands of temp files: an Electron profile per user flow, engine caches and
proxy videos, Node and Playwright caches. In the system temp dir Microsoft Defender scans each
of them as it is written; dev machines exclude the checkout from real-time scanning, so files
under `.tmp` are not scanned (docs/06-dev-process.md §8). `scripts/gpu-lock.py` calls this
before starting its command, so a gate run through it (every step) inherits it.

* The folder is `.tmp` in the MAIN checkout (found from `git rev-parse --git-common-dir`, which
  from a worktree names the main checkout's `.git`), the same for every worktree. Not the running
  worktree's own `.tmp`, and not the system temp dir (which Defender scans). Outside a git
  checkout, or when the main one's `.tmp` cannot be made, it falls back to `<checkout>/.tmp`.
* Why shared (#317): the sccache server keeps the temp dir it started with for its whole life,
  and creates a folder in it for every compile. A per-worktree `.tmp` was deleted with its
  worktree, and every uncached compile then failed ("The system cannot find the path
  specified") until the server restarted. Whoever starts the server, and whenever it quits, the
  main checkout's `.tmp` stays.
* Windows only: the cost is Defender's, and on Unix a deep temp path could break socket paths.
* `CUTWEAVE_KEEP_TEMP=1` keeps the system temp dir.
* Entries untouched for two days are deleted when a run starts, except sccache's (see `prune`).
* Names in the shared folder must not collide between checkouts running at once: the temp
  folders tests make carry the process id or a random suffix. Checked 2026-11-30: a few use a
  fixed name (cutweave-presets-test.mp4, cutweave-props-export.mp4, cutweave-preview-alloc-*,
  picked.mp4 in the export-dialog e2e), so two checkouts running those at once can meet.
"""

import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

ENV = "CUTWEAVE_REPO_TEMP"
KEEP_ENV = "CUTWEAVE_KEEP_TEMP"
KEEP_DAYS = 2


def main_checkout(checkout: Path) -> Path | None:
    """The main checkout that `checkout` (a worktree, or the main one) belongs to, or None."""
    try:
        r = subprocess.run(
            ["git", "rev-parse", "--git-common-dir"],
            cwd=checkout,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    out = r.stdout.strip()
    if r.returncode != 0 or not out:
        return None
    common = Path(out)  # absolute from a worktree, relative to `checkout` from the main one
    common = (common if common.is_absolute() else checkout / common).resolve()
    # A checkout's common dir is its `.git`; anything else (a bare repo) has no checkout beside it.
    return common.parent if common.name == ".git" else None


def stable_temp(checkout: Path) -> Path | None:
    """The shared `.tmp` (created), else `<checkout>/.tmp`, else None when neither can be made."""
    main = main_checkout(checkout)
    for base in ([main] if main else []) + [checkout]:
        tmp = base / ".tmp"
        try:
            tmp.mkdir(exist_ok=True)
        except OSError:
            continue
        return tmp
    return None


def use_repo_temp(checkout: Path) -> str | None:
    """Sets TMP, TEMP and TMPDIR to the shared `.tmp`; returns it, or None when left alone."""
    if os.name != "nt" or os.environ.get(KEEP_ENV) == "1":
        return None
    if os.environ.get(ENV):  # an outer run already chose one; keep it
        return os.environ[ENV]
    tmp = stable_temp(checkout)
    if tmp is None:
        return None
    prune(tmp)
    start_build_cache()
    for key in ("TMP", "TEMP", "TMPDIR"):
        os.environ[key] = str(tmp)
    os.environ[ENV] = str(tmp)
    tempfile.tempdir = None  # this process's own temp files follow too
    return str(tmp)


def start_build_cache() -> None:
    """Starts the shared sccache server, unless one runs, while TMP is still the system's.

    `sccache --show-stats` connects to the running server or starts one; a failure is left to
    the build, which reports it. A server it starts never quits for being idle
    (`SCCACHE_IDLE_TIMEOUT=0`), so a long step does not cost a restart. Since #317 this is no
    longer what keeps builds alive after a worktree is deleted: the temp dir is the main
    checkout's, which no landed branch removes, whichever server runs. Only this call gets the
    setting: a server some other build starts keeps sccache's default.
    """
    exe = shutil.which("sccache")
    if not exe:
        return
    try:
        subprocess.run(
            [exe, "--show-stats"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=60,
            check=False,
            env={**os.environ, "SCCACHE_IDLE_TIMEOUT": "0"},
        )
    except (OSError, subprocess.SubprocessError):
        pass


def is_build_cache(name: str) -> bool:
    """sccache names its per-compile folders `sccache` + random letters, in its temp dir."""
    return name.lower().startswith("sccache")


def prune(tmp: Path, days: float = KEEP_DAYS) -> None:
    """Deletes entries of `tmp` untouched for `days`, except the build cache's.

    sccache's folders are never deleted, whatever their age: the server that owns them can run
    for days (no idle timeout), and `rmtree(ignore_errors=True)` deletes what it can, so a
    folder in use would be emptied piece by piece without a word. Windows has no check for
    "in use" to rely on (a folder between two compiles holds no open file), so the name decides.
    The price is a few empty leftover folders from compiles that died.
    """
    cutoff = time.time() - days * 86400
    try:
        entries = list(tmp.iterdir())
    except OSError:
        return
    for entry in entries:
        if is_build_cache(entry.name):
            continue
        try:
            if entry.lstat().st_mtime >= cutoff:
                continue
            if entry.is_dir() and not entry.is_symlink():
                shutil.rmtree(entry, ignore_errors=True)
            else:
                entry.unlink()
        except OSError:
            pass
