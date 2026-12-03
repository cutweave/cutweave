// SPDX-License-Identifier: GPL-3.0-or-later
//! Helpers shared by the integration tests.
#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::missing_panics_doc
)]

use cutweave_compose::{Compiled, FrameInput, Limits, QuickJsRuntime, SceneSize, Sources, compile};
use cutweave_model::FrameRate;

/// The §12 lower-third (WP-3B.02's example, compiled under `tsc --strict` there).
pub const LOWER_THIRD: &str =
    include_str!("../../../../packages/compose-runtime/examples/lower-third.tsx");
/// A 200-line title card using every `p` builder.
pub const TITLE_CARD: &str = include_str!("../fixtures/title-card.tsx");
/// 200 nodes, every one animated with spring, interpolate and random (the stress case).
pub const ANIMATED_200: &str = include_str!("../fixtures/animated-200.tsx");
/// 200 nodes laid out from a few shared animated values (a typical template).
pub const TYPICAL_200: &str = include_str!("../fixtures/typical-200.tsx");

pub fn rate(fps: u32) -> FrameRate {
    FrameRate::new(fps, 1).expect("rate")
}

pub fn hd() -> SceneSize {
    SceneSize::for_canvas(1920, 1080)
}

/// The input for `frame` of a 120-frame instance at 30 fps on a 1080p canvas.
pub fn at(frame: i64, props: &serde_json::Value) -> FrameInput<'_> {
    FrameInput {
        frame,
        frames: 120,
        rate: rate(30),
        size: hd(),
        props,
        seed: 7,
    }
}

pub fn compiled(source: &str) -> Compiled {
    match compile(&Sources::single("index.tsx", source)) {
        Ok(c) => c,
        Err(e) => panic!("does not compile: {e:#?}"),
    }
}

/// A runtime for `source` with the default limits, except a hard frame time of 5 s: these tests
/// check what frames contain, and a debug build on a machine busy with other builds can take
/// longer than 50 ms for a 200-node frame. Fuel still bounds every frame. The sandbox tests of
/// the time limits use [`Limits::default`].
pub fn runtime(source: &str) -> QuickJsRuntime {
    runtime_with(source, test_limits())
}

pub fn test_limits() -> Limits {
    Limits {
        hard_time: std::time::Duration::from_secs(5),
        ..Limits::default()
    }
}

pub fn runtime_with(source: &str, limits: Limits) -> QuickJsRuntime {
    match QuickJsRuntime::new(&compiled(source), limits) {
        Ok(r) => r,
        Err(e) => panic!("does not load: {e:#?}"),
    }
}

/// A composition whose render body is `body` (a function body over `ctx`, returning nodes).
pub fn render_body(body: &str) -> String {
    format!(
        "import {{ defineComposition, Rect, Group, Text }} from \"@cutweave/compose\";\n\
         export default defineComposition({{\n  id: \"t.case\",\n  duration: 1,\n  render: (ctx) => {{\n{body}\n  }},\n}});\n"
    )
}
