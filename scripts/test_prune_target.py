# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/prune_target.py: python -m unittest discover -s scripts -p "test_prune*"."""

import os
import tempfile
import time
import unittest
from pathlib import Path

import prune_target

DAY = 86400.0


class PruneTargetTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.checkout = Path(self._tmp.name).resolve()
        self.debug = self.checkout / "target" / "debug"
        self.now = time.time()
        os.environ.pop("CARGO_TARGET_DIR", None)
        os.environ.pop(prune_target.KEEP_ENV, None)

    def tearDown(self):
        self._tmp.cleanup()

    def unit(self, pkg: str, hash_: str, age_days: float, size: int = 1000) -> Path:
        u = self.debug / "build" / pkg / hash_
        (u / "fingerprint").mkdir(parents=True)
        (u / "out").mkdir()
        self.file(u / "fingerprint" / "lib-x", age_days, 10)
        self.file(u / "out" / "libx.rlib", age_days, size)
        return u

    def incremental(self, name: str, age_days: float, size: int = 1000) -> Path:
        d = self.debug / "incremental" / name
        d.mkdir(parents=True)
        self.file(d / "s-session" / "query-cache.bin", age_days, size)
        return d

    def file(self, path: Path, age_days: float, size: int) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * size)
        t = self.now - age_days * DAY
        os.utime(path, (t, t))

    def prune(self, **kw):
        kw.setdefault("now", self.now)
        kw.setdefault("force", True)
        return prune_target.prune(self.checkout, **kw)

    def test_removes_units_and_sessions_not_rebuilt_for_two_days(self):
        old = self.unit("cutweave-engine", "00000000000000aa", age_days=5)
        fresh = self.unit("cutweave-engine", "00000000000000bb", age_days=0.5)
        old_inc = self.incremental("cutweave_engine-1abc", age_days=3)
        fresh_inc = self.incremental("cutweave_engine-2def", age_days=0.1)
        r = self.prune()
        self.assertFalse(old.exists())
        self.assertFalse(old_inc.exists())
        self.assertTrue(fresh.exists())
        self.assertTrue(fresh_inc.exists())
        self.assertEqual(r.removed, 2)

    def test_a_unit_counts_as_fresh_if_any_of_its_files_is(self):
        u = self.unit("serde", "00000000000000cc", age_days=6)
        self.file(u / "fingerprint" / "invoked.timestamp", 0.2, 1)
        self.prune()
        self.assertTrue(u.exists())

    def test_over_the_cap_drops_incremental_sessions_before_units(self):
        unit_old = self.unit("a", "00000000000000a1", age_days=1.0, size=4000)
        unit_new = self.unit("b", "00000000000000b1", age_days=0.1, size=4000)
        inc = self.incremental("a-1", age_days=0.05, size=4000)
        # 12 kB of fresh files against an 8.5 kB cap: the session goes, then nothing else.
        self.prune(max_gb=8.5e-6)
        self.assertFalse(inc.exists())
        self.assertTrue(unit_old.exists())
        self.assertTrue(unit_new.exists())
        # Against a 5 kB cap the oldest unit goes too.
        self.prune(max_gb=5e-6)
        self.assertFalse(unit_old.exists())
        self.assertTrue(unit_new.exists())

    def test_dry_run_deletes_nothing(self):
        old = self.unit("x", "00000000000000dd", age_days=9)
        r = self.prune(dry_run=True)
        self.assertTrue(old.exists())
        self.assertEqual(r.removed, 1)

    def test_runs_at_most_once_an_hour_unless_forced(self):
        self.unit("x", "00000000000000ee", age_days=0.1)
        self.prune(force=False)
        old = self.unit("y", "00000000000000ff", age_days=9)
        r = self.prune(force=False)
        self.assertEqual(r.skipped, "pruned within the last hour")
        self.assertTrue(old.exists())

    def test_the_keep_switch_turns_it_off(self):
        old = self.unit("x", "0000000000000011", age_days=9)
        os.environ[prune_target.KEEP_ENV] = "1"
        try:
            r = self.prune()
        finally:
            os.environ.pop(prune_target.KEEP_ENV, None)
        self.assertTrue(old.exists())
        self.assertIsNotNone(r.skipped)

    def test_skips_while_cargo_holds_the_build_lock(self):
        old = self.unit("x", "0000000000000022", age_days=9)
        lock = self.debug / ".cargo-lock"
        lock.write_bytes(b"")
        with open(lock, "r+b") as fh:
            self.assertTrue(prune_target.try_lock(fh))
            try:
                # A second handle cannot take it, as a running cargo would hold it.
                r = self.prune()
            finally:
                prune_target.unlock(fh)
        self.assertEqual(r.skipped, "a build is running in this checkout")
        self.assertTrue(old.exists())

    @unittest.skipUnless(os.name == "nt", "range locks are per handle only on Windows")
    def test_skips_while_another_run_is_live_in_the_checkout(self):
        old = self.unit("x", "0000000000000044", age_days=9)
        marker = prune_target.RunMarker(self.checkout, wait_s=0)
        self.assertIsNotNone(marker.fh)
        try:
            r = self.prune()
        finally:
            marker.release()
        self.assertEqual(r.skipped, "another gate or run is live in this checkout")
        self.assertTrue(old.exists())
        # Once the run has ended, the prune goes ahead.
        self.prune()
        self.assertFalse(old.exists())

    def test_skips_while_a_program_runs_from_the_build_folder(self):
        old = self.unit("x", "0000000000000055", age_days=9)
        running = [str(self.checkout / "target" / "debug" / "deps" / "engine-1234.exe")]
        real = prune_target.running_executables
        prune_target.running_executables = lambda: running
        try:
            r = self.prune()
        finally:
            prune_target.running_executables = real
        self.assertEqual(r.skipped, "1 program(s) run from this checkout's build folder")
        self.assertTrue(old.exists())

    def test_finds_running_programs(self):
        import sys

        self.assertIn(
            os.path.normcase(os.path.realpath(sys.executable)),
            [os.path.normcase(os.path.realpath(p)) for p in prune_target.running_executables()],
        )

    def test_leaves_folders_that_are_not_build_output_alone(self):
        golden = self.checkout / "target" / "golden" / "actual"
        self.file(golden / "frame.png", 30, 100)
        self.unit("x", "0000000000000033", age_days=9)
        self.prune()
        self.assertTrue((golden / "frame.png").exists())


if __name__ == "__main__":
    unittest.main()
