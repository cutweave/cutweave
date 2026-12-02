// SPDX-License-Identifier: GPL-3.0-or-later
//! #354 (found by WP-2I.06, #287): what `timeline.get` carries per item, and where the rest of
//! an item's properties are. The issue lists `name`, `transform`, `opacity`, `keyframes` and
//! `fades` as missing; `name` was already returned, and the other four now come with
//! `include` (ADR-0056).
//!
//! The first half of the file is the **default**: a read without `include` carries no item
//! property at any `depth` or `detail`, exactly as before the parameter existed. The second
//! half is `include` itself: only the properties away from their default, the same in both
//! detail levels, depth 2 only, and capped at [`MAX_INCLUDED_KEYS`] keys per call.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::needless_pass_by_value
)]

mod common;

use common::{H, P, assert_code, assert_invalid, insert_av};
use cutweave_model::ItemId;
use cutweave_ops::timeline::MAX_INCLUDED_KEYS;
use serde_json::{Value, json};

/// Half a second and one second in flicks (705,600,000 per second).
const HALF_SECOND: i64 = 352_800_000;
const ONE_SECOND: i64 = 705_600_000;

/// Property names that no `timeline.get` result carries anywhere **without `include`**. `gain`
/// and `pan` are left out of the list: a *track* has both, and this is about *items*.
/// `keyframes` is in the list because no item property reaches a default read; a *track* gain
/// may be keyed, so the fixture leaves track gain alone.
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
/// detail levels. The rest of the claim holds **of a read without `include`**: no depth and no
/// detail carries an item's transform, opacity, crop, flip, blend mode, audio, fades or keys.
/// This is the guard that `include` left the default alone.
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

/// `item.get` reads exactly one item: there is no batch form (the product owner declined one
/// alongside ADR-0056), so an agent that wants the *whole* of N items still pays N calls.
#[test]
fn item_get_reads_one_item_only() {
    let (h, _, picture, sound) = edited();
    assert_code(
        h.query("item.get", json!({"items": [picture, sound]})),
        "invalid",
    );
    // `fields` narrows one item's result; it does not widen it to more items.
    let narrowed = h
        .query("item.get", json!({"item": picture, "fields": ["visual"]}))
        .unwrap();
    assert!(!narrowed["visual"].is_null());
    for section in ["name", "source", "audio"] {
        assert!(narrowed.get(section).is_none(), "{section}");
    }
}

// ----- include (ADR-0056) ---------------------------------------------------------------------

/// `include: ["visual"]` returns the reframed clip's transform and its keyed opacity, and
/// **only** what is away from its default: no `crop`, `flip` or `blend_mode`, and no
/// `transform.rotation` or `anchor`, which nobody touched. The untouched sound clip carries no
/// `visual` object at all, which is what keeps a long timeline cheap.
#[test]
fn include_visual_returns_only_what_is_away_from_its_default() {
    let (h, p, _, _) = edited();
    let out = get(&h, p, json!({"depth": 2, "include": ["visual"]}));
    let listed = items(&out);

    let visual = &listed[0]["visual"];
    assert_eq!(visual["transform"]["scale"]["x"], 1.78);
    assert_eq!(visual["transform"]["position"]["x"], -120.0);
    for untouched in ["rotation", "anchor"] {
        assert!(
            visual["transform"].get(untouched).is_none(),
            "transform.{untouched} is at its default"
        );
    }
    // The keys come with it, in the shape `item.get` serves.
    let keyframes = visual["opacity"]["keyframes"].as_array().unwrap();
    assert_eq!(keyframes.len(), 2);
    assert_eq!(keyframes[1]["t"], ONE_SECOND);
    assert_eq!(keyframes[1]["value"], 1.0);
    for untouched in ["crop", "flip", "blend_mode"] {
        assert!(visual.get(untouched).is_none(), "{untouched}");
    }
    // Only what was asked for: `audio` is not in the result.
    assert!(listed[0].get("audio").is_none());
    assert!(listed[1].get("audio").is_none());
    // An item at every visual default has no `visual` object.
    assert!(listed[1].get("visual").is_none(), "{}", listed[1]);
}

/// `include: ["audio"]` returns the sound clip's two fades and nothing else: its gain and pan
/// are untouched, and the picture clip — a clip with default audio — carries no `audio` object.
#[test]
fn include_audio_returns_the_fades_that_were_set() {
    let (h, p, _, _) = edited();
    let out = get(&h, p, json!({"depth": 2, "include": ["audio"]}));
    let listed = items(&out);

    let audio = &listed[1]["audio"];
    assert_eq!(audio["fade_in"]["duration"], HALF_SECOND);
    assert_eq!(audio["fade_in"]["curve"], "equal_power");
    assert_eq!(audio["fade_out"]["duration"], ONE_SECOND);
    for untouched in ["gain", "pan"] {
        assert!(audio.get(untouched).is_none(), "{untouched}");
    }
    assert!(listed[1].get("visual").is_none(), "only audio was asked");
    assert!(listed[0].get("audio").is_none(), "{}", listed[0]);

    // Both sections together, in one read.
    let both = get(&h, p, json!({"depth": 2, "include": ["visual", "audio"]}));
    let listed = items(&both);
    assert!(!listed[0]["visual"].is_null());
    assert_eq!(listed[1]["audio"]["fade_in"]["duration"], HALF_SECOND);
}

