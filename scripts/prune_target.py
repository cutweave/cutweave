#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Delete build files a checkout no longer uses, so `target/` stops growing without end.

Cargo never deletes a build unit it has replaced. Each change to a crate's dependencies or
features gives the crate and everything above it a new unit, and the old one stays: the main
checkout reached 345 GB this way (2026-11-30). This script removes:

* **Stale units:** every `target/<profile>/build/<package>/<hash>/` (Cargo's build-dir layout;
  a unit holds its fingerprint and its outputs) and every `incremental/<crate>-<hash>/` whose
  newest file is older than `--days` (default 2). A unit still in use but not rebuilt for that
  long is rebuilt on the next build, from sccache where it can.
* **Over the cap:** if `target/` is still larger than `--max-gb` (default 60), incremental
  folders go first, oldest first (they only speed up rebuilds), then the oldest units.

It runs before every gate (`scripts/gpu-lock.py` calls it) at most once an hour, and only on the
checkout the gate runs in. It skips the checkout entirely while another `gpu-lock.py` run is live
in it (each run marks itself, `RunMarker`), while Cargo holds its build lock, or while any program
runs from its `target/` (a test, the engine, the app). A run that starts during a prune waits for
it to finish.

Usage: python scripts/prune_target.py [--checkout DIR] [--days N] [--max-gb N] [--dry-run] [--force]
"""

from __future__ import annotations

import argparse
import contextlib
import os
import re
import shutil
import sys
import time
from dataclasses import dataclass
from pathlib import Path

KEEP_DAYS = 2.0
MAX_GB = 60.0
MIN_INTERVAL_S = 3600
STAMP = ".cutweave-prune-stamp"
KEEP_ENV = "CUTWEAVE_KEEP_BUILD"
UNIT_HASH = re.compile(r"^[0-9a-f]{16}$")
LOCK_FILES = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")
# Every `scripts/gpu-lock.py` run holds one byte of this file for its lifetime (`RunMarker`); a
# prune takes the whole range, so it never runs while another run in the checkout is live.
RUNS_LOCK = ".cutweave-runs.lock"
SLOTS = 4096


@dataclass
class Entry:
    path: Path
    size: int
    newest: float
    incremental: bool


@dataclass
class Report:
    removed: int = 0
    freed: int = 0
    kept_bytes: int = 0
    skipped: str | None = None


def target_dir(checkout: Path) -> Path:
    env = os.environ.get("CARGO_TARGET_DIR")
    return Path(env) if env else checkout / "target"


def profile_dirs(target: Path) -> list[Path]:
    """`target/<profile>` and `target/<triple>/<profile>` folders that hold a build dir."""
    found = []
    try:
        level1 = [p for p in target.iterdir() if p.is_dir()]
    except OSError:
        return found
    for p in level1:
        if (p / "build").is_dir() or (p / "incremental").is_dir():
            found.append(p)
            continue
        try:
            found += [q for q in p.iterdir() if (q / "build").is_dir() or (q / "incremental").is_dir()]
        except OSError:
            pass
    return found


def measure(path: Path) -> tuple[int, float]:
    """Total size and newest modification time of the files under `path`."""
    size, newest = 0, 0.0
    for dirpath, _dirs, files in os.walk(path):
        for name in files:
            try:
                st = os.lstat(os.path.join(dirpath, name))
            except OSError:
                continue
            size += st.st_size
            newest = max(newest, st.st_mtime)
    if newest == 0.0:
        with contextlib.suppress(OSError):
            newest = path.lstat().st_mtime
    return size, newest


def entries(profile: Path) -> list[Entry]:
    """The units under `build/` and the session folders under `incremental/`."""
    out = []
    build = profile / "build"
    if build.is_dir():
        for pkg in build.iterdir():
            if not pkg.is_dir():
                continue
            children = [c for c in pkg.iterdir() if c.is_dir()]
            if children and all(UNIT_HASH.match(c.name) for c in children):
                units = children  # build-dir layout: build/<package>/<hash>/
            else:
                units = [pkg]  # older layout: build/<package>-<hash>/ (a build script's output)
            for unit in units:
                size, newest = measure(unit)
                out.append(Entry(unit, size, newest, incremental=False))
    inc = profile / "incremental"
    if inc.is_dir():
        for d in inc.iterdir():
            if d.is_dir():
                size, newest = measure(d)
                out.append(Entry(d, size, newest, incremental=True))
    return out


@contextlib.contextmanager
def no_live_runs(target: Path):
    """Holds every run slot for the duration; yields False if a live run holds one."""
    try:
        fh = open(target / RUNS_LOCK, "a+b")
    except OSError:
        yield True
        return
    try:
        if not try_lock(fh, 1, SLOTS):
            yield False
            return
        try:
            yield True
        finally:
            unlock(fh, 1, SLOTS)
    finally:
        fh.close()


@contextlib.contextmanager
def cargo_idle(profiles: list[Path]):
    """Holds Cargo's build locks for the duration; yields False if a build holds one now."""
    handles = []
    ok = True
    try:
        for profile in profiles:
            for name in LOCK_FILES:
                path = profile / name
                if not path.exists():
                    continue
                try:
                    fh = open(path, "r+b")
                except OSError:
                    continue
                if not try_lock(fh):
                    fh.close()
                    ok = False
                    break
                handles.append(fh)
            if not ok:
                break
        yield ok
    finally:
        for fh in handles:
            unlock(fh)
            fh.close()


