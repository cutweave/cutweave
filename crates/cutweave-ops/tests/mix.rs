// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.02b (ADR-0034): the mix in the document. `track.set{pan}`, `track.set_gain` (a static
//! gain is set, a keyframed one is keyed at the playhead), the `keyframe.*` commands on a
//! track's gain (sequence-time keys), `audio.set_master` (`Sequence.mix`, the defaults stored
//! as no field) and `sequence.duplicate` keeping all of it. Every successful step is checked
//! for the undo and redo identity by the harness (`H::run`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::{H, P, assert_code, assert_invalid};
use cutweave_model::{Animatable, FLICKS_PER_SECOND, MixSettings, SequenceId, Track};
use serde_json::{Value, json};

fn track(h: &H, p: P) -> Track {
    h.doc().sequences[&p.sequence].tracks[&p.audio].clone()
}

/// The sequence time of `frame` at the fixture's 30 fps, in flicks.
fn frame(n: i64) -> i64 {
    n * FLICKS_PER_SECOND / 30
}

/// Keys the audio track's gain at 1 s (0 dB) and 2 s (−12 dB).
fn keyed(h: &mut H, p: P) -> Value {
    h.ok(
        "keyframe.set",
        json!({"track": p.audio, "prop": "audio_gain",
               "keys": [{"at": "1s", "value": 0.0}, {"at": "2s", "value": -12.0}]}),
    )
}

// ----- track.set{pan, gain} ---------------------------------------------------------------------