/// `detail` decides how much of an item's structure is listed, `include` whether its properties
/// are: the two are independent, so the `visual` and `audio` objects are identical in a concise
/// read and a full one.
#[test]
fn include_is_the_same_in_both_detail_levels() {
    let (h, p, _, _) = edited();
    let read = |detail: &str| {
        get(
            &h,
            p,
            json!({"depth": 2, "detail": detail, "include": ["visual", "audio"]}),
        )
    };
    let (full, concise) = (read("full"), read("concise"));
    for (a, b) in items(&full).iter().zip(items(&concise)) {
        assert_eq!(a.get("visual"), b.get("visual"));
        assert_eq!(a.get("audio"), b.get("audio"));
    }
    // And concise is still smaller: `include` did not make it full.
    assert!(
        serde_json::to_string(&concise).unwrap().len()
            < serde_json::to_string(&full).unwrap().len()
    );
}

/// A read without `include` is untouched, and an empty `include` is the same read: it asks for
/// nothing, so nothing is added. The byte-identical default is why ADR-0056 could be additive.
#[test]
fn no_include_and_an_empty_include_read_the_same() {
    let (h, p, _, _) = edited();
    let wire = |extra: Value| serde_json::to_string(&get(&h, p, extra)).unwrap();
    let plain = wire(json!({"depth": 2}));
    assert_eq!(plain, wire(json!({"depth": 2, "include": []})));
    assert!(!plain.contains("\"visual\":"), "{plain}");
    assert!(!plain.contains("\"audio\":"), "{plain}");
    // A repeated section is a set, not a second copy.
    assert_eq!(
        wire(json!({"depth": 2, "include": ["visual"]})),
        wire(json!({"depth": 2, "include": ["visual", "visual"]})),
    );
}

/// `include` adds to listed items, and only depth 2 lists them: below that it is refused at
/// `/include`, like `range`, `limit` and `cursor`. An unknown section is refused too.
#[test]
fn include_is_refused_below_depth_2_and_for_an_unknown_section() {
    let (h, p, _, _) = edited();
    for depth in 0..=1 {
        assert_invalid(
            h.query(
                "timeline.get",
                json!({"sequence": p.sequence, "depth": depth, "include": ["visual"]}),
            ),
            "/include",
        );
    }
    assert_invalid(
        h.query(
            "timeline.get",
            json!({"sequence": p.sequence, "depth": 2, "include": ["source"]}),
        ),
        "/include/0",
    );
}

/// The key budget. A keyed property may hold up to `MAX_KEYFRAMES` keys *each*, so `include`
/// caps what one call may answer with: exactly `MAX_INCLUDED_KEYS` keys is allowed, one more is
/// refused at `/include`. The cap counts only the *included* properties of the *listed* items,
/// so the read without `include` still works and a narrower `range` is the way out — which is
/// what the error says.
#[test]
fn include_caps_the_keys_one_call_returns() {
    let (mut h, p) = H::project();
    let av = h.add_video("/m/take.mp4", 60, true);
    let (picture, _) = insert_av(&mut h, p, av, "0s");
    let still = h.add_image("/m/title.png");
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": still, "at": "70s",
               "duration": "4s"}),
    );
    let title: ItemId = common::id(&out["clips"][0]);

    // Exactly the budget, on one item: accepted.
    let opacity_keys = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| {
                let value = if i % 2 == 0 { 1.0_f64 } else { 0.0_f64 };
                json!({"t": format!("f:{i}"), "value": value})
            })
            .collect()
    };
    h.ok(
        "keyframe.set",
        json!({"item": picture, "prop": "opacity", "replace": true,
               "keys": opacity_keys(MAX_INCLUDED_KEYS)}),
    );
    let at_the_cap = get(&h, p, json!({"depth": 2, "include": ["visual"]}));
    assert_eq!(
        items(&at_the_cap)[0]["visual"]["opacity"]["keyframes"]
            .as_array()
            .unwrap()
            .len(),
        MAX_INCLUDED_KEYS
    );

    // One key more, anywhere in the read: refused.
    h.ok(
        "keyframe.set",
        json!({"item": title, "prop": "opacity",
               "keys": [{"t": "f:0", "value": 0.0}]}),
    );
    assert_invalid(
        h.query(
            "timeline.get",
            json!({"sequence": p.sequence, "depth": 2, "include": ["visual"]}),
        ),
        "/include",
    );

    // The cap is only on what `include` returns: the same read without it is fine, and so is
    // the narrower `range` the error asks for (the 60 s picture clip is left out, the title is
    // not), which is how an agent gets the properties it was after.
    h.query("timeline.get", json!({"sequence": p.sequence, "depth": 2}))
        .unwrap();
    let narrowed = get(
        &h,
        p,
        json!({"depth": 2, "include": ["visual"], "range": {"from": "65s"}}),
    );
    let listed = items(&narrowed);
    assert_eq!(listed.len(), 1, "{narrowed}");
    assert_eq!(listed[0]["id"], json!(title));
    assert_eq!(
        listed[0]["visual"]["opacity"]["keyframes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
