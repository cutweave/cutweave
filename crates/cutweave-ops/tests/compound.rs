// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2B.04: compound clips through the registry: `compound.create`, `compound.break_apart`,
//! `sequence.insert_as_compound`, `view.enter_compound` and the `sequence.references` query,
//! plus what placing a compound asset does in `timeline.insert` and
//! `sequence.create_from_media`.
//!
//! `H::run` asserts the undo/redo identity and `Project::validate` after every success and that
//! a failure changes nothing, so every call here also covers "undo restores exactly" and "no
//! command ever leaves a cycle in the document".

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{H, P, assert_invalid, id, secs};
use cutweave_commands::{CmdError, InvalidReason};
use cutweave_model::{
    Duration, Item, ItemId, MAX_COMPOUND_DEPTH, MediaId, Project, SequenceId, Time, TrackId,
};
use serde_json::{Value, json};

/// Asserts the refusal is an `Invalid` without a reason.
#[track_caller]
fn assert_reason_absent(r: Result<Value, CmdError>) {
    match r {
        Err(CmdError::Invalid { reason, limit, .. }) => assert_eq!((reason, limit), (None, None)),
        other => panic!("expected Invalid, got {other:?}"),
    }
}

/// Asserts the refusal carries `reason` (ADR-0052) and the number it names, if any.
#[track_caller]
fn assert_reason(r: Result<Value, CmdError>, want: &str, want_limit: Option<usize>) {
    match r {
        Err(CmdError::Invalid { reason, limit, .. }) => {
            assert_eq!(reason, InvalidReason::from_name(want), "{want}");
            assert!(reason.is_some(), "`{want}` is not a known reason");
            assert_eq!(limit.map(|n| n as usize), want_limit, "{want}");
        }
        other => panic!("expected Invalid, got {other:?}"),
    }
}

/// A project with two video clips (each with its linked sound) on `V1`/`A1`, back to back.
fn two_clips(h: &mut H, p: &P) -> (MediaId, Vec<ItemId>) {
    let media = h.add_video("/media/a.mp4", 60, true);
    let mut items = Vec::new();
    for at in [0, 4] {
        let out = h.ok(
            "timeline.insert",
            json!({
                "sequence": p.sequence, "track": p.video, "media": media,
                "at": secs(at), "duration": secs(4), "mode": "overwrite"
            }),
        );
        for clip in out["clips"].as_array().unwrap() {
            items.push(id::<ItemId>(clip));
        }
    }
    (media, items)
}

/// Every clip of `sequence` as `(media, start, duration, source_in)`, sorted: structural
/// equality that ignores IDs.
fn shape(doc: &Project, sequence: SequenceId) -> Vec<(MediaId, i64, i64, i64)> {
    let mut v: Vec<(MediaId, i64, i64, i64)> = doc.sequences[&sequence]
        .tracks
        .values()
        .flat_map(|t| t.items.iter().filter_map(Item::as_clip))
        .map(|c| {
            (
                c.media,
                c.start.flicks(),
                c.duration.flicks(),
                c.source_in.flicks(),
            )
        })
        .collect();
    v.sort_unstable();
    v
}

fn items_of(out: &Value, key: &str) -> Vec<ItemId> {
    out[key]
        .as_array()
        .unwrap()
        .iter()
        .map(id::<ItemId>)
        .collect()
}

// ----- compound.create -----------------------------------------------------------------------

