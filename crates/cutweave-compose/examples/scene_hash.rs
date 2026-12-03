// SPDX-License-Identifier: GPL-3.0-or-later
//! Prints one digest per test composition: the BLAKE3 of its frames' scene hashes, frames 0 to
//! 119 at 30 fps on a 1080p canvas. Run it in separate processes (or on other machines) and
//! compare: WBS 3B.03 wants the scene-graph hash identical across runs, and per platform across
//! machines (QuickJS uses the platform's libm).
//!
//! `cargo run --release -p cutweave-compose --example scene_hash`

#![allow(missing_docs, clippy::expect_used)]

use cutweave_compose::{
    FrameInput, Limits, QuickJsRuntime, SceneRuntime, SceneSize, Sources, compile,
};
use cutweave_model::FrameRate;
use serde_json::json;

fn main() {
    let cases = [
        (
            "lower-third",
            include_str!("../../../packages/compose-runtime/examples/lower-third.tsx"),
            json!({ "name": "Ada", "title": "Analyst" }),
        ),
        (
            "title-card",
            include_str!("../tests/fixtures/title-card.tsx"),
            json!({ "logo": "logo-1" }),
        ),
        (
            "animated-200",
            include_str!("../tests/fixtures/animated-200.tsx"),
            json!({}),
        ),
        (
            "typical-200",
            include_str!("../tests/fixtures/typical-200.tsx"),
            json!({}),
        ),
    ];
    let rate = FrameRate::new(30, 1).expect("30 fps");
    // Content, not speed: a machine busy with builds can deschedule a frame past the 50 ms
    // watchdog. The fuel budget still bounds every frame.
    let limits = Limits {
        frame_cache: 0,
        hard_time: std::time::Duration::from_secs(5),
        ..Limits::default()
    };
    for (name, source, props) in cases {
        let compiled = compile(&Sources::single("index.tsx", source)).expect("compiles");
        let mut rt = QuickJsRuntime::new(&compiled, limits).expect("loads");
        let mut digest = blake3::Hasher::new();
        for frame in 0..120 {
            let input = FrameInput {
                frame,
                frames: 120,
                rate,
                size: SceneSize::for_canvas(1920, 1080),
                props: &props,
                seed: 7,
            };
            let scene = rt.try_eval(&input).expect("renders");
            digest.update(&scene.hash().0);
        }
        println!("{name}: {}", digest.finalize().to_hex());
    }
}
