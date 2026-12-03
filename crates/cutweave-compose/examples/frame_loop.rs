// SPDX-License-Identifier: GPL-3.0-or-later
//! Evaluates many frames of one test composition and prints the wall time per frame. On a
//! machine busy with other work, run it under a CPU-time meter (the process's CPU time divided
//! by the frame count) to measure the frame's own cost: the criterion bench measures wall time,
//! which includes time the process spent descheduled.
//!
//! `cargo run --release -p cutweave-compose --example frame_loop -- typical-200 20000`
//! (`typical-200`, `animated-200` or `lower-third`).

#![allow(missing_docs, clippy::expect_used)]

use std::time::{Duration, Instant};

use cutweave_compose::{
    FrameInput, Limits, QuickJsRuntime, SceneRuntime, SceneSize, Sources, compile,
};
use cutweave_model::FrameRate;
use serde_json::json;

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_else(|| "typical-200".into());
    let frames: i64 = args.next().and_then(|n| n.parse().ok()).unwrap_or(10_000);
    let (source, props) = match name.as_str() {
        "animated-200" => (
            include_str!("../tests/fixtures/animated-200.tsx"),
            json!({}),
        ),
        "lower-third" => (
            include_str!("../../../packages/compose-runtime/examples/lower-third.tsx"),
            json!({ "name": "Ada", "title": "Analyst" }),
        ),
        _ => (include_str!("../tests/fixtures/typical-200.tsx"), json!({})),
    };
    let compiled = compile(&Sources::single("index.tsx", source)).expect("compiles");
    let limits = Limits {
        frame_cache: 0,
        hard_time: Duration::from_secs(5),
        ..Limits::default()
    };
    let mut rt = QuickJsRuntime::new(&compiled, limits).expect("loads");
    let rate = FrameRate::new(30, 1).expect("30 fps");
    let start = Instant::now();
    for i in 0..frames {
        let input = FrameInput {
            frame: i % 120,
            frames: 120,
            rate,
            size: SceneSize::for_canvas(1920, 1080),
            props: &props,
            seed: 7,
        };
        rt.try_eval(&input).expect("renders");
    }
    #[allow(clippy::cast_precision_loss)]
    let per_frame = start.elapsed().as_secs_f64() * 1e3 / frames as f64;
    println!("{name}: {frames} frames, {per_frame:.4} ms per frame (wall)");
}
