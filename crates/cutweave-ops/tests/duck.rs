// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.06: the ducking commands. `track.set_role`, `audio.set_ducking` (partial updates, clear,
//! checked sources and numbers) and `audio.auto_duck` (the voice-role tracks, the defaults), and
//! that a project with neither stores nothing new. The harness checks the undo and redo identity
//! of every step.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::{H, P, assert_code, assert_invalid, id};
use cutweave_model::{Ducking, TrackId, TrackKind, TrackRole};
use serde_json::json;

fn duck(h: &H, p: P, track: TrackId) -> Option<Ducking> {
    h.doc().sequences[&p.sequence].tracks[&track]
        .ducking
        .as_deref()
        .cloned()
}

/// The fixture's audio track (the music) and a second audio track added to it (the voice).
fn with_voice(h: &mut H, p: P) -> TrackId {
    let out = h.ok(
        "track.add",
        json!({"sequence": p.sequence, "kind": "audio", "name": "Voice"}),
    );
    id(&out["track"])
}

#[test]
fn a_project_without_roles_or_ducking_stores_neither() {
    let (h, p) = H::project();
    let value = serde_json::to_value(&h.doc().sequences[&p.sequence].tracks[&p.audio]).unwrap();
    assert!(
        value.get("role").is_none() && value.get("ducking").is_none(),
        "{value}"
    );
}

#[test]
fn set_role_stores_the_role_and_none_removes_it() {
    let (mut h, p) = H::project();
    let out = h.ok("track.set_role", json!({"track": p.audio, "role": "voice"}));
    assert_eq!(out["role"], "voice");
    assert_eq!(out["changed"], true);
    let value = serde_json::to_value(&h.doc().sequences[&p.sequence].tracks[&p.audio]).unwrap();
    assert_eq!(value["role"], "voice");
    let out = h.ok("track.set_role", json!({"track": p.audio, "role": "voice"}));
    assert_eq!(out["changed"], false);
    h.ok("track.set_role", json!({"track": p.audio, "role": "none"}));
    let value = serde_json::to_value(&h.doc().sequences[&p.sequence].tracks[&p.audio]).unwrap();
    assert!(value.get("role").is_none(), "{value}");
    // A picture track has no role.
    assert_code(
        h.run("track.set_role", json!({"track": p.video, "role": "voice"})),
        "unsupported",
    );
}

#[test]
fn auto_duck_ducks_under_the_voice_tracks_with_the_defaults() {
    let (mut h, p) = H::project();
    let voice = with_voice(&mut h, p);
    // No voice track yet.
    assert_invalid(
        h.run("audio.auto_duck", json!({"track": p.audio})),
        "/track",
    );
    h.ok("track.set_role", json!({"track": voice, "role": "voice"}));
    let out = h.ok("audio.auto_duck", json!({"track": p.audio}));
    assert_eq!(out["changed"], true);
    let d = duck(&h, p, p.audio).unwrap();
    assert_eq!(
        d,
        Ducking {
            sources: vec![voice],
            ..Ducking::default()
        }
    );
    assert_eq!(
        (d.threshold_db, d.reduction_db, d.attack_ms, d.release_ms),
        (-35.0, -12.0, 50.0, 400.0)
    );
    assert_eq!((d.hold_ms, d.lookahead_ms), (100.0, 10.0));
    // Running it again changes nothing; a hand-tuned number goes back to the default.
    assert_eq!(
        h.ok("audio.auto_duck", json!({"track": p.audio}))["changed"],
        false
    );
    h.ok(
        "audio.set_ducking",
        json!({"track": p.audio, "reduction_db": -6.0}),
    );
    assert_eq!(
        h.ok("audio.auto_duck", json!({"track": p.audio}))["changed"],
        true
    );
    assert_eq!(duck(&h, p, p.audio).unwrap().reduction_db, -12.0);
    // The voice track is not its own source.
    assert_invalid(h.run("audio.auto_duck", json!({"track": voice})), "/track");
}

#[test]
fn set_ducking_changes_the_fields_it_is_given() {
    let (mut h, p) = H::project();
    let voice = with_voice(&mut h, p);
    h.ok(
        "audio.set_ducking",
        json!({"track": p.audio, "sources": [voice], "reduction_db": -9.0, "attack_ms": 20.0}),
    );
    let d = duck(&h, p, p.audio).unwrap();
    assert_eq!(
        (d.sources.clone(), d.reduction_db, d.attack_ms, d.release_ms),
        (vec![voice], -9.0, 20.0, 400.0)
    );
    h.ok(
        "audio.set_ducking",
        json!({"track": p.audio, "enabled": false}),
    );
    let d = duck(&h, p, p.audio).unwrap();
    assert!(!d.enabled);
    assert_eq!(d.reduction_db, -9.0, "switching off keeps the settings");
    let out = h.ok(
        "audio.set_ducking",
        json!({"track": p.audio, "clear": true}),
    );
    assert!(out["ducking"].is_null());
    assert_eq!(duck(&h, p, p.audio), None);
}

#[test]
fn set_ducking_refuses_what_the_mixer_cannot_do() {
    let (mut h, p) = H::project();
    let voice = with_voice(&mut h, p);
    assert_invalid(h.run("audio.set_ducking", json!({"track": p.audio})), "");
    assert_invalid(
        h.run(
            "audio.set_ducking",
            json!({"track": p.audio, "reduction_db": -90.0}),
        ),
        "/reduction_db",
    );
    assert_invalid(
        h.run(
            "audio.set_ducking",
            json!({"track": p.audio, "lookahead_ms": 50.0}),
        ),
        "/lookahead_ms",
    );
    assert_invalid(
        h.run(
            "audio.set_ducking",
            json!({"track": p.audio, "sources": [p.audio]}),
        ),
        "/sources/0",
    );
    assert_invalid(
        h.run(
            "audio.set_ducking",
            json!({"track": p.audio, "sources": [p.video]}),
        ),
        "/sources/0",
    );
    assert_invalid(
        h.run(
            "audio.set_ducking",
            json!({"track": p.audio, "sources": [voice], "clear": true}),
        ),
        "/clear",
    );
    assert_code(
        h.run(
            "audio.set_ducking",
            json!({"track": p.video, "enabled": true}),
        ),
        "unsupported",
    );
    assert_eq!(
        h.doc().sequences[&p.sequence].tracks[&p.video].kind,
        TrackKind::Video
    );
    assert_eq!(duck(&h, p, p.audio), None, "nothing was stored");
    let _ = TrackRole::Voice;
}
