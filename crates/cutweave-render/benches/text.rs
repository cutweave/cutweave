// SPDX-License-Identifier: GPL-3.0-or-later
//! The text pass bench (WP-3A.05; arch §8, §19): the GPU time of the text pass itself, measured
//! with timestamp queries around its render pass ([`Compositor::last_text_gpu_ns`]), and the wall
//! time of the whole frame (evaluate-free: the graph is built once; execution + upload + the
//! glyph atlas lookups) for context.
//!
//! - `text/title_1080p`: one title at 1080p in the built-in `title` look (fill and a soft shadow,
//!   two draws of every glyph). Budget: at most 0.4 ms GPU.
//! - `text/title_1080p_full_stack`: the same with two outlines, two shadows, a glow and a box
//!   (eight draws of every glyph), as the worst case a style can ask for.
//! - `text/glyphs_1000_animated`: a 1,000 glyph caption block at 1080p whose glyphs are moved,
//!   scaled and turned every frame through the instance buffer, so the instance upload is paid
//!   too. Budget: under 1 ms GPU.
//!
//! The criterion time of each is the **GPU time** (`iter_custom`); the wall time per frame is
//! printed after the group. The adapter is `CUTWEAVE_GPU` (default `integrated`, the reference
//! iGPU class, else whatever exists). A device without timestamp queries skips the bench.
//!
//! Font: `crates/cutweave-text/tests/fonts/BebasNeue-Regular.ttf` (OFL-1.1).
//!
//! `cargo bench -p cutweave-render --bench text`

#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::cast_precision_loss
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use cutweave_model::text::{
    Background, BackgroundMode, Fill, Glow, RichText, Shadow, Stroke, StrokeJoin, StrokeOrder,
    TextBox, TextItem, TextStyle, TextStyleRef,
};
use cutweave_model::{Color, FrameRate, ItemId, SequenceId, Time, TrackId, Vec2};
use cutweave_render::gpu::{AdapterChoice, Compositor, CompositorOptions, GpuContext};
use cutweave_render::graph::{GraphOptions, RenderGraph, Target, build};
use cutweave_render::text::TextPassInput;
use cutweave_render::{
    BlendMode, Crop, Flip, FrameError, FrameRequest, FrameSource, LayerTransform, SceneDescription,
    TextLayer, VideoFrame,
};
use cutweave_text::fonts::{FontDb, FontSource};

const BEBAS: &[u8] = include_bytes!("../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");
const W: u32 = 1920;
const H: u32 = 1080;

struct Fonts(Arc<FontDb>);

impl FrameSource for Fonts {
    fn frame(&self, _: &FrameRequest) -> Result<Arc<VideoFrame>, FrameError> {
        Err(FrameError::Unavailable("no pictures".into()))
    }

    fn fonts(&self) -> Option<Arc<FontDb>> {
        Some(Arc::clone(&self.0))
    }
}

fn fonts() -> Fonts {
    let mut db = FontDb::new();
    db.add_data(BEBAS.to_vec(), FontSource::Bundled).unwrap();
    Fonts(Arc::new(db))
}

fn scene(text: &str, style: TextStyle, text_box: TextBox) -> SceneDescription {
    let mut item = TextItem::new(
        ItemId::from_u128(1),
        Time::ZERO,
        cutweave_model::Duration::from_secs(5).unwrap(),
        RichText::plain(text),
    );
    item.style = TextStyleRef::Inline {
        style: Box::new(style),
    };
    item.text_box = text_box;
    SceneDescription {
        sequence: SequenceId::from_u128(1),
        time: Time::ZERO,
        width: W,
        height: H,
        frame_rate: FrameRate::FPS_30,
        background: Color::rgb(20, 24, 32),
        background_node: None,
        layers: Vec::new(),
        texts: vec![TextLayer {
            item: item.id,
            track: TrackId::from_u128(1),
            below: 0,
            content: Arc::new(item),
            time: Time::ZERO,
            transform: LayerTransform {
                position: Vec2::ZERO,
                scale: Vec2::ONE,
                rotation_deg: 0.0,
                anchor: Vec2::new(0.5, 0.5),
            },
            opacity: 1.0,
            blend: BlendMode::Normal,
            crop: Crop::default(),
            flip: Flip::default(),
        }],
        audio: Vec::new(),
    }
}

fn base_style() -> TextStyle {
    let mut s = TextStyle::default();
    s.font.family = "Bebas Neue".into();
    s.font.weight = 400;
    s
}

fn compositor() -> Option<Compositor> {
    let ctx = GpuContext::new(&AdapterChoice::from_env_or(AdapterChoice::Integrated)).ok()?;
    eprintln!("adapter: {}", ctx.info().key);
    let options = CompositorOptions {
        text_timing: true,
        ..CompositorOptions::default()
    };
    let c = Compositor::new(ctx, options).ok()?;
    c.context().supports_timestamps().then_some(c)
}

