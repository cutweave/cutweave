// SPDX-License-Identifier: GPL-3.0-or-later
//! MSDF atlas benchmark (WP-3A.04): the acceptance figure is at least 2,000 glyphs per second of
//! generation. Throughput is reported per glyph, so criterion's `thrpt` line is glyphs/s.
//!
//! Run with `python scripts/gpu-lock.py -- cargo bench -p cutweave-text --bench msdf` so it does
//! not share the machine with a render job. It uses the font committed for the tests
//! (`tests/fonts/BebasNeue-Regular.ttf`); `Arial` from `C:\Windows\Fonts` is added when present.

#![allow(
    clippy::expect_used,
    reason = "a benchmark with no font has nothing to measure"
)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use cutweave_text::fonts::{FontDb, FontSource};
use cutweave_text::msdf::{Atlas, AtlasConfig, GlyphKey, Mode, Params, generate};

const BEBAS: &[u8] = include_bytes!("../tests/fonts/BebasNeue-Regular.ttf");

fn glyph_count(data: &[u8]) -> u16 {
    ttf_parser::Face::parse(data, 0).map_or(0, |f| f.number_of_glyphs().min(1000))
}

fn atlas_for(data: &[u8], cfg: AtlasConfig) -> (Atlas, Vec<GlyphKey>) {
    let mut db = FontDb::new();
    db.add_data(data.to_vec(), FontSource::Bundled)
        .expect("font");
    let font = db.faces().next().expect("face").id;
    let keys = (0..glyph_count(data))
        .map(|g| GlyphKey::new(font, g))
        .collect();
    (Atlas::new(db, cfg), keys)
}

fn bench(c: &mut Criterion) {
    let arial = std::fs::read("C:/Windows/Fonts/arial.ttf").ok();
    let mut fonts: Vec<(&str, &[u8])> = vec![("bebas", BEBAS)];
    if let Some(a) = &arial {
        fonts.push(("arial", a));
    }
    let mut g = c.benchmark_group("msdf");
    g.sample_size(10);
    for (name, data) in fonts {
        let n = glyph_count(data);
        g.throughput(Throughput::Elements(u64::from(n)));
        // One thread, no atlas: the generator alone.
        g.bench_function(format!("{name}/generate_single_thread"), |b| {
            b.iter(|| {
                for glyph in 0..n {
                    black_box(generate(data, 0, glyph, 0, Params::default(), 96));
                }
            });
        });
        // The atlas in export mode: generation threads, packing, in key order.
        g.bench_function(format!("{name}/atlas_export_pool"), |b| {
            b.iter_batched(
                || {
                    atlas_for(
                        data,
                        AtlasConfig {
                            mode: Mode::Export,
                            vram_budget: 512 << 20,
                            ..AtlasConfig::default()
                        },
                    )
                },
                |(mut atlas, keys)| {
                    atlas.begin_frame();
                    let _ = black_box(atlas.ensure(&keys));
                    atlas
                },
                BatchSize::PerIteration,
            );
        });
    }
    g.finish();

    // The per-frame cost of asking for glyphs that are already there (what the render thread
    // pays every frame) and of queueing ones that are not (preview).
    let (mut warm, keys) = atlas_for(
        BEBAS,
        AtlasConfig {
            mode: Mode::Export,
            ..AtlasConfig::default()
        },
    );
    warm.begin_frame();
    let _ = warm.ensure(&keys);
    let mut g = c.benchmark_group("msdf_frame");
    g.throughput(Throughput::Elements(keys.len() as u64));
    g.bench_function("ensure_all_resident", |b| {
        b.iter(|| {
            warm.begin_frame();
            black_box(warm.ensure(&keys))
        });
    });
    g.bench_function("ensure_preview_queue_cold", |b| {
        b.iter_batched(
            || {
                atlas_for(
                    BEBAS,
                    AtlasConfig {
                        mode: Mode::Preview,
                        ..AtlasConfig::default()
                    },
                )
            },
            |(mut atlas, keys)| {
                atlas.begin_frame();
                let r = black_box(atlas.ensure(&keys));
                (atlas, r)
            },
            BatchSize::PerIteration,
        );
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
