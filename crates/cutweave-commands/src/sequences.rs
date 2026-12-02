// SPDX-License-Identifier: GPL-3.0-or-later
//! Choosing the sequence a command acts on when its `sequence` argument is absent
//! ([`one_sequence`]).
//!
//! Several commands take an optional `sequence` and fall back to the project's only one. The
//! fallback and its two errors were written out again in each of them, in slightly different
//! words. They live here once so an agent reads the same message whichever command it called,
//! and so the message can say what to do next: with more than one sequence it lists them with
//! their ids, names and whether anything is on them, and says that `sequence.delete` removes
//! one (#349). `project.new` always makes a sequence, so an agent that creates a project and
//! then the sequence it wants has two, and until it names one on every call every render and
//! export fails here; the list and the hint are what it needs to get out of that without
//! searching the catalog first.

use std::fmt::Write as _;

use cutweave_model::{Duration, EntityKind, Project, Sequence, SequenceId};

use crate::{CmdError, QuotedText};

/// How many sequences [`one_sequence`]'s message names before it stops counting them out.
pub const MAX_LISTED_SEQUENCES: usize = 8;

/// The sequence named by `id`, or the project's only one.
///
/// `path` is the JSON Pointer of the caller's `sequence` argument and `verb` what the command
/// does with the sequence ("export", "take a frame of"), which both messages use.
///
/// # Errors
/// `NotFound` for a sequence the project does not have; `Invalid` at `path` when the project
/// has no sequence, or when it has several and `id` is `None` (then the message lists them, see
/// [the module docs](self)).
pub fn one_sequence<'a>(
    doc: &'a Project,
    id: Option<SequenceId>,
    path: &str,
    verb: &str,
) -> Result<(SequenceId, &'a Sequence), CmdError> {
    if let Some(id) = id {
        return doc
            .sequences
            .get(&id)
            .map(|seq| (id, seq))
            .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, id));
    }
    let mut all = doc.sequences.iter();
    match (all.next(), all.next()) {
        (Some((id, seq)), None) => Ok((*id, seq)),
        (None, _) => Err(CmdError::invalid(
            path,
            format!("the project has no sequence to {verb}"),
        )),
        (Some(_), Some(_)) => Err(several(doc, path, verb)),
    }
}

/// The refusal for a project with more than one sequence: which ones there are, and the two ways
/// out (name one, or delete the one that is not wanted).
///
/// The ids and the counts are in the message, because they are the engine's own and are what a
/// caller acts on. **The sequences' names are not**: a name is a person's words, and a command
/// error carries no wrapper, so a name in the message would reach an agent as though the engine
/// had said it (#347, ADR-0028). They go in `quoted` instead, in the same order as the ids, where
/// the MCP layer labels them.
fn several(doc: &Project, path: &str, verb: &str) -> CmdError {
    let total = doc.sequences.len();
    let mut msg =
        format!("the project has {total} sequences; name the one to {verb} in `sequence`: ");
    let mut names = Vec::new();
    for (i, (id, seq)) in doc.sequences.iter().take(MAX_LISTED_SEQUENCES).enumerate() {
        if i > 0 {
            msg.push_str(", ");
        }
        let empty = if seq.duration() == Duration::ZERO {
            ", nothing on it"
        } else {
            ""
        };
        // error-text: allow an engine-minted sequence id
        let _ = write!(msg, "{id}{empty}");
        names.push(QuotedText::name(seq.name.clone()));
    }
    let rest = total.saturating_sub(MAX_LISTED_SEQUENCES);
    if rest > 0 {
        let _ = write!(msg, " and {rest} more (project.info lists them all)");
    }
    msg.push_str(
        ". project.new makes a sequence of its own, so a project you added one to has two; \
         sequence.delete removes the one you do not want. The names are in `quoted`, in the \
         order of the ids.",
    );
    names
        .into_iter()
        .fold(CmdError::invalid(path, msg), CmdError::quoting)
}

#[cfg(test)]
mod tests {
    use cutweave_model::{Clip, ItemId, MediaId, SequenceFormat, Time, Track, TrackId, TrackKind};

    use super::*;