#[test]
fn create_replaces_the_selection_with_one_linked_pair() {
    let (mut h, p) = H::project();
    let (media, items) = two_clips(&mut h, &p);
    let before = shape(&h.doc(), p.sequence);
    let out = h.ok("compound.create", json!({"items": items, "name": "Pack"}));
    let doc = h.doc();
    let inner: SequenceId = id(&out["sequence"]);
    let asset: MediaId = id(&out["media"]);
    let clips = items_of(&out, "clips");

    // The outer timeline holds one compound clip with its linked sound, over the whole span.
    assert_eq!(clips.len(), 2);
    let outer = shape(&doc, p.sequence);
    assert_eq!(
        outer,
        vec![
            (asset, 0, secs(8).flicks(), 0),
            (asset, 0, secs(8).flicks(), 0)
        ]
    );
    assert!(out["linked_group"].is_string());
    assert_eq!(doc.media[&asset].sequence, Some(inner));

    // The inner sequence holds exactly what was selected, at the same relative positions, on
    // tracks named like the ones it came from.
    assert_eq!(shape(&doc, inner), before);
    assert_eq!(doc.sequences[&inner].name, "Pack");
    let names: Vec<&str> = doc.sequences[&inner]
        .tracks_in_order()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["V1", "A1"]);
    assert_eq!(
        doc.sequences[&inner].duration(),
        Duration::from_secs(8).unwrap()
    );
    // Nothing of the original media was lost: the inner clips still play it.
    assert!(shape(&doc, inner).iter().all(|c| c.0 == media));
}

#[test]
fn create_keeps_the_relative_layout_of_a_gap() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, false);
    let mut items = Vec::new();
    for at in [2, 10] {
        let out = h.ok(
            "timeline.insert",
            json!({
                "sequence": p.sequence, "track": p.video, "media": media,
                "at": secs(at), "duration": secs(3), "mode": "overwrite"
            }),
        );
        items.push(id::<ItemId>(&out["clips"][0]));
    }
    let out = h.ok("compound.create", json!({"items": items}));
    let doc = h.doc();
    let inner: SequenceId = id(&out["sequence"]);
    // The earliest item moves to zero and the gap between the two is kept.
    let starts: Vec<i64> = shape(&doc, inner).iter().map(|c| c.1).collect();
    assert_eq!(starts, vec![0, secs(8).flicks()]);
    // The compound clip starts where the earliest item did and covers the whole span.
    assert_eq!(id::<Time>(&out["at"]), secs(2));
    assert_eq!(
        id::<Duration>(&out["duration"]),
        Duration::from_secs(11).unwrap()
    );
}

#[test]
fn create_takes_a_linked_partner_along() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    // Only the picture of the first clip is named; its sound must come along, or the link
    // would be split between two timelines.
    let out = h.ok("compound.create", json!({"items": [items[0]]}));
    assert_eq!(id::<u32>(&out["moved_items"]), 2);
    let doc = h.doc();
    let inner: SequenceId = id(&out["sequence"]);
    assert_eq!(shape(&doc, inner).len(), 2);
}

#[test]
fn an_unselected_item_inside_the_span_is_refused() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, false);
    let mut items = Vec::new();
    for at in [0, 4, 8] {
        let out = h.ok(
            "timeline.insert",
            json!({
                "sequence": p.sequence, "track": p.video, "media": media,
                "at": secs(at), "duration": secs(4), "mode": "overwrite"
            }),
        );
        items.push(id::<ItemId>(&out["clips"][0]));
    }
    // The middle clip is inside the span of the two ends but is not selected.
    let r = h.run("compound.create", json!({"items": [items[0], items[2]]}));
    assert_reason(r, "compound.selection_gap", None);
}

#[test]
fn items_from_two_sequences_are_refused() {
    let (mut h, p) = H::project();
    let (media, items) = two_clips(&mut h, &p);
    let other = h.ok("sequence.create", json!({"name": "Other"}));
    let out = h.ok(
        "timeline.insert",
        json!({
            "sequence": id::<SequenceId>(&other["sequence"]),
            "track": id::<TrackId>(&other["video_track"]),
            "media": media, "at": secs(0), "duration": secs(2)
        }),
    );
    let far = id::<ItemId>(&out["clips"][0]);
    assert_invalid(
        h.run("compound.create", json!({"items": [items[0], far]})),
        "/items/1",
    );
}

