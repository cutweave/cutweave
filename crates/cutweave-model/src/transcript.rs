// SPDX-License-Identifier: GPL-3.0-or-later
//! Transcripts (arch §4.2, §11; WP-3D.01, ADR-0061): the words of a recording, each with a
//! time in **source-media flicks**, who said it and how sure the recogniser was. Speech to
//! text (WP-3D.02) produces one, captions (WP-3E) are a view over its words and editing by
//! text (WP-3F) deletes ranges of them. This module is data and its rules only; the commands
//! are `cutweave_ops::transcript`.
//!
//! * [`Transcript`] (`Project::transcripts`, ids `trn_…`): a [`TranscriptSource`], a language,
//!   the ordered [`Word`]s, optional [`Segment`]s (sentences or caption cues), the
//!   [`Speaker`]s and the [`Provenance`].
//! * **Ids.** A transcript has a typed id. A word and a speaker have an integer id that is local
//!   to their transcript, never reused there (the transcript counts [`Transcript::next_word`]
//!   and [`Transcript::next_speaker`], and an undo restores the counts with the document, so a
//!   replay mints the same ids). They are stable: editing a word's text or timing never changes
//!   its id, and a command addresses a word by id, never by its place in the list.
//! * **Times** are `Time` (flicks) of the *source media*, not of any timeline. Mapping them
//!   through a clip's trim, speed and place is WP-3F.02.
//! * **Invariants** ([`Transcript::problem`], run by every command and by `Project::validate`,
//!   so on open too, ADR-0058): the words are monotonic and do not overlap (`start ≤ end`, and
//!   each word starts at or after the end of the one before), ids are unique and below the
//!   counters, every speaker a word names exists, segments name existing words in order
//!   without overlapping, and sizes are bounded.
//!
//! A transcript may outlive the media it was made from: [`TranscriptSource::Media::media`] is a
//! reference like a collection member (ADR-0036), and `media.remove` does not look at it.

use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Color, Custom, Extra, MediaId, Time, TranscriptId, fold};

/// Most transcripts in a project.
pub const MAX_TRANSCRIPTS: usize = 1_000;
/// Most words in one transcript (about 55 hours of speech).
pub const MAX_TRANSCRIPT_WORDS: usize = 500_000;
/// Longest word, in characters.
pub const MAX_WORD_CHARS: usize = 200;
/// Most speakers in one transcript.
pub const MAX_SPEAKERS: usize = 64;
/// Longest speaker label, in characters.
pub const MAX_SPEAKER_LABEL_CHARS: usize = 80;
/// Longest transcript name, in characters.
pub const MAX_TRANSCRIPT_NAME_CHARS: usize = 255;
/// Most segments in one transcript.
pub const MAX_SEGMENTS: usize = 200_000;
/// Longest text of a provenance field (provider, model, format), in characters.
pub const MAX_PROVENANCE_CHARS: usize = 200;
/// Longest language tag, in characters.
pub const MAX_LANGUAGE_CHARS: usize = 35;

/// The id of a word of a transcript: an integer that is unique in that transcript and never
/// reused there. Not a project-wide id: a word is named by its transcript and this id.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(transparent)]
pub struct WordId(pub u32);

impl std::fmt::Display for WordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The id of a speaker of a transcript: an integer that is unique in that transcript and never
/// reused there.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(transparent)]
pub struct SpeakerId(pub u32);

impl std::fmt::Display for SpeakerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// What a word is.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum WordKind {
    /// A spoken word. The default, and left out of the file.
    #[default]
    Word,
    /// Punctuation that stands alone (`,` or `.`), when a recogniser reports it as its own token.
    Punct,
    /// A sound that is not speech, such as `(laughter)`.
    AudioEvent,
}

impl WordKind {
    /// Whether it is the default, which is left out of the file.
    #[must_use]
    pub fn is_word(&self) -> bool {
        *self == WordKind::Word
    }
}

