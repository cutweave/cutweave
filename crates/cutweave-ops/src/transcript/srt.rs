// SPDX-License-Identifier: GPL-3.0-or-later
//! SubRip (`.srt`) text into words (WP-3D.01, `transcript.import{srt}`).
//!
//! A subtitle file times a *cue*, not a word, so the words of a cue get **estimated** times: the
//! cue's span is shared out in proportion to each word's length in characters (the first word
//! starts with the cue, the last ends with it, and each word ends where the next starts). Such
//! a word carries the `estimated` flag. Markup (`<i>`, `{\an8}`) is dropped and a line break is a
//! space. A cue that starts before the one before it ends makes that one end early (subtitle
//! files overlap; words do not).

use cutweave_model::{Time, TimeInput};

/// Most cues one file may hold.
pub const MAX_CUES: usize = 200_000;

/// One cue of the file.
#[derive(Debug, PartialEq, Eq)]
pub struct Cue {
    /// Its place in the file, from 1 (the file's own number is not used).
    pub number: usize,
    /// When it appears.
    pub start: Time,
    /// When it goes.
    pub end: Time,
    /// What it says, markup removed, on one line.
    pub text: String,
}

/// One word with its estimated span, and the cue it came from (an index into the cue list).
#[derive(Debug, PartialEq, Eq)]
pub struct CueWord {
    /// The word as written, with its punctuation.
    pub text: String,
    /// Estimated start.
    pub start: Time,
    /// Estimated end.
    pub end: Time,
    /// The cue (index into the list the words came from).
    pub cue: usize,
}

/// `HH:MM:SS,mmm` (also `.` before the milliseconds, one or two digits for the hours, and
/// `MM:SS,mmm`) as a time.
fn parse_time(s: &str) -> Option<Time> {
    let (clock, millis) = s.split_once([',', '.'])?;
    if millis.is_empty() || millis.len() > 3 || !millis.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut parts = clock.split(':').rev();
    let mut next = |max: u64| -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u64 = part.parse().ok()?;
        (n <= max).then_some(n)
    };
    let seconds = next(59)?;
    let minutes = next(59)?;
    let hours = parts.next().map_or(Some(0), |h| {
        (h.len() <= 3 && h.bytes().all(|b| b.is_ascii_digit()))
            .then(|| h.parse::<u64>().ok())
            .flatten()
    })?;
    if parts.next().is_some() {
        return None;
    }
    let millis: u64 = format!("{millis:0<3}").parse().ok()?;
    let secs = hours * 3600 + minutes * 60 + seconds;
    // The conversion helper for "seconds with decimals" is the time input.
    format!("{secs}.{millis:03}s")
        .parse::<TimeInput>()
        .ok()?
        .resolve(None)
        .ok()
}

