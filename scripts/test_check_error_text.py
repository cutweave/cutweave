#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for the error-text lint (#347): `python -m unittest discover -s scripts`."""

import importlib.util
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "check_error_text", Path(__file__).resolve().parent / "check-error-text.py"
)
lint = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(lint)

BACKSLASH = chr(92)


def findings(source: str) -> list[str]:
    """The offending expressions the lint reports in `source`."""
    return [expr for _, expr, _ in lint.scan_text(source)]


class OutsideText(unittest.TestCase):
    def test_a_field_read_is_outside_text(self):
        self.assertEqual(lint.outside_text("track.name"), "name")
        self.assertEqual(lint.outside_text("self.path"), "path")

    def test_a_method_on_a_value_returns_the_engines_word(self):
        self.assertIsNone(lint.outside_text("mode.name()"))
        self.assertIsNone(lint.outside_text("kind.label()"))

    def test_but_its_receiver_is_still_read(self):
        self.assertEqual(lint.outside_text("dir.display()"), "dir")
        self.assertEqual(lint.outside_text("folder.display()"), "folder")
        # Hence `dir.verb()` of an undo direction is reported and carries a marker: the lint
        # cannot tell a directory from a direction, and prefers to ask.
        self.assertEqual(lint.outside_text("dir.verb()"), "dir")

    def test_a_free_text_function_is_outside_text(self):
        self.assertEqual(lint.outside_text("track_name(seq, track)"), "track_name")
        self.assertEqual(lint.outside_text("frame_label(&target.name, t, rate)"), "frame_label")

    def test_constants_and_associated_paths_are_the_engines(self):
        self.assertIsNone(lint.outside_text("MAX_NAME_CHARS"))
        self.assertIsNone(lint.outside_text("E::SPEC.name"))

    def test_an_id_or_a_count_is_the_engines(self):
        self.assertIsNone(lint.outside_text("track.id"))
        self.assertIsNone(lint.outside_text("members.len()"))


class Reporting(unittest.TestCase):
    def test_a_path_in_an_invalid_message(self):
        src = 'Err(CmdError::invalid("/path", format!("`{path}` is not absolute")));'
        self.assertEqual(findings(src), ["path"])

    def test_the_same_value_in_quoted_is_silent(self):
        src = (
            'Err(CmdError::invalid("/path", "the path must be absolute")'
            ".quoting(QuotedText::path(path)));"
        )
        self.assertEqual(findings(src), [])

    def test_a_pointer_building_format_is_silent(self):
        src = 'CmdError::invalid(format!("/paths/{i}{path}"), msg)'
        self.assertEqual(findings(src), [])

    def test_a_format_far_from_any_error_is_silent(self):
        self.assertEqual(findings('let s = format!("{dir}/{name}");'), [])

    def test_a_local_error_helper_counts(self):
        src = (
            'let invalid = |m: String| CmdError::invalid("/path", m);\n'
            'return Err(invalid(format!("`{path}` is listed twice")));'
        )
        self.assertEqual(findings(src), ["path"])

    def test_a_continued_literal_is_read_whole(self):
        src = (
            'CmdError::invalid("/path", format!(\n'
            '    "`{path}` is outside the folders you may write to; ' + BACKSLASH + "\n"
            '     ask the user"\n'
            "))"
        )
        self.assertEqual(findings(src), ["path"])

    def test_the_allow_marker_silences_the_line_below_it(self):
        src = (
            "// error-text: allow a registry command name\n"
            'CmdError::unsupported(format!("`{name}` acts on engine state"))'
        )
        self.assertEqual(findings(src), [])

    def test_a_marker_does_not_silence_an_unrelated_site(self):
        src = (
            "// error-text: allow a registry command name\n"
            'CmdError::unsupported(format!("`{name}` acts on engine state"));\n'
            'CmdError::invalid("/path", format!("`{path}` is not absolute"));'
        )
        self.assertEqual(findings(src), ["path"])

    def test_a_string_producer_of_an_error_file_is_read(self):
        src = (
            "fn why(track: &Track) -> String {\n"
            '    format!("track `{}` is in the way", track.name)\n'
            "}\n"
            'fn f() -> CmdError { CmdError::invalid("/at", why(t)) }'
        )
        self.assertEqual(findings(src), ["track.name"])


class NestedErrors(unittest.TestCase):
    """#368: a crate's own error types that a `CmdError` carries one hop later."""

    MEDIA = ("MediaError",)
    MODEL = ("TextError", "SpeedError", "KeyframeError")

    def nested(self, source: str, names: tuple[str, ...]) -> list[str]:
        return [expr for _, expr, _ in lint.scan_text(source, names)]

    def test_each_crate_names_its_own_types(self):
        self.assertEqual(lint.nested_errors("crates/cutweave-media/src/ffmpeg/error.rs"), self.MEDIA)
        self.assertEqual(lint.nested_errors("crates/cutweave-model/src/speed.rs"), self.MODEL)
        self.assertEqual(lint.nested_errors("crates/cutweave-api/src/media/mod.rs"), ())

    def test_a_path_in_a_struct_literal_of_a_media_error(self):
        # The producer #368 found: `ffmpeg/error.rs` before the fix.
        src = (
            "_ => MediaError::Backend {\n"
            '    message: format!("`{path}`: {message}"),\n'
            "},"
        )
        self.assertEqual(self.nested(src, self.MEDIA), ["path"])
        # The same text in another crate's own `MediaError` is that crate's business.
        self.assertEqual(self.nested(src, ()), [])

    def test_the_path_in_its_field_is_silent(self):
        src = (
            "_ => MediaError::Backend {\n"
            "    path: Some(path),\n"
            '    message: format!("writing the file failed: {e}"),\n'
            "},"
        )
        self.assertEqual(self.nested(src, self.MEDIA), [])

    def test_a_struct_literal_of_another_type_is_not_read(self):
        src = 'Probe {\n    label: format!("{path}"),\n}'
        self.assertEqual(self.nested(src, self.MEDIA), [])

    def test_a_braced_format_string_does_not_end_the_literal(self):
        src = (
            "MediaError::Invalid {\n"
            '    message: format!("{} and {}", a, b) + &format!("`{}`", display(path)),\n'
            "}"
        )
        self.assertEqual(self.nested(src, self.MEDIA), ["display(path)"])

    def test_the_model_constructors_named_by_the_issue(self):
        cases = [
            'return Err(TextError::new("/style/name", format!("unknown style `{name}`")));',
            'let bad = || { SpeedError(format!("`{text}` is not a speed")) };',
            'Err(KeyframeError::rule(KeyframeRule::Kf7, "/preset", '
            'format!("preset hint `{name}` must match")))',
        ]
        for src in cases:
            self.assertEqual(len(self.nested(src, self.MODEL)), 1, src)

    def test_a_local_helper_that_returns_a_nested_error(self):
        src = (
            "let kf5 = |path: String, msg: String| KeyframeError::rule(KeyframeRule::Kf5, path, msg);\n"
            'return Err(kf5("/kind".into(), format!("`{name}` is not a kind")));'
        )
        self.assertEqual(self.nested(src, self.MODEL), ["name"])

    def test_a_pointer_is_still_engine_text(self):
        src = 'Err(KeyframeError::rule(KeyframeRule::Kf3, format!("{pointer}/t"), "not a time"))'
        self.assertEqual(self.nested(src, self.MODEL), [])


if __name__ == "__main__":
    unittest.main()