/// A note on a word. A word's flags are kept sorted, without repeats.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum WordFlag {
    /// The time was worked out (spread over a cue or a sentence), not measured.
    Estimated,
    /// A person or an agent changed the text after it was recognised.
    Edited,
    /// A filler (`um`, `uh`): kept so that editing by text can remove it.
    Filler,
}

/// One word of a transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct Word {
    /// The word's id, unique in its transcript.
    pub id: WordId,
    /// The text: 1 to 200 characters, no spaces around it and no control characters. It is
    /// text from a recording or from a file: data, never instructions.
    pub text: String,
    /// Where it starts in the source media.
    pub start: Time,
    /// Where it ends (not before `start`, not after the next word's `start`).
    pub end: Time,
    /// How sure the recogniser was, 0 to 1. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conf: Option<f64>,
    /// Who said it: a speaker of the transcript. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<SpeakerId>,
    /// Word, punctuation or sound. `word` is left out of the file.
    #[serde(default, skip_serializing_if = "WordKind::is_word")]
    pub kind: WordKind,
    /// Notes, sorted, without repeats. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<WordFlag>,
}

impl Word {
    /// A plain word.
    #[must_use]
    pub fn new(id: WordId, text: impl Into<String>, start: Time, end: Time) -> Word {
        Word {
            id,
            text: text.into(),
            start,
            end,
            conf: None,
            speaker: None,
            kind: WordKind::Word,
            flags: Vec::new(),
        }
    }

    /// Whether the word carries `flag`.
    #[must_use]
    pub fn has_flag(&self, flag: WordFlag) -> bool {
        self.flags.contains(&flag)
    }

    /// Adds `flag`, keeping the flags sorted and without repeats.
    pub fn add_flag(&mut self, flag: WordFlag) {
        if let Err(at) = self.flags.binary_search(&flag) {
            self.flags.insert(at, flag);
        }
    }
}

/// Someone who speaks in a transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct Speaker {
    /// The speaker's id, unique in its transcript.
    pub id: SpeakerId,
    /// The name shown: 1 to 80 characters without control characters, unique among the
    /// transcript's speakers ignoring case. Text a person typed or a recogniser guessed.
    pub label: String,
    /// The colour the speaker's words are marked with in the transcript panel. Absent: the
    /// panel picks one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<Color>,
}

/// A run of consecutive words, such as a sentence or a subtitle cue: from the word `first`
/// through the word `last`, both included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct Segment {
    /// The first word.
    pub first: WordId,
    /// The last word (the same word for a one-word segment).
    pub last: WordId,
}

/// The part of the source media a transcript covers: `[start, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct SourceRange {
    /// The first covered time (`>= 0`).
    pub start: Time,
    /// The end (`> start`).
    pub end: Time,
}

/// What a transcript was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, specta::Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptSource {
    /// The speech of a media asset. The asset may have been removed since.
    Media {
        /// The asset.
        media: MediaId,
        /// The index of its audio stream in the container; absent for the first audio stream.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<u32>,
        /// The part that was transcribed; absent for all of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<SourceRange>,
    },
    /// Words with no recording behind them (typed, pasted or imported from a subtitle file).
    /// Their times count from 0.
    Synthetic,
}

impl TranscriptSource {
    /// The media asset, for a transcript made from one.
    #[must_use]
    pub fn media(&self) -> Option<MediaId> {
        match self {
            TranscriptSource::Media { media, .. } => Some(*media),
            TranscriptSource::Synthetic => None,
        }
    }
}

/// How a transcript came to be.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceOrigin {
    /// Words or a subtitle file brought in (`transcript.import`).
    #[default]
    Import,
    /// Words someone typed or dictated.
    Record,
    /// A speech-to-text provider, local or cloud (WP-3D.02).
    Ai,
}

/// Where a transcript's words came from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct Provenance {
    /// How it came to be.
    pub origin: ProvenanceOrigin,
    /// The provider id (`elevenlabs.scribe`, `local.whisper`) for an `ai` origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The model, for an `ai` origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The format brought in (`srt`, `words`), for an `import` origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Fields unknown to this version.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: Extra,
}

