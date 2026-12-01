# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/check-temp-names.py: python -m unittest discover -s scripts -p "test_check_temp*".

The samples live in `scripts/check-temp-names/fixtures/`, not in this file: `scripts/` is in the
scanned tree, so a fixed temp name written here is reported like any other (it was, until they
moved out). Each planted violation carries a trailing `expect:` marker naming the leaf that must be
reported on that line; a fixture with no marker must come back clean.
"""

import importlib.util
import re
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "check_temp_names", Path(__file__).resolve().parent / "check-temp-names.py"
)
ctn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ctn)

EXPECT_RX = re.compile(r"expect:\s*(\S+)\s*$")
FIXTURE_NAMES = (
    "fixed.rs",
    "unique.rs",
    "allowed.rs",
    "fixed.ts",
    "unique.ts",
    "fixed.tsx",
    "fixed.py",
    "unique.py",
)


def planted(path: Path) -> list[tuple[int, str]]:
    """The (line, leaf) pairs the fixture says must be reported, from its `expect:` markers."""
    out = []
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        m = EXPECT_RX.search(line)
        if m:
            out.append((lineno, m.group(1)))
    return out


class FixtureTest(unittest.TestCase):
    """Every fixture scans to exactly what its `expect:` markers claim."""

    def check(self, name: str) -> None:
        path = ctn.FIXTURES / name
        self.assertTrue(path.is_file(), f"missing fixture {path}")
        found = ctn.scan_text(path.read_text(encoding="utf-8"), path.suffix)
        self.assertEqual(found, planted(path))

    def test_fixed_rust_names_are_reported(self):
        # Direct, through a bare `let dir = temp_dir();`, and a bare `{}` that is not a process id.
        self.check("fixed.rs")

    def test_unique_rust_names_are_not(self):
        # Per-process names and the constant leaves under them, a TempDir handle, a shadowing
        # binding, a bare temp dir with nothing joined, and repo-local scratch.
        self.check("unique.rs")

    def test_allowed_and_commented_rust_names_are_not(self):
        self.check("allowed.rs")

    def test_fixed_ts_names_are_reported(self):
        self.check("fixed.ts")

    def test_unique_ts_names_are_not(self):
        self.check("unique.ts")

    def test_tsx_is_scanned_with_the_ts_rules(self):
        self.check("fixed.tsx")

    def test_fixed_python_names_are_reported(self):
        self.check("fixed.py")

    def test_unique_python_names_are_not(self):
        self.check("unique.py")

    def test_the_fixtures_plant_real_findings(self):
        """Guards the fixtures against going inert: a `fixed.*` with no finding proves nothing."""
        for name in ("fixed.rs", "fixed.ts", "fixed.tsx", "fixed.py"):
            self.assertTrue(planted(ctn.FIXTURES / name), f"{name} plants nothing")

    def test_every_fixture_is_read_by_a_case(self):
        """A fixture nobody reads proves nothing either, so a new one must come with its case."""
        present = {p.name for p in ctn.FIXTURES.iterdir() if p.suffix in ctn.EXTS}
        self.assertEqual(present, set(FIXTURE_NAMES))


class RepositoryTest(unittest.TestCase):
    def test_the_repository_is_clean(self):
        """The scan `just lint-temp-names` runs must pass on this tree.

        Unit tests over planted samples cannot see the lint reporting the repository it ships in --
        its own fixtures did, while 22 of them passed. This case is that scan, so it fails here
        instead of a whole gate run later.
        """
        files = ctn.repo_files()
        self.assertGreater(len(files), 100, "the walk found almost nothing; check ROOTS")
        self.assertEqual(ctn.check_files(files), [])

    def test_the_walk_skips_this_lints_own_fixtures(self):
        """When this stops holding, the fixtures are being scanned and the tree goes red."""
        walked = set(ctn.repo_files())
        self.assertTrue(ctn.FIXTURES.is_dir())
        for p in ctn.FIXTURES.iterdir():
            if p.suffix in ctn.EXTS:
                self.assertNotIn(p, walked, f"{p.name} is in the scanned tree")


class CheckFilesTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        self.addCleanup(self._tmp.cleanup)

    def write(self, rel: str, text: str) -> Path:
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8", newline="\n")
        return p

    def test_message_names_the_file_line_and_remedy(self):
        p = self.write(
            "crates/x/tests/a.rs",
            'fn f() {\n    let p = std::env::temp_dir().join("cw-planted.mp4");\n}\n',
        )
        out = ctn.check_files([p], self.root)
        self.assertEqual(len(out), 1)
        self.assertIn("crates/x/tests/a.rs:2:", out[0])
        self.assertIn("`cw-planted.mp4`", out[0])
        self.assertIn("per-process component", out[0])

    def test_main_exits_one_on_a_finding_and_zero_when_clean(self):
        """A check that reports and exits 0 is a dead gate step (#290)."""
        bad = self.write("a.rs", 'let p = std::env::temp_dir().join("cw-planted.mp4");\n')
        good = self.write("b.rs", 'let p = tmp.path().join("a.mp4");\n')
        self.assertEqual(ctn.main([str(bad)]), 1)
        self.assertEqual(ctn.main([str(good)]), 0)

    def test_repo_files_skips_vendor_and_build_trees(self):
        self.write("packages/ui/node_modules/dep/a.ts", 'path.join(tmpdir(), "x.mp4");\n')
        self.write("crates/x/target/debug/b.rs", 'std::env::temp_dir().join("y.mp4");\n')
        kept = self.write("crates/x/src/c.rs", "fn f() {}\n")
        self.assertEqual(ctn.repo_files(self.root), [kept])


if __name__ == "__main__":
    unittest.main()
