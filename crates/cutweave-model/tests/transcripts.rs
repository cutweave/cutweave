// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3D.01 (ADR-0061) acceptance for the model: the invariants of a transcript hold for every
//! list of words built the way commands build them, and `Project::validate` (which the engine
//! runs when a document opens, ADR-0058) names every way a document can break them.

#![allow(clippy::unwrap_used)]

use cutweave_model::{
    IdGen, Invariant, MediaId, Project, SeededGen, Time, Transcript, TranscriptId,
    TranscriptSource, Word, WordId,
};
use proptest::prelude::*;

fn at(ms: i64) -> Time {
    Time::from_flicks(ms * 705_600).unwrap()
}

/// Words of `lengths_and_gaps` (milliseconds): each starts `gap` after the previous ends.
fn words(ids: &mut SeededGen, spec: &[(i64, i64)]) -> Vec<Word> {
    let mut at_ms = 0;
    spec.iter()
        .enumerate()
        .map(|(i, (len, gap))| {
            let start = at_ms + gap;
            at_ms = start + len;
            Word::new(ids.mint::<WordId>(), format!("w{i}"), at(start), at(at_ms))
        })
        .collect()
}

fn transcript(ids: &mut SeededGen, spec: &[(i64, i64)]) -> Transcript {
    let mut t = Transcript::new(ids.mint::<TranscriptId>(), TranscriptSource::Synthetic);
    t.words = words(ids, spec);
    t
}

proptest! {
    /// Words laid out one after another (gaps and zero lengths allowed) are valid; moving any
    /// word's start before the end of the one before it, or its end before its start, is not.
    #[test]
    fn monotonic_words_are_valid_and_a_break_is_found(
        spec in prop::collection::vec((0_i64..2000, 0_i64..500), 1..60),
        victim in any::<prop::sample::Index>(),
    ) {
        let mut ids = SeededGen::new(1);
        let mut t = transcript(&mut ids, &spec);
        prop_assert_eq!(t.problem(), None);

        let i = victim.index(t.words.len());
        if i > 0 && t.words[i - 1].end > Time::ZERO {
            let broken = t.words[i - 1].end;
            let before = t.words[i].clone();
            // Starts one flick before the previous word ends (never later than its own end).
            t.words[i].start = Time::from_flicks(broken.flicks() - 1).unwrap();
            if t.words[i].end < t.words[i].start {
                t.words[i].end = t.words[i].start;
            }
            let error = t.problem().expect("an overlap is a problem");
            prop_assert_eq!(error.path, format!("/words/{i}/start"));
            t.words[i] = before;
            prop_assert_eq!(t.problem(), None);
        }
        t.words[i].end = Time::from_flicks(t.words[i].start.flicks() - 1).unwrap();
        prop_assert!(t.problem().is_some());
    }
}

fn project_with(transcripts: Vec<Transcript>) -> Project {
    let mut project = Project::new("Words");
    for t in transcripts {
        project.transcripts.insert(t.id, t);
    }
    project
}

#[test]
fn a_valid_project_with_transcripts_validates_and_round_trips() {
    let mut ids = SeededGen::new(2);
    let a = transcript(&mut ids, &[(500, 0), (400, 100)]);
    let b = transcript(&mut ids, &[(300, 0)]);
    let project = project_with(vec![a, b]);
    assert_eq!(project.violations(), vec![]);
    let json = serde_json::to_value(&project).unwrap();
    assert_eq!(json["transcripts"].as_object().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<Project>(json).unwrap(), project);
    assert!(
        serde_json::to_value(Project::new("Empty"))
            .unwrap()
            .get("transcripts")
            .is_none(),
        "no transcripts, no key"
    );
}

#[test]
fn a_word_id_names_one_word_in_the_whole_project() {
    let mut ids = SeededGen::new(3);
    let a = transcript(&mut ids, &[(500, 0)]);
    let mut b = transcript(&mut ids, &[(300, 0)]);
    b.words[0].id = a.words[0].id;
    let project = project_with(vec![a, b.clone()]);
    let violations = project.violations();
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        matches!(&violations[0], Invariant::InvalidValue { path, reason }
            if path == &format!("/transcripts/{}/words/0/id", b.id)
                && reason.contains("another transcript")),
        "{violations:?}"
    );
}

#[test]
fn a_key_that_is_not_the_id_and_too_many_problems_are_reported() {
    let mut ids = SeededGen::new(4);
    let mut t = transcript(&mut ids, &[(10, 0); 100]);
    // Every word starts at 0: 99 overlaps, of which a document reports a bounded number.
    for w in &mut t.words {
        w.start = Time::ZERO;
        w.end = at(10);
    }
    let mut project = project_with(vec![t.clone()]);
    let violations = project.violations();
    assert_eq!(violations.len(), 16, "{violations:?}");

    project.transcripts.clear();
    project
        .transcripts
        .insert(TranscriptId::from_u128(99), Transcript::new(t.id, t.source));
    assert!(matches!(
        project.violations()[0],
        Invariant::KeyMismatch { .. }
    ));
}

#[test]
fn a_source_medium_that_is_gone_is_allowed() {
    let mut ids = SeededGen::new(5);
    let mut t = transcript(&mut ids, &[(500, 0)]);
    t.source = TranscriptSource::Media {
        media: MediaId::from_u128(7),
        stream: None,
        range: None,
    };
    assert_eq!(project_with(vec![t]).violations(), vec![]);
}