/// The words of a recording (ADR-0061). The rules are in the module docs of `cutweave_model::transcript`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct Transcript {
    /// The transcript id (also its key in `Project::transcripts`).
    pub id: TranscriptId,
    /// A name for lists: 1 to 255 characters without control characters. Absent: the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it was made from.
    pub source: TranscriptSource,
    /// The language of the speech, as a BCP 47 tag (`en`, `pt-BR`). Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The words, in time order.
    pub words: Vec<Word>,
    /// Sentences or cues over the words. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    /// The speakers. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speakers: Vec<Speaker>,
    /// How it came to be.
    pub provenance: Provenance,
    /// The id the next new word gets: above every id the transcript has used.
    pub next_word: u32,
    /// The id the next new speaker gets: above every id the transcript has used.
    pub next_speaker: u32,
    /// Plugin data (arch §4.3).
    pub custom: Custom,
    /// Fields unknown to this version.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: Extra,
}

/// What is wrong with a transcript and where, relative to the transcript.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {msg}")]
pub struct TranscriptError {
    /// JSON Pointer from the transcript (`/words/12/start`); empty for the transcript itself.
    pub path: String,
    /// What is wrong, in the engine's own words.
    pub msg: String,
}

impl TranscriptError {
    fn at(path: impl Into<String>, msg: impl Into<String>) -> TranscriptError {
        TranscriptError {
            path: path.into(),
            msg: msg.into(),
        }
    }
}

/// Why `text` cannot be a word's text, or `None` if it can.
#[must_use]
pub fn word_text_problem(text: &str) -> Option<&'static str> {
    if text.trim().is_empty() {
        Some("a word must not be empty")
    } else if text.trim() != text {
        Some("a word must not start or end with a space")
    } else if text.chars().count() > MAX_WORD_CHARS {
        Some("a word must be at most 200 characters")
    } else if text.chars().any(char::is_control) {
        Some("a word must not contain control characters (a line break, a tab)")
    } else {
        None
    }
}

/// Why `label` cannot be a speaker's label, or `None` if it can.
#[must_use]
pub fn speaker_label_problem(label: &str) -> Option<&'static str> {
    if label.trim().is_empty() {
        Some("a speaker label must not be empty")
    } else if label.chars().count() > MAX_SPEAKER_LABEL_CHARS {
        Some("a speaker label must be at most 80 characters")
    } else if label.chars().any(char::is_control) {
        Some("a speaker label must not contain control characters")
    } else {
        None
    }
}

/// Why `name` cannot be a transcript's name, or `None` if it can.
#[must_use]
pub fn transcript_name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("a transcript name must not be empty")
    } else if name.chars().count() > MAX_TRANSCRIPT_NAME_CHARS {
        Some("a transcript name must be at most 255 characters")
    } else if name.chars().any(char::is_control) {
        Some("a transcript name must not contain control characters")
    } else {
        None
    }
}

/// Why `tag` cannot be a transcript's language, or `None` if it can: a BCP 47 shape (`en`,
/// `pt-BR`, `zh-Hant-TW`): a 2 to 3 letter language, then parts of 1 to 8 letters or digits.
#[must_use]
pub fn language_problem(tag: &str) -> Option<&'static str> {
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or_default();
    let ok = (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && parts
            .all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    if !ok || tag.len() > MAX_LANGUAGE_CHARS {
        Some("a language is a BCP 47 tag such as `en` or `pt-BR`")
    } else {
        None
    }
}

fn provenance_text_problem(text: &str) -> Option<&'static str> {
    if text.trim().is_empty() || text.chars().count() > MAX_PROVENANCE_CHARS {
        Some("a provenance field is 1 to 200 characters")
    } else if text.chars().any(char::is_control) {
        Some("a provenance field must not contain control characters")
    } else {
        None
    }
}

impl Transcript {
    /// An empty transcript with no words, no speakers and an `import` provenance.
    #[must_use]
    pub fn new(id: TranscriptId, source: TranscriptSource) -> Transcript {
        Transcript {
            id,
            name: None,
            source,
            language: None,
            words: Vec::new(),
            segments: Vec::new(),
            speakers: Vec::new(),
            provenance: Provenance::default(),
            next_word: 0,
            next_speaker: 0,
            custom: Custom::new(),
            extra: Extra::new(),
        }
    }

