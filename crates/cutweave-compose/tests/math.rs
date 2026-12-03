// SPDX-License-Identifier: GPL-3.0-or-later
//! `@cutweave/compose`'s motion helpers, run inside the sandbox on this platform's QuickJS and
//! libm, against WP-3B.02's reference tables (`packages/compose-runtime/fixtures/math.json`, an
//! independent implementation): every value within 1e-9, and every `ctx.random` value exact.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{at, runtime_with};
use cutweave_compose::{FrameInput, Limits, NodeKind, SceneRuntime};
use serde_json::{Value, json};

const FIXTURES: &str = include_str!("../../../packages/compose-runtime/fixtures/math.json");
const TOLERANCE: f64 = 1e-9;

/// A composition that evaluates every fixture case and returns the results as JSON text.
fn evaluator() -> String {
    format!(
        r#"import {{ defineComposition, Easing, interpolate, spring, Text }} from "@cutweave/compose";
const F: any = {FIXTURES};
export default defineComposition({{
  id: "t.math",
  duration: 1,
  render: (ctx) => {{
    const out: any = {{ easing: {{}}, cubicBezier: [], interpolate: [], spring: [], random: [] }};
    for (const name of Object.keys(F.easing)) {{
      out.easing[name] = F.easing[name].map(([t]: number[]) => (Easing as any)[name](t));
    }}
    for (const c of F.cubicBezier) {{
      const f = Easing.cubicBezier(c.points[0], c.points[1], c.points[2], c.points[3]);
      out.cubicBezier.push(c.values.map(([t]: number[]) => f(t)));
    }}
    for (const c of F.interpolate) {{
      const options: any = {{ clamp: c.clamp }};
      if (c.easing !== null) options.easing = (Easing as any)[c.easing];
      out.interpolate.push(c.samples.map(([x]: number[]) => interpolate(x, c.input, c.output, options)));
    }}
    for (const c of F.spring) {{
      out.spring.push(c.values.map(([frame]: number[]) =>
        spring({{ frame, fps: c.fps, from: c.from, to: c.to, stiffness: c.stiffness, damping: c.damping, mass: c.mass }})));
    }}
    for (const r of F.random) out.random.push(ctx.random(r.seed));
    return <Text>{{JSON.stringify(out)}}</Text>;
  }},
}});
"#
    )
}

fn results(seed: u32) -> Value {
    // Thousands of evaluations in one frame: more than a frame's default budget allows.
    let limits = Limits {
        hard_time: Duration::from_secs(30),
        load_time: Duration::from_secs(30),
        fuel: None,
        ..Limits::default()
    };
    let mut rt = runtime_with(&evaluator(), limits);
    let props = json!({});
    let input = FrameInput {
        seed,
        ..at(0, &props)
    };
    let scene = rt.try_eval(&input).expect("evaluates");
    let NodeKind::Text(t) = scene.nodes()[0].kind() else {
        panic!("text")
    };
    serde_json::from_str(&t.text).expect("JSON")
}

fn close(got: &Value, want: &Value, what: &str) {
    let (g, w) = (
        got.as_f64().expect("number"),
        want.as_f64().expect("number"),
    );
    assert!((g - w).abs() <= TOLERANCE, "{what}: got {g}, want {w}");
}

#[test]
fn the_helpers_match_the_reference_tables_in_quickjs() {
    let fixtures: Value = serde_json::from_str(FIXTURES).expect("fixtures");
    let out = results(0);
    for (name, table) in fixtures["easing"].as_object().expect("easing") {
        for (i, row) in table.as_array().expect("rows").iter().enumerate() {
            close(
                &out["easing"][name][i],
                &row[1],
                &format!("Easing.{name}({})", row[0]),
            );
        }
    }
    for (k, case) in fixtures["cubicBezier"]
        .as_array()
        .expect("cases")
        .iter()
        .enumerate()
    {
        for (i, row) in case["values"].as_array().expect("rows").iter().enumerate() {
            close(
                &out["cubicBezier"][k][i],
                &row[1],
                &format!("cubicBezier {k} at {}", row[0]),
            );
        }
    }
    for (k, case) in fixtures["interpolate"]
        .as_array()
        .expect("cases")
        .iter()
        .enumerate()
    {
        for (i, row) in case["samples"].as_array().expect("rows").iter().enumerate() {
            close(
                &out["interpolate"][k][i],
                &row[1],
                &format!("interpolate {k} at {}", row[0]),
            );
        }
    }
    for (k, case) in fixtures["spring"]
        .as_array()
        .expect("cases")
        .iter()
        .enumerate()
    {
        for (i, row) in case["values"].as_array().expect("rows").iter().enumerate() {
            close(
                &out["spring"][k][i],
                &row[1],
                &format!("spring {} at frame {}", case["name"], row[0]),
            );
        }
    }
}

#[test]
fn ctx_random_matches_the_reference_table_exactly() {
    let fixtures: Value = serde_json::from_str(FIXTURES).expect("fixtures");
    let rows = fixtures["random"].as_array().expect("rows");
    let mut items: Vec<u64> = rows
        .iter()
        .map(|r| r["item"].as_u64().expect("item"))
        .collect();
    items.sort_unstable();
    items.dedup();
    let mut checked = 0;
    for item in items {
        let out = results(u32::try_from(item).expect("u32"));
        for (i, row) in rows.iter().enumerate() {
            if row["item"].as_u64() == Some(item) {
                let (got, want) = (out["random"][i].as_f64(), row["value"].as_f64());
                assert_eq!(got, want, "item {item}, seed {}", row["seed"]);
                checked += 1;
            }
        }
    }
    assert_eq!(checked, rows.len());
}
