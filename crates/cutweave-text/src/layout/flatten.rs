// SPDX-License-Identifier: GPL-3.0-or-later
//! Flattening: the runs of a [`RichText`] become one string to shape, with every character
//! remembering the run it came from and its byte offset in the item's **stored** plain text, so
//! a caret and a selection can be placed on the characters a person typed even when a case
//! transform changed them (`ß` upper-cases to two characters, and `İ` lower-cases to two).

use cutweave_model::text::{CaseTransform, RichText, RunStyle};

/// One character on its way to the shaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FlatChar {
    /// The character after the case transform.
    pub ch: char,
    /// Its byte offset in [`Flat::text`].
    pub offset: u32,
    /// The byte offset of the character it came from, in the stored plain text.
    pub source: u32,
    /// The run it came from.
    pub run: u32,
}

/// The text to shape and where each of its characters came from.
#[derive(Clone, Debug, Default)]
pub(super) struct Flat {
    /// The runs joined and case-transformed.
    pub text: String,
    /// One entry per character of `text`, in order.
    pub chars: Vec<FlatChar>,
    /// Byte ranges of `text` between hard line breaks, in order. A trailing break makes a last,
    /// empty paragraph, as a text editor shows one.
    pub paragraphs: Vec<(u32, u32)>,
}

impl Flat {
    /// The byte offset in the stored plain text that `offset`, a byte offset in
    /// [`text`](Flat::text), came from. Offsets between characters map to the next character's
    /// source, and the end maps to the end.
    pub fn source_of(&self, offset: u32, plain_len: u32) -> u32 {
        match self.chars.binary_search_by_key(&offset, |c| c.offset) {
            Ok(i) => self.chars[i].source,
            Err(i) => self.chars.get(i).map_or(plain_len, |c| c.source),
        }
    }
}

/// Whether `ch` can be inside a word for the purpose of the `title` transform.
fn in_word(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '\'' | '\u{2019}')
}

/// The case transform in effect for a run.
fn case_of(style: Option<&RunStyle>, item: CaseTransform) -> CaseTransform {
    style.and_then(|s| s.case_transform).unwrap_or(item)
}

/// `ch` under `case`. `after_word` says whether the previous character was part of a word, which
/// only [`CaseTransform::Title`] cares about (it upper-cases a word's first character and leaves
/// the rest as typed, as CSS `text-transform: capitalize` does).
fn transform(ch: char, case: CaseTransform, after_word: bool) -> Vec<char> {
    match case {
        CaseTransform::None => vec![ch],
        CaseTransform::Lower => ch.to_lowercase().collect(),
        CaseTransform::Title if after_word => vec![ch],
        CaseTransform::Upper | CaseTransform::Title => ch.to_uppercase().collect(),
    }
}

/// Joins the runs, applies the case transforms and splits the result into paragraphs. `\r\n` and
/// a lone `\r` count as one line break, like `\n`.
pub(super) fn flatten(rich: &RichText, item_case: CaseTransform) -> Flat {
    let mut flat = Flat::default();
    let mut source = 0u32;
    let mut after_word = false;
    for (run_index, run) in rich.runs.iter().enumerate() {
        let case = case_of(run.style.as_ref(), item_case);
        let run_index = u32::try_from(run_index).unwrap_or(u32::MAX);
        for ch in run.text.chars() {
            let len = u32::try_from(ch.len_utf8()).unwrap_or(1);
            if ch == '\r' {
                source += len;
                continue;
            }
            for out in transform(ch, case, after_word) {
                let offset = u32::try_from(flat.text.len()).unwrap_or(u32::MAX);
                flat.text.push(out);
                flat.chars.push(FlatChar {
                    ch: out,
                    offset,
                    source,
                    run: run_index,
                });
            }
            after_word = in_word(ch);
            source += len;
        }
    }
    flat.paragraphs = paragraphs_of(&flat.text);
    flat
}

/// The byte ranges between `\n`s, the breaks themselves left out.
fn paragraphs_of(text: &str) -> Vec<(u32, u32)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0u32;
    for (i, _) in text.match_indices('\n') {
        let end = u32::try_from(i).unwrap_or(u32::MAX);
        out.push((start, end));
        start = end + 1;
    }
    out.push((start, u32::try_from(text.len()).unwrap_or(u32::MAX)));
    out
}

#[cfg(test)]
mod tests {
    use cutweave_model::text::Run;

    use super::*;

    fn plain(text: &str, case: CaseTransform) -> String {
        flatten(&RichText::plain(text), case).text
    }

    #[test]
    fn the_case_transforms_follow_unicode_and_css() {
        assert_eq!(plain("straße", CaseTransform::Upper), "STRASSE");
        assert_eq!(plain("ÅNGSTRÖM", CaseTransform::Lower), "ångström");
        assert_eq!(
            plain("hello wide world", CaseTransform::Title),
            "Hello Wide World"
        );
        assert_eq!(
            plain("it's a dog's life", CaseTransform::Title),
            "It's A Dog's Life"
        );
        assert_eq!(plain("keep AS typed", CaseTransform::None), "keep AS typed");
    }

    #[test]
    fn a_grown_character_still_points_at_the_one_that_was_typed() {
        let flat = flatten(&RichText::plain("straße"), CaseTransform::Upper);
        assert_eq!(flat.text, "STRASSE");
        // Both `S`s of `SS` came from the `ß` at byte 5.
        let sources: Vec<u32> = flat.chars.iter().map(|c| c.source).collect();
        assert_eq!(sources, vec![0, 1, 2, 3, 4, 4, 6]);
        assert_eq!(flat.source_of(4, 7), 4);
        assert_eq!(flat.source_of(7, 7), 7);
    }

    #[test]
    fn a_run_style_overrides_the_items_case_and_runs_are_numbered() {
        let rich = RichText {
            runs: vec![
                Run::plain("ab"),
                Run {
                    text: "cd".to_owned(),
                    style: Some(RunStyle {
                        case_transform: Some(CaseTransform::None),
                        ..RunStyle::default()
                    }),
                },
            ],
        };
        let flat = flatten(&rich, CaseTransform::Upper);
        assert_eq!(flat.text, "ABcd");
        assert_eq!(
            flat.chars.iter().map(|c| c.run).collect::<Vec<_>>(),
            vec![0, 0, 1, 1]
        );
    }

    #[test]
    fn line_breaks_split_paragraphs_and_a_trailing_break_leaves_an_empty_one() {
        let flat = flatten(&RichText::plain("a\r\nbb\n"), CaseTransform::None);
        assert_eq!(flat.text, "a\nbb\n");
        assert_eq!(flat.paragraphs, vec![(0, 1), (2, 4), (5, 5)]);
    }
}
