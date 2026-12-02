#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Error-text lint (#347, ADR-0028 amendment 2026-12-01): a command error's human text carries
the engine's own words only.

A `CmdError`'s `message`, `msg` and `detail` are free-form strings that reach an AI agent, and
the MCP layer cannot label a substring of them. So a file name, a path or a string a person
typed must not be formatted into one: it goes into a structured field beside the message
(`CmdError::quoting`, `/error/quoted/*/text`), which the MCP layer labels `untrusted` like any
other text from outside the engine.

This lint scans every `crates/*/src/**/*.rs`. For each `format!` that flows into a `CmdError`
(the same statement names `CmdError`, or calls a local helper of this file whose body does), it
reads the interpolated expressions -- inline captures (`{path}`) and trailing arguments alike --
and rejects any that names outside text:

    path paths file files filename file_name dir folder dest stem
    name names display_name label title note tag tags comment caption family plain text

What it does not reject, because the value is the engine's own:
  * a format string that builds a JSON Pointer, not a sentence (it starts with `/`, `{pointer}`
    or `{prefix}`): a pointer into the caller's own params is engine text;
  * a method call -- `mode.name()` returns an enum's own word, while `track.name` reads the
    document; the receiver chain is still read, so `dir.display()` is rejected;
  * a path with `::` (an associated constant) and an ALL_CAPS segment (a constant).

A line carrying `error-text: allow <why>` is skipped. Use it only when the value is the
engine's and the rules above cannot see that, and say why on the line.

