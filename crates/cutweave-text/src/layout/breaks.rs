// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a line may break and where a word begins.
//!
//! Line breaks come from the ICU segmenter's UAX #14 implementation at **strict** strictness,
//! which is what gives CJK text its line breaking: a Japanese or Chinese line may break between
//! most ideographs, and class CJ (small kana, the prolonged sound mark) resolves to "no start",
//! which is the first half of *kinsoku shori*. Thai, Lao, Khmer and Burmese use the segmenter's
//! **dictionary** models, not the LSTM ones: a dictionary lookup is a table walk with no
//! floating-point step, so the same text breaks the same way on every platform.
//!
//! On top of UAX #14 this module applies the Japanese typesetting prohibitions that the
//! algorithm leaves to the renderer ([`NOT_AT_LINE_START`], [`NOT_AT_LINE_END`]): a line never
//! starts with a closing bracket, a full stop, a comma, an iteration mark or a small kana, and
//! never ends with an opening bracket. A break opportunity that would do either is dropped.
//!
//! Word boundaries come from UAX #29 (the same dictionary models), and only the "word-like"
//! segments become words, so spaces and punctuation are not words.

use icu_segmenter::options::{
    LineBreakOptions, LineBreakStrictness, LineBreakWordOption, WordBreakInvariantOptions,
};
use icu_segmenter::{LineSegmenter, WordSegmenter};

/// Characters a line never starts with (行頭禁則): closing brackets and quotes, the ideographic
/// full stop and comma, the middle dot, sentence-ending marks, the prolonged sound mark, the
/// iteration marks, the small kana and the Japanese dash forms.
pub const NOT_AT_LINE_START: &str = concat!(
    ")]}>）］｝〉》」』】〕〗〙〛｠",
    "、。，．・：；？！?!",
    "ー々〻ゝゞヽヾ",
    "ぁぃぅぇぉっゃゅょゎゕゖ",
    "ァィゥェォッャュョヮヵヶ",
    "゛゜〜～‐–—…‥",
    "%‰℃°′″",
);

/// Characters a line never ends with (行末禁則): opening brackets and quotes, and the currency
/// signs that bind to the number after them.
pub const NOT_AT_LINE_END: &str = concat!("([{<（［｛〈《「『【〔〖〘〚｟", "¥￥$＄£€#＃");

/// The segmenters, built once: both are static compiled data, so this is free.
fn line_segmenter() -> icu_segmenter::LineSegmenterBorrowed<'static> {
    let mut options = LineBreakOptions::default();
    options.strictness = Some(LineBreakStrictness::Strict);
    options.word_option = Some(LineBreakWordOption::Normal);
    LineSegmenter::new_dictionary(options)
}

/// Whether a break at `offset` would put a prohibited character at the start of the next line or
/// leave one at the end of this one.
fn kinsoku_forbids(text: &str, offset: usize) -> bool {
    if offset == 0 || offset >= text.len() {
        return false;
    }
    let after = text[offset..].chars().next();
    let before = text[..offset].chars().next_back();
    after.is_some_and(|c| NOT_AT_LINE_START.contains(c))
        || before.is_some_and(|c| NOT_AT_LINE_END.contains(c))
}

/// The byte offsets a line may break at, ascending, never 0 and always ending with `text.len()`.
/// `kinsoku` applies the Japanese prohibitions on top of UAX #14.
#[must_use]
pub fn line_breaks(text: &str, kinsoku: bool) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for offset in line_segmenter().segment_str(text) {
        if offset == 0 || (kinsoku && kinsoku_forbids(text, offset)) {
            continue;
        }
        if let Ok(o) = u32::try_from(offset) {
            out.push(o);
        }
    }
    let end = u32::try_from(text.len()).unwrap_or(u32::MAX);
    if out.last() != Some(&end) {
        out.push(end);
    }
    out
}

