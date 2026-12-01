# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/repo_temp.py: python -m unittest discover -s scripts -p "test_repo_temp*"."""

import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

import repo_temp

DAY = 86400.0
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid"]


def age(path: Path, days: float) -> None:
    t = time.time() - days * DAY
    os.utime(path, (t, t))


class PruneTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name).resolve()

    def tearDown(self):
        self._tmp.cleanup()

    def test_sccache_folders_survive_whatever_their_age(self):
        live = self.tmp / "sccache08aY5f"
        live.mkdir()
        (live / "obj.o").write_text("in use")
        old = self.tmp / "sccacheXb1C2u"
        old.mkdir()
        (old / "obj.o").write_text("server running for days")
        age(old / "obj.o", 5)
        age(old, 5)
        stale_dir = self.tmp / "cutweave-e2e-abc"
        stale_dir.mkdir()
        (stale_dir / "f").write_text("x")
        age(stale_dir / "f", 5)
        age(stale_dir, 5)
        stale_file = self.tmp / "picked.mp4"
        stale_file.write_text("x")
        age(stale_file, 5)
        recent = self.tmp / "cutweave-e2e-new"
        recent.mkdir()

        repo_temp.prune(self.tmp)

        self.assertTrue((live / "obj.o").exists())
        self.assertTrue((old / "obj.o").exists())
        self.assertTrue(recent.exists())
        self.assertFalse(stale_dir.exists())
        self.assertFalse(stale_file.exists())


class StableTempTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        self.main = self.root / "main"
        self.main.mkdir()
        self.git("init", "-q", cwd=self.main)
        self.git("commit", "-q", "--allow-empty", "-m", "x", cwd=self.main)

    def tearDown(self):
        self._tmp.cleanup()

    def git(self, *args, cwd):
        subprocess.run(GIT + list(args), cwd=cwd, check=True, capture_output=True)

    def test_main_checkout_is_its_own_stable_dir(self):
        self.assertEqual(repo_temp.stable_temp(self.main), self.main / ".tmp")

    def test_worktrees_share_the_main_checkouts_dir(self):
        a, b = self.root / "wt-a", self.root / "wt-b"
        self.git("worktree", "add", "-q", "-b", "a", str(a), cwd=self.main)
        self.git("worktree", "add", "-q", "-b", "b", str(b), cwd=self.main)
        want = self.main / ".tmp"
        self.assertEqual(repo_temp.stable_temp(a), want)
        self.assertEqual(repo_temp.stable_temp(b), want)
        self.assertTrue(want.is_dir())
        self.assertFalse((a / ".tmp").exists())

    def test_outside_a_repository_falls_back_to_the_checkout(self):
        plain = self.root / "plain"
        plain.mkdir()
        env = {**os.environ, "GIT_CEILING_DIRECTORIES": str(self.root)}
        old = os.environ.copy()
        os.environ.update(env)
        try:
            self.assertEqual(repo_temp.stable_temp(plain), plain / ".tmp")
        finally:
            os.environ.clear()
            os.environ.update(old)


if __name__ == "__main__":
    unittest.main()
