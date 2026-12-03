// SPDX-License-Identifier: GPL-3.0-or-later
//! The runtime end to end: compile, load, describe, evaluate, cache, fail gracefully.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::float_cmp)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    ANIMATED_200, LOWER_THIRD, TITLE_CARD, TYPICAL_200, at, hd, rate, render_body, runtime,
};
use cutweave_compose::scene::{Paint, Rect};
use cutweave_compose::{
    FrameInput, Limits, NodeKind, SceneRuntime, SceneSize, SceneWorker, Sources, codes, compile,
};
use cutweave_model::{BlendMode, Color};
use serde_json::json;

#[test]
fn the_lower_third_describes_itself() {
    let rt = runtime(LOWER_THIRD);
    let d = rt.description();
    assert_eq!(d.id, "acme.lower-third");
    assert_eq!(d.duration, 4.0);
    assert_eq!(
        d.props["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(d.props["required"], json!(["name", "title"]));
    assert_eq!(d.props["properties"]["accent"]["default"], "#7c5cff");
    assert_eq!(
        d.props["x-cutweave-ui"]["order"],
        json!(["name", "title", "accent"])
    );
}

#[test]
fn the_lower_third_renders_frames_0_60_119() {
    let mut rt = runtime(LOWER_THIRD);
    let props = json!({ "name": "Ada Lovelace", "title": "Analyst" });
    for frame in [0, 60, 119] {
        let f = rt.eval(&at(frame, &props));
        assert!(f.is_ok(), "frame {frame}: {:?}", f.error);
        let nodes = f.scene.nodes();
        assert_eq!(nodes.len(), 1);
        let NodeKind::Group { children, .. } = nodes[0].kind() else {
            panic!("a group")
        };
        assert_eq!(children.len(), 3);
        let NodeKind::Rect(Rect {
            w, radius, fill, ..
        }) = children[0].kind()
        else {
            panic!("a rect")
        };
        assert_eq!((*w, *radius), (520.0, 18.0));
        assert_eq!(*fill, Paint::Solid(Color::rgb(0x7c, 0x5c, 0xff)));
        let NodeKind::Text(t) = children[1].kind() else {
            panic!("text")
        };
        assert_eq!(t.text, "Ada Lovelace");
        assert_eq!((t.font.family.as_str(), t.font.weight), ("Inter", 700));
        assert_eq!(nodes[0].common().y, 1080.0 - 220.0);
    }
    // The spring starts at -400; the fade runs from frame 100 to 120.
    assert_eq!(rt.eval(&at(0, &props)).scene.nodes()[0].common().x, -400.0);
    let fading = rt.eval(&at(119, &props)).scene.nodes()[0].common().opacity;
    assert!((fading - 0.05).abs() < 1e-12, "{fading}");
}

#[test]
fn props_are_checked_before_a_frame_runs() {
    let mut rt = runtime(LOWER_THIRD);
    let f = rt.eval(&at(0, &json!({ "name": "Ada" })));
    let e = f.error.expect("missing title");
    assert_eq!(e.code, codes::PROPS);
    assert_eq!(e.path.as_deref(), Some("/"));
    let e = rt
        .try_eval(&at(
            0,
            &json!({ "name": "Ada", "title": "x", "accent": "purple" }),
        ))
        .expect_err("bad colour");
    assert_eq!((e.code, e.path.as_deref()), (codes::PROPS, Some("/accent")));
    let e = rt
        .try_eval(&at(
            0,
            &json!({ "name": "Ada", "title": "x", "colour": "#000000" }),
        ))
        .expect_err("unknown prop");
    assert!(
        e.message.contains("unknown prop \"colour\""),
        "{}",
        e.message
    );
}

#[test]
fn every_fixture_renders_with_its_defaults() {
    let props = json!({});
    for (name, source, nodes) in [
        ("title card", TITLE_CARD, None),
        ("animated 200", ANIMATED_200, Some(200)),
        ("typical 200", TYPICAL_200, Some(200)),
    ] {
        let mut rt = runtime(source);
        for frame in [0, 30, 60, 119] {
            let f = rt.eval(&at(frame, &props));
            assert!(f.is_ok(), "{name} frame {frame}: {:#?}", f.error);
            if let Some(n) = nodes {
                assert_eq!(f.scene.node_count(), n, "{name}");
            }
        }
    }
}

#[test]
fn the_frame_cache_returns_the_same_scene() {
    let mut rt = runtime(LOWER_THIRD);
    let props = json!({ "name": "a", "title": "b" });
    let first = rt.eval(&at(10, &props));
    assert!(!first.cached);
    let again = rt.eval(&at(10, &props));
    assert!(again.cached);
    assert!(Arc::ptr_eq(&first.scene, &again.scene));
    // Anything the frame depends on is part of the key.
    let other_seed = FrameInput {
        seed: 8,
        ..at(10, &props)
    };
    assert!(!rt.eval(&other_seed).cached);
    let other_props = json!({ "name": "a", "title": "c" });
    assert!(!rt.eval(&at(10, &other_props)).cached);
}

#[test]
fn unchanged_subtrees_keep_their_arc_between_frames() {
    let mut rt = runtime(&render_body(
        "return <Group><Rect w={10} h={10} fill=\"#123456\" /><Rect x={ctx.frame} w={5} h={5} /></Group>;",
    ));
    let props = json!({});
    let a = rt.eval(&at(1, &props)).scene;
    let b = rt.eval(&at(2, &props)).scene;
    let children = |s: &cutweave_compose::SceneGraph| match s.nodes()[0].kind() {
        NodeKind::Group { children, .. } => children.clone(),
        _ => panic!("group"),
    };
    let (ca, cb) = (children(&a), children(&b));
    assert!(Arc::ptr_eq(&ca[0], &cb[0]), "the static rect is shared");
    assert_eq!(ca[0].hash(), cb[0].hash());
    assert!(!Arc::ptr_eq(&ca[1], &cb[1]), "the moving rect is not");
    assert_ne!(a.hash(), b.hash());
}

#[test]
fn an_invalid_scene_is_reported_not_drawn() {
    let mut rt = runtime(&render_body(
        "return { type: \"rect\", w: 1, h: 1, colour: \"#fff\" };",
    ));
    let e = rt
        .try_eval(&at(0, &json!({})))
        .expect_err("unknown property");
    assert_eq!(e.code, codes::SCENE_INVALID);
    assert_eq!(e.path.as_deref(), Some("nodes/0 (rect)"));
    let mut rt = runtime(&render_body("return { type: \"rect\", w: NaN, h: 1 };"));
    let e = rt.try_eval(&at(0, &json!({}))).expect_err("NaN");
    assert!(e.message.contains("finite"), "{}", e.message);
    let mut rt = runtime(&render_body(
        "return { type: \"rect\", w: 1, h: 1, x: undefined };",
    ));
    rt.try_eval(&at(0, &json!({})))
        .expect("undefined reads as absent");
}

#[test]
fn blend_modes_and_effects_parse_into_model_types() {
    let mut rt = runtime(
        "import { defineComposition, EffectRef, Rect } from \"@cutweave/compose\";\n\
         export default defineComposition({ id: \"t.fx\", duration: 1, render: () => (\n\
           <EffectRef effect=\"cutweave.fx.gaussian-blur@1\" params={{ radius: 4 }} blend=\"soft_light\">\n\
             <Rect w={1} h={1} />\n\
           </EffectRef>) });\n",
    );
    let f = rt.eval(&at(0, &json!({})));
    let n = &f.scene.nodes()[0];
    assert_eq!(n.common().blend, BlendMode::SoftLight);
    let NodeKind::Effect(e) = n.kind() else {
        panic!("effect")
    };
    assert_eq!(e.effect.id(), "cutweave.fx.gaussian-blur");
    assert_eq!(e.effect.version(), Some(1));
    assert_eq!(e.params["radius"], 4.0);
}

#[test]
fn a_failure_gives_a_placeholder_and_the_next_frame_renders() {
    let mut rt = runtime(&render_body(
        "if (ctx.frame === 5) throw new RangeError(\"frame five\");\nreturn <Rect w={1} h={1} />;",
    ));
    let props = json!({});
    let bad = rt.eval(&at(5, &props));
    let e = bad.error.as_ref().expect("error");
    assert_eq!(e.code, codes::EXCEPTION);
    assert_eq!(e.message, "RangeError: frame five");
    assert_eq!(e.file.as_deref(), Some("index.tsx"));
    assert_eq!(e.line, Some(6));
    assert!(
        bad.scene.to_json().contains("CW0301"),
        "the overlay names the code"
    );
    assert!(rt.eval(&at(4, &props)).is_ok());
    assert!(rt.eval(&at(6, &props)).is_ok());
}

#[test]
fn errors_point_at_the_tsx_source() {
    let source = "import { defineComposition, interpolate } from \"@cutweave/compose\";\n\
                  type Unused = { a: number };\n\
                  export default defineComposition({\n\
                    id: \"t.throw\",\n\
                    duration: 1,\n\
                    render: (ctx) => {\n\
                      const v = interpolate(ctx.frame, [0], [1]);\n\
                      return null;\n\
                    },\n\
                  });\n";
    let mut rt = runtime(source);
    let e = rt
        .try_eval(&at(0, &json!({})))
        .expect_err("interpolate throws");
    assert_eq!(e.code, codes::EXCEPTION);
    assert!(
        e.message.starts_with("RangeError: interpolate()"),
        "{}",
        e.message
    );
    // QuickJS places a call's position inside its parentheses; the line is the call's.
    assert_eq!(e.line, Some(7), "{e:#?}");
    assert!(e.col.is_some_and(|c| (11..=44).contains(&c)), "{e:#?}");
    assert!(
        e.stack
            .iter()
            .any(|f| f.starts_with("render (index.tsx:7:")),
        "{:?}",
        e.stack
    );
}

#[test]
fn multi_file_compositions_load() {
    let sources = Sources::new(
        "index.tsx",
        [
            (
                "index.tsx".to_string(),
                "import { defineComposition } from \"@cutweave/compose\";\nimport { Bar } from \"./parts/bar\";\n\
                 export default defineComposition({ id: \"t.multi\", duration: 1, render: (ctx) => <Bar w={ctx.frame + 1} /> });\n"
                    .to_string(),
            ),
            (
                "parts/bar.tsx".to_string(),
                "import { Rect } from \"@cutweave/compose\";\nexport function Bar({ w }: { w: number }) {\n  return <Rect w={w} h={4} />;\n}\n"
                    .to_string(),
            ),
        ],
    );
    let compiled = compile(&sources).expect("compiles");
    let mut rt =
        cutweave_compose::QuickJsRuntime::new(&compiled, Limits::default()).expect("loads");
    let f = rt.eval(&at(9, &json!({})));
    let NodeKind::Rect(r) = f.scene.nodes()[0].kind() else {
        panic!("rect")
    };
    assert_eq!(r.w, 10.0);
}

#[test]
fn not_a_composition_is_a_definition_error() {
    let e = cutweave_compose::load("index.tsx", "export default { id: 1 };").expect_err("not one");
    assert_eq!(e[0].code, codes::DEFINITION, "{e:#?}");
    let e = cutweave_compose::load(
        "index.tsx",
        "import { defineComposition } from \"@cutweave/compose\";\n\
         export default defineComposition({ id: \"Bad Id\", duration: 1, render: () => null });\n",
    )
    .expect_err("bad id");
    assert_eq!(e[0].code, codes::EXCEPTION);
    assert_eq!(e[0].line, Some(2), "{e:#?}");
}

#[test]
fn check_pure_catches_module_state() {
    let mut pure = runtime(LOWER_THIRD);
    let props = json!({ "name": "a", "title": "b" });
    let inputs: Vec<_> = (0..5).map(|f| at(f, &props)).collect();
    pure.check_pure(&inputs).expect("pure");
    let mut impure = runtime(
        "import { defineComposition, Rect } from \"@cutweave/compose\";\nlet n = 0;\n\
         export default defineComposition({ id: \"t.impure\", duration: 1, render: () => <Rect w={++n} h={1} /> });\n",
    );
    let empty = json!({});
    let inputs: Vec<_> = (0..3).map(|f| at(f, &empty)).collect();
    assert_eq!(
        impure.check_pure(&inputs).expect_err("impure").code,
        codes::IMPURE
    );
}

#[test]
fn console_lines_come_back_with_the_frame() {
    let mut rt = runtime(&render_body(
        "console.log(\"frame\", ctx.frame, { a: 1 });\nfor (let i = 0; i < 100; i++) console.warn(i);\nreturn null;",
    ));
    let f = rt.eval(&at(3, &json!({})));
    assert!(f.is_ok());
    assert_eq!(f.logs[0].message, "frame 3 {\"a\":1}");
    assert_eq!(f.logs.len(), 51);
    assert_eq!(f.logs[50].message, "51 more console lines were dropped");
}

#[test]
fn a_slow_frame_is_a_warning() {
    let limits = Limits {
        soft_time: Duration::from_millis(1),
        ..Limits::default()
    };
    let mut rt = common::runtime_with(
        &render_body(
            "let s = 0; for (let i = 0; i < 1e5; i++) s += Math.sqrt(i); return <Rect w={1} h={s > 0 ? 1 : 2} />;",
        ),
        limits,
    );
    let f = rt.eval(&at(0, &json!({})));
    assert!(f.is_ok(), "{:?}", f.error);
    assert_eq!(f.warnings[0].code, codes::SLOW_FRAME, "{:?}", f.warnings);
}

#[test]
fn the_worker_renders_off_thread_and_survives_a_wedge() {
    let compiled = common::compiled(LOWER_THIRD);
    let mut w = SceneWorker::spawn(compiled, Limits::default()).expect("spawns");
    assert_eq!(w.description().id, "acme.lower-third");
    let props = json!({ "name": "a", "title": "b" });
    assert!(w.eval(&at(0, &props)).is_ok());

    // A native builtin the interrupt cannot stop outlives the watchdog: the caller gets a
    // placeholder right away and the worker is abandoned.
    let slow = common::compiled(&render_body(
        "const a = []; for (let i = 0; i < 400000; i++) a.push((i * 7919) % 400000);\n\
         a.sort(); a.sort((x, y) => 0); return null;",
    ));
    let mut w = SceneWorker::spawn(slow, Limits::default()).expect("spawns");
    w.set_watchdog(Duration::from_millis(1));
    let f = w.eval(&at(0, &json!({})));
    assert!(f.error.is_some());
    assert!(w.is_wedged());
    assert_eq!(
        w.eval(&at(1, &json!({})))
            .error
            .expect("still a placeholder")
            .code,
        codes::ENGINE
    );
}

#[test]
fn a_worker_reports_a_load_error() {
    let compiled = common::compiled("export default 1;");
    assert!(matches!(
        SceneWorker::spawn(compiled, Limits::default()),
        Err(cutweave_compose::WorkerError::Load(_))
    ));
}

#[test]
fn portrait_canvases_get_portrait_scenes() {
    let mut rt = runtime(&render_body(
        "return <Rect w={ctx.size.w} h={ctx.size.h} />;",
    ));
    let props = json!({});
    let input = FrameInput {
        size: SceneSize::for_canvas(720, 1280),
        ..at(0, &props)
    };
    let f = rt.eval(&input);
    let NodeKind::Rect(r) = f.scene.nodes()[0].kind() else {
        panic!("rect")
    };
    assert_eq!((r.w, r.h), (1080.0, 1920.0));
    let _ = (hd(), rate(30));
}

#[test]
fn a_full_frame_cache_forgets_the_oldest_frame() {
    let limits = Limits {
        frame_cache: 1,
        ..common::test_limits()
    };
    let mut rt = common::runtime_with(LOWER_THIRD, limits);
    let props = json!({ "name": "a", "title": "b" });
    assert!(!rt.eval(&at(1, &props)).cached);
    assert!(!rt.eval(&at(2, &props)).cached);
    assert!(rt.eval(&at(2, &props)).cached);
    assert!(!rt.eval(&at(1, &props)).cached, "frame 1 was evicted");
}

/// The default fuel (1,000 polls a frame) is far above what a heavy frame uses: the fully
/// animated 200-node scene stays under 10 polls a frame. Polls are counted, not timed, so this
/// holds on every machine.
#[test]
fn the_default_fuel_leaves_a_hundredfold_headroom() {
    let mut rt = runtime(ANIMATED_200);
    let props = json!({});
    let before = rt.polls();
    for frame in 0..30 {
        assert!(rt.eval(&at(frame, &props)).is_ok());
    }
    let per_frame = (rt.polls() - before) / 30;
    assert!(per_frame < 10, "{per_frame} polls a frame");
    let default_fuel = cutweave_compose::Limits::default()
        .fuel
        .expect("fuel by default");
    assert!(default_fuel >= 100 * 10, "{default_fuel}");
}
