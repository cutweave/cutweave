// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.03: `audio.extract`: the sound of a picture clip as an audio clip of its own, aligned
//! to the picture to the flick, linked or free, with the picture's own sound muted. Undo
//! identity is asserted by `H::run`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::{H, P, assert_code, assert_invalid, clip_of, item_id, track_of};
use cutweave_model::{ItemId, MediaId, TrackKind};
use serde_json::json;

/// A 10 s video with sound placed at 2 s **without** its sound (`link: false`), source offset
/// 1 s, 4 s long: the picture clip.
fn setup() -> (H, P, ItemId, MediaId) {
    let (mut h, p) = H::project();
    let m = h.add_video("/m/v.mp4", 10, true);
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": m, "at": "2s",
               "source_in": "1s", "duration": "4s", "link": false}),
    );
    (h, p, item_id(&out["clips"][0]), m)
}

#[test]
fn the_sound_lands_on_the_audio_track_at_the_pictures_start() {
    let (mut h, p, video, media) = setup();
    let before = clip_of(&h, video);
    let out = h.ok("audio.extract", json!({"item": video}));
    let sound = item_id(&out["item"]);
    let clip = clip_of(&h, sound);
    assert_eq!(track_of(&h, sound), p.audio);
    assert_eq!(clip.media, media);
    // Same start to the flick, same source range and length.
    assert_eq!(clip.start, before.start);
    assert_eq!(clip.duration, before.duration);
    assert_eq!(clip.source_in, before.source_in);
    // Linked by default, and the picture joined the group.
    assert!(clip.linked_group.is_some());
    assert_eq!(clip.linked_group, clip_of(&h, video).linked_group);
    assert_eq!(out["linked_group"], json!(clip.linked_group));
    // The picture's own sound is muted.
    assert_eq!(out["muted_original"], json!(true));
    assert_eq!(*clip_of(&h, video).audio.gain.value(), -144.0);
    assert_eq!(*clip.audio.gain.value(), 0.0);
}

#[test]
fn unlink_leaves_the_sound_free_and_the_original_can_stay_audible() {
    let (mut h, _, video, _) = setup();
    let out = h.ok(
        "audio.extract",
        json!({"item": video, "link": "unlink", "mute_original": false}),
    );
    let clip = clip_of(&h, item_id(&out["item"]));
    assert_eq!(clip.linked_group, None);
    assert_eq!(clip_of(&h, video).linked_group, None);
    assert_eq!(out["linked_group"], json!(null));
    assert_eq!(*clip_of(&h, video).audio.gain.value(), 0.0);
}

#[test]
fn a_busy_track_gets_a_new_one_and_a_named_track_is_checked() {
    let (mut h, p, video, m) = setup();
    // Something already plays on the audio track over the same time.
    h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.audio, "media": m, "at": "2s",
               "duration": "1s"}),
    );
    let out = h.ok("audio.extract", json!({"item": video}));
    let sound = item_id(&out["item"]);
    let track = track_of(&h, sound);
    assert_ne!(track, p.audio, "the busy track is not used");
    assert_eq!(out["created_tracks"], json!([track]));
    let doc = h.doc();
    assert_eq!(
        doc.sequences[&p.sequence].tracks[&track].kind,
        TrackKind::Audio
    );

    let (mut h, p, video, m) = setup();
    h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.audio, "media": m, "at": "2s",
               "duration": "1s"}),
    );
    assert_invalid(
        h.run(
            "audio.extract",
            json!({"item": video, "audio_track": p.audio}),
        ),
        "/audio_track",
    );
    assert_invalid(
        h.run(
            "audio.extract",
            json!({"item": video, "audio_track": p.video}),
        ),
        "/audio_track",
    );
}

#[test]
fn clips_with_nothing_to_extract_are_refused() {
    let (mut h, p) = H::project();
    let with_sound = h.add_video("/m/v.mp4", 10, true);
    let silent = h.add_video("/m/silent.mp4", 10, false);
    // Already has its sound, linked.
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": with_sound, "at": 0}),
    );
    let (video, audio) = (item_id(&out["clips"][0]), item_id(&out["clips"][1]));
    assert_invalid(h.run("audio.extract", json!({"item": video})), "/item");
    // The refusal says why: the sound is there already, and where.
    let Err(cutweave_commands::CmdError::Invalid { msg, .. }) =
        h.run("audio.extract", json!({"item": video}))
    else {
        panic!("expected Invalid");
    };
    assert!(msg.contains("already has its sound"), "{msg}");
    assert!(
        msg.contains(&audio.to_string()),
        "names the clip that plays it: {msg}"
    );
    // An audio clip is not a picture.
    assert_invalid(h.run("audio.extract", json!({"item": audio})), "/item");
    // A picture without sound.
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": silent, "at": "20s"}),
    );
    assert_invalid(
        h.run("audio.extract", json!({"item": item_id(&out["clips"][0])})),
        "/item",
    );
    assert_code(
        h.run("audio.extract", json!({"item": ItemId::from_u128(77)})),
        "not_found",
    );
}

#[test]
fn a_locked_track_is_not_changed() {
    let (mut h, p, video, _) = setup();
    h.ok("track.set", json!({"track": p.audio, "locked": true}));
    // The only audio track is locked: nowhere to put the sound.
    assert_invalid(
        h.run("audio.extract", json!({"item": video})),
        "/audio_track",
    );
    h.ok("track.set", json!({"track": p.audio, "locked": false}));
    h.ok("track.set", json!({"track": p.video, "locked": true}));
    assert_code(h.run("audio.extract", json!({"item": video})), "locked");
}

/// A second video track holding a 10 s parent from 0 s, with the picture of `setup` attached.
fn attach_to_parent(h: &mut H, p: P, video: ItemId, m: MediaId) -> ItemId {
    let v2 = h.ok(
        "track.add",
        json!({"sequence": p.sequence, "kind": "video"}),
    )["track"]
        .clone();
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": v2, "media": m, "at": "0s",
               "duration": "10s", "link": false}),
    );
    let parent = item_id(&out["clips"][0]);
    h.ok("item.attach", json!({"items": [video], "parent": parent}));
    parent
}

#[test]
fn the_sound_of_an_attached_clip_is_attached_to_the_same_parent() {
    let (mut h, p, video, m) = setup();
    let parent = attach_to_parent(&mut h, p, video, m);
    // `H::run` runs `Project::validate` on the committed document; this asserts the cause too.
    let out = h.ok(
        "audio.extract",
        json!({"item": video, "mute_original": false}),
    );
    let sound = clip_of(&h, item_id(&out["item"]));
    assert_eq!(sound.attached_to, Some(parent));
    assert_eq!(clip_of(&h, video).attached_to, Some(parent));
    assert_eq!(sound.linked_group, clip_of(&h, video).linked_group);
    h.doc().validate().expect("a valid document");
}

#[test]
fn an_unlinked_sound_of_an_attached_clip_is_free() {
    let (mut h, p, video, m) = setup();
    attach_to_parent(&mut h, p, video, m);
    let out = h.ok("audio.extract", json!({"item": video, "link": "unlink"}));
    assert_eq!(clip_of(&h, item_id(&out["item"])).attached_to, None);
    h.doc().validate().expect("a valid document");
}