def try_lock(fh, offset: int | None = None, length: int = 1) -> bool:
    """Takes an exclusive, non-blocking lock: the whole file as Cargo locks it (`offset` None),
    or bytes [offset, offset + length). Windows locks are per handle; on Unix the whole-file
    lock is `flock` (Cargo's) and a range lock is a POSIX record lock (per process)."""
    try:
        if os.name == "nt":
            import msvcrt

            fh.seek(offset or 0)
            msvcrt.locking(fh.fileno(), msvcrt.LK_NBLCK, length)
        else:
            import fcntl

            if offset is None:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            else:
                fcntl.lockf(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB, length, offset)
        return True
    except OSError:
        return False


def unlock(fh, offset: int | None = None, length: int = 1) -> None:
    with contextlib.suppress(OSError):
        if os.name == "nt":
            import msvcrt

            fh.seek(offset or 0)
            msvcrt.locking(fh.fileno(), msvcrt.LK_UNLCK, length)
        else:
            import fcntl

            if offset is None:
                fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
            else:
                fcntl.lockf(fh.fileno(), fcntl.LOCK_UN, length, offset)


class RunMarker:
    """Marks a run as live in its checkout until the process exits (or `release()`)."""

    def __init__(self, checkout: Path, wait_s: float = 3600.0):
        self.fh = None
        self.offset = 0
        target = target_dir(checkout)
        try:
            target.mkdir(parents=True, exist_ok=True)
            fh = open(target / RUNS_LOCK, "a+b")
        except OSError:
            return
        start = os.getpid() % SLOTS
        deadline = time.monotonic() + wait_s
        while True:
            for i in range(SLOTS):
                offset = 1 + (start + i) % SLOTS
                if try_lock(fh, offset):
                    self.fh, self.offset = fh, offset
                    return
            # Every slot refused: a prune holds the whole range. Wait for it to finish.
            if time.monotonic() > deadline:
                fh.close()
                return
            time.sleep(1.0)

    def release(self) -> None:
        if self.fh is not None:
            unlock(self.fh, self.offset)
            self.fh.close()
            self.fh = None


def live_programs(target: Path) -> list[str]:
    """Running programs whose executable lies under `target` (tests, the engine, the app)."""
    root = os.path.normcase(str(target.resolve())) + os.sep
    found = []
    for exe in running_executables():
        if os.path.normcase(exe).startswith(root):
            found.append(exe)
    return found