#[test]
fn the_compound_clip_fills_the_hole_on_the_magnetic_track() {
    let (mut h, p) = H::project();
    h.ok(
        "track.set_magnetic",
        json!({"track": p.video, "magnetic": true}),
    );
    let overlay = h.ok(
        "track.add",
        json!({"sequence": p.sequence, "kind": "video"}),
    );
    let v2 = id::<TrackId>(&overlay["track"]);
    let media = h.add_video("/media/a.mp4", 60, false);
    let main = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": media,
               "at": secs(0), "duration": secs(6)}),
    );
    let over = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": v2, "media": media,
               "at": secs(0), "duration": secs(6), "mode": "overwrite"}),
    );
    // The selection touches the magnetic main track and an overlay above it. The compound clip
    // has to land on the magnetic track, or it would be left with a gap from zero.
    let out = h.ok(
        "compound.create",
        json!({"items": [id::<ItemId>(&main["clips"][0]), id::<ItemId>(&over["clips"][0])]}),
    );
    let doc = h.doc();
    let clip = items_of(&out, "clips")[0];
    assert_eq!(
        doc.sequences[&p.sequence].find_item(&clip).unwrap().0.id,
        p.video
    );
}

// ----- compound.break_apart ------------------------------------------------------------------

#[test]
fn create_then_break_apart_restores_the_items() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let before = shape(&h.doc(), p.sequence);
    let sequences = h.doc().sequences.len();

    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    let inner: SequenceId = id(&created["sequence"]);
    let asset: MediaId = id(&created["media"]);

    let out = h.ok("compound.break_apart", json!({"item": clip}));
    let doc = h.doc();
    // The same clips are back, structurally, on the same timeline.
    assert_eq!(shape(&doc, p.sequence), before);
    // And the project is as it was: the inner sequence and its asset went with the clip.
    assert_eq!(
        id::<Option<SequenceId>>(&out["removed_sequence"]),
        Some(inner)
    );
    assert_eq!(id::<Option<MediaId>>(&out["removed_media"]), Some(asset));
    assert_eq!(doc.sequences.len(), sequences);
    assert!(!doc.media.contains_key(&asset));
    assert_eq!(out["created_tracks"].as_array().unwrap().len(), 0);
}

#[test]
fn break_apart_refuses_a_trimmed_or_retimed_compound() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    // Half as long as the sequence it plays: breaking it apart would mean flattening what it
    // shows, not putting back what it holds.
    h.ok(
        "clip.trim",
        json!({"item": clip, "edge": "end", "to": secs(4)}),
    );
    assert_reason(
        h.run("compound.break_apart", json!({"item": clip})),
        "compound.trimmed_end",
        None,
    );
}

#[test]
fn break_apart_names_a_clip_that_starts_part_way_in() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    h.ok(
        "clip.trim",
        json!({"item": clip, "edge": "start", "to": secs(2)}),
    );
    assert_reason(
        h.run("compound.break_apart", json!({"item": clip})),
        "compound.trimmed_start",
        None,
    );
}

/// A compound clip with `change` applied to it behind the commands' back, so that break apart
/// meets exactly one thing it refuses (the commands that make a clip retimed also change its
/// length, which breaks apart names first).
fn broken_apart_after(change: impl FnOnce(&mut cutweave_model::Clip)) -> Result<Value, CmdError> {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    let track = common::track_of(&h, clip);
    let mut doc = h.doc();
    doc.sequences
        .get_mut(&p.sequence)
        .unwrap()
        .track_mut(&track)
        .unwrap()
        .items
        .update(&clip, |item| change(item.as_clip_mut().unwrap()))
        .unwrap();
    h.replace_doc(doc);
    h.run("compound.break_apart", json!({"item": clip}))
}

#[test]
fn break_apart_names_a_retimed_reversed_or_frozen_clip() {
    assert_reason(
        broken_apart_after(|c| c.speed = cutweave_model::Speed::new(2, 1).unwrap()),
        "compound.speed",
        None,
    );
    assert_reason(
        broken_apart_after(|c| c.reverse = true),
        "compound.reversed",
        None,
    );
    assert_reason(
        broken_apart_after(|c| {
            c.freeze = Some(cutweave_model::Freeze {
                at_source: Time::ZERO,
            });
        }),
        "compound.frozen",
        None,
    );
}