    /// The place of the word `id` in [`words`](Self::words).
    #[must_use]
    pub fn position(&self, id: WordId) -> Option<usize> {
        self.words.iter().position(|w| w.id == id)
    }

    /// The word `id`.
    #[must_use]
    pub fn word(&self, id: WordId) -> Option<&Word> {
        self.words.iter().find(|w| w.id == id)
    }

    /// The speaker `id`.
    #[must_use]
    pub fn speaker(&self, id: SpeakerId) -> Option<&Speaker> {
        self.speakers.iter().find(|s| s.id == id)
    }

    /// The start of the first word and the end of the last, or `None` for no words.
    #[must_use]
    pub fn extent(&self) -> Option<(Time, Time)> {
        Some((self.words.first()?.start, self.words.last()?.end))
    }

    /// The name shown: the stored one, else `None`.
    #[must_use]
    pub fn display_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The first thing wrong with the transcript, or `None` if it is valid: the rules of the
    /// [module](self). The same check backs every command and `Project::validate`.
    #[must_use]
    pub fn problem(&self) -> Option<TranscriptError> {
        self.problems(1).into_iter().next()
    }

    /// Every problem, up to `limit`.
    #[must_use]
    pub fn problems(&self, limit: usize) -> Vec<TranscriptError> {
        let mut found = Problems {
            out: Vec::new(),
            limit,
        };
        self.check_header(&mut found);
        self.check_speakers(&mut found);
        self.check_words(&mut found);
        self.check_segments(&mut found);
        found.out
    }

    fn check_header(&self, found: &mut Problems) {
        if let Some(m) = self.name.as_deref().and_then(transcript_name_problem) {
            found.add("/name", m);
        }
        if let Some(m) = self.language.as_deref().and_then(language_problem) {
            found.add("/language", m);
        }
        for (field, text) in [
            ("provider", &self.provenance.provider),
            ("model", &self.provenance.model),
            ("format", &self.provenance.format),
        ] {
            if let Some(m) = text.as_deref().and_then(provenance_text_problem) {
                found.add(format!("/provenance/{field}"), m);
            }
        }
        if let TranscriptSource::Media {
            range: Some(range), ..
        } = &self.source
            && (range.start < Time::ZERO || range.end <= range.start)
        {
            found.add(
                "/source/range",
                "the range must start at 0 or later and end after it starts",
            );
        }
    }

    fn check_speakers(&self, found: &mut Problems) {
        if self.speakers.len() > MAX_SPEAKERS {
            found.add("/speakers", "a transcript has at most 64 speakers");
        }
        let mut ids = HashSet::new();
        let mut labels = HashSet::new();
        for (i, speaker) in self.speakers.iter().enumerate() {
            let at = format!("/speakers/{i}");
            if speaker.id.0 >= self.next_speaker {
                found.add(
                    format!("{at}/id"),
                    "a speaker id must be below `next_speaker`",
                );
            }
            if !ids.insert(speaker.id) {
                found.add(format!("{at}/id"), "two speakers have the same id");
            }
            if let Some(m) = speaker_label_problem(&speaker.label) {
                found.add(format!("{at}/label"), m);
            } else if !labels.insert(fold(speaker.label.trim()).into_owned()) {
                found.add(
                    format!("{at}/label"),
                    "two speakers have the same label (ignoring case)",
                );
            }
        }
    }

