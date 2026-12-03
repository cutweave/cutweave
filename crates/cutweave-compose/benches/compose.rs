// SPDX-License-Identifier: GPL-3.0-or-later
//! The composition runtime's budgets (WP-3B.03, ADR-0012):
//!
//! * `transpile_200_line_tsx`: oxc, a 200-line TSX title card, under 50 ms;
//! * `eval_typical_200` and `eval_animated_200`: one frame of a 200-node scene (render in
//!   QuickJS, the host's read from the heap, the schema check and the subtree hashes), under
//!   1 ms; the typical template is ADR-0012's restated budget, the animated one (a spring, an
//!   eased interpolation and two random numbers per node) the stress case;
//! * `eval_lower_third`: the §12 example, for scale;
//! * `load_lower_third`: a cold start (sandbox, `@cutweave/compose`, hardening, the module).
//!
//! Frames go round 0..120 with the frame cache off, so every iteration renders.
//!
//! `cargo bench -p cutweave-compose --bench compose`

#![allow(missing_docs, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use cutweave_compose::{
    Compiled, FrameInput, Limits, QuickJsRuntime, SceneRuntime, SceneSize, Sources, compile,
};
use cutweave_model::FrameRate;
use serde_json::json;

const TITLE_CARD: &str = include_str!("../tests/fixtures/title-card.tsx");
const TYPICAL_200: &str = include_str!("../tests/fixtures/typical-200.tsx");
const ANIMATED_200: &str = include_str!("../tests/fixtures/animated-200.tsx");
const LOWER_THIRD: &str =
    include_str!("../../../packages/compose-runtime/examples/lower-third.tsx");

fn compiled(source: &str) -> Compiled {
    compile(&Sources::single("index.tsx", source)).expect("compiles")
}

fn transpile(c: &mut Criterion) {
    let sources = Sources::single("index.tsx", TITLE_CARD);
    c.bench_function("transpile_200_line_tsx", |b| {
        b.iter(|| black_box(compile(black_box(&sources)).expect("compiles")));
    });
}

fn eval(c: &mut Criterion) {
    // A machine busy with other builds can deschedule a frame past the 50 ms watchdog; the bench
    // measures frames, so it gives them room (fuel still bounds them).
    let limits = Limits {
        frame_cache: 0,
        hard_time: std::time::Duration::from_secs(5),
        ..Limits::default()
    };
    let rate = FrameRate::new(30, 1).expect("30 fps");
    let size = SceneSize::for_canvas(1920, 1080);
    for (name, source, props) in [
        ("eval_typical_200", TYPICAL_200, json!({})),
        ("eval_animated_200", ANIMATED_200, json!({})),
        (
            "eval_lower_third",
            LOWER_THIRD,
            json!({ "name": "Ada Lovelace", "title": "Analyst" }),
        ),
    ] {
        let mut rt = QuickJsRuntime::new(&compiled(source), limits).expect("loads");
        let mut frame = 0;
        c.bench_function(name, |b| {
            b.iter(|| {
                frame = (frame + 1) % 120;
                let input = FrameInput {
                    frame,
                    frames: 120,
                    rate,
                    size,
                    props: &props,
                    seed: 7,
                };
                black_box(rt.try_eval(&input).expect("renders"))
            });
        });
    }
}

fn load(c: &mut Criterion) {
    let lower_third = compiled(LOWER_THIRD);
    c.bench_function("load_lower_third", |b| {
        b.iter(|| black_box(QuickJsRuntime::new(&lower_third, Limits::default()).expect("loads")));
    });
}

criterion_group!(benches, transpile, eval, load);
criterion_main!(benches);