#[test]
fn break_apart_names_a_sequence_with_no_track_to_go_back_to() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    // The picture clip's linked partner is on the audio track; with no video track left in the
    // outer sequence the inner video has nowhere to go.
    let partner = h
        .doc()
        .sequences
        .get(&p.sequence)
        .unwrap()
        .tracks
        .values()
        .flat_map(|t| t.items.iter().filter_map(Item::as_clip))
        .find(|c| c.id != clip && h.doc().compound_target(c.media).is_some())
        .map(|c| c.id)
        .expect("the linked sound clip");
    let video_track = common::track_of(&h, clip);
    h.ok("track.remove", json!({"track": video_track}));
    assert_reason(
        h.run("compound.break_apart", json!({"item": partner})),
        "compound.no_room",
        None,
    );
}

#[test]
fn create_names_a_selection_no_track_can_hold() {
    // Items that cannot be packed: a title sits on a text track.
    let (mut h, _) = H::project();
    let title = h.ok("text.add", json!({"text": "Hello"}));
    assert_reason(
        h.run(
            "compound.create",
            json!({"items": [common::item_id(&title["item"])]}),
        ),
        "compound.no_track",
        None,
    );
    // `compound.no_length` has no test: it guards a selection whose span is zero, and the
    // model refuses a document with a zero-length item ("duration must be positive"), so no
    // reachable document can make the command meet one.
}

#[test]
fn break_apart_refuses_an_ordinary_clip() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    // An ordinary clip is not one of the compound refusals: no reason, only the message.
    assert_reason_absent(h.run("compound.break_apart", json!({"item": items[0]})));
}

#[test]
fn break_apart_makes_room_above_when_the_track_is_busy() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, false);
    let first = h.ok(
        "timeline.insert",
        json!({
            "sequence": p.sequence, "track": p.video, "media": media,
            "at": secs(0), "duration": secs(4), "mode": "overwrite"
        }),
    );
    let packed = h.ok(
        "compound.create",
        json!({"items": [id::<ItemId>(&first["clips"][0])]}),
    );
    let clip = items_of(&packed, "clips")[0];
    // Something else now sits where the inner item would land.
    h.ok(
        "timeline.insert",
        json!({
            "sequence": p.sequence, "track": p.video, "media": media,
            "at": secs(10), "duration": secs(2), "mode": "overwrite"
        }),
    );
    h.ok(
        "item.move",
        json!({"item": clip, "start": secs(10), "mode": "new_track"}),
    );
    let out = h.ok("compound.break_apart", json!({"item": clip}));
    // The inner item came back, wherever it had to go, and the document stayed valid (the
    // harness checks that for every call).
    assert_eq!(out["items"].as_array().unwrap().len(), 1);
}

#[test]
fn break_apart_makes_the_new_track_of_the_right_kind() {
    let (mut h, p) = H::project();
    let sound = h.add_audio("/media/s.wav", 60);
    let second = h.ok(
        "track.add",
        json!({"sequence": p.sequence, "kind": "audio"}),
    );
    let a2 = id::<TrackId>(&second["track"]);
    let mut items = Vec::new();
    for track in [p.audio, a2] {
        let out = h.ok(
            "timeline.insert",
            json!({"sequence": p.sequence, "track": track, "media": sound,
                   "at": secs(0), "duration": secs(3)}),
        );
        items.push(id::<ItemId>(&out["clips"][0]));
    }
    // The inner sequence gets two audio tracks …
    let created = h.ok("compound.create", json!({"items": items}));
    let inner: SequenceId = id(&created["sequence"]);
    assert_eq!(h.doc().sequences[&inner].tracks.len(), 2);
    // … but the outer one is left with a single audio track to put them back on.
    h.ok("track.remove", json!({"track": a2}));
    let out = h.ok(
        "compound.break_apart",
        json!({"item": items_of(&created, "clips")[0]}),
    );
    let doc = h.doc();
    let new_tracks = items_of_tracks(&out);
    assert_eq!(new_tracks.len(), 1);
    // The track that was made is an audio track, not a copy of whatever the clip sat on.
    assert_eq!(
        doc.sequences[&p.sequence].tracks[&new_tracks[0]].kind,
        cutweave_model::TrackKind::Audio
    );
}

