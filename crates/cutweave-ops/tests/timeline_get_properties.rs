// SPDX-License-Identifier: GPL-3.0-or-later
//! #354 (found by WP-2I.06, #287): what `timeline.get` carries per item today and where the
//! rest of an item's properties are. The issue lists `name`, `transform`, `opacity`,
//! `keyframes` and `fades` as missing; `name` is returned and the other four are not, at any
//! `depth` or `detail`. These tests pin that division so a change to it is deliberate: adding
//! a field to the result or a parameter to the query is a contract change (ADR-0039,
//! ADR-0040), and the owner's decision is recorded before the code moves.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::needless_pass_by_value
)]

mod common;

use common::{H, P, assert_code, assert_invalid, insert_av};
use cutweave_model::ItemId;
use serde_json::{Value, json};

/// Half a second and one second in flicks (705,600,000 per second).
const HALF_SECOND: i64 = 352_800_000;
const ONE_SECOND: i64 = 705_600_000;

/// Property names that no `timeline.get` result carries, anywhere in it, today. `gain` and
/// `pan` are left out of the list: a *track* has both, and this is about *items*. `keyframes`
/// is in the list because no item property reaches the result; a *track* gain may be keyed, so
/// the fixture leaves track gain alone.
const NOT_IN_TIMELINE_GET: &[&str] = &[
    "transform",
    "position",
    "scale",
    "rotation",
    "anchor",
    "opacity",
    "crop",
    "flip",
    "blend_mode",
    "audio",
    "audio_gain",
    "audio_pan",
    "fade_in",
    "fade_out",
    "keyframes",
    "visual",
    "source",
    "props",
];

/// A video clip reframed (a static scale and position) with a keyed opacity, and its linked
/// audio clip with both fades set. Returns the picture and the sound item.
fn edited() -> (H, P, ItemId, ItemId) {
    let (mut h, p) = H::project();
    let av = h.add_video("/m/take.mp4", 60, true);
    let (picture, sound) = insert_av(&mut h, p, av, "0s");
    h.ok(
        "item.set_props",
        json!({"item": picture, "props": {
            "name": "Reframed",
            "transform": {"scale": {"x": 1.78, "y": 1.78}, "position": {"x": -120.0, "y": 0.0}}
        }}),
    );
    h.ok(
        "keyframe.set",
        json!({"item": picture, "prop": "opacity",
               "keys": [{"at": "0s", "value": 0.0}, {"at": "1s", "value": 1.0}]}),
    );
    h.ok(
        "audio.set",
        json!({"item": sound,
               "set": {"kind": "fade", "in": "0.5s", "out": "1s", "curve": "equal_power"}}),
    );
    (h, p, picture, sound)
}

fn get(h: &H, p: P, extra: Value) -> Value {
    let mut params = json!({"sequence": p.sequence});
    for (k, v) in extra.as_object().unwrap() {
        params[k] = v.clone();
    }
    h.query("timeline.get", params).unwrap()
}

