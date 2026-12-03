// SPDX-License-Identifier: GPL-3.0-or-later
//! The text pass on a headless device (WP-3A.05). Font: `cutweave-text/tests/fonts/
//! BebasNeue-Regular.ttf` (OFL-1.1, committed for WP-3A.02). The device is the one
//! `CUTWEAVE_GPU` selects, software by default (see `tests.rs`).
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::manual_midpoint,
    clippy::similar_names,
    clippy::float_cmp
)]

use std::sync::Arc;

use cutweave_model::text::{RichText, TextItem, TextStyle, TextStyleRef};
use cutweave_model::{Color, Duration, ItemId, Time, TrackId};
use cutweave_text::fonts::{FontDb, FontSource};

use super::tests::{compositor, identity, scene, serial};
use super::*;
use crate::frame::{FrameError, FrameSource, VideoFrame};
use crate::graph::Target;
use crate::image::Image;
use crate::scene::{BlendMode, Crop, Flip, FrameRequest, SceneDescription, TextLayer};

const BEBAS: &[u8] = include_bytes!("../../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");

/// A frame source with fonts and no pictures.
struct Fonts(Arc<FontDb>);

impl Fonts {
    /// The one font set of the tests. The same `Arc` comes back every time, as the engine's
    /// cached font set does, so the atlas is never even told the set changed (a different `Arc`
    /// makes it remap its glyphs onto the new ids, not forget them; see `Atlas::set_fonts`).
    fn bebas() -> Fonts {
        static SET: std::sync::OnceLock<Arc<FontDb>> = std::sync::OnceLock::new();
        Fonts(Arc::clone(SET.get_or_init(|| {
            let mut db = FontDb::new();
            db.add_data(BEBAS.to_vec(), FontSource::Bundled).unwrap();
            Arc::new(db)
        })))
    }
}

impl FrameSource for Fonts {
    fn frame(&self, _: &FrameRequest) -> Result<Arc<VideoFrame>, FrameError> {
        Err(FrameError::Unavailable("no pictures".into()))
    }

    fn fonts(&self) -> Option<Arc<FontDb>> {
        Some(Arc::clone(&self.0))
    }
}

fn style() -> TextStyle {
    let mut s = TextStyle::default();
    s.font.family = "Bebas Neue".into();
    s.font.weight = 400;
    s.size = 160.0.into();
    s.shadows.clear();
    s
}

fn layer(text: &str, style: TextStyle, n: u128) -> TextLayer {
    let mut item = TextItem::new(
        ItemId::from_u128(n),
        Time::ZERO,
        Duration::from_secs(5).unwrap(),
        RichText::plain(text),
    );
    item.style = TextStyleRef::Inline {
        style: Box::new(style),
    };
    TextLayer {
        item: item.id,
        track: TrackId::from_u128(n),
        below: 0,
        content: Arc::new(item),
        time: Time::ZERO,
        transform: identity(),
        opacity: 1.0,
        blend: BlendMode::Normal,
        crop: Crop::default(),
        flip: Flip::default(),
    }
}

fn text_scene(w: u32, h: u32, bg: Color, texts: Vec<TextLayer>) -> SceneDescription {
    let mut s = scene(w, h, bg, Vec::new());
    s.texts = texts;
    s
}

fn render_text(c: &mut Compositor, s: &SceneDescription, w: u32, h: u32) -> Image {
    let f = c
        .render(s, &Fonts::bebas(), Target::rgba8(w, h))
        .expect("render");
    f.into_image().expect("CPU target")
}

/// Writes `image` as a PNG into `CUTWEAVE_TEXT_DUMP` when it is set (for looking at).
fn dump(name: &str, image: &Image) {
    if let Ok(dir) = std::env::var("CUTWEAVE_TEXT_DUMP") {
        let mut png = Vec::new();
        crate::encode::encode_png(image, &mut png).unwrap();
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png).unwrap();
    }
}

#[test]
fn a_title_is_drawn() {
    let _g = serial();
    let Some(mut c) = compositor() else { return };
    let black = Color::rgb(0, 0, 0);
    let s = text_scene(1280, 720, black, vec![layer("Ag@%", style(), 1)]);
    let img = render_text(&mut c, &s, 1280, 720);
    dump("smoke", &img);
    let lit = img
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 128 && p[1] > 128 && p[2] > 128)
        .count();
    assert!(lit > 5_000, "only {lit} white pixels");
}

// ----- golden frames: style combinations, preview == export, determinism ----------------------

use cutweave_model::Vec2;
use cutweave_model::text::{
    Background, BackgroundMode, Fill, Glow, GradientStop, Run, RunStyle, Shadow, Stroke,
    StrokeJoin, StrokeOrder,
};

use crate::golden::{GoldenStore, Verdict, update_requested};

const GW: u32 = 640;
const GH: u32 = 360;
const SLATE: Color = Color {
    r: 22,
    g: 26,
    b: 36,
    a: 255,
};