fn items_of_tracks(out: &Value) -> Vec<TrackId> {
    out["created_tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(id::<TrackId>)
        .collect()
}

// ----- cycles and depth ----------------------------------------------------------------------

#[test]
fn a_sequence_cannot_be_dropped_into_itself() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, false);
    h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": media,
               "at": secs(0), "duration": secs(4)}),
    );
    let r = h.run(
        "sequence.insert_as_compound",
        json!({"sequence": p.sequence, "track": p.video, "at": secs(10)}),
    );
    assert_invalid(r, "/sequence");
}

#[test]
fn a_cycle_through_another_sequence_is_refused() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, false);
    h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": media,
               "at": secs(0), "duration": secs(4)}),
    );
    let middle = h.ok("sequence.create", json!({"name": "Middle"}));
    let (mid, mid_video) = (
        id::<SequenceId>(&middle["sequence"]),
        id::<TrackId>(&middle["video_track"]),
    );
    h.ok(
        "timeline.insert",
        json!({"sequence": mid, "track": mid_video, "media": media,
               "at": secs(0), "duration": secs(4)}),
    );
    // Main plays Middle …
    h.ok(
        "sequence.insert_as_compound",
        json!({"sequence": mid, "track": p.video, "at": secs(10)}),
    );
    // … so Middle may not play Main.
    let r = h.run(
        "sequence.insert_as_compound",
        json!({"sequence": p.sequence, "track": mid_video, "at": secs(10)}),
    );
    assert_reason(r, "compound.cycle", None);
}

/// A chain of `levels` sequences, the outermost first: each plays the next as a compound clip.
fn chain(h: &mut H, levels: usize) -> Vec<(SequenceId, TrackId)> {
    let media = h.add_video("/media/a.mp4", 600, false);
    let mut out = Vec::new();
    for i in 0..levels {
        let s = h.ok("sequence.create", json!({"name": format!("L{i}")}));
        let (seq, video) = (
            id::<SequenceId>(&s["sequence"]),
            id::<TrackId>(&s["video_track"]),
        );
        h.ok(
            "timeline.insert",
            json!({"sequence": seq, "track": video, "media": media,
                   "at": secs(0), "duration": secs(2)}),
        );
        out.push((seq, video));
    }
    for i in 0..levels.saturating_sub(1) {
        h.ok(
            "sequence.insert_as_compound",
            json!({"sequence": out[i + 1].0, "track": out[i].1, "at": secs(10)}),
        );
    }
    out
}

#[test]
fn nesting_stops_at_the_depth_limit() {
    let (mut h, _) = H::project();
    // A chain exactly at the limit is fine …
    let levels = chain(&mut h, MAX_COMPOUND_DEPTH);
    let deepest = levels[MAX_COMPOUND_DEPTH - 1];
    assert_eq!(
        h.doc().compound_depth_below(levels[0].0),
        MAX_COMPOUND_DEPTH
    );
    // … and one more sequence inside the deepest one is not.
    let extra = h.ok("sequence.create", json!({"name": "Extra"}));
    let (extra_seq, extra_video) = (
        id::<SequenceId>(&extra["sequence"]),
        id::<TrackId>(&extra["video_track"]),
    );
    let media = h.add_video("/media/b.mp4", 60, false);
    h.ok(
        "timeline.insert",
        json!({"sequence": extra_seq, "track": extra_video, "media": media,
               "at": secs(0), "duration": secs(2)}),
    );
    let r = h.run(
        "sequence.insert_as_compound",
        json!({"sequence": extra_seq, "track": deepest.1, "at": secs(20)}),
    );
    assert_reason(r, "compound.too_deep", Some(MAX_COMPOUND_DEPTH));
    // One level shallower it still fits exactly: the boundary, not an off-by-one.
    let next_up = levels[MAX_COMPOUND_DEPTH - 2];
    h.ok(
        "sequence.insert_as_compound",
        json!({"sequence": extra_seq, "track": next_up.1, "at": secs(20)}),
    );
}