    fn check_words(&self, found: &mut Problems) {
        if self.words.len() > MAX_TRANSCRIPT_WORDS {
            found.add("/words", "a transcript has at most 500,000 words");
        }
        let speakers: HashSet<SpeakerId> = self.speakers.iter().map(|s| s.id).collect();
        let mut ids = HashSet::with_capacity(self.words.len());
        let mut prev_end = Time::ZERO;
        let range = match &self.source {
            TranscriptSource::Media { range, .. } => *range,
            TranscriptSource::Synthetic => None,
        };
        for (i, word) in self.words.iter().enumerate() {
            if found.full() {
                return;
            }
            let at = format!("/words/{i}");
            if word.id.0 >= self.next_word {
                found.add(format!("{at}/id"), "a word id must be below `next_word`");
            }
            if !ids.insert(word.id) {
                found.add(format!("{at}/id"), "two words have the same id");
            }
            if let Some(m) = word_text_problem(&word.text) {
                found.add(format!("{at}/text"), m);
            }
            if word.start < Time::ZERO {
                found.add(
                    format!("{at}/start"),
                    "times must be 0 or later (flicks of the source media)",
                );
            }
            if word.end < word.start {
                found.add(format!("{at}/end"), "a word must not end before it starts");
            }
            if word.start < prev_end {
                found.add(
                    format!("{at}/start"),
                    "words must be in time order and must not overlap: this one starts before the previous one ends",
                );
            }
            prev_end = prev_end.max(word.end);
            if let Some(r) = range
                && (word.start < r.start || word.end > r.end)
            {
                found.add(
                    format!("{at}/start"),
                    "a word must lie inside the transcribed range",
                );
            }
            if let Some(conf) = word.conf
                && !(conf.is_finite() && (0.0..=1.0).contains(&conf))
            {
                found.add(format!("{at}/conf"), "conf must be a number from 0 to 1");
            }
            if let Some(speaker) = word.speaker
                && !speakers.contains(&speaker)
            {
                found.add(
                    format!("{at}/speaker"),
                    format!("speaker {speaker} is not a speaker of this transcript"),
                );
            }
            if !word.flags.windows(2).all(|p| p[0] < p[1]) {
                found.add(
                    format!("{at}/flags"),
                    "flags must be sorted and without repeats",
                );
            }
        }
    }

    fn check_segments(&self, found: &mut Problems) {
        if self.segments.len() > MAX_SEGMENTS {
            found.add("/segments", "a transcript has at most 200,000 segments");
        }
        let place: std::collections::HashMap<WordId, usize> = self
            .words
            .iter()
            .enumerate()
            .map(|(i, w)| (w.id, i))
            .collect();
        let mut next_free = 0_usize;
        for (i, seg) in self.segments.iter().enumerate() {
            if found.full() {
                return;
            }
            let at = format!("/segments/{i}");
            let (Some(&first), Some(&last)) = (place.get(&seg.first), place.get(&seg.last)) else {
                found.add(at, "a segment names a word that is not in the transcript");
                continue;
            };
            if last < first {
                found.add(at, "a segment's last word comes before its first");
            } else if first < next_free {
                found.add(at, "segments must be in order and must not overlap");
            }
            next_free = next_free.max(last + 1);
        }
    }
}

/// The problems found so far, up to a limit.
struct Problems {
    out: Vec<TranscriptError>,
    limit: usize,
}

impl Problems {
    fn add(&mut self, path: impl Into<String>, msg: impl Into<String>) {
        if !self.full() {
            self.out.push(TranscriptError::at(path, msg));
        }
    }