fn stroke(width: f64, join: StrokeJoin, color: Color, order: StrokeOrder) -> Stroke {
    Stroke {
        width,
        join,
        color,
        order,
    }
}

fn shadow(x: f64, y: f64, blur: f64, color: Color) -> Shadow {
    Shadow {
        offset: Vec2::new(x, y),
        blur,
        color,
    }
}

fn stops(list: &[(f64, Color)]) -> Vec<GradientStop> {
    list.iter()
        .map(|&(at, color)| GradientStop { at, color })
        .collect()
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color { r, g, b, a }
}

/// Fifteen style combinations, each one title on `SLATE`. Sizes are reference pixels (a
/// canvas with a 1080 shorter side), so 240 is an 80 px title on the 360-line golden canvas.
fn combos() -> Vec<(&'static str, Vec<TextLayer>)> {
    let white = Color::rgb(255, 255, 255);
    let red = Color::rgb(230, 40, 60);
    let gold = Color::rgb(255, 196, 0);
    let blue = Color::rgb(40, 120, 255);
    let ink = Color::rgb(10, 10, 20);
    let one = |name, text: &str, f: &dyn Fn(&mut TextStyle)| {
        let mut s = style();
        s.size = 240.0.into();
        f(&mut s);
        (name, vec![layer(text, s, 1)])
    };
    let mut out = vec![
        one("text_fill", "Title", &|_| {}),
        one("text_outline_miter", "Title", &|s| {
            s.strokes = vec![stroke(14.0, StrokeJoin::Miter, red, StrokeOrder::Behind)];
        }),
        one("text_outline_round", "Title", &|s| {
            s.strokes = vec![stroke(14.0, StrokeJoin::Round, red, StrokeOrder::Behind)];
        }),
        one("text_outline_bevel", "Title", &|s| {
            s.strokes = vec![stroke(14.0, StrokeJoin::Bevel, red, StrokeOrder::Behind)];
        }),
        one("text_outline_two_strokes", "Title", &|s| {
            s.strokes = vec![
                stroke(22.0, StrokeJoin::Round, ink, StrokeOrder::Behind),
                stroke(10.0, StrokeJoin::Miter, gold, StrokeOrder::Behind),
            ];
        }),
        one("text_outline_over", "Title", &|s| {
            s.fill = Fill::solid(gold);
            s.strokes = vec![stroke(10.0, StrokeJoin::Round, ink, StrokeOrder::Over)];
        }),
        one("text_shadow_soft", "Title", &|s| {
            s.shadows = vec![shadow(0.0, 10.0, 16.0, rgba(0, 0, 0, 200))];
        }),
        one("text_shadow_hard", "Title", &|s| {
            s.shadows = vec![shadow(14.0, 14.0, 0.0, red), shadow(7.0, 7.0, 0.0, blue)];
        }),
        one("text_glow", "Title", &|s| {
            s.fill = Fill::solid(Color::rgb(220, 250, 255));
            s.glow = Some(Glow {
                radius: 30.0,
                color: Color::rgb(0, 200, 255),
                intensity: 1.4,
            });
        }),
        one("text_outline_shadow_glow", "Title", &|s| {
            s.strokes = vec![stroke(10.0, StrokeJoin::Round, blue, StrokeOrder::Behind)];
            s.shadows = vec![shadow(10.0, 12.0, 14.0, rgba(0, 0, 0, 220))];
            s.glow = Some(Glow {
                radius: 26.0,
                color: Color::rgb(255, 120, 0),
                intensity: 1.0,
            });
        }),
        one("text_gradient_linear", "Title", &|s| {
            s.fill = Fill::Linear {
                angle: 90.0,
                stops: stops(&[(0.0, gold), (0.5, red), (1.0, blue)]),
            };
        }),
        one("text_gradient_radial", "Title", &|s| {
            s.fill = Fill::Radial {
                center: Vec2::new(0.5, 0.5),
                radius: 0.6,
                stops: stops(&[(0.0, white), (1.0, blue)]),
            };
        }),
        one("text_box_block", "Title", &|s| {
            s.background = Some(Background {
                color: rgba(200, 30, 60, 230),
                padding: 36.0,
                radius: 28.0,
                mode: BackgroundMode::Block,
            });
        }),
        one("text_box_pill_two_lines", "Big title\nsecond", &|s| {
            s.size = 170.0.into();
            s.background = Some(Background {
                color: rgba(250, 250, 250, 235),
                padding: 24.0,
                radius: 90.0,
                mode: BackgroundMode::PerLine,
            });
            s.fill = Fill::solid(ink);
        }),
    ];
    // Placement: rotated, scaled and half transparent.
    let mut moving = style();
    moving.size = 240.0.into();
    moving.strokes = vec![stroke(10.0, StrokeJoin::Round, red, StrokeOrder::Behind)];
    let mut moved = layer("Title", moving, 1);
    moved.transform.rotation_deg = -12.0;
    moved.transform.scale = Vec2::new(0.8, 0.8);
    moved.transform.position = Vec2::new(0.1, -0.05);
    moved.opacity = 0.6;
    out.push(("text_transform_opacity", vec![moved]));
    // A per-run colour.
    let mut run_style = style();
    run_style.size = 240.0.into();
    let mut run = layer("x", run_style, 1);
    let mut item = (*run.content).clone();
    item.content = RichText {
        runs: vec![
            Run::plain("Ti"),
            Run {
                text: "tle".into(),
                style: Some(RunStyle {
                    fill: Some(Fill::solid(gold)),
                    ..RunStyle::default()
                }),
            },
        ],
    };
    run.content = Arc::new(item);
    out.push(("text_run_colour", vec![run]));
    out
}

