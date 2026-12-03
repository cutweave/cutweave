// SPDX-License-Identifier: GPL-3.0-or-later
//! Determinism (WBS 3B.03: the scene-graph hash is identical across runs). Three independent
//! runtimes evaluate the same frames, in order, in reverse and shuffled, with the frame cache
//! off, and must agree on every frame's hash. The `scene_hash` example prints the same digest
//! from a separate process, for comparing processes and machines.
//!
//! QuickJS uses the platform's libm (`Math.sin`, `Math.exp`), which can differ in the last bit
//! between Windows, macOS and Linux (S4b finding 17), so hashes are compared per platform.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::{ANIMATED_200, LOWER_THIRD, TITLE_CARD, TYPICAL_200, at, runtime_with};
use cutweave_compose::{Limits, SceneHash, SceneRuntime};
use serde_json::json;

/// The frame hashes of `source` for `frames`, from a fresh runtime with no frame cache.
fn hashes(source: &str, props: &serde_json::Value, frames: &[i64]) -> Vec<(i64, SceneHash)> {
    let limits = Limits {
        frame_cache: 0,
        ..common::test_limits()
    };
    let mut rt = runtime_with(source, limits);
    let mut out: Vec<_> = frames
        .iter()
        .map(|&f| {
            let scene = rt.try_eval(&at(f, props)).expect("renders");
            (f, scene.hash())
        })
        .collect();
    out.sort_by_key(|(f, _)| *f);
    out
}

#[test]
fn three_runs_in_any_order_agree() {
    let forward: Vec<i64> = (0..120).collect();
    let backward: Vec<i64> = forward.iter().rev().copied().collect();
    let shuffled: Vec<i64> = (0..120).map(|i| (i * 37) % 120).collect();
    for (name, source, props) in [
        (
            "lower third",
            LOWER_THIRD,
            json!({ "name": "Ada", "title": "Analyst" }),
        ),
        ("title card", TITLE_CARD, json!({ "logo": "logo-1" })),
        ("animated 200", ANIMATED_200, json!({})),
        ("typical 200", TYPICAL_200, json!({})),
    ] {
        let a = hashes(source, &props, &forward);
        let b = hashes(source, &props, &backward);
        let c = hashes(source, &props, &shuffled);
        assert_eq!(a, b, "{name}: forward vs backward");
        assert_eq!(a, c, "{name}: forward vs shuffled");
        let distinct: std::collections::BTreeSet<_> = a.iter().map(|(_, h)| *h).collect();
        assert!(distinct.len() > 1, "{name}: the frames differ");
    }
}

#[test]
fn the_json_form_is_byte_identical_too() {
    let props = json!({});
    let limits = Limits {
        frame_cache: 0,
        ..common::test_limits()
    };
    let mut a = runtime_with(ANIMATED_200, limits);
    let mut b = runtime_with(ANIMATED_200, limits);
    for f in [0, 17, 59, 119] {
        let x = a.try_eval(&at(f, &props)).expect("a");
        let y = b.try_eval(&at(f, &props)).expect("b");
        assert_eq!(x.to_json(), y.to_json(), "frame {f}");
    }
}

#[test]
fn the_seed_changes_random_and_only_random() {
    let source = common::render_body("return <Rect w={ctx.random(\"w\") * 100} h={1} />;");
    let mut rt = common::runtime(&source);
    let props = json!({});
    let input = |seed| cutweave_compose::FrameInput {
        seed,
        ..at(0, &props)
    };
    let a = rt.try_eval(&input(1)).expect("seed 1");
    let a2 = rt
        .try_eval(&cutweave_compose::FrameInput {
            frame: 50,
            ..input(1)
        })
        .expect("frame 50");
    let b = rt.try_eval(&input(2)).expect("seed 2");
    assert_ne!(a.hash(), b.hash());
    assert_eq!(a.hash(), a2.hash(), "random does not depend on the frame");
}
