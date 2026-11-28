// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.02b (ADR-0034): the mix fields of the format, `Track.pan`, a keyframed `Track.gain`
//! (sequence-time keys) and `Sequence.mix`, are optional and join the current schema version.
//! A document without them reads with the defaults and saves byte-identical; one with them
//! round-trips; a build from before them keeps `pan` and `mix` in `extra` through open and save
//! (a keyframed gain is the one shape it cannot read); the numbers are validated.

#![allow(clippy::unwrap_used, clippy::float_cmp)]

use std::collections::BTreeMap;

use cutweave_model::{
    Animatable, CURRENT_SCHEMA_VERSION, FrameRate, Interp, Invariant, Keyframe, Keyframes,
    LimiterSettings, MixSettings, OpenOutcome, Project, SampleRate, Sequence, SequenceFormat,
    SequenceId, Time, Track, TrackId, TrackKind, open_str, to_document_string,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SEQ: SequenceId = SequenceId::from_u128(1);
const A1: TrackId = TrackId::from_u128(2);

fn project() -> Project {
    let mut doc = Project::new("Mix");
    let format = SequenceFormat::new(1920, 1080, FrameRate::FPS_30, SampleRate::HZ_48_000);
    let mut seq = Sequence::new(SEQ, "Main", format);
    seq.insert_track(0, Track::new(A1, TrackKind::Audio, "A1"));
    doc.sequences.insert(SEQ, seq);
    doc
}

fn edit(doc: &mut Project, f: impl FnOnce(&mut Sequence)) {
    f(doc.sequences.get_mut(&SEQ).unwrap());
}

fn keys() -> Animatable<f64> {
    Animatable::Keyframes(
        Keyframes::new(vec![
            Keyframe::new(Time::from_flicks(705_600_000).unwrap(), 0.0, Interp::Linear),
            Keyframe::new(
                Time::from_flicks(1_411_200_000).unwrap(),
                -12.0,
                Interp::Hold,
            ),
        ])
        .unwrap(),
    )
}

fn editable(text: &str) -> Project {
    match open_str(text).unwrap() {
        OpenOutcome::Editable { project, report } => {
            assert!(report.steps.is_empty(), "no migration ran");
            project
        }
        OpenOutcome::ReadOnly { reason, .. } => panic!("read-only: {reason}"),
    }
}

#[test]
fn a_document_without_the_fields_reads_the_defaults_and_saves_the_same_bytes() {
    let doc = project();
    let text = to_document_string(&doc).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    let seq = &value["sequences"][SEQ.to_string()];
    let track = &seq["tracks"][A1.to_string()];
    assert!(seq.get("mix").is_none(), "{seq}");
    assert!(track.get("pan").is_none(), "{track}");
    assert_eq!(track["gain"], json!(0.0), "a static gain is a bare number");
    let read = editable(&text);
    let s = &read.sequences[&SEQ];
    assert_eq!(s.mix, None);
    assert_eq!(*s.mix(), MixSettings::default());
    assert!(s.mix().limiter.enabled);
    assert_eq!(s.mix().limiter.ceiling_dbtp, -1.0);
    assert_eq!(s.tracks[&A1].pan, 0.0);
    assert_eq!(s.tracks[&A1].gain, Animatable::Static(0.0));
    assert_eq!(to_document_string(&read).unwrap(), text, "byte-identical");
    // A centred pan and a default mix written out by a command stay out of the file too.
    let mut same = read.clone();
    edit(&mut same, |s| {
        s.track_mut(&A1).unwrap().pan = 0.0;
        s.mix = None;
    });
    assert_eq!(to_document_string(&same).unwrap(), text);
}

#[test]
fn the_fields_round_trip() {
    let mut doc = project();
    edit(&mut doc, |s| {
        let t = s.track_mut(&A1).unwrap();
        t.pan = -0.5;
        t.gain = keys();
        s.mix = Some(MixSettings {
            master_gain_db: -3.0,
            limiter: LimiterSettings {
                enabled: false,
                ceiling_dbtp: -2.0,
                ..LimiterSettings::default()
            },
            ..MixSettings::default()
        });
    });
    assert_eq!(doc.violations(), vec![]);
    let text = to_document_string(&doc).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    let seq = &value["sequences"][SEQ.to_string()];
    assert_eq!(
        seq["mix"],
        json!({"master_gain_db": -3.0, "limiter": {"enabled": false, "ceiling_dbtp": -2.0}})
    );
    let track = &seq["tracks"][A1.to_string()];
    assert_eq!(track["pan"], json!(-0.5));
    assert_eq!(
        track["gain"],
        json!({"keyframes": [
            {"t": 705_600_000, "value": 0.0, "interp": {"kind": "linear"}},
            {"t": 1_411_200_000, "value": -12.0, "interp": {"kind": "hold"}}
        ]})
    );
    let read = editable(&text);
    assert_eq!(read, doc);
    assert_eq!(to_document_string(&read).unwrap(), text);
    // A partial `mix` (a newer build may write fewer fields) reads with the defaults.
    let partial: MixSettings = serde_json::from_value(json!({"master_gain_db": -1.5})).unwrap();
    assert_eq!(partial.limiter, LimiterSettings::default());
}

/// A track as a build from before ADR-0034 reads it: a numeric gain, everything else it does
/// not know in `extra`.
#[derive(Serialize, Deserialize)]
struct OldTrack {
    id: Value,
    kind: Value,
    name: Value,
    items: Value,
    muted: Value,
    hidden: Value,
    locked: Value,
    solo: Value,
    magnetic: Value,
    height: Value,
    gain: f64,
    custom: Value,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// A sequence as that build reads it.
#[derive(Serialize, Deserialize)]
struct OldSequence {
    id: Value,
    name: Value,
    format: Value,
    tracks: BTreeMap<String, OldTrack>,
    track_order: Value,
    markers: Value,
    in_out: Value,
    custom: Value,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// The project as that build reads it.
#[derive(Serialize, Deserialize)]
struct OldProject {
    sequences: BTreeMap<String, OldSequence>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[test]
fn an_older_build_keeps_pan_and_mix_in_extra_through_open_and_save() {
    let mut doc = project();
    edit(&mut doc, |s| {
        let t = s.track_mut(&A1).unwrap();
        t.pan = 0.25;
        t.gain = Animatable::Static(-4.5);
        s.mix = Some(MixSettings {
            master_gain_db: -6.0,
            ..MixSettings::default()
        });
    });
    let text = to_document_string(&doc).unwrap();
    let old: OldProject = serde_json::from_str(&text).unwrap();
    let seq = &old.sequences[&SEQ.to_string()];
    assert!(seq.extra.contains_key("mix"), "`mix` lands in extra");
    let track = &seq.tracks[&A1.to_string()];
    assert!(track.extra.contains_key("pan"), "`pan` lands in extra");
    assert_eq!(
        track.gain, -4.5,
        "a static gain reads as the number it always was"
    );
    let saved = serde_json::to_string_pretty(&old).unwrap();
    assert_eq!(editable(&saved), doc, "nothing was lost");
    // A keyframed gain is the one shape such a build cannot read (it joins the current
    // version, ADR-0034).
    edit(&mut doc, |s| s.track_mut(&A1).unwrap().gain = keys());
    let text = to_document_string(&doc).unwrap();
    assert!(serde_json::from_str::<OldProject>(&text).is_err());
    let version: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        cutweave_model::schema_version_of(&version).unwrap(),
        CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn the_numbers_are_validated() {
    let invalid = |f: &dyn Fn(&mut Sequence)| -> Vec<String> {
        let mut doc = project();
        edit(&mut doc, |s| f(s));
        doc.violations()
            .into_iter()
            .filter_map(|v| match v {
                Invariant::InvalidValue { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    };
    let track = format!("/sequences/{SEQ}/tracks/{A1}");
    assert_eq!(
        invalid(&|s| s.track_mut(&A1).unwrap().pan = 1.5),
        [format!("{track}/pan")]
    );
    assert_eq!(
        invalid(&|s| {
            s.track_mut(&A1).unwrap().gain = Animatable::Keyframes(
                Keyframes::new(vec![Keyframe::new(Time::ZERO, 60.0, Interp::Linear)]).unwrap(),
            );
        }),
        [format!("{track}/gain")]
    );
    // A static gain only has to be finite, as before keys were allowed.
    assert_eq!(
        invalid(&|s| s.track_mut(&A1).unwrap().gain = Animatable::Static(-200.0)),
        Vec::<String>::new()
    );
    let seq = format!("/sequences/{SEQ}");
    assert_eq!(
        invalid(&|s| {
            s.mix = Some(MixSettings {
                master_gain_db: 30.0,
                ..MixSettings::default()
            });
        }),
        [format!("{seq}/mix/master_gain_db")]
    );
    assert_eq!(
        invalid(&|s| {
            s.mix = Some(MixSettings {
                limiter: LimiterSettings {
                    ceiling_dbtp: 1.0,
                    ..LimiterSettings::default()
                },
                ..MixSettings::default()
            });
        }),
        [format!("{seq}/mix/limiter/ceiling_dbtp")]
    );
}