fn compositor_in(mode: cutweave_text::msdf::Mode) -> Option<Compositor> {
    let choice = AdapterChoice::from_env_or(AdapterChoice::Software);
    let options = CompositorOptions {
        text_mode: mode,
        ..CompositorOptions::default()
    };
    GpuContext::new(&choice)
        .and_then(|ctx| Compositor::new(ctx, options))
        .ok()
}

#[test]
fn style_combinations_match_goldens_and_preview_equals_export() {
    let _g = serial();
    let Some(mut export) = compositor() else {
        return;
    };
    let Some(mut preview) = compositor_in(cutweave_text::msdf::Mode::Preview) else {
        return;
    };
    let store = GoldenStore::workspace();
    let update = update_requested();
    let key = export.context().info().key.clone();
    let cases = combos();
    assert!(cases.len() >= 12, "{} combinations", cases.len());
    let mut failures = Vec::new();
    for (name, texts) in cases {
        let s = text_scene(GW, GH, SLATE, texts);
        let img = render_text(&mut export, &s, GW, GH);
        dump(name, &img);
        // Determinism: a second render, on a warm atlas, is bit-identical.
        if render_text(&mut export, &s, GW, GH) != img {
            failures.push(format!("{name}: not deterministic"));
        }
        // Preview == export: once the preview's atlas has every glyph (it generates them in the
        // background and draws nothing for a glyph that is not there yet) its frame is
        // bit-identical to the export's, which waited for them.
        let mut shown = render_text(&mut preview, &s, GW, GH);
        for _ in 0..400 {
            if preview.text_atlas_stats().is_some_and(|s| s.pending == 0) {
                shown = render_text(&mut preview, &s, GW, GH);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            shown = render_text(&mut preview, &s, GW, GH);
        }
        if shown != img {
            let (n, max) = img
                .data
                .iter()
                .zip(&shown.data)
                .fold((0usize, 0u8), |(n, m), (a, b)| {
                    (n + usize::from(a != b), m.max(a.abs_diff(*b)))
                });
            failures.push(format!(
                "{name}: preview differs from export in {n} bytes, by {max} at most; atlas {:?}",
                preview.text_atlas_stats()
            ));
        }
        let lit = img
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[..3] != [SLATE.r, SLATE.g, SLATE.b])
            .count();
        if lit < 2_000 {
            failures.push(format!(
                "{name}: only {lit} pixels differ from the background"
            ));
        }
        let r = store
            .check(&key, super::tests::FALLBACK_SET, name, &img, update)
            .expect("golden I/O");
        eprintln!("{key} {r}");
        match r.verdict {
            Verdict::BitIdentical | Verdict::WithinTolerance | Verdict::Updated => {}
            Verdict::Unavailable | Verdict::Missing
                if std::env::var("CI").is_err() && !super::tests::required() => {}
            _ => failures.push(format!("{key} {r}")),
        }
    }
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}

// ----- crop and flip (#376) --------------------------------------------------------------------

/// A title with an outline and a hard shadow down and to the right, so a flip and a crop are
/// plain to see: the shadow changes side with the flip and is cut with the glyphs.
fn crop_flip_style() -> TextStyle {
    let mut s = style();
    s.size = 240.0.into();
    s.strokes = vec![stroke(
        8.0,
        StrokeJoin::Round,
        Color::rgb(230, 40, 60),
        StrokeOrder::Behind,
    )];
    s.shadows = vec![shadow(16.0, 12.0, 0.0, Color::rgb(40, 120, 255))];
    s.fill = Fill::Linear {
        angle: 0.0,
        stops: stops(&[
            (0.0, Color::rgb(255, 196, 0)),
            (1.0, Color::rgb(255, 255, 255)),
        ]),
    };
    s
}

