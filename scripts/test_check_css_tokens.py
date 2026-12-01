# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for scripts/check-css-tokens.py: python -m unittest discover -s scripts -p "test_check_css*"."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "check_css_tokens", Path(__file__).resolve().parent / "check-css-tokens.py"
)
cct = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cct)


class CheckCssTokensTest(unittest.TestCase):
    def setUp(self):
        cct._unit_cache.clear()
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name).resolve()
        self.addCleanup(self._tmp.cleanup)
        self.write("design/tokens.css", ":root { --surface-0: #111; --border-default: #333; }\n")
        self.write("packages/ui/src/tokens/tokens.css", ":root { --surface-0: #111; }\n")

    def write(self, rel: str, text: str) -> Path:
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8", newline="\n")
        return p

    def check(self, rel: str, text: str) -> list[str]:
        cct._unit_cache.clear()
        return cct.check_files([self.write(rel, text)], self.root)

    def test_unknown_token_fails_with_location_and_suggestion(self):
        out = self.check("packages/ui/src/a.css", "a {}\nb { border: 1px solid var(--border-defalt); }\n")
        self.assertEqual(len(out), 1)
        self.assertIn("packages/ui/src/a.css:2:", out[0])
        self.assertIn("var(--border-defalt)", out[0])
        self.assertIn("Did you mean --border-default", out[0])

    def test_generated_token_passes(self):
        self.assertEqual(self.check("packages/ui/src/a.css", "a { color: var(--surface-0); }\n"), [])

    def test_locally_defined_property_passes(self):
        css = ".row { --row-height: 20px; height: var(--row-height); }\n"
        self.assertEqual(self.check("packages/ui/src/a.css", css), [])

    def test_property_set_from_tsx_in_same_package_passes(self):
        self.write("packages/ui/src/F.tsx", 'const s = { "--at": "1%" };\n')
        self.assertEqual(self.check("packages/ui/src/F.css", ".f { left: var(--at); }\n"), [])

    def test_other_package_definition_does_not_count(self):
        self.write("packages/editor/src/x.css", ".x { --only-here: 1px; }\n")
        out = self.check("packages/ui/src/a.css", "a { top: var(--only-here); }\n")
        self.assertEqual(len(out), 1)

    def test_fallback_counts_as_defined(self):
        self.assertEqual(self.check("packages/ui/src/a.css", "a { top: var(--maybe, 8px); }\n"), [])

    def test_nested_fallback_still_checks_inner_var(self):
        out = self.check("packages/ui/src/a.css", "a { top: var(--maybe, var(--typo)); }\n")
        self.assertEqual(len(out), 1)
        self.assertIn("var(--typo)", out[0])

    def test_dynamic_name_skipped_but_neighbour_checked(self):
        tsx = "const a = `var(--${name})`; const b = `var(--tone-${t})`; const c = 'var(--nope)';\n"
        out = self.check("packages/ui/src/a.tsx", tsx)
        self.assertEqual(len(out), 1)
        self.assertIn("var(--nope)", out[0])

    def test_comments_ignored_and_allow_marker(self):
        css = "/* var(--ghost) */\na { top: var(--ghost2); /* css-tokens: allow */ }\n"
        self.assertEqual(self.check("packages/ui/src/a.css", css), [])

    def test_external_library_prefix_accepted(self):
        css = "a { width: var(--radix-popover-trigger-width); }\n"
        self.assertEqual(self.check("packages/ui/src/a.css", css), [])


if __name__ == "__main__":
    unittest.main()