#[test]
fn packing_a_compound_clip_counts_towards_the_depth() {
    let (mut h, _) = H::project();
    let levels = chain(&mut h, MAX_COMPOUND_DEPTH);
    // The compound clip at the top of a chain that is already at the limit cannot be packed
    // into one more sequence.
    let top = levels[0];
    let compound = h.doc().sequences[&top.0]
        .tracks
        .values()
        .flat_map(|t| t.items.iter().filter_map(Item::as_clip))
        .find(|c| h.doc().compound_target(c.media).is_some())
        .map(|c| c.id)
        .expect("a compound clip at the top of the chain");
    assert_reason(
        h.run("compound.create", json!({"items": [compound]})),
        "compound.too_deep",
        Some(MAX_COMPOUND_DEPTH),
    );
}

#[test]
fn pasting_a_compound_clip_into_its_own_sequence_is_refused() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    let inner: SequenceId = id(&created["sequence"]);
    let payload = h.query("timeline.copy", json!({"items": [clip]})).unwrap()["clipboard"].clone();
    // The clipboard carries the compound clip; pasting it into the sequence it plays would
    // make that sequence contain itself.
    let inner_track = *h.doc().sequences[&inner].track_order.iter().next().unwrap();
    assert_reason(
        h.run(
            "timeline.paste",
            json!({"payload": payload, "at": secs(20), "track": inner_track}),
        ),
        "compound.cycle",
        None,
    );
    // Pasting it back where it came from is still fine.
    h.ok(
        "timeline.paste",
        json!({"payload": payload, "at": secs(20)}),
    );
}

/// A loop counter as a timeline second.
fn at(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

#[test]
fn a_frame_that_would_draw_too_many_nested_sequences_is_refused() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 600, false);
    // One sequence played by as many clips as a frame may draw.
    let inner = h.ok("sequence.create", json!({"name": "Leaf"}));
    let (leaf, leaf_video) = (
        id::<SequenceId>(&inner["sequence"]),
        id::<TrackId>(&inner["video_track"]),
    );
    h.ok(
        "timeline.insert",
        json!({"sequence": leaf, "track": leaf_video, "media": media,
               "at": secs(0), "duration": secs(1)}),
    );
    for i in 0..cutweave_model::MAX_COMPOUND_SCENES {
        h.ok(
            "sequence.insert_as_compound",
            json!({"sequence": leaf, "track": p.video, "at": secs(at(i) * 2)}),
        );
    }
    // One more clip would take the frame past the budget, and the message names the limit.
    let r = h.run(
        "sequence.insert_as_compound",
        json!({"sequence": leaf, "track": p.video,
               "at": secs(at(cutweave_model::MAX_COMPOUND_SCENES) * 2)}),
    );
    assert_reason(
        r.clone(),
        "compound.too_wide",
        Some(cutweave_model::MAX_COMPOUND_SCENES),
    );
    match r {
        Err(cutweave_commands::CmdError::Invalid { path, msg, .. }) => {
            assert_eq!(path, "/sequence");
            assert!(
                msg.contains(&cutweave_model::MAX_COMPOUND_SCENES.to_string()),
                "{msg}"
            );
        }
        other => panic!("expected Invalid, got {other:?}"),
    }
    // And packing those clips into one more sequence is refused for the same reason: it would
    // double what a frame draws.
    let clips: Vec<ItemId> = h.doc().sequences[&p.sequence]
        .tracks
        .values()
        .flat_map(|t| t.items.iter().filter_map(Item::as_clip))
        .map(|c| c.id)
        .collect();
    assert_reason(
        h.run("compound.create", json!({"items": clips})),
        "compound.too_wide",
        Some(cutweave_model::MAX_COMPOUND_SCENES),
    );
}

// ----- placing and reading -------------------------------------------------------------------