/// One text item on a text track of a `GW` x `GH` sequence on `SLATE`, from 0 for 5 s, with
/// `visual` changed by `f`; evaluated at `t` seconds.
fn evaluated(f: &dyn Fn(&mut cutweave_model::VisualProps), t: f64) -> SceneDescription {
    use cutweave_model::{
        FrameRate, Project, SampleRate, Sequence, SequenceFormat, SequenceId, Track, TrackKind,
    };
    let seq = SequenceId::from_u128(7);
    let track = TrackId::from_u128(8);
    let mut format = SequenceFormat::new(GW, GH, FrameRate::FPS_30, SampleRate::HZ_48_000);
    format.background = SLATE;
    let mut sequence = Sequence::new(seq, "Wipe", format);
    sequence.insert_track(0, Track::new(track, TrackKind::Text, "T1"));
    let mut item = (*layer("Title", crop_flip_style(), 9).content).clone();
    f(&mut item.visual);
    sequence
        .track_mut(&track)
        .unwrap()
        .items
        .insert(item.into());
    let mut project = Project::new("Wipe");
    project.sequences.insert(seq, sequence);
    let at = Time::from_flicks((t * 705_600_000.0).round() as i64).unwrap();
    crate::eval::evaluate(&project, seq, at).unwrap()
}

/// Columns `x` of `img` whose pixels all equal `colour` (alpha ignored).
fn column_is(img: &Image, x: u32, colour: Color) -> bool {
    (0..img.height).all(|y| {
        let o = ((y * img.width + x) * 4) as usize;
        img.data[o..o + 3] == [colour.r, colour.g, colour.b]
    })
}

/// #376: a crop masks a title without moving it, a flip mirrors it in place, and a keyframed
/// crop wipes it in, on the device and against goldens (`text_crop`, `text_flip`,
/// `text_crop_keyframed_{0,1,2}`); preview equals export for each.
#[test]
fn crop_and_flip_of_a_title_match_goldens_and_mean_what_a_pictures_do() {
    use cutweave_model::{Animatable, Interp, Keyframe, Keyframes};

    let _g = serial();
    let Some(mut c) = compositor() else { return };
    let store = GoldenStore::workspace();
    let update = update_requested();
    let key = c.context().info().key.clone();
    let mut failures = Vec::new();
    let mut golden = |c: &mut Compositor, name: &str, scene: &SceneDescription| {
        let img = render_text(c, scene, GW, GH);
        dump(name, &img);
        let r = store
            .check(&key, super::tests::FALLBACK_SET, name, &img, update)
            .expect("golden I/O");
        eprintln!("{key} {r}");
        match r.verdict {
            Verdict::BitIdentical | Verdict::WithinTolerance | Verdict::Updated => {}
            Verdict::Unavailable | Verdict::Missing
                if std::env::var("CI").is_err() && !super::tests::required() => {}
            _ => failures.push(format!("{key} {r}")),
        }
        img
    };

    // Uncropped and unflipped: what the crop and the flip are measured against.
    let plain_scene = text_scene(GW, GH, SLATE, vec![layer("Title", crop_flip_style(), 1)]);
    let plain = render_text(&mut c, &plain_scene, GW, GH);
    let lit = |img: &Image| {
        img.data
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[..3] != [SLATE.r, SLATE.g, SLATE.b])
            .count()
    };
    assert!(lit(&plain) > 5_000, "{}", lit(&plain));

    // A crop of the left 40% and the top 30%: those parts are gone, the rest is where it was,
    // to the pixel.
    let mut cropped = layer("Title", crop_flip_style(), 1);
    cropped.crop = Crop {
        left: 0.4,
        top: 0.3,
        right: 0.0,
        bottom: 0.0,
    };
    let crop_scene = text_scene(GW, GH, SLATE, vec![cropped.clone()]);
    let crop_img = golden(&mut c, "text_crop", &crop_scene);
    let input = crate::text::resolve(&cropped, (GW, GH), (GW, GH), &Fonts::bebas().0).unwrap();
    let [a, _, _, d, tx, ty] = input.matrix;
    let (cut_x, cut_y) = (a * input.clip[0] + tx, d * input.clip[1] + ty);
    assert!(cut_x > 0.0 && cut_y > 0.0, "{cut_x} {cut_y}");
    let mut kept = 0;
    for y in 0..GH {
        for x in 0..GW {
            let o = ((y * GW + x) * 4) as usize;
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if fx < cut_x - 1.0 || fy < cut_y - 1.0 {
                assert_eq!(
                    crop_img.data[o..o + 3],
                    [SLATE.r, SLATE.g, SLATE.b],
                    "({x}, {y}) is cut"
                );
            } else if fx > cut_x + 1.0 && fy > cut_y + 1.0 {
                assert_eq!(crop_img.data[o..o + 4], plain.data[o..o + 4], "({x}, {y})");
                kept += usize::from(plain.data[o..o + 3] != [SLATE.r, SLATE.g, SLATE.b]);
            }
        }
    }
    assert!(kept > 1_000, "only {kept} pixels of the title are left");

    // A horizontal flip: the mirror image about the box's centre, which is the frame's centre
    // here, shadow and gradient included.
    let mut flipped = layer("Title", crop_flip_style(), 1);
    flipped.flip = Flip {
        horizontal: true,
        vertical: false,
    };
    let flip_img = golden(
        &mut c,
        "text_flip",
        &text_scene(GW, GH, SLATE, vec![flipped]),
    );
    let mut off = 0usize;
    for y in 0..GH {
        for x in 0..GW {
            let o = ((y * GW + x) * 4) as usize;
            let m = ((y * GW + (GW - 1 - x)) * 4) as usize;
            let worst = (0..3)
                .map(|i| flip_img.data[o + i].abs_diff(plain.data[m + i]))
                .max()
                .unwrap_or(0);
            off += usize::from(worst > 2);
        }
    }
    assert!(
        off * 1000 < (GW * GH) as usize,
        "{off} pixels differ from the mirror image"
    );
    assert!(
        !column_is(&flip_img, GW / 2, SLATE),
        "the title stays in the middle"
    );

    // A crop keyframed across three times: the right edge wipes the title in over two seconds.
    let wipe = |v: &mut cutweave_model::VisualProps| {
        v.crop.right = Animatable::Keyframes(
            Keyframes::new(vec![
                Keyframe::new(Time::ZERO, 1.0, Interp::Linear),
                Keyframe::new(Time::from_secs(2).unwrap(), 0.0, Interp::Linear),
            ])
            .unwrap(),
        );
    };
    let mut shown = Vec::new();
    for (i, t) in [0.5, 1.0, 1.5].into_iter().enumerate() {
        let scene = evaluated(&wipe, t);
        let expected = 1.0 - t / 2.0;
        assert!((scene.texts[0].crop.right - expected).abs() < 1e-9);
        let img = golden(&mut c, &format!("text_crop_keyframed_{i}"), &scene);
        shown.push(lit(&img));
    }
    assert!(
        shown[0] < shown[1] && shown[1] < shown[2] && shown[2] < lit(&plain),
        "the wipe reveals more at each time: {shown:?} of {}",
        lit(&plain)
    );
    // Before the wipe starts nothing shows; after it ends, all of it.
    assert_eq!(lit(&render_text(&mut c, &evaluated(&wipe, 0.0), GW, GH)), 0);
    assert_eq!(render_text(&mut c, &evaluated(&wipe, 2.5), GW, GH), plain);

    // Preview equals export once the preview's atlas holds the glyphs.
    drop(c);
    let Some(mut preview) = compositor_in(cutweave_text::msdf::Mode::Preview) else {
        return;
    };
    let mut shown = render_text(&mut preview, &crop_scene, GW, GH);
    for _ in 0..400 {
        if preview.text_atlas_stats().is_some_and(|s| s.pending == 0) {
            shown = render_text(&mut preview, &crop_scene, GW, GH);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        shown = render_text(&mut preview, &crop_scene, GW, GH);
    }
    assert!(shown == crop_img, "preview differs from export");
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}