/// Every object key in `value`, at any depth.
fn keys(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                out.push(k.clone());
                keys(v, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

/// The items of every track of a depth 2 result, in track order.
fn items(out: &Value) -> Vec<&Value> {
    out["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["items"].as_array().unwrap())
        .collect()
}

/// #354's first claim, `name`, is wrong: a named item carries its name at depth 2, in both
/// detail levels. The rest of the claim holds: no read of any depth or detail carries an
/// item's transform, opacity, crop, flip, blend mode, audio, fades or keys.
#[test]
fn timeline_get_names_items_but_carries_no_item_properties() {
    let (h, p, _, _) = edited();
    for detail in ["full", "concise"] {
        for depth in 0..=2 {
            let out = get(&h, p, json!({"depth": depth, "detail": detail}));
            let mut found = Vec::new();
            keys(&out, &mut found);
            for property in NOT_IN_TIMELINE_GET {
                assert!(
                    !found.iter().any(|k| k == property),
                    "`{property}` is in the depth {depth} {detail} result: {out}"
                );
            }
        }
        let out = get(&h, p, json!({"depth": 2, "detail": detail}));
        let listed = items(&out);
        assert_eq!(listed.len(), 2, "{out}");
        assert_eq!(listed[0]["name"], "Reframed", "the picture keeps its name");
    }
}

/// A clip with no name of its own has no `name` at all: the field is omitted, and nothing
/// falls back to the media's name (what the field's own documentation used to claim).
#[test]
fn an_unnamed_clip_has_no_name_and_no_media_name_fallback() {
    let (h, p, _, _) = edited();
    for detail in ["full", "concise"] {
        let out = get(&h, p, json!({"depth": 2, "detail": detail}));
        let sound = items(&out)[1];
        assert!(sound.get("name").is_none(), "{sound}");
    }
}

/// `timeline.get` already has a `fields` parameter, and it selects *sequence* sections, not
/// item properties. #354 proposes spelling the new selector `fields` "like `item.get`'s
/// `name`, `source`, `audio`, `visual`"; those four values are refused today, so that spelling
/// would change the meaning of an accepted argument rather than add one.
#[test]
fn timeline_get_fields_refuses_the_item_get_sections() {
    let (h, p, _, _) = edited();
    for section in ["name", "source", "audio", "visual"] {
        let r = h.query(
            "timeline.get",
            json!({"sequence": p.sequence, "depth": 2, "fields": [section]}),
        );
        if section == "name" {
            // `name` is a sequence section of its own: accepted, and it selects the sequence's
            // name, not the items'.
            let out = r.unwrap();
            assert!(out.get("tracks").is_none(), "{out}");
            assert!(out["name"].is_string(), "{out}");
        } else {
            assert_invalid(r, "/fields/0");
        }
    }
}

/// Where the four properties the issue wants really are today: `item.get`, one item per call.
#[test]
fn item_get_returns_transform_opacity_keys_and_fades() {
    let (h, _, picture, sound) = edited();
    let visual = &h.query("item.get", json!({"item": picture})).unwrap()["visual"];
    assert_eq!(visual["transform"]["scale"]["x"], 1.78);
    assert_eq!(visual["transform"]["position"]["x"], -120.0);
    // A keyed property arrives as `{"keyframes": [...]}`, so the keys come with it.
    let keyframes = visual["opacity"]["keyframes"].as_array().unwrap();
    assert_eq!(keyframes.len(), 2);
    assert_eq!(keyframes[0]["t"], 0);
    assert_eq!(keyframes[1]["t"], ONE_SECOND);
    assert_eq!(keyframes[1]["value"], 1.0);
    for group in ["crop", "flip", "blend_mode"] {
        assert!(!visual[group].is_null(), "{group}");
    }

    let audio = &h.query("item.get", json!({"item": sound})).unwrap()["audio"];
    assert_eq!(audio["fade_in"]["duration"], HALF_SECOND);
    assert_eq!(audio["fade_in"]["curve"], "equal_power");
    assert_eq!(audio["fade_out"]["duration"], ONE_SECOND);
    assert_eq!(audio["fade_out"]["curve"], "equal_power");
}

/// `item.get` reads exactly one item: there is no batch form, so an agent that wants the
/// properties of N items pays N calls. This is #354's cost, pinned.
#[test]
fn item_get_reads_one_item_only() {
    let (h, _, picture, sound) = edited();
    assert_code(h.query("item.get", json!({"items": [picture, sound]})), "invalid");
    // `fields` narrows one item's result; it does not widen it to more items.
    let narrowed = h
        .query("item.get", json!({"item": picture, "fields": ["visual"]}))
        .unwrap();
    assert!(!narrowed["visual"].is_null());
    for section in ["name", "source", "audio"] {
        assert!(narrowed.get(section).is_none(), "{section}");
    }
}