/// The text with `<...>` and `{...}` tags removed and every run of white space one space.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut closing: Option<char> = None;
    for c in text.chars() {
        match (closing, c) {
            (Some(end), c) if c == end => closing = None,
            (Some(_), _) => {}
            (None, '<') => closing = Some('>'),
            (None, '{') => closing = Some('}'),
            (None, c) => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The cues of a SubRip file, in file order. Cues with no text are skipped. The message names
/// the cue by its place in the file and never quotes the file.
pub fn parse(text: &str) -> Result<Vec<Cue>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut blocks = 0_usize;
    for line in text.split('\n').chain(std::iter::once("")) {
        if !line.trim().is_empty() {
            block.push(line);
            continue;
        }
        if block.is_empty() {
            continue;
        }
        blocks += 1;
        if blocks > MAX_CUES {
            return Err(format!("a subtitle file has at most {MAX_CUES} cues"));
        }
        let at = block
            .iter()
            .take(2)
            .position(|l| l.contains("-->"))
            .ok_or_else(|| {
                format!("cue {blocks} has no time line (`00:00:01,000 --> 00:00:02,500`)")
            })?;
        let (from, to) = block[at]
            .split_once("-->")
            .ok_or_else(|| format!("cue {blocks} has no time line"))?;
        let to = to.split_whitespace().next().unwrap_or_default();
        let (Some(start), Some(end)) = (parse_time(from.trim()), parse_time(to)) else {
            return Err(format!(
                "cue {blocks} has a time that is not `HH:MM:SS,mmm`"
            ));
        };
        if end < start {
            return Err(format!("cue {blocks} ends before it starts"));
        }
        let body = plain(&block[at + 1..].join(" "));
        block.clear();
        if body.is_empty() {
            continue;
        }
        cues.push(Cue {
            number: blocks,
            start,
            end,
            text: body,
        });
    }
    Ok(cues)
}

/// The length of `text` in characters, the weight a word has in its cue.
fn chars(text: &str) -> i128 {
    i128::from(u32::try_from(text.chars().count()).unwrap_or(u32::MAX))
}

/// The words of `cues` with estimated times, in order. A cue that starts before the previous
/// one's start is an error (the file must be in time order); one that starts before the previous
/// one ends makes that one end there.
pub fn words(cues: &[Cue]) -> Result<Vec<CueWord>, String> {
    let mut out = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        let mut end = cue.end;
        if let Some(next) = cues.get(i + 1) {
            if next.start < cue.start {
                return Err(format!(
                    "cue {} starts before cue {}: the cues must be in time order",
                    next.number, cue.number
                ));
            }
            end = end.min(next.start);
        }
        let tokens: Vec<&str> = cue.text.split_whitespace().collect();
        let total_chars: i128 = tokens.iter().map(|t| chars(t)).sum();
        let span = i128::from(end.flicks()) - i128::from(cue.start.flicks());
        let mut seen: i128 = 0;
        for token in tokens {
            let at = |chars: i128| -> Result<Time, String> {
                let flicks = i128::from(cue.start.flicks()) + span * chars / total_chars;
                i64::try_from(flicks)
                    .ok()
                    .and_then(|f| Time::from_flicks(f).ok())
                    .ok_or_else(|| format!("cue {} is too long", cue.number))
            };
            let start = at(seen)?;
            seen += chars(token);
            out.push(CueWord {
                text: token.to_owned(),
                start,
                end: at(seen)?,
                cue: i,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn ms(n: i64) -> Time {
        Time::from_flicks(n * 705_600).unwrap()
    }

    #[test]
    fn times_parse_with_comma_or_dot_and_short_parts() {
        assert_eq!(parse_time("00:00:01,500"), Some(ms(1500)));
        assert_eq!(parse_time("01:02:03.004"), Some(ms(3_723_004)));
        assert_eq!(parse_time("1:02,5"), Some(ms(62_500)));
        assert_eq!(parse_time("00:61:00,000"), None);
        assert_eq!(parse_time("00:00:01"), None);
        assert_eq!(parse_time("00:00:01,5000"), None);
        assert_eq!(parse_time("a:00:01,500"), None);
    }

    #[test]
    fn a_file_parses_to_cues_without_markup() {
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>Hello</i>\r\nthere {\\an8}friend\r\n\r\n\
                   2\r\n00:00:03,000 --> 00:00:04,000 X1:0\r\nBye\r\n\r\n\r\n3\r\n00:00:05,000 --> 00:00:06,000\r\n<b></b>\r\n";
        let cues = parse(srt).unwrap();
        assert_eq!(cues.len(), 2, "{cues:?}");
        assert_eq!(cues[0].text, "Hello there friend");
        assert_eq!((cues[0].start, cues[0].end), (ms(1000), ms(2000)));
        assert_eq!(cues[1].text, "Bye");
        assert_eq!(cues[1].number, 2);
    }

    #[test]
    fn a_cue_without_an_index_and_bad_files_are_reported_by_number() {
        assert_eq!(parse("00:00:01,000 --> 00:00:02,000\nHi").unwrap().len(), 1);
        assert!(parse("1\nnonsense\n").unwrap_err().contains("cue 1"));
        assert!(
            parse("1\n00:00:02,000 --> 00:00:01,000\nHi\n")
                .unwrap_err()
                .contains("ends before")
        );
        assert!(
            parse("1\n00:00:0x,000 --> 00:00:01,000\nHi\n")
                .unwrap_err()
                .contains("HH:MM:SS")
        );
        assert_eq!(parse("").unwrap(), vec![]);
    }

    #[test]
    fn a_cue_is_shared_out_by_character_count_and_ends_with_the_cue() {
        let cues = parse("1\n00:00:00,000 --> 00:00:01,000\nab cdef\n").unwrap();
        let words = words(&cues).unwrap();
        assert_eq!(words.len(), 2);
        // 2 of 6 characters of one second: exactly a third of a second (235,200,000 flicks).
        assert_eq!(
            (words[0].start, words[0].end),
            (ms(0), Time::from_flicks(235_200_000).unwrap())
        );
        assert_eq!(words[1].start, words[0].end);
        assert_eq!(words[1].end, ms(1000));
    }

    #[test]
    fn an_overlapping_cue_ends_the_one_before_and_disorder_is_refused() {
        let cues = parse(
            "1\n00:00:00,000 --> 00:00:03,000\none\n\n2\n00:00:01,000 --> 00:00:02,000\ntwo\n",
        )
        .unwrap();
        let words = words(&cues).unwrap();
        assert_eq!(words[0].end, ms(1000));
        assert_eq!(words[1].start, ms(1000));
        let cues = parse(
            "1\n00:00:05,000 --> 00:00:06,000\none\n\n2\n00:00:01,000 --> 00:00:02,000\ntwo\n",
        )
        .unwrap();
        assert!(super::words(&cues).unwrap_err().contains("time order"));
    }
}