/// #429: a compositor switched to `Export` mode draws every glyph of the first frame that
/// asks for it (a paused frame), and back in `Preview` mode it does not wait.
#[test]
fn a_still_drawn_in_export_mode_has_every_glyph_on_a_cold_atlas() {
    let _g = serial();
    let Some(mut c) = compositor_in(cutweave_text::msdf::Mode::Preview) else {
        return;
    };
    let s = text_scene(GW, GH, SLATE, vec![layer("Paused", crop_flip_style(), 1)]);
    c.set_text_mode(cutweave_text::msdf::Mode::Export);
    let still = render_text(&mut c, &s, GW, GH);
    assert_eq!(c.text_atlas_stats().map(|s| s.pending), Some(0));
    assert_eq!(c.options().text_mode, cutweave_text::msdf::Mode::Export);
    // Back to playback: a title never seen before is not waited for (its glyphs are still
    // being generated when the frame is done).
    c.set_text_mode(cutweave_text::msdf::Mode::Preview);
    let other = text_scene(GW, GH, SLATE, vec![layer("QWXZJK", style(), 1)]);
    let _ = render_text(&mut c, &other, GW, GH);
    assert!(
        c.text_atlas_stats().is_some_and(|s| s.pending > 0),
        "{:?}",
        c.text_atlas_stats()
    );
    // One software device at a time (see `tests.rs`).
    drop(c);
    let Some(mut export) = compositor() else {
        return;
    };
    assert!(
        render_text(&mut export, &s, GW, GH) == still,
        "the still differs from an export"
    );
}

// ----- 4K crispness: the pass against an exact vector render ----------------------------------
//
// The harness is `cutweave-text/tests/msdf.rs`'s (an exact-area vector renderer and an SSIM),
// copied here because a test crate cannot import another's test module; only the drawing under
// test changed: the atlas drawn with the shader's arithmetic on the CPU is replaced by this
// pass's output on the device.