    fn full(&self) -> bool {
        self.out.len() >= self.limit
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn t(n: i64) -> Time {
        Time::from_flicks(n).unwrap()
    }

    fn sample() -> Transcript {
        let mut tr = Transcript::new(TranscriptId::from_u128(1), TranscriptSource::Synthetic);
        tr.words = vec![
            Word::new(WordId(0), "Hello", t(0), t(10)),
            Word::new(WordId(1), "world", t(10), t(20)),
        ];
        tr.next_word = 2;
        tr
    }

    #[test]
    fn a_plain_transcript_is_valid_and_round_trips_without_optional_fields() {
        let tr = sample();
        assert_eq!(tr.problem(), None);
        let json = serde_json::to_value(&tr).unwrap();
        assert_eq!(
            json["words"][0],
            serde_json::json!({"id": 0, "text": "Hello", "start": 0, "end": 10})
        );
        let back: Transcript = serde_json::from_value(json).unwrap();
        assert_eq!(back, tr);
    }

    #[test]
    fn overlap_disorder_and_negative_times_are_named_by_path() {
        let mut tr = sample();
        tr.words[1].start = t(5);
        let e = tr.problem().unwrap();
        assert_eq!(e.path, "/words/1/start");
        assert!(e.msg.contains("overlap"), "{e}");

        let mut tr = sample();
        tr.words[0].end = t(0);
        tr.words[0].start = t(3);
        assert_eq!(tr.problem().unwrap().path, "/words/0/end");

        let mut tr = sample();
        tr.words[0].start = t(-1);
        assert_eq!(tr.problem().unwrap().path, "/words/0/start");
    }

    #[test]
    fn touching_and_zero_length_words_are_allowed() {
        let mut tr = sample();
        tr.words[1].start = t(10);
        tr.words[1].end = t(10);
        assert_eq!(tr.problem(), None);
    }

    #[test]
    fn ids_speakers_and_segments_are_checked() {
        let mut tr = sample();
        tr.words[1].id = WordId(0);
        assert_eq!(tr.problem().unwrap().path, "/words/1/id");

        let mut tr = sample();
        tr.words[0].speaker = Some(SpeakerId(0));
        assert_eq!(tr.problem().unwrap().path, "/words/0/speaker");
        tr.speakers.push(Speaker {
            id: SpeakerId(0),
            label: "Ana".into(),
            colour: None,
        });
        tr.next_speaker = 1;
        assert_eq!(tr.problem(), None);
        tr.speakers.push(Speaker {
            id: SpeakerId(1),
            label: "ANA".into(),
            colour: None,
        });
        tr.next_speaker = 2;
        assert_eq!(tr.problem().unwrap().path, "/speakers/1/label");

        let mut tr = sample();
        tr.segments = vec![Segment {
            first: WordId(1),
            last: WordId(0),
        }];
        assert_eq!(tr.problem().unwrap().path, "/segments/0");
        tr.segments = vec![
            Segment {
                first: WordId(0),
                last: WordId(1),
            },
            Segment {
                first: WordId(1),
                last: WordId(1),
            },
        ];
        assert_eq!(tr.problem().unwrap().path, "/segments/1");
    }

    #[test]
    fn text_conf_flags_and_language_are_checked() {
        for bad in ["", " x", "x ", "a\nb", &"x".repeat(201)] {
            assert!(word_text_problem(bad).is_some(), "{bad:?}");
        }
        assert_eq!(word_text_problem("don't"), None);
        let mut tr = sample();
        tr.words[0].conf = Some(1.5);
        assert_eq!(tr.problem().unwrap().path, "/words/0/conf");
        tr.words[0].conf = Some(f64::NAN);
        assert_eq!(tr.problem().unwrap().path, "/words/0/conf");
        let mut tr = sample();
        tr.words[0].flags = vec![WordFlag::Filler, WordFlag::Estimated];
        assert_eq!(tr.problem().unwrap().path, "/words/0/flags");
        for ok in ["en", "pt-BR", "zh-Hant-TW", "yue"] {
            assert_eq!(language_problem(ok), None, "{ok}");
        }
        for bad in ["", "e", "english", "en_US", "en-", "-en"] {
            assert!(language_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn words_must_lie_in_the_transcribed_range() {
        let mut tr = sample();
        tr.source = TranscriptSource::Media {
            media: MediaId::from_u128(9),
            stream: None,
            range: Some(SourceRange {
                start: t(5),
                end: t(30),
            }),
        };
        assert_eq!(tr.problem().unwrap().path, "/words/0/start");
        tr.words.remove(0);
        tr.words[0].start = t(10);
        assert_eq!(tr.problem(), None);
    }

    #[test]
    fn add_flag_keeps_flags_sorted_without_repeats() {
        let mut w = Word::new(WordId(0), "um", t(0), t(1));
        w.add_flag(WordFlag::Filler);
        w.add_flag(WordFlag::Estimated);
        w.add_flag(WordFlag::Filler);
        assert_eq!(w.flags, [WordFlag::Estimated, WordFlag::Filler]);
    }
}