    fn seq(n: u128, name: &str) -> Sequence {
        Sequence::new(SequenceId::from_u128(n), name, SequenceFormat::default())
    }

    /// `seq` with one clip on a video track, so it is not empty.
    fn with_a_clip(mut sequence: Sequence) -> Sequence {
        let mut track = Track::new(TrackId::from_u128(100), TrackKind::Video, "V1");
        track.items.insert(
            Clip::new(
                ItemId::from_u128(101),
                MediaId::from_u128(102),
                Time::ZERO,
                Duration::from_flicks(1_000_000).unwrap(),
            )
            .into(),
        );
        sequence.insert_track(0, track);
        sequence
    }

    fn doc_with(sequences: impl IntoIterator<Item = Sequence>) -> Project {
        let mut doc = Project::new("Test");
        for s in sequences {
            doc.sequences.insert(s.id, s);
        }
        doc
    }

    #[test]
    fn the_only_sequence_needs_no_name() {
        let doc = doc_with([seq(1, "Sequence 1")]);
        let (id, _) = one_sequence(&doc, None, "/sequence", "export").unwrap();
        assert_eq!(id, SequenceId::from_u128(1));
    }

    #[test]
    fn a_named_sequence_is_taken_as_it_is() {
        let doc = doc_with([seq(1, "Sequence 1"), seq(2, "Short")]);
        let id = SequenceId::from_u128(2);
        assert_eq!(
            one_sequence(&doc, Some(id), "/sequence", "export")
                .unwrap()
                .0,
            id
        );
        let missing = SequenceId::from_u128(9);
        assert!(matches!(
            one_sequence(&doc, Some(missing), "/sequence", "export"),
            Err(CmdError::NotFound { .. })
        ));
    }

    #[test]
    fn an_empty_project_says_so() {
        let doc = Project::new("Test");
        let err = one_sequence(&doc, None, "/sequence", "export").unwrap_err();
        // `message()` is the Display form, so it carries the pointer prefix the agent reads
        // alongside the sentence. Asserting the whole string keeps both halves honest.
        assert_eq!(
            err.message(),
            "invalid value at `/sequence`: the project has no sequence to export"
        );
    }

    /// The refusal an agent reads after `project.new` and one `sequence.create` (#349): both
    /// sequences by id, which one has nothing on it, and that `sequence.delete` removes it. The
    /// names are a person's words, so they are in `quoted` and **not** in the message (#347).
    #[test]
    fn several_sequences_are_listed_with_the_way_out() {
        let doc = doc_with([seq(1, "Sequence 1"), with_a_clip(seq(2, "Short"))]);
        let err = one_sequence(&doc, None, "/target/sequence", "take a frame of").unwrap_err();
        let msg = err.message();
        assert!(msg.contains("the project has 2 sequences"), "{msg}");
        assert!(
            msg.contains("name the one to take a frame of in `sequence`"),
            "{msg}"
        );
        assert!(msg.contains("nothing on it"), "{msg}");
        assert!(
            msg.contains("sequence.delete removes the one you do not want"),
            "{msg}"
        );
        assert!(msg.contains(&SequenceId::from_u128(1).to_string()), "{msg}");
        assert!(msg.contains(&SequenceId::from_u128(2).to_string()), "{msg}");

        // The names reach the caller labelled, in the order of the ids, and never in the prose.
        assert!(
            !msg.contains("Sequence 1"),
            "a name is in the message: {msg}"
        );
        assert!(!msg.contains("Short"), "a name is in the message: {msg}");
        let CmdError::Invalid { quoted, .. } = &err else {
            panic!("an Invalid was expected: {err}")
        };
        let names: Vec<&str> = quoted.iter().map(|q| q.text.as_str()).collect();
        assert_eq!(names, ["Sequence 1", "Short"], "{quoted:?}");
    }

    #[test]
    fn a_long_list_is_cut_short() {
        let doc = doc_with((1..=12).map(|n| seq(n, &format!("Seq {n}"))));
        let err = one_sequence(&doc, None, "/sequence", "export").unwrap_err();
        let msg = err.message();
        assert!(msg.contains("the project has 12 sequences"), "{msg}");
        assert!(
            msg.contains("and 4 more (project.info lists them all)"),
            "{msg}"
        );
    }
}