#[test]
fn timeline_insert_places_a_compound_clip_and_follows_its_length() {
    let (mut h, p) = H::project();
    let media = h.add_video("/media/a.mp4", 60, true);
    let inner = h.ok("sequence.create", json!({"name": "Inner"}));
    let (inner_seq, inner_video) = (
        id::<SequenceId>(&inner["sequence"]),
        id::<TrackId>(&inner["video_track"]),
    );
    h.ok(
        "timeline.insert",
        json!({"sequence": inner_seq, "track": inner_video, "media": media,
               "at": secs(0), "duration": secs(5)}),
    );
    let placed = h.ok(
        "sequence.insert_as_compound",
        json!({"sequence": inner_seq, "track": p.video, "at": secs(0)}),
    );
    // No duration was asked for, so it is the inner sequence's own length.
    assert_eq!(
        id::<Duration>(&placed["placed"]["duration"]),
        Duration::from_secs(5).unwrap()
    );
    // The inner sequence has sound, so the picture came with a linked audio clip.
    assert_eq!(placed["placed"]["clips"].as_array().unwrap().len(), 2);

    // The same sequence dropped again reuses the one asset in the bin.
    let again = h.ok(
        "sequence.insert_as_compound",
        json!({"sequence": inner_seq, "track": p.video, "at": secs(10)}),
    );
    assert_eq!(
        id::<MediaId>(&placed["media"]),
        id::<MediaId>(&again["media"])
    );
}

#[test]
fn an_empty_sequence_has_nothing_to_place() {
    let (mut h, p) = H::project();
    let inner = h.ok("sequence.create", json!({"name": "Empty"}));
    let r = h.run(
        "sequence.insert_as_compound",
        json!({"sequence": id::<SequenceId>(&inner["sequence"]), "track": p.video,
               "at": secs(0)}),
    );
    assert_reason(r, "compound.empty_sequence", None);
}

#[test]
fn references_names_the_users_and_delete_refuses_them() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let inner: SequenceId = id(&created["sequence"]);

    let refs = h
        .query("sequence.references", json!({"sequence": inner}))
        .unwrap();
    // Two compound clips play it: the picture and its linked sound.
    assert_eq!(refs["references"].as_array().unwrap().len(), 2);
    assert_eq!(refs["deletable"], json!(false));
    assert_eq!(id::<u32>(&refs["depth_above"]), 2);
    assert_eq!(id::<u32>(&refs["depth_below"]), 1);
    for r in refs["references"].as_array().unwrap() {
        assert_eq!(id::<SequenceId>(&r["sequence"]), p.sequence);
    }
    assert_reason(
        h.run("sequence.delete", json!({"sequence": inner})),
        "compound.sequence_in_use",
        None,
    );

    // The outer sequence has nothing playing it.
    let outer = h
        .query("sequence.references", json!({"sequence": p.sequence}))
        .unwrap();
    assert_eq!(outer["deletable"], json!(true));
    assert_eq!(id::<u32>(&outer["depth_below"]), 2);
}

#[test]
fn create_from_media_places_a_compound_asset() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let asset: MediaId = id(&created["media"]);
    let out = h.ok(
        "sequence.create_from_media",
        json!({"media": [asset], "name": "From media"}),
    );
    let doc = h.doc();
    let built: SequenceId = id(&out["sequence"]);
    // The compound asset was placed with the inner sequence's length, and its sound linked.
    let clips = shape(&doc, built);
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().all(|c| c.2 == secs(8).flicks()));
}

#[test]
fn entering_a_compound_clip_shows_its_sequence() {
    let (mut h, p) = H::project();
    let (_, items) = two_clips(&mut h, &p);
    let created = h.ok("compound.create", json!({"items": items}));
    let clip = items_of(&created, "clips")[0];
    let inner: SequenceId = id(&created["sequence"]);

    let mut ctx = cutweave_ops::view::ViewCtx::new(h.doc());
    let out = h
        .registry
        .invoke_engine_json(
            "view.enter_compound",
            json!({"item": clip}),
            &mut ctx,
            cutweave_commands::Access::STANDARD,
        )
        .expect("view.enter_compound");
    assert_eq!(id::<SequenceId>(&out["sequence"]), inner);
    assert_eq!(ctx.state().active_sequence, Some(inner));

    // An ordinary clip is not a compound one.
    let media = h.add_video("/media/b.mp4", 10, false);
    let plain = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": media,
               "at": secs(20), "duration": secs(2)}),
    );
    let mut ctx = cutweave_ops::view::ViewCtx::new(h.doc());
    let r = h.registry.invoke_engine_json(
        "view.enter_compound",
        json!({"item": id::<ItemId>(&plain["clips"][0])}),
        &mut ctx,
        cutweave_commands::Access::STANDARD,
    );
    assert_invalid(r, "/item");
}
