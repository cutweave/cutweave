// SPDX-License-Identifier: GPL-3.0-or-later
//! Layout benchmark (WP-3A.03): the acceptance figure is 1,000 glyphs laid out in under 2 ms.
//!
//! Run with `python scripts/gpu-lock.py -- cargo bench -p cutweave-text --bench layout` so it
//! does not share the machine with a render job. It needs the bundled fonts
//! (`cargo xtask fetch-fonts`) and measures nothing without them.

use std::hint::black_box;
use std::path::Path;

use criterion::{Criterion, criterion_group, criterion_main};
use cutweave_model::text::{AutoFit, RichText, TextStyle};
use cutweave_text::fonts::{FontDb, FontSource};
use cutweave_text::layout::{LayoutBox, LayoutStyle, layout};

/// The faces the benchmark lays out with.
const FILES: &[&str] = &["inter/Inter-Variable.ttf", "notosans/NotoSans-Variable.ttf"];

fn bundled() -> Option<FontDb> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut db = FontDb::new();
    for file in FILES {
        db.add_data(std::fs::read(dir.join(file)).ok()?, FontSource::Bundled)
            .ok()?;
    }
    Some(db)
}

/// About 1,000 glyphs of Latin text: 130 words of seven or eight letters.
fn thousand_glyphs() -> RichText {
    let words: Vec<String> = (0..130u32)
        .map(|i| {
            let n = 7 + i % 2;
            (0..n)
                .map(|j| char::from(b'a' + u8::try_from((i * 7 + j) % 26).unwrap_or(0)))
                .collect()
        })
        .collect();
    RichText::plain(words.join(" "))
}

fn style(size: f64, auto_fit: AutoFit) -> LayoutStyle {
    let mut style = TextStyle::default();
    style.size.set(size);
    style.auto_fit = auto_fit;
    LayoutStyle::from_style(&style)
}

fn bench(c: &mut Criterion) {
    let Some(db) = bundled() else {
        eprintln!("bundled fonts not fetched (cargo xtask fetch-fonts): skipping the bench");
        return;
    };
    let text = thousand_glyphs();
    let bx = LayoutBox::new(1600.0, 900.0);
    let glyphs = layout(&db, &text, &style(32.0, AutoFit::None), bx, 1.0)
        .glyphs
        .len();
    let mut group = c.benchmark_group("layout");
    group.bench_function(format!("latin_{glyphs}_glyphs"), |b| {
        b.iter(|| {
            black_box(layout(
                &db,
                black_box(&text),
                &style(32.0, AutoFit::None),
                bx,
                1.0,
            ))
        });
    });
    group.bench_function(format!("latin_{glyphs}_glyphs_auto_fit"), |b| {
        b.iter(|| {
            black_box(layout(
                &db,
                black_box(&text),
                &style(64.0, AutoFit::Shrink),
                bx,
                1.0,
            ))
        });
    });
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