use cutweave_text::msdf::{Outline, Segment, V};

/// Exact-area coverage accumulation (the signed-area method of font-rs and stb_truetype v2).
struct Acc {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Acc {
    fn new(w: usize, h: usize) -> Acc {
        Acc {
            w: w + 2,
            h,
            a: vec![0.0; (w + 2) * h + 4],
        }
    }

    #[allow(clippy::float_cmp)]
    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if p0.1 == p1.1 {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 {
            (1.0, p0, p1)
        } else {
            (-1.0, p1, p0)
        };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        let y0 = p0.1.max(0.0) as usize;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        for y in y0..self.h.min(p1.1.ceil() as usize) {
            let ls = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xn = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < xn { (x, xn) } else { (xn, x) };
            let x0f = x0.floor();
            let x0i = x0f as i32;
            let x1c = x1.ceil();
            let x1i = x1c as i32;
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + xn) - x0f;
                self.a[ls + x0i as usize] += d - d * xmf;
                self.a[ls + x0i as usize + 1] += d * xmf;
            } else {
                let s = 1.0 / (x1 - x0);
                let x0fr = x0 - x0f;
                let a0 = 0.5 * s * (1.0 - x0fr) * (1.0 - x0fr);
                let x1fr = x1 - x1c + 1.0;
                let am = 0.5 * s * x1fr * x1fr;
                self.a[ls + x0i as usize] += d * a0;
                if x1i == x0i + 2 {
                    self.a[ls + x0i as usize + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - x0fr);
                    self.a[ls + x0i as usize + 1] += d * (a1 - a0);
                    for xi in x0i + 2..x1i - 1 {
                        self.a[ls + xi as usize] += d * s;
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.a[ls + (x1i - 1) as usize] += d * (1.0 - a2 - am);
                }
                self.a[ls + x1i as usize] += d * am;
            }
            x = xn;
        }
    }

    fn finish(self, w: usize) -> Vec<f32> {
        let mut out = vec![0.0; w * self.h];
        let mut acc = 0.0f32;
        for y in 0..self.h {
            for x in 0..self.w {
                acc += self.a[y * self.w + x];
                if x < w {
                    out[y * w + x] = acc.abs().min(1.0);
                }
            }
        }
        out
    }
}

/// A grayscale region of a larger canvas.
struct Gray {
    w: usize,
    h: usize,
    px: Vec<f32>,
}

fn flatten(seg: &Segment, out: &mut Vec<V>) {
    match *seg {
        Segment::Line(_, b) => out.push(b),
        Segment::Quad(..) | Segment::Cubic(..) => {
            for i in 1..=48 {
                out.push(seg.point(f64::from(i) / 48.0));
            }
        }
    }
}

/// The text as a vector render: every glyph's outline, flattened and filled exactly. `glyphs`
/// are `(glyph id, pen x in em)` on one baseline `base_y`, `size` pixels per em.
fn vector_reference(
    face: &ttf_parser::Face,
    glyphs: &[(u16, f64)],
    size: f64,
    base_y: f64,
    region: (i32, i32, usize, usize),
) -> Gray {
    let (rx, ry, w, h) = region;
    let mut acc = Acc::new(w, h);
    for &(g, pen) in glyphs {
        let Some(o) = Outline::from_face(face, g) else {
            continue;
        };
        for c in &o.contours {
            let mut pts = vec![c.edges[0].seg.point(0.0)];
            for e in &c.edges {
                flatten(&e.seg, &mut pts);
            }
            let map = |p: V| {
                (
                    ((pen + p.x) * size - f64::from(rx)) as f32,
                    (base_y - p.y * size - f64::from(ry)) as f32,
                )
            };
            for pair in pts.windows(2) {
                acc.line(map(pair[0]), map(pair[1]));
            }
            acc.line(map(*pts.last().unwrap()), map(pts[0]));
        }
    }
    Gray {
        w,
        h,
        px: acc.finish(w),
    }
}