/// The word-like segments of `text` as byte ranges, in order (UAX #29). Spaces and punctuation
/// are left out.
#[must_use]
pub fn words(text: &str) -> Vec<(u32, u32)> {
    let segmenter = WordSegmenter::new_dictionary(WordBreakInvariantOptions::default());
    let mut out = Vec::new();
    let mut previous = 0usize;
    for (offset, kind) in segmenter.segment_str(text).iter_with_word_type() {
        if kind.is_word_like()
            && offset > previous
            && let (Ok(a), Ok(b)) = (u32::try_from(previous), u32::try_from(offset))
        {
            out.push((a, b));
        }
        previous = offset;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A string's length as a byte offset.
    fn len(s: &str) -> u32 {
        u32::try_from(s.len()).unwrap_or(u32::MAX)
    }

    #[test]
    fn latin_breaks_at_spaces() {
        assert_eq!(line_breaks("one two three", true), vec![4, 8, 13]);
    }

    #[test]
    fn japanese_breaks_between_ideographs() {
        // 日本語の文章 — every ideograph boundary is an opportunity, and the particle の does not
        // forbid one.
        let text = "日本語の文章";
        let breaks = line_breaks(text, true);
        assert_eq!(breaks.last(), Some(&len(text)));
        assert!(breaks.len() > 2, "{breaks:?}");
    }

    /// A sentence with every kind of character the prohibitions are about: a full stop, a comma,
    /// a middle dot, brackets of both widths, a small kana, the prolonged sound mark, an
    /// iteration mark, an exclamation mark, a per-cent sign and a degree sign.
    const KINSOKU_SAMPLE: &str =
        "日本語の文章、そして「引用」や（括弧）。ちょっとヒーロー々だ！温度は25°、割合は50%です";

    #[test]
    fn no_line_may_start_with_a_prohibited_character() {
        for offset in line_breaks(KINSOKU_SAMPLE, true) {
            let next = KINSOKU_SAMPLE[offset as usize..].chars().next();
            assert!(
                !next.is_some_and(|c| NOT_AT_LINE_START.contains(c)),
                "a line would start with {next:?} at {offset}"
            );
        }
    }

    #[test]
    fn no_line_may_end_with_a_prohibited_character() {
        for offset in line_breaks(KINSOKU_SAMPLE, true) {
            let last = KINSOKU_SAMPLE[..offset as usize].chars().next_back();
            assert!(
                !last.is_some_and(|c| NOT_AT_LINE_END.contains(c)),
                "a line would end with {last:?} at {offset}"
            );
        }
    }

    #[test]
    fn the_prohibitions_are_applied_on_top_of_the_algorithm() {
        // UAX #14 at strict strictness already refuses most of these, so the table is a guard:
        // asking for the opportunities without it must never lose one.
        let with = line_breaks(KINSOKU_SAMPLE, true);
        let without = line_breaks(KINSOKU_SAMPLE, false);
        assert!(with.len() <= without.len());
        assert!(with.iter().all(|o| without.contains(o)));
        // And the rule itself answers for both halves.
        assert!(kinsoku_forbids("あ」", "あ".len()));
        assert!(kinsoku_forbids("あ「い", "あ「".len()));
        assert!(!kinsoku_forbids("ab", 1));
    }

    #[test]
    fn thai_breaks_between_words_without_spaces() {
        // "I can eat glass" in Thai, which has no spaces between words.
        let text = "ฉันกินกระจกได้";
        let breaks = line_breaks(text, true);
        assert!(
            breaks.len() > 1,
            "a Thai phrase has inner breaks: {breaks:?}"
        );
        assert_eq!(breaks.last(), Some(&len(text)));
    }

    #[test]
    fn only_word_like_segments_are_words() {
        let text = "Hello, wide world!";
        let found: Vec<&str> = words(text)
            .into_iter()
            .map(|(a, b)| &text[a as usize..b as usize])
            .collect();
        assert_eq!(found, vec!["Hello", "wide", "world"]);
    }

    #[test]
    fn the_same_text_segments_the_same_way_twice() {
        let text = "ฉันกินกระจกได้ and 日本語の文章";
        assert_eq!(line_breaks(text, true), line_breaks(text, true));
        assert_eq!(words(text), words(text));
    }
}
