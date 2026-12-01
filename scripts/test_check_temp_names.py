# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/check-temp-names.py: python -m unittest discover -s scripts -p "test_check_temp*"."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "check_temp_names", Path(__file__).resolve().parent / "check-temp-names.py"
)
ctn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ctn)


class ScanTest(unittest.TestCase):
    def rs(self, body: str) -> list[tuple[int, str]]:
        return ctn.scan_text(body, ".rs")

    def ts(self, body: str) -> list[tuple[int, str]]:
        return ctn.scan_text(body, ".ts")

    def py(self, body: str) -> list[tuple[int, str]]:
        return ctn.scan_text(body, ".py")

    # ---- Rust -------------------------------------------------------------------------------

    def test_fixed_rust_leaf_is_reported_with_line_and_name(self):
        src = "fn f() {\n    let p = std::env::temp_dir().join(\"cw-fixed.mp4\");\n}\n"
        self.assertEqual(self.rs(src), [(2, "cw-fixed.mp4")])

    def test_process_id_in_the_same_format_passes(self):
        src = 'let d = std::env::temp_dir().join(format!("cw-{}", std::process::id()));\n'
        self.assertEqual(self.rs(src), [])

    def test_process_id_two_lines_below_passes(self):
        src = (
            "let d = std::env::temp_dir().join(format!(\n"
            '    "cw-{tag}-{}-{}",\n'
            "    std::process::id(),\n"
            "    N.fetch_add(1, Ordering::Relaxed)\n"
            "));\n"
        )
        self.assertEqual(self.rs(src), [])

    def test_fixed_leaf_under_a_per_process_dir_is_not_a_finding(self):
        src = (
            'let dir = std::env::temp_dir().join(format!("cw-{}", std::process::id()));\n'
            'let file = dir.join("tone.wav");\n'
            'let meta = dir.join(".cutweave").join("journal");\n'
        )
        self.assertEqual(self.rs(src), [])

    def test_fixed_leaf_under_a_temp_dir_handle_is_not_a_finding(self):
        src = 'let dir = TempDir::new().unwrap();\nlet f = dir.path().join("a.mp4");\n'
        self.assertEqual(self.rs(src), [])

    def test_bare_binding_is_followed(self):
        src = (
            "fn fixture() {\n"
            "    let dir = std::env::temp_dir();\n"
            '    let a = dir.join("cw-alloc-a.mp4");\n'
            "}\n"
        )
        self.assertEqual(self.rs(src), [(3, "cw-alloc-a.mp4")])

    def test_bare_binding_with_a_process_id_leaf_passes(self):
        src = (
            "let dir = std::env::temp_dir();\n"
            "let pid = std::process::id();\n"
            'let a = dir.join(format!("cw-alloc-{pid}-a.mp4"));\n'
        )
        self.assertEqual(self.rs(src), [])

    def test_a_later_binding_takes_the_name_back(self):
        """`let dir = …` of anything else ends the temp root: its constant leaves are correct."""
        src = (
            "fn a() {\n"
            "    let dir = std::env::temp_dir();\n"
            "}\n"
            "fn b() {\n"
            '    let dir = std::env::temp_dir().join(format!("cw-{}", std::process::id()));\n'
            '    let f = dir.join("tone.wav");\n'
            "}\n"
        )
        self.assertEqual(self.rs(src), [])

    def test_bare_temp_dir_without_a_join_is_not_a_finding(self):
        src = (
            "let free = free_space(&std::env::temp_dir()).expect(\"ok\");\n"
            "let e = sounds(Some(std::env::temp_dir())).write(id).unwrap_err();\n"
        )
        self.assertEqual(self.rs(src), [])

    def test_allow_marker_on_the_line_and_on_the_line_above(self):
        same = 'let p = std::env::temp_dir().join("cw-gone.mp4"); // temp-names: allow — never made\n'
        above = (
            "// temp-names: allow — never made\n"
            'let p = std::env::temp_dir().join("cw-gone.mp4");\n'
        )
        self.assertEqual(self.rs(same), [])
        self.assertEqual(self.rs(above), [])

    def test_comments_are_not_scanned(self):
        src = (
            '//! let dir = std::env::temp_dir().join("demo");\n'
            '/* std::env::temp_dir().join("also-demo") */\n'
        )
        self.assertEqual(self.rs(src), [])

    def test_repo_local_scratch_is_out_of_scope(self):
        src = 'let d = workspace_root().join("target").join("tmp").join("bench-scratch");\n'
        self.assertEqual(self.rs(src), [])

    # ---- TypeScript -------------------------------------------------------------------------

    def test_fixed_ts_leaf_is_reported(self):
        src = 'const picked = path.join(tmpdir(), "picked.mp4");\n'
        self.assertEqual(self.ts(src), [(1, "picked.mp4")])

    def test_mkdtemp_passes(self):
        src = 'const dir = mkdtempSync(path.join(tmpdir(), "cutweave-export-"));\n'
        self.assertEqual(self.ts(src), [])

    def test_process_pid_in_a_template_passes(self):
        src = "const picked = path.join(tmpdir(), `picked-${process.pid}.mp4`);\n"
        self.assertEqual(self.ts(src), [])

    def test_tsx_is_scanned_as_ts(self):
        src = 'const p = path.join(os.tmpdir(), "fixed.json");\n'
        self.assertEqual(ctn.scan_text(src, ".tsx"), [(1, "fixed.json")])

    # ---- Python -----------------------------------------------------------------------------

    def test_fixed_python_leaf_is_reported(self):
        src = 'LOCK = os.path.join(tempfile.gettempdir(), "cutweave-gate.lock")\n'
        self.assertEqual(self.py(src), [(1, "cutweave-gate.lock")])

    def test_python_pathlib_division_is_reported(self):
        src = 'p = Path(gettempdir()) / "fixed.json"\n'
        self.assertEqual(self.py(src), [(1, "fixed.json")])

    def test_python_allow_marker_and_getpid_pass(self):
        allowed = (
            "# temp-names: allow — one machine-wide lock\n"
            'LOCK = os.path.join(tempfile.gettempdir(), "cutweave-gate.lock")\n'
        )
        unique = 'p = os.path.join(tempfile.gettempdir(), f"cw-{os.getpid()}.json")\n'
        self.assertEqual(self.py(allowed), [])
        self.assertEqual(self.py(unique), [])

    def test_python_comments_are_not_scanned(self):
        src = '# os.path.join(tempfile.gettempdir(), "demo.lock")\n'
        self.assertEqual(self.py(src), [])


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
            'fn f() {\n    let p = std::env::temp_dir().join("cw-fixed.mp4");\n}\n',
        )
        out = ctn.check_files([p], self.root)
        self.assertEqual(len(out), 1)
        self.assertIn("crates/x/tests/a.rs:2:", out[0])
        self.assertIn("`cw-fixed.mp4`", out[0])
        self.assertIn("per-process component", out[0])

    def test_repo_files_skips_vendor_and_build_trees(self):
        self.write("packages/ui/node_modules/dep/a.ts", 'path.join(tmpdir(), "x.mp4");\n')
        self.write("crates/x/target/debug/b.rs", 'std::env::temp_dir().join("y.mp4");\n')
        kept = self.write("crates/x/src/c.rs", "fn f() {}\n")
        self.assertEqual(ctn.repo_files(self.root), [kept])


if __name__ == "__main__":
    unittest.main()