def running_executables() -> list[str]:
    if os.name != "nt":
        out = []
        for pid in os.listdir("/proc") if os.path.isdir("/proc") else []:
            if pid.isdigit():
                with contextlib.suppress(OSError):
                    out.append(os.readlink(f"/proc/{pid}/exe"))
        return out
    import ctypes
    from ctypes import wintypes

    psapi = ctypes.WinDLL("psapi")
    k32 = ctypes.WinDLL("kernel32")
    k32.OpenProcess.restype = wintypes.HANDLE
    pids = (wintypes.DWORD * 8192)()
    needed = wintypes.DWORD()
    if not psapi.EnumProcesses(pids, ctypes.sizeof(pids), ctypes.byref(needed)):
        return []
    out = []
    buf = ctypes.create_unicode_buffer(1024)
    for pid in pids[: needed.value // ctypes.sizeof(wintypes.DWORD)]:
        h = k32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not h:
            continue
        size = wintypes.DWORD(len(buf))
        if k32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(size)):
            out.append(buf.value)
        k32.CloseHandle(h)
    return out


def remove(path: Path) -> None:
    """Deletes a folder; a file that cannot go (a running program holds it) stays."""

    def retry_writable(func, p, _exc):
        with contextlib.suppress(OSError):
            os.chmod(p, 0o700)
            func(p)

    long = Path("\\\\?\\" + str(path.resolve())) if os.name == "nt" else path
    if sys.version_info >= (3, 12):
        shutil.rmtree(long, onexc=retry_writable)
    else:
        shutil.rmtree(long, onerror=retry_writable)


def prune(
    checkout: Path,
    days: float = KEEP_DAYS,
    max_gb: float = MAX_GB,
    dry_run: bool = False,
    force: bool = False,
    now: float | None = None,
) -> Report:
    report = Report()
    target = target_dir(checkout)
    if os.environ.get(KEEP_ENV) == "1":
        report.skipped = f"{KEEP_ENV}=1"
        return report
    if not target.is_dir():
        report.skipped = "no target folder"
        return report
    now = time.time() if now is None else now
    stamp = target / STAMP
    if not force and not dry_run:
        with contextlib.suppress(OSError):
            if now - stamp.stat().st_mtime < MIN_INTERVAL_S:
                report.skipped = "pruned within the last hour"
                return report
    profiles = profile_dirs(target)
    with no_live_runs(target) as quiet, cargo_idle(profiles) as idle:
        if not quiet:
            report.skipped = "another gate or run is live in this checkout"
            return report
        if not idle:
            report.skipped = "a build is running in this checkout"
            return report
        programs = live_programs(target)
        if programs:
            report.skipped = f"{len(programs)} program(s) run from this checkout's build folder"
            return report
        all_entries = [e for p in profiles for e in entries(p)]
        cutoff = now - days * 86400
        doomed = [e for e in all_entries if e.newest < cutoff]
        kept = [e for e in all_entries if e.newest >= cutoff]
        cap = int(max_gb * 1e9)
        total = sum(e.size for e in kept)
        if total > cap:
            # Incremental sessions first (they only speed up rebuilds), then units; oldest first.
            for e in sorted(kept, key=lambda e: (not e.incremental, e.newest)):
                if total <= cap:
                    break
                doomed.append(e)
                total -= e.size
        for e in doomed:
            if not dry_run:
                remove(e.path)
                if e.path.exists():
                    # A running program holds a file: what was deleted is rebuilt next time.
                    left, _ = measure(e.path)
                    report.freed += max(0, e.size - left)
                    continue
            report.removed += 1
            report.freed += e.size
        report.kept_bytes = total
    if not dry_run:
        with contextlib.suppress(OSError):
            stamp.touch()
    return report


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--checkout", type=Path, default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--days", type=float, default=KEEP_DAYS)
    ap.add_argument("--max-gb", type=float, default=MAX_GB)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--force", action="store_true", help="ignore the once-an-hour limit")
    args = ap.parse_args(argv)
    r = prune(args.checkout, args.days, args.max_gb, args.dry_run, args.force)
    if r.skipped:
        print(f"[prune-target] skipped: {r.skipped}")
        return 0
    verb = "would free" if args.dry_run else "freed"
    print(
        f"[prune-target] {verb} {r.freed / 1e9:.1f} GB in {r.removed} folders; "
        f"{r.kept_bytes / 1e9:.1f} GB of current build files kept"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