/// Runs `graph` `iters` times (`touch` changes it before each run), returning the summed GPU
/// time of the text pass; prints the wall time per frame.
fn run(
    c: &mut Compositor,
    graph: &mut RenderGraph,
    iters: u64,
    mut touch: impl FnMut(&mut TextPassInput, u64),
    label: &str,
) -> Duration {
    let (mut gpu, mut wall) = (0u64, Duration::ZERO);
    for i in 0..iters {
        if let Some(t) = graph.texts.first_mut() {
            touch(Arc::make_mut(t), i);
        }
        let started = Instant::now();
        let _ = c.execute(graph).expect("render");
        wall += started.elapsed();
        gpu += c.last_text_gpu_ns().unwrap_or(0);
    }
    eprintln!(
        "{label}: wall {:.3} ms per frame (execute, with the blocking device wait)",
        wall.as_secs_f64() * 1e3 / iters.max(1) as f64
    );
    Duration::from_nanos(gpu)
}

fn bench(c: &mut Criterion) {
    let Some(mut comp) = compositor() else {
        eprintln!("skipping: no adapter with timestamp queries");
        return;
    };
    let source = fonts();
    let target = Target::Texture {
        width: W,
        height: H,
    };
    let mut group = c.benchmark_group("text");

    // One 1080p title in the built-in `title` look: fill and a soft shadow.
    let mut title = base_style();
    title.size = 96.0.into();
    let s = scene("Hello, world", title, TextBox::default());
    let mut graph = build(&s, target, &source, &GraphOptions::default()).unwrap();
    group.bench_function("title_1080p", |b| {
        b.iter_custom(|n| run(&mut comp, &mut graph, n, |_, _| {}, "title_1080p"));
    });

    // The most a style can ask for: two outlines, two shadows, a glow and a box.
    let mut full = base_style();
    full.size = 96.0.into();
    full.strokes = vec![
        Stroke {
            width: 10.0,
            join: StrokeJoin::Round,
            color: Color::rgb(0, 0, 0),
            order: StrokeOrder::Behind,
        },
        Stroke {
            width: 4.0,
            join: StrokeJoin::Miter,
            color: Color::rgb(255, 196, 0),
            order: StrokeOrder::Over,
        },
    ];
    full.shadows = vec![
        Shadow {
            offset: Vec2::new(6.0, 8.0),
            blur: 12.0,
            color: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 200,
            },
        },
        Shadow {
            offset: Vec2::new(0.0, 0.0),
            blur: 4.0,
            color: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 120,
            },
        },
    ];
    full.glow = Some(Glow {
        radius: 24.0,
        color: Color::rgb(0, 200, 255),
        intensity: 1.2,
    });
    full.background = Some(Background {
        color: Color {
            r: 0,
            g: 0,
            b: 0,
            a: 160,
        },
        padding: 30.0,
        radius: 24.0,
        mode: BackgroundMode::Block,
    });
    full.fill = Fill::solid(Color::rgb(255, 255, 255));
    let s = scene("Hello, world", full, TextBox::default());
    let mut graph = build(&s, target, &source, &GraphOptions::default()).unwrap();
    group.bench_function("title_1080p_full_stack", |b| {
        b.iter_custom(|n| {
            run(
                &mut comp,
                &mut graph,
                n,
                |_, _| {},
                "title_1080p_full_stack",
            )
        });
    });

    // 1,000 glyphs in a caption block, each moved, scaled and turned every frame.
    let mut block = base_style();
    block.size = 40.0.into();
    let words = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG ";
    let text: String = words.chars().cycle().take(1_100).collect();
    let s = scene(
        &text,
        block,
        TextBox {
            width: Some(0.9),
            height: None,
        },
    );
    let mut graph = build(&s, target, &source, &GraphOptions::default()).unwrap();
    let glyphs = graph.texts[0].glyphs.len();
    eprintln!("caption block: {glyphs} glyphs");
    assert!(glyphs >= 1_000, "{glyphs} glyphs");
    group.bench_function("glyphs_1000_animated", |b| {
        b.iter_custom(|n| {
            run(
                &mut comp,
                &mut graph,
                n,
                |t, frame| {
                    #[allow(clippy::cast_precision_loss)]
                    let phase = frame as f32 * 0.1;
                    for (i, g) in t.glyphs.iter_mut().enumerate() {
                        #[allow(clippy::cast_precision_loss)]
                        let k = i as f32 * 0.37 + phase;
                        g.offset = [k.sin() * 6.0, k.cos() * 6.0];
                        g.rotation = k.sin() * 0.3;
                        g.scale = [1.0 + 0.2 * k.cos(), 1.0 + 0.2 * k.cos()];
                        g.opacity = 0.6 + 0.4 * k.sin().abs();
                    }
                },
                "glyphs_1000_animated",
            )
        });
    });
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