#[test]
fn set_pan_and_a_static_gain() {
    let (mut h, p) = H::project();
    let out = h.ok("track.set", json!({"track": p.audio, "pan": -0.25}));
    assert_eq!(out["pan"], -0.25);
    assert_eq!(out["gain"], 0.0);
    assert_eq!(track(&h, p).pan, -0.25);
    assert_invalid(
        h.run("track.set", json!({"track": p.audio, "pan": 1.5})),
        "/pan",
    );
    // A static gain replaces the keys.
    keyed(&mut h, p);
    assert!(track(&h, p).gain.is_animated());
    let out = h.ok("track.set", json!({"track": p.audio, "gain": -3.0}));
    assert_eq!(out["gain"], -3.0);
    assert_eq!(track(&h, p).gain, Animatable::Static(-3.0));
    let list = h
        .query("track.list", json!({"sequence": p.sequence}))
        .unwrap();
    let a1 = list["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(p.audio))
        .unwrap()
        .clone();
    assert_eq!(
        (a1["gain"].clone(), a1["pan"].clone()),
        (json!(-3.0), json!(-0.25))
    );
}

#[test]
fn a_centred_pan_is_left_out_of_the_file() {
    let (mut h, p) = H::project();
    h.ok("track.set", json!({"track": p.audio, "pan": 0.5}));
    let value = serde_json::to_value(track(&h, p)).unwrap();
    assert_eq!(value["pan"], 0.5);
    h.ok("track.set", json!({"track": p.audio, "pan": 0.0}));
    let value = serde_json::to_value(track(&h, p)).unwrap();
    assert!(value.get("pan").is_none(), "{value}");
}

// ----- track.set_gain ---------------------------------------------------------------------------

#[test]
fn set_gain_sets_a_static_gain_and_keys_a_keyframed_one() {
    let (mut h, p) = H::project();
    let out = h.ok(
        "track.set_gain",
        json!({"track": p.audio, "db": -6.0, "at": "3s"}),
    );
    assert_eq!(out["gain"], -6.0);
    assert_eq!(out["changed"], true);
    assert!(out.get("keyed_at").is_none());
    let again = h.ok("track.set_gain", json!({"track": p.audio, "db": -6.0}));
    assert_eq!(again["changed"], false);
    keyed(&mut h, p);
    // Keyframed: `at` is needed, and the key lands on the frame grid in sequence time.
    assert_invalid(
        h.run("track.set_gain", json!({"track": p.audio, "db": -6.0})),
        "/at",
    );
    let out = h.ok(
        "track.set_gain",
        json!({"track": p.audio, "db": -6.0, "at": frame(45) + 7}),
    );
    assert_eq!(out["keyed_at"], frame(45));
    let keys = track(&h, p).gain.keyframes().unwrap().keys().to_vec();
    let at: Vec<(i64, f64)> = keys.iter().map(|k| (k.t.flicks(), k.value)).collect();
    assert_eq!(
        at,
        [(frame(30), 0.0), (frame(45), -6.0), (frame(60), -12.0)]
    );
    // An existing key's value changes.
    h.ok(
        "track.set_gain",
        json!({"track": p.audio, "db": -9.0, "at": "2s"}),
    );
    assert_eq!(
        *track(&h, p)
            .gain
            .value_at(cutweave_model::Time::from_flicks(frame(60)).unwrap()),
        -9.0
    );
    assert_invalid(
        h.run(
            "track.set_gain",
            json!({"track": p.audio, "db": 60.0, "at": "1s"}),
        ),
        "/db",
    );
    assert_invalid(
        h.run("track.set_gain", json!({"track": p.video, "db": 0.0})),
        "/track",
    );
}

#[test]
fn set_gain_works_on_a_locked_track() {
    let (mut h, p) = H::project();
    h.ok("track.set", json!({"track": p.audio, "locked": true}));
    h.ok("track.set_gain", json!({"track": p.audio, "db": -2.0}));
    keyed(&mut h, p);
    h.ok(
        "track.set_gain",
        json!({"track": p.audio, "db": -4.0, "at": "1s"}),
    );
}

// ----- keyframe.* on a track's gain -------------------------------------------------------------

#[test]
fn keyframe_commands_take_a_track_gain() {
    let (mut h, p) = H::project();
    let out = keyed(&mut h, p);
    let keys = out["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0]["track"], json!(p.audio));
    assert!(keys[0].get("item").is_none());
    assert_eq!(keys[0]["t"], keys[0]["at"], "sequence time: t is at");
    assert_eq!(keys[1]["outside"], false);
    // Evaluated half-way: linear in dB.
    let eval = h
        .query(
            "keyframe.eval",
            json!({"track": p.audio, "prop": "audio_gain", "at": "1.5s"}),
        )
        .unwrap();
    assert_eq!(eval["samples"][0]["value"], -6.0);
    assert_eq!(eval["samples"][0]["in_item"], true);
    // Easing, move, copy and paste, delete, clear.
    h.ok(
        "keyframe.set_interp",
        json!({"track": p.audio, "keys": [{"prop": "audio_gain", "t": frame(30)}], "easing": "hold"}),
    );
    let moved = h.ok(
        "keyframe.move",
        json!({"track": p.audio, "keys": [{"prop": "audio_gain", "t": frame(60)}], "to_at": "3s"}),
    );
    assert_eq!(moved["moved"][0]["t"], frame(90));
    let copy = h
        .query(
            "keyframe.copy",
            json!({"track": p.audio, "keys": [{"prop": "audio_gain", "t": frame(30)},
                                              {"prop": "audio_gain", "t": frame(90)}]}),
        )
        .unwrap();
    let pasted = h.ok(
        "keyframe.paste",
        json!({"track": p.audio, "payload": copy["clipboard"], "at": "5s"}),
    );
    assert_eq!(pasted["keys"].as_array().unwrap().len(), 2);
    assert_eq!(pasted["keys"][0]["track"], json!(p.audio));
    assert_eq!(track(&h, p).gain.keyframes().unwrap().keys().len(), 4);
    let deleted = h.ok(
        "keyframe.delete",
        json!({"track": p.audio, "keys": [{"prop": "audio_gain", "t": frame(150)}]}),
    );
    assert_eq!(deleted["deleted"].as_array().unwrap().len(), 1);
    assert_code(
        h.run(
            "keyframe.delete",
            json!({"track": p.audio, "keys": [{"prop": "audio_gain", "t": frame(151)}]}),
        ),
        "not_found",
    );
    let cleared = h.ok(
        "keyframe.clear",
        json!({"track": p.audio, "prop": "audio_gain", "at": "1s"}),
    );
    assert_eq!(cleared["track"], json!(p.audio));
    assert_eq!(cleared["items"], json!([]));
    assert_eq!(track(&h, p).gain, Animatable::Static(0.0));
}

#[test]
fn a_track_target_is_checked() {
    let (mut h, p) = H::project();
    let key = json!([{"at": "1s", "value": -3.0}]);
    assert_invalid(
        h.run(
            "keyframe.set",
            json!({"track": p.audio, "prop": "opacity", "keys": key}),
        ),
        "/prop",
    );
    assert_invalid(
        h.run(
            "keyframe.set",
            json!({"track": p.video, "prop": "audio_gain", "keys": key}),
        ),
        "/track",
    );
    assert_invalid(
        h.run(
            "keyframe.set",
            json!({"track": p.audio, "item": "itm_00000000000000000000000000000001",
                   "prop": "audio_gain", "keys": key}),
        ),
        "",
    );
    assert_invalid(
        h.run(
            "keyframe.delete",
            json!({"keys": [{"prop": "audio_gain", "t": 0}]}),
        ),
        "",
    );
    // Values follow the property's range.
    assert_invalid(
        h.run(
            "keyframe.set",
            json!({"track": p.audio, "prop": "audio_gain", "keys": [{"at": "1s", "value": 90.0}]}),
        ),
        "/keys/0/value",
    );
}

// ----- audio.set_master -------------------------------------------------------------------------

#[test]
fn set_master_stores_only_what_differs_from_the_defaults() {
    let (mut h, p) = H::project();
    let out = h.ok(
        "audio.set_master",
        json!({"gain": -3.0, "limiter": {"ceiling": -2.0}}),
    );
    assert_eq!(out["sequence"], json!(p.sequence));
    assert_eq!(out["gain"], -3.0);
    assert_eq!(out["limiter"], json!({"enabled": true, "ceiling": -2.0}));
    assert_eq!(out["changed"], true);
    let mix = h.doc().sequences[&p.sequence].mix.clone().unwrap();
    assert_eq!(mix.master_gain_db, -3.0);
    assert_eq!(mix.limiter.ceiling_dbtp, -2.0);
    h.ok(
        "audio.set_master",
        json!({"sequence": p.sequence, "limiter": {"enabled": false}}),
    );
    assert!(!h.doc().sequences[&p.sequence].mix().limiter.enabled);
    // Back to the defaults: no `mix` in the file.
    h.ok(
        "audio.set_master",
        json!({"gain": 0.0, "limiter": {"enabled": true, "ceiling": -1.0}}),
    );
    assert_eq!(h.doc().sequences[&p.sequence].mix, None);
    let again = h.ok("audio.set_master", json!({"gain": 0.0}));
    assert_eq!(again["changed"], false);
    assert_eq!(
        *h.doc().sequences[&p.sequence].mix(),
        MixSettings::default()
    );
}

#[test]
fn set_master_validates() {
    let (mut h, _) = H::project();
    assert_invalid(h.run("audio.set_master", json!({})), "");
    assert_invalid(h.run("audio.set_master", json!({"gain": 30.0})), "/gain");
    assert_invalid(
        h.run("audio.set_master", json!({"gain": f64::MAX})),
        "/gain",
    );
    assert_invalid(
        h.run("audio.set_master", json!({"limiter": {"ceiling": 0.5}})),
        "/limiter/ceiling",
    );
    assert_invalid(
        h.run("audio.set_master", json!({"limiter": {}})),
        "/limiter",
    );
    assert_code(
        h.run(
            "audio.set_master",
            json!({"sequence": SequenceId::from_u128(77), "gain": 0.0}),
        ),
        "not_found",
    );
    // Two sequences: the sequence must be named.
    h.ok("sequence.create", json!({"name": "Shorts"}));
    assert_invalid(
        h.run("audio.set_master", json!({"gain": -1.0})),
        "/sequence",
    );
}

// ----- sequence.duplicate -----------------------------------------------------------------------

#[test]
fn a_duplicate_keeps_the_mix() {
    let (mut h, p) = H::project();
    keyed(&mut h, p);
    h.ok("track.set", json!({"track": p.audio, "pan": 0.75}));
    h.ok("audio.set_master", json!({"gain": -4.0}));
    let out = h.ok("sequence.duplicate", json!({"sequence": p.sequence}));
    let copy: SequenceId = common::id(&out["sequence"]);
    let doc = h.doc();
    let (src, dst) = (&doc.sequences[&p.sequence], &doc.sequences[&copy]);
    assert_eq!(dst.mix, src.mix);
    let a = |s: &cutweave_model::Sequence| {
        s.tracks_in_order()
            .find(|t| t.kind == cutweave_model::TrackKind::Audio)
            .map(|t| (t.gain.clone(), t.pan))
            .unwrap()
    };
    assert_eq!(a(dst), a(src));
}
