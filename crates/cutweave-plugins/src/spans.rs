// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a key is in a file, for diagnostics found after parsing (a duplicate id, a missing
//! file): [`TomlSpans`] looks a key path up in toml's spanned document tree, and
//! [`json_key_offset`] finds a top-level key in JSON text.

use std::ops::Range;

use toml::de::{DeTable, DeValue};

/// One step of a key path: a table key or an array index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key<'a> {
    /// A table key.
    Field(&'a str),
    /// An array element.
    Index(usize),
}

/// The dotted form of a key path: `contributes.effects[1].path`.
pub(crate) fn key_path(path: &[Key<'_>]) -> String {
    let mut out = String::new();
    for key in path {
        match key {
            Key::Field(name) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(name);
            }
            Key::Index(i) => {
                out.push('[');
                out.push_str(&i.to_string());
                out.push(']');
            }
        }
    }
    out
}

/// The spans of a parsed TOML document.
pub(crate) struct TomlSpans<'i> {
    root: toml::Spanned<DeTable<'i>>,
}

impl<'i> TomlSpans<'i> {
    /// Parses `source`; `None` if it is not valid TOML (the parse error is reported elsewhere).
    pub(crate) fn parse(source: &'i str) -> Option<TomlSpans<'i>> {
        DeTable::parse(source).ok().map(|root| TomlSpans { root })
    }

    /// The root table.
    pub(crate) fn root(&self) -> &DeTable<'i> {
        self.root.get_ref()
    }

    /// The byte range of the value at `path`, or of the deepest part of it that exists (a
    /// missing key reports its table). `None` when nothing along the path has a position.
    pub(crate) fn span(&self, path: &[Key<'_>]) -> Option<Range<usize>> {
        let mut best: Option<Range<usize>> = None;
        let mut table = self.root.get_ref();
        let mut value: Option<&toml::Spanned<DeValue<'i>>> = None;
        for key in path {
            let next = match (key, value.map(toml::Spanned::get_ref)) {
                (Key::Field(name), None) => table.get(*name),
                (Key::Field(name), Some(DeValue::Table(t))) => t.get(*name),
                (Key::Index(i), Some(DeValue::Array(a))) => a.get(*i),
                _ => None,
            };
            let Some(next) = next else { break };
            let span = next.span();
            if span.start < span.end || best.is_none() {
                best = Some(span);
            }
            if let DeValue::Table(t) = next.get_ref() {
                table = t;
            }
            value = Some(next);
        }
        best
    }

    /// The integer at top-level `key`, if it is one.
    pub(crate) fn top_integer(&self, key: &str) -> Option<i64> {
        match self.root().get(key).map(toml::Spanned::get_ref) {
            Some(DeValue::Integer(i)) => i64::from_str_radix(i.as_str(), i.radix()).ok(),
            _ => None,
        }
    }

    /// The string at top-level `key`, if it is one.
    pub(crate) fn top_string(&self, key: &str) -> Option<&str> {
        match self.root().get(key).map(toml::Spanned::get_ref) {
            Some(DeValue::String(s)) => Some(s.as_ref()),
            _ => None,
        }
    }
}

/// The byte offset of the value of top-level `key` in the JSON object `source`, if the text
/// has it. Skips strings (with escapes) and nested values, so only a key of the outermost
/// object matches.
pub(crate) fn json_key_offset(source: &str, key: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i + 1;
                i = start;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                let text = source.get(start..i.min(bytes.len()))?;
                i += 1;
                if depth == 1 && text == key {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b':') {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        return Some(j);
                    }
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn toml_paths_find_their_values() {
        let src = "schema = 1\nid = \"a.b\"\n\n[[contributes.effects]]\nid = \"x.y\"\npath = \"e.toml\"\n\n[[contributes.effects]]\nid = \"x.z\"\npath = \"f.toml\"\n";
        let spans = TomlSpans::parse(src).unwrap();
        let at = |path: &[Key<'_>]| {
            let span = spans.span(path).unwrap();
            crate::diagnostic::line_column(src, span.start)
        };
        assert_eq!(at(&[Key::Field("id")]), (2, 6));
        assert_eq!(
            at(&[
                Key::Field("contributes"),
                Key::Field("effects"),
                Key::Index(1),
                Key::Field("path")
            ]),
            (10, 8)
        );
        assert_eq!(spans.top_integer("schema"), Some(1));
        assert_eq!(spans.top_string("id"), Some("a.b"));
        assert_eq!(
            key_path(&[
                Key::Field("contributes"),
                Key::Field("effects"),
                Key::Index(1)
            ]),
            "contributes.effects[1]"
        );
    }

    #[test]
    fn json_finds_only_top_level_keys() {
        let src = "{\n  \"style\": {\"id\": \"inner\"},\n  \"note\": \"say \\\"id\\\": no\",\n  \"id\" : \"outer\"\n}";
        let at = json_key_offset(src, "id").unwrap();
        assert!(src[at..].starts_with("\"outer\""));
        assert_eq!(crate::diagnostic::line_column(src, at), (4, 10));
        assert_eq!(json_key_offset(src, "missing"), None);
    }
}
