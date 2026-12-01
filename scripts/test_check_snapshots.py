# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/check-snapshots.py: python -m unittest discover -s scripts -p "test_check_snap*"."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "check_snapshots", Path(__file__).resolve().parent / "check-snapshots.py"
)
cs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cs)

CLEAN = "---\nsource: a.rs\nexpression: x\n---\nbody\n"
PENDING = "---\nsource: a.rs\nassertion_line: 12\nexpression: x\n---\nbody\n"


class CheckSnapshotsTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def put(self, rel: str, text: str) -> str:
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")
        return rel

    def test_clean_tree_passes(self):
        rels = [self.put("s/a.snap", CLEAN), self.put("src/lib.rs", "fn main() {}")]
        self.assertEqual(cs.scan(self.root, rels), [])

    def test_snap_new_fails_and_is_named(self):
        rel = self.put("x/snapshots/t__a.snap.new", PENDING)
        found = cs.scan(self.root, [rel])
        self.assertEqual([r for r, _ in found], [rel])

    def test_snap_new_fails_even_with_clean_header(self):
        rel = self.put("t.snap.new", CLEAN)
        self.assertEqual(len(cs.scan(self.root, [rel])), 1)

    def test_snap_with_assertion_line_fails(self):
        rel = self.put("t.snap", PENDING)
        found = cs.scan(self.root, [rel])
        self.assertEqual([r for r, _ in found], [rel])
        self.assertIn("assertion_line", found[0][1])

    def test_assertion_line_in_body_is_not_a_header(self):
        rel = self.put("t.snap", "---\nsource: a.rs\n---\nassertion_line: 3\n")
        self.assertEqual(cs.scan(self.root, [rel]), [])

    def test_file_without_front_matter_passes(self):
        rel = self.put("t.snap", "assertion_line: 3\n")
        self.assertEqual(cs.scan(self.root, [rel]), [])

    def test_missing_file_is_skipped(self):
        self.assertEqual(cs.scan(self.root, ["gone.snap"]), [])

    def test_only_snap_extensions_are_checked(self):
        rel = self.put("notes.txt", PENDING)
        self.assertEqual(cs.scan(self.root, [rel]), [])

    def test_main_exit_codes(self):
        bad = self.put("t.snap.new", PENDING)
        good = self.put("t.snap", CLEAN)
        import os

        old = os.getcwd()
        os.chdir(self.root)
        try:
            self.assertEqual(cs.main([bad]), 1)
            self.assertEqual(cs.main([good]), 0)
        finally:
            os.chdir(old)


if __name__ == "__main__":
    unittest.main()