/// Mean SSIM (Gaussian 11x11, sigma 1.5, L = 1, K = 0.01 and 0.03, valid region only).
fn ssim(a: &Gray, b: &Gray) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let (w, h) = (a.w, a.h);
    let k: Vec<f64> = {
        let raw: Vec<f64> = (-5..=5)
            .map(|i| (-f64::from(i * i) / (2.0 * 1.5 * 1.5)).exp())
            .collect();
        let s: f64 = raw.iter().sum();
        raw.iter().map(|v| v / s).collect()
    };
    let blur = |src: &dyn Fn(usize) -> f64| -> Vec<f64> {
        let (ow, oh) = (w - 10, h - 10);
        let mut tmp = vec![0.0; ow * h];
        for y in 0..h {
            for x in 0..ow {
                tmp[y * ow + x] = (0..11).map(|i| k[i] * src(y * w + x + i)).sum();
            }
        }
        let mut out = vec![0.0; ow * oh];
        for y in 0..oh {
            for x in 0..ow {
                out[y * ow + x] = (0..11).map(|i| k[i] * tmp[(y + i) * ow + x]).sum();
            }
        }
        out
    };
    let ma = blur(&|i| f64::from(a.px[i]));
    let mb = blur(&|i| f64::from(b.px[i]));
    let aa = blur(&|i| f64::from(a.px[i]) * f64::from(a.px[i]));
    let bb = blur(&|i| f64::from(b.px[i]) * f64::from(b.px[i]));
    let ab = blur(&|i| f64::from(a.px[i]) * f64::from(b.px[i]));
    let (c1, c2) = (0.01f64 * 0.01, 0.03f64 * 0.03);
    let mut sum = 0.0;
    for i in 0..ma.len() {
        let (va, vb, cov) = (
            aa[i] - ma[i] * ma[i],
            bb[i] - mb[i] * mb[i],
            ab[i] - ma[i] * mb[i],
        );
        sum += ((2.0 * ma[i] * mb[i] + c1) * (2.0 * cov + c2))
            / ((ma[i] * ma[i] + mb[i] * mb[i] + c1) * (va + vb + c2));
    }
    sum / ma.len() as f64
}

/// The sRGB transfer function (linear to encoded).
fn encode_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// White "Ag@%" at 3840 x 2160, 216 px (a 108 reference pixel title on a 4K canvas), drawn by the
/// pass, against the vector render, over the text's box plus 32 px. The picture is compared as
/// stored (sRGB encoded, the harder case: the dark end of an edge weighs more) and as light.
#[test]
fn ag_at_percent_at_4k_matches_the_vector_reference() {
    let _g = serial();
    let Some(mut c) = compositor() else { return };
    let (w, h) = (3840u32, 2160u32);
    let mut s = style();
    s.size = 108.0.into();
    let l = layer("Ag@%", s, 1);
    let fonts = Fonts::bebas();
    let scene = text_scene(w, h, Color::rgb(0, 0, 0), vec![l.clone()]);
    let started = std::time::Instant::now();
    let img = render_text(&mut c, &scene, w, h);
    println!(
        "4K frame with the title, cold: {:.0} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
    dump("ag_4k", &img);

    // The same layout the pass drew.
    let input = crate::text::resolve(&l, (w, h), (w, h), &fonts.0).expect("a layout");
    let [a, _, _, d, tx, ty] = input.matrix.map(f64::from);
    let size = f64::from(input.glyphs[0].size) * a;
    let base_y = d * f64::from(input.glyphs[0].origin[1]) + ty;
    let glyphs: Vec<(u16, f64)> = input
        .glyphs
        .iter()
        .map(|g| (g.key.glyph, (a * f64::from(g.origin[0]) + tx) / size))
        .collect();
    let left = a * f64::from(input.glyphs[0].origin[0]) + tx;
    let right = glyphs.last().map_or(left, |g| g.1 * size) + size;
    let region = (
        (left - 32.0) as i32,
        (base_y - size - 32.0) as i32,
        (right - left + 64.0) as usize,
        (size * 1.4 + 64.0) as usize,
    );
    let face = ttf_parser::Face::parse(BEBAS, 0).unwrap();
    let reference = vector_reference(&face, &glyphs, size, base_y, region);
    let (rx, ry, rw, rh) = region;
    let mut stored = Vec::with_capacity(rw * rh);
    let mut light = Vec::with_capacity(rw * rh);
    for y in 0..rh {
        for x in 0..rw {
            let o = ((ry as usize + y) * w as usize + rx as usize + x) * 4;
            let v = f32::from(img.data[o]) / 255.0;
            stored.push(v);
            light.push(crate::color::to_linear(f64::from(v), crate::color::Transfer::Srgb) as f32);
        }
    }
    let encoded_ref = Gray {
        w: rw,
        h: rh,
        px: reference.px.iter().map(|&v| encode_srgb(v)).collect(),
    };
    let encoded = ssim(
        &encoded_ref,
        &Gray {
            w: rw,
            h: rh,
            px: stored,
        },
    );
    let linear = ssim(
        &reference,
        &Gray {
            w: rw,
            h: rh,
            px: light,
        },
    );
    println!(
        "SSIM(Ag@%, 4K, 216 px) pass vs vector: {encoded:.5} as stored (sRGB), {linear:.5} as light"
    );
    assert!(encoded >= 0.99, "SSIM {encoded} (sRGB)");
    assert!(linear >= 0.99, "SSIM {linear} (linear)");
}

#[test]
fn a_cold_compositor_and_a_warm_one_draw_the_same_pixels() {
    let _g = serial();
    // One device at a time (several software devices at once crash the process, see tests.rs):
    // the first compositor is dropped before the second one is made.
    let cases = combos();
    let pick = |name: &str| {
        cases
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| t.clone())
            .unwrap()
    };
    let scenes: Vec<SceneDescription> = ["text_outline_shadow_glow", "text_box_pill_two_lines"]
        .iter()
        .map(|n| text_scene(GW, GH, SLATE, pick(n)))
        .collect();
    let first: Vec<Image> = {
        let Some(mut c) = compositor() else { return };
        scenes
            .iter()
            .map(|s| render_text(&mut c, s, GW, GH))
            .collect()
    };
    let Some(mut c) = compositor() else { return };
    // Cold, in the opposite order (so the atlas packs the glyphs in a different order).
    for (s, want) in scenes.iter().zip(&first).rev() {
        let got = render_text(&mut c, s, GW, GH);
        let (n, max) = got
            .data
            .iter()
            .zip(&want.data)
            .fold((0usize, 0u8), |(n, m), (a, b)| {
                (n + usize::from(a != b), m.max(a.abs_diff(*b)))
            });
        assert!(n == 0, "a new device differs in {n} bytes by {max} at most");
    }
    // And after the atlas has grown and been used by other text.
    let other = text_scene(
        GW,
        GH,
        SLATE,
        vec![layer("The quick brown fox", style(), 1)],
    );
    let _ = render_text(&mut c, &other, GW, GH);
    for (s, want) in scenes.iter().zip(&first) {
        assert!(
            render_text(&mut c, s, GW, GH) == *want,
            "a warm atlas differs"
        );
    }
}