Nested errors (#368). A `CmdError` often carries another crate's error as `{e}`, and that text
was composed one crate earlier, where the rule above cannot see it. So the crates whose errors
reach a `CmdError` that way are held to the same rule for their own error types (`NESTED`): a
`format!` that builds a `MediaError` in `cutweave-media`, or a `TextError`, `SpeedError` or
`KeyframeError` in `cutweave-model`, is read like one that builds a `CmdError` -- in the same
statement, inside a struct literal of the type (`MediaError::Corrupt { message: format!(..) }`)
or through a local helper that returns one. The path or name such an error is about goes in a
field of its own (`MediaError::path`, `TextError::name`, `SpeedError::text`), which the
conversion into a `CmdError` can put in `quoted`. Their `#[error(..)]` attributes are not read:
`Display` composes those fields, for logs.

What it cannot see, by construction: a value that reaches the format string through another
local binding or another function (`let what = asset.name; ... format!("{what}")`), and text a
nested error of a crate not in `NESTED` carries (`{e}`). Rust's `io::Error` does not include the
path it failed on, so `{e}` is normally engine text; a child process's stderr is not, and the
sites that format one are reviewed by hand, not by this lint. And it does not make a conversion
use a nested error's fields: a `CmdError` that formats one with `{e}` still flattens its path
into the message. **Since filed (#368)**: `media.import_sequence`'s probe refusal reads the
fields (`ProbeError::{path, reason}`, `MediaError::reason`); a `CacheError` (`cutweave-cache`,
not in `NESTED`) formats paths of its own and a `MediaError`'s `Display`, and the engine's
`Internal` wrappers of it (`full/mod.rs` `cache_failure`, `full/proxy.rs` `failure`) still carry
that text. The keyframe parser's KF-5/KF-7 messages (`animate/interp.rs` `parse`) and a text
style patch's unknown key (`text_patch.rs`) still echo the caller's own JSON at the pointer they
name: they reach a `CmdError` through serde's error text, where no field survives, and the wasm
parity fixture pins their wording.

Usage:
  python scripts/check-error-text.py              # scan the repository
  python scripts/check-error-text.py --self-test  # prove the rules fire on planted fixtures
  python scripts/check-error-text.py PATH...      # scan specific files
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = Path(__file__).resolve().parent / "check-error-text" / "fixtures"
ALLOW_MARKER = "error-text: allow"
BACKSLASH = chr(92)

#: Names whose value is a file name, a path, or a string a person typed.
OUTSIDE = {
    "path", "paths", "file", "files", "filename", "file_name", "dir", "folder", "dest", "stem",
    "name", "names", "display_name", "label", "title", "note", "tag", "tags", "comment",
    "caption", "family", "plain", "text",
}

#: The error type every crate's refusals end up in.
COMMAND_ERROR = "CmdError"

#: Nested error types (#368), by the crate that defines them: a `CmdError` of another crate
#: carries their text one hop later, so a `format!` that builds one in its own crate is read as
#: error text too.
NESTED = {
    "cutweave-media": ("MediaError",),
    "cutweave-model": ("TextError", "SpeedError", "KeyframeError"),
}

#: Macros whose result is human text.
MACROS = re.compile(r"\b(?:format|write|writeln)!\s*\(")
#: A format placeholder, with its inline capture when it has one.
PLACEHOLDER = re.compile(r"\{([a-zA-Z_][\w.]*(?:\(\))?)?[^{}]*\}")
#: `let name = |args| ... CmdError ...` (or a nested error type).
HELPER_CLOSURE = re.compile(r"let\s+(\w+)\s*=\s*\|[^|]*\|\s*([^;]{0,200})")


def helper_fn(names: tuple[str, ...]) -> re.Pattern:
    """`fn name(...) -> E` and `fn name(...) -> Result<.., E>` for each error type `E`."""
    alt = "|".join(re.escape(n) for n in names)
    return re.compile(rf"fn\s+(\w+)\s*\([^)]*\)\s*->\s*(?:(?:{alt})|Result<[^;]{{0,120}}(?:{alt}))")


def literal_of(names: tuple[str, ...]) -> re.Pattern:
    """The text before a `{` that opens a struct literal of one of `names`
    (`MediaError::Corrupt {`, `SpeedError {`)."""
    alt = "|".join(re.escape(n) for n in names)
    return re.compile(rf"\b(?:{alt})(?:::\w+)?\s*$")
#: A string literal (escapes honoured, including the `\<newline>` that continues a long one).
STRING = re.compile(r'"((?:[^"\\]|\\[\s\S])*)"')
#: A format string that addresses a param instead of describing a refusal.
POINTERISH = re.compile(r"^(?:/|\{pointer\}|\{prefix\}|\{at\})")


def strip_comments(text: str) -> str:
    """Blank out comments, keeping offsets (so line numbers and spans hold)."""
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "*":
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append(re.sub(r"[^\n]", " ", text[i:j]))
            i = j
        elif c == "/" and nxt == "/":
            j = text.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif c == "r" and text[i + 1 : i + 2] in ('"', "#"):
            m = re.match(r'r(#*)"', text[i:])
            if not m:
                out.append(c)
                i += 1
                continue
            end = '"' + m.group(1)
            j = text.find(end, i + len(m.group(0)))
            j = n if j < 0 else j + len(end)
            out.append(text[i:j])
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == BACKSLASH else 1
            out.append(text[i : j + 1])
            i = j + 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def macro_calls(text: str):
    """Every text macro call, as `(start, end, source)`, parens balanced, strings skipped."""
    for m in MACROS.finditer(text):
        i = m.end() - 1
        depth, j, n = 0, i, len(text)
        while j < n:
            c = text[j]
            if c == '"':
                j += 1
                while j < n and text[j] != '"':
                    j += 2 if text[j] == BACKSLASH else 1
            elif c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            j += 1
        yield m.start(), j + 1, text[m.start() : j + 1]


def error_helpers(text: str, errors: tuple[str, ...] = (COMMAND_ERROR,)) -> set[str]:
    """Local names of this file whose call builds one of `errors` (a `CmdError`)."""
    names = {
        m.group(1)
        for m in HELPER_CLOSURE.finditer(text)
        if any(e in m.group(2) for e in errors)
    }
    return names | {m.group(1) for m in helper_fn(errors).finditer(text)}


def blank_strings(code: str) -> str:
    """`code` with the inside of every string literal blanked, so its braces can be counted."""
    out, i, n = [], 0, len(code)
    while i < n:
        if code[i] == '"':
            j = i + 1
            while j < n and code[j] != '"':
                j += 2 if code[j] == BACKSLASH else 1
            out.append('"' + re.sub(r"[^\n]", " ", code[i + 1 : j]) + '"')
            i = j + 1
        else:
            out.append(code[i])
            i += 1
    return "".join(out)


#: How far back the `{` of a struct literal is looked for: one constructor's worth.
LITERAL_WINDOW = 800


def in_literal(blank: str, start: int, rx: re.Pattern) -> bool:
    """Whether `start` is inside a struct literal `rx` names (`MediaError::Io { .. }`): the
    innermost unclosed `{` before it follows the type's name."""
    depth, low = 0, max(0, start - LITERAL_WINDOW)
    for i in range(start - 1, low - 1, -1):
        c = blank[i]
        if c == "}":
            depth += 1
        elif c == "{":
            if depth == 0:
                return bool(rx.search(blank[max(0, i - 80) : i]))
            depth -= 1
    return False


def nested_errors(rel: str) -> tuple[str, ...]:
    """The nested error types (`NESTED`) of the crate a repository path is in."""
    parts = rel.split("/")
    return NESTED.get(parts[1], ()) if len(parts) > 1 and parts[0] == "crates" else ()


def statement(text: str, start: int, end: int) -> str:
    """The statement around `[start, end)`: from the last `;{}` before it to the first after it.

    A tail expression has no `;` of its own, so the end stops at a `}` too: without that, a
    plain `format!` that ends a block would borrow the next statement's `CmdError`.
    """
    before = max(text.rfind(ch, 0, start) for ch in ";{}")
    after = min(
        (p for p in (text.find(ch, end) for ch in ";}") if p >= 0),
        default=len(text),
    )
    return text[before + 1 : after]


def split_args(args: str) -> list[str]:
    """The top-level comma-separated arguments of `args` (`(` `[` nesting and strings honoured)."""
    out, depth, cur, i, n = [], 0, "", 0, len(args)
    while i < n:
        c = args[i]
        if c == '"':
            j = i + 1
            while j < n and args[j] != '"':
                j += 2 if args[j] == BACKSLASH else 1
            cur += args[i : j + 1]
            i = j + 1
            continue
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        if c == "," and depth == 0:
            out.append(cur)
            cur = ""
        else:
            cur += c
        i += 1
    out.append(cur)
    return [a.strip() for a in out if a.strip()]


#: A free function whose result is outside text (`track_name(seq, track)`).
TEXT_FN = re.compile(r"_(?:name|label|path|file)$")


def outside_text(expr: str) -> str | None:
    """The segment of `expr` that names outside text, or `None` when it names the engine's."""
    if "::" in expr:
        return None  # an associated constant or a path to one: the engine's own
    for m in re.finditer(r"(\.?)([A-Za-z_]\w*)(\s*\()?", expr):
        dot, word, called = m.group(1), m.group(2), bool(m.group(3))
        if word.isupper():
            continue  # a constant
        if called:
            # `mode.name()` returns an enum's own word; a free `track_name(…)` returns the
            # document's. Either way the receiver chain is still read, so `dir.display()`
            # is rejected on `dir`.
            if not dot and (word in OUTSIDE or TEXT_FN.search(word)):
                return word
            continue
        if word in OUTSIDE:
            return word
    return None


def scan_text(text: str, nested: tuple[str, ...] = ()) -> list[tuple[int, str, str]]:
    """`(line, expression, format string)` for every outside-text interpolation in an error.

    `nested` are the error types of this file's own crate that are read like a `CmdError`
    (`NESTED`, #368): in a statement that names one, in a struct literal of one, or through a
    local helper that builds one. `-> String` producers are read for `CmdError` files only.
    """
    raw_lines = text.splitlines()
    code = strip_comments(text)
    errors = (COMMAND_ERROR, *nested)
    helpers = error_helpers(code, errors)
    helper_rx = (
        re.compile(r"\b(" + "|".join(re.escape(h) for h in sorted(helpers)) + r")\s*\(")
        if helpers
        else None
    )
    nested_rx = (
        re.compile(r"\b(?:" + "|".join(re.escape(e) for e in nested) + r")\b") if nested else None
    )
    literal_rx = literal_of(nested) if nested else None
    blank = blank_strings(code) if nested else ""
    text_bodies = producers(code)
    findings = []
    for start, end, call in macro_calls(code):
        line = text[:start].count("\n") + 1
        # The marker sits on the macro's line or on the one above it (where a comment survives
        # `cargo fmt` without moving).
        nearby = "".join(raw_lines[max(0, line - 2) : line])
        if ALLOW_MARKER in nearby:
            continue
        around = statement(code, start, end)
        in_producer = any(a <= start < b for a, b in text_bodies)
        if not (
            in_producer
            or COMMAND_ERROR in around
            or (nested_rx and nested_rx.search(around))
            or (helper_rx and helper_rx.search(around))
            or (literal_rx and in_literal(blank, start, literal_rx))
        ):
            continue
        literal = STRING.search(call)
        if not literal:
            continue
        template = literal.group(1)
        if POINTERISH.search(template):
            continue
        captures = [c for c in PLACEHOLDER.findall(template) if c]
        tail = split_args(call[literal.end() : call.rfind(")")])
        for expr in captures + tail:
            if outside_text(expr):
                findings.append((line, expr.strip(), template[:80]))
    return findings


#: `fn … -> String {`: a function whose whole result is human text.
TEXT_PRODUCER = re.compile(r"\bfn\s+(\w+)\s*(?:<[^>]{0,80}>)?\s*\([^;{]{0,400}?\)\s*->\s*String\s*\{")


def block(text: str, open_brace: int) -> str:
    """The `{…}` block starting at `open_brace`, braces balanced."""
    depth, j = 0, open_brace
    while j < len(text):
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return text[open_brace : j + 1]
        j += 1
    return text[open_brace:]


def producers(code: str) -> list[tuple[int, int]]:
    """The bodies (`start, end` offsets) of the `-> String` functions of an error-building file.

    Their result is human text that reaches a `message` one hop later (`in_the_way`,
    `track_name`, `describe`), which the one-statement rule cannot see.
    """
    if "CmdError" not in code:
        return []
    spans = []
    for m in TEXT_PRODUCER.finditer(code):
        start = code.find("{", m.end() - 1)
        if start < 0:
            continue
        spans.append((start, start + len(block(code, start))))
    return spans


def repo_files() -> list[Path]:
    return sorted(p for p in ROOT.glob("crates/*/src/**/*.rs") if p.is_file())


def scan_paths(paths: list[Path]) -> int:
    bad = 0
    for p in paths:
        try:
            rel = p.resolve().relative_to(ROOT).as_posix()
        except ValueError:
            rel = p.as_posix()
        nested = nested_errors(rel)
        for line, expr, template in scan_text(p.read_text(encoding="utf-8"), nested):
            print(f'{rel}:{line}: `{expr}` in an error message: "{template}"')
            bad += 1
    return bad


#: The fixtures are read as a crate with every nested error type (#368).
FIXTURE_NESTED = tuple(sorted({e for names in NESTED.values() for e in names}))


def self_test() -> int:
    """Every `expect: error-text` line of the bad fixture fires; the good fixture is silent."""
    bad_file, good_file = FIXTURES / "bad.rs", FIXTURES / "good.rs"
    if not bad_file.exists() or not good_file.exists():
        print("self-test: fixtures missing", file=sys.stderr)
        return 1
    failures = []
    src = bad_file.read_text(encoding="utf-8")
    found = {line for line, _, _ in scan_text(src, FIXTURE_NESTED)}
    for line, text in enumerate(src.splitlines(), 1):
        # The marker sits above the macro, like the `allow` one; `//!` is the fixture's prose.
        if text.strip().startswith("// expect: error-text") and not {line, line + 1} & found:
            failures.append(f"bad.rs:{line}: expected a finding, got none")
    for line, expr, template in scan_text(good_file.read_text(encoding="utf-8"), FIXTURE_NESTED):
        failures.append(f'good.rs:{line}: false positive `{expr}` in "{template}"')
    # The headline case from the amendment: a path formatted into an `Invalid`.
    planted = 'Err(CmdError::invalid("/path", format!("`{path}` is not a folder")));'
    if not scan_text(planted):
        failures.append("a planted path interpolation was not rejected")
    # And its nested form (#368): a path formatted into a media error's message.
    planted = 'MediaError::Backend { path: None, message: format!("`{path}`: {e}") }'
    if not scan_text(planted, ("MediaError",)):
        failures.append("a planted path in a nested error was not rejected")
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print("check-error-text self-test ok (2 fixtures)")
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()
    if argv:
        return 1 if scan_paths([Path(a) for a in argv]) else 0
    files = repo_files()
    bad = scan_paths(files)
    if bad:
        print(
            f"\ncheck-error-text: {bad} error message(s) quote text from outside the engine. "
            "Keep the engine's words in the message and pass the value to "
            "`CmdError::quoting(QuotedText::path(..) | QuotedText::name(..))`, which the MCP "
            "layer labels untrusted (#347, ADR-0028). If the value is the engine's own, add "
            "`error-text: allow <why>` on the line above it.",
            file=sys.stderr,
        )
        return 1
    print(f"check-error-text: ok ({len(files)} files scanned)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
