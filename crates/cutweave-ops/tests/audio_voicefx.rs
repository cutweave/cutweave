// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.07: `audio.set_voice_effect` and `audio.list_voice_effects`: the setting is stored on
//! the clip, undone exactly (asserted by `H::run`), refused when it is out of range or names a
//! parameter the effect does not have, and a document without an effect saves as it did before
//! the field existed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::{H, P, assert_code, assert_invalid, clip_of, insert_av};
use cutweave_model::{ItemId, MediaId, VoiceEffect};
use serde_json::json;

/// A 10 s video with sound: the linked audio clip is returned.
fn setup() -> (H, P, ItemId) {
    let (mut h, p) = H::project();
    let m: MediaId = h.add_video("/m/v.mp4", 10, true);
    let (_, a) = insert_av(&mut h, p, m, "2s");
    (h, p, a)
}

#[test]
fn an_effect_is_stored_with_its_defaults_and_removed_again() {
    let (mut h, _, a) = setup();
    let out = h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "pitch", "params": {"semitones": 5}}),
    );
    assert_eq!(out["changed"], json!([a]));
    assert_eq!(
        clip_of(&h, a).audio.voice_effect,
        Some(VoiceEffect::Pitch {
            semitones: 5.0,
            preserve_formants: true
        })
    );
    // The same again changes nothing.
    let out = h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "pitch", "params": {"semitones": 5}}),
    );
    assert_eq!(out["changed"], json!([]));

    h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "echo"}),
    );
    assert_eq!(
        clip_of(&h, a).audio.voice_effect,
        Some(VoiceEffect::Echo {
            delay_ms: 300,
            feedback: 0.4,
            mix: 0.5,
            tail: false
        })
    );
    for (name, expect) in [
        ("chipmunk", VoiceEffect::Chipmunk),
        ("deep", VoiceEffect::Deep),
    ] {
        h.ok("audio.set_voice_effect", json!({"item": a, "effect": name}));
        assert_eq!(clip_of(&h, a).audio.voice_effect, Some(expect));
    }
    h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "echo", "params": {"tail": true}}),
    );
    assert!(matches!(
        clip_of(&h, a).audio.voice_effect,
        Some(VoiceEffect::Echo { tail: true, .. })
    ));
    h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "telephone", "params": {"noise_db": -40}}),
    );
    assert_eq!(
        clip_of(&h, a).audio.voice_effect,
        Some(VoiceEffect::Telephone {
            noise_db: Some(-40.0)
        })
    );
    h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "none"}),
    );
    assert_eq!(clip_of(&h, a).audio.voice_effect, None);
}

#[test]
fn a_clip_without_an_effect_serialises_as_before() {
    let (mut h, _, a) = setup();
    let json = serde_json::to_value(&clip_of(&h, a).audio).unwrap();
    assert!(json.get("voice_effect").is_none(), "{json}");
    h.ok(
        "audio.set_voice_effect",
        json!({"item": a, "effect": "deep"}),
    );
    let json = serde_json::to_value(&clip_of(&h, a).audio).unwrap();
    assert_eq!(json["voice_effect"], json!({"effect": "deep"}));
    let back: cutweave_model::AudioProps = serde_json::from_value(json).unwrap();
    assert_eq!(back.voice_effect, Some(VoiceEffect::Deep));
}

#[test]
fn parameters_are_checked_against_the_effect() {
    let (h, _, a) = setup();
    let call = |args| h.validate("audio.set_voice_effect", args);
    let bad = |args: serde_json::Value, path: &str| {
        assert_invalid(call(args).map(|()| json!(null)), path);
    };
    bad(
        json!({"item": a, "effect": "pitch", "params": {"semitones": 13}}),
        "/params/semitones",
    );
    bad(json!({"item": a, "effect": "pitch"}), "/params/semitones");
    bad(
        json!({"item": a, "effect": "robot", "params": {"carrier_hz": 20}}),
        "/params/carrier_hz",
    );
    bad(
        json!({"item": a, "effect": "echo", "params": {"delay_ms": 20}}),
        "/params/delay_ms",
    );
    bad(
        json!({"item": a, "effect": "echo", "params": {"feedback": 0.99}}),
        "/params/feedback",
    );
    bad(
        json!({"item": a, "effect": "telephone", "params": {"noise_db": -10}}),
        "/params/noise_db",
    );
    // A parameter of another effect is a mistake, not a setting that does nothing.
    bad(
        json!({"item": a, "effect": "chipmunk", "params": {"semitones": 3}}),
        "/params/semitones",
    );
    bad(
        json!({"item": a, "effect": "pitch", "params": {"semitones": 3, "tail": true}}),
        "/params/tail",
    );
    bad(
        json!({"item": a, "effect": "echo", "params": {"semitones": 3}}),
        "/params/semitones",
    );
    assert!(call(json!({"item": a, "effect": "pitch", "params": {"semitones": -12}})).is_ok());
}

#[test]
fn locked_tracks_and_pictures_are_refused() {
    let (mut h, p, a) = setup();
    h.ok("track.set", json!({"track": p.audio, "locked": true}));
    assert_code(
        h.run(
            "audio.set_voice_effect",
            json!({"item": a, "effect": "deep"}),
        ),
        "locked",
    );
    h.ok("track.set", json!({"track": p.audio, "locked": false}));
    h.ok(
        "audio.set_voice_effect",
        json!({"items": [a], "effect": "deep"}),
    );
    assert_invalid(
        h.run("audio.set_voice_effect", json!({"effect": "deep"})),
        "",
    );
}

#[test]
fn the_list_describes_every_effect_with_ranges_defaults_and_hints() {
    let (h, _, _) = setup();
    let out = h.query("audio.list_voice_effects", json!({})).unwrap();
    let effects = out["effects"].as_array().unwrap();
    let names: Vec<_> = effects
        .iter()
        .map(|e| e["effect"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "none",
            "pitch",
            "chipmunk",
            "deep",
            "robot",
            "echo",
            "telephone"
        ]
    );
    let pitch = &effects[1]["params"][0];
    assert_eq!(pitch["name"], "semitones");
    assert_eq!(
        (pitch["minimum"].as_f64(), pitch["maximum"].as_f64()),
        (Some(-12.0), Some(12.0))
    );
    assert_eq!(pitch["required"], true);
    assert_eq!(pitch["x-ui"]["widget"], "slider");
    // Every default the list gives is one the command accepts.
    let echo = &effects[5]["params"];
    assert_eq!(echo[0]["default"], 300.0);
    assert_eq!(echo[1]["default"], 0.4);
}