/// Issue #327: text scales by the canvas's shorter side. A 16:9 canvas scales by its height,
/// exactly as before; a 9:16 one by its width, so a size is the same share of the frame's
/// shorter side in both. The old rule (height) made 9:16 text 1920/1080 = 1.78x too large.
#[test]
fn text_scales_by_the_shorter_side_of_the_canvas() {
    let fonts = Fonts::bebas();
    let glyph_size = |w: u32, h: u32| {
        let l = layer("Ag", style(), 1); // size 160 reference pixels
        let input = crate::text::resolve(&l, (w, h), (w, h), &fonts.0).expect("a layout");
        f64::from(input.glyphs[0].size)
    };
    // 16:9: shorter side = height = 360, scale 360/1080 = 1/3, unchanged from the height rule.
    let landscape = glyph_size(640, 360);
    assert!((landscape - 160.0 / 3.0).abs() < 1e-2, "{landscape}");
    // 9:16: shorter side = width = 360, the same scale. The height rule gave 160 * 640/1080 = 94.8.
    let vertical = glyph_size(360, 640);
    assert!((vertical - 160.0 / 3.0).abs() < 1e-2, "{vertical}");
    assert!((vertical - landscape).abs() < 1e-2);
    // A square canvas: either side.
    assert!((glyph_size(360, 360) - landscape).abs() < 1e-2);
}

/// Issue #327: a 26-character title in a box 85% of a 1080x1920 canvas wide wrapped to four
/// lines or more at the old height scale (1.78: 6 lines for a 240 px style in Bebas) and wraps to
/// fewer now (3), because the scale is 1.0. The box in output pixels is the same in both.
#[test]
fn a_vertical_title_wraps_less_than_it_did_at_the_height_scale() {
    use cutweave_model::text::TextBox;
    use cutweave_text::layout::{LayoutBox, LayoutStyle, layout, reference_scale};

    let fonts = Fonts::bebas();
    let mut s = style();
    s.size = 240.0.into();
    let resolved = LayoutStyle::at(&s, Time::ZERO);
    let rich = RichText::plain("Cutweave Shorts Title Test"); // 26 characters
    let text_box = TextBox {
        width: Some(0.85),
        height: None,
    };
    let canvas = (1080.0, 1920.0);

    let scale = reference_scale(canvas);
    assert!((scale - 1.0).abs() < 1e-12, "width 1080 / 1080: {scale}");
    let now = layout(
        &fonts.0,
        &rich,
        &resolved,
        LayoutBox::from_model(&text_box, canvas),
        scale,
    );
    // The box is 85% of the canvas width in output pixels at every scale.
    let box_px = now.text_box.width;
    assert!((box_px - 0.85 * 1080.0).abs() < 1e-6, "{box_px}");

    // The old rule: scale 1920/1080, the same box in output pixels (0.85 * 1080).
    let old_scale = 1920.0 / 1080.0;
    let old_box = LayoutBox {
        width: Some(0.85 * 1080.0 / old_scale),
        height: None,
    };
    let old = layout(&fonts.0, &rich, &resolved, old_box, old_scale);
    println!("lines: old {} now {}", old.lines.len(), now.lines.len());
    assert!(old.lines.len() >= 4, "{}", old.lines.len());
    assert!(now.lines.len() < old.lines.len(), "{}", now.lines.len());
}
