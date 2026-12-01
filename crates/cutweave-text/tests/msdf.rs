// SPDX-License-Identifier: GPL-3.0-or-later
//! The MSDF atlas (WP-3A.04). Fonts: `tests/fonts/BebasNeue-Regular.ttf` (OFL-1.1, committed
//! for WP-3A.02); tests that want a colour or a more complex face use one from
//! `C:\Windows\Fonts` and skip when it is absent. No network.
//!
//! The harness at the bottom (`CpuFrame`, `vector_reference`, `ssim`) is what WP-3A.05 extends
//! into the end-to-end proof: lay out a title, ask the atlas for its glyphs, draw them with the
//! shader's arithmetic ([`cutweave_text::msdf::reference`]) and compare with the vector render.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::float_cmp,
    clippy::manual_midpoint,
    clippy::too_many_lines,
    missing_docs
)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cutweave_text::fonts::{FontDb, FontId, FontSource};
use cutweave_text::msdf::reference::{coverage, px_range, sample};
use cutweave_text::msdf::{
    Atlas, AtlasConfig, DirStore, FallbackReason, Generated, GlyphEntry, GlyphKey, GlyphKind, Mode,
    Outline, Params, Readiness, Segment, V, generate,
};

const BEBAS: &[u8] = include_bytes!("fonts/BebasNeue-Regular.ttf");

fn bebas_db() -> (FontDb, FontId) {
    let mut db = FontDb::new();
    db.add_data(BEBAS.to_vec(), FontSource::Bundled).unwrap();
    let id = db.faces().next().unwrap().id;
    (db, id)
}

/// The same bundled face, in a set that also carries a project font. A project face sorts before
/// every bundled one, so the bundled face is no longer `FontId(0)`: the font set changing under
/// a resident atlas, which is what the system-font scan finishing does (#323).
fn bebas_db_behind_a_project_font() -> (FontDb, FontId) {
    let mut db = FontDb::new();
    db.add_data(BEBAS.to_vec(), FontSource::Project).unwrap();
    db.add_data(BEBAS.to_vec(), FontSource::Bundled).unwrap();
    let id = db
        .faces()
        .find(|f| f.source == FontSource::Bundled)
        .unwrap()
        .id;
    (db, id)
}

fn glyph_of(c: char) -> u16 {
    let face = ttf_parser::Face::parse(BEBAS, 0).unwrap();
    face.glyph_index(c).unwrap().0
}

fn all_glyph_ids() -> Vec<u16> {
    let face = ttf_parser::Face::parse(BEBAS, 0).unwrap();
    (0..face.number_of_glyphs()).collect()
}

fn export_cfg() -> AtlasConfig {
    AtlasConfig {
        mode: Mode::Export,
        ..AtlasConfig::default()
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "cutweave-msdf-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    d
}

// ----------------------------------------------------------------------------------------
// The harness: a vector reference, the atlas drawn with the shader's arithmetic, and SSIM.
// ----------------------------------------------------------------------------------------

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
struct CpuFrame {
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

/// The text as a vector render: every glyph's outline, flattened and filled exactly.
fn vector_reference(
    face: &ttf_parser::Face,
    glyphs: &[(u16, f64)],
    size: f64,
    base: (f64, f64),
    region: (i32, i32, usize, usize),
) -> CpuFrame {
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
                    (base.0 + (pen + p.x) * size - f64::from(rx)) as f32,
                    (base.1 - p.y * size - f64::from(ry)) as f32,
                )
            };
            for pair in pts.windows(2) {
                acc.line(map(pair[0]), map(pair[1]));
            }
            acc.line(map(*pts.last().unwrap()), map(pts[0]));
        }
    }
    CpuFrame {
        w,
        h,
        px: acc.finish(w),
    }
}

/// The text drawn from the atlas with the shader's arithmetic.
fn atlas_render(
    atlas: &Atlas,
    keys_pen: &[(GlyphKey, f64)],
    size: f64,
    base: (f64, f64),
    region: (i32, i32, usize, usize),
) -> CpuFrame {
    let (rx, ry, w, h) = region;
    let mut px = vec![0.0f32; w * h];
    let pr = px_range(atlas.params(), size as f32);
    for &(key, pen) in keys_pen {
        let e = atlas.lookup(key);
        if e.kind != GlyphKind::Msdf {
            continue;
        }
        let p = e.metrics.plane;
        let left = base.0 + (pen + f64::from(p[0])) * size;
        let right = base.0 + (pen + f64::from(p[2])) * size;
        let top = base.1 - f64::from(p[3]) * size;
        let bottom = base.1 - f64::from(p[1]) * size;
        let page = atlas.page_bytes(e.page);
        let ps = atlas.texture_desc().width;
        for y in (top.floor() as i32).max(ry)..(bottom.ceil() as i32).min(ry + h as i32) {
            for x in (left.floor() as i32).max(rx)..(right.ceil() as i32).min(rx + w as i32) {
                let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                if fx < left || fx > right || fy < top || fy > bottom {
                    continue;
                }
                let u = e.uv[0] + ((fx - left) / (right - left)) as f32 * (e.uv[2] - e.uv[0]);
                let v = e.uv[1] + ((fy - top) / (bottom - top)) as f32 * (e.uv[3] - e.uv[1]);
                let t = sample(page, ps, ps, u, v);
                let c = coverage([t[0], t[1], t[2]], pr);
                let i = (y - ry) as usize * w + (x - rx) as usize;
                px[i] = px[i].max(c);
            }
        }
    }
    CpuFrame { w, h, px }
}

/// Mean SSIM (Gaussian 11x11, sigma 1.5, L = 1, K = 0.01 and 0.03, valid region only).
fn ssim(a: &CpuFrame, b: &CpuFrame) -> f64 {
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

// ----------------------------------------------------------------------------------------
// Acceptance: image quality.
// ----------------------------------------------------------------------------------------

/// "Ag@%" at 4K (3840 x 2160) through the atlas against the vector render. The title is 216 px
/// (a 108 reference pixel title on a 4K canvas), centred; SSIM is taken over the text's box plus
/// a 32 px margin (the rest of the frame is flat and would only dilute it).
#[test]
fn ag_at_percent_at_4k_ssim() {
    let score = ssim_of_ag_percent(BEBAS, "Bebas Neue");
    assert!(score >= 0.99, "SSIM {score}");
    // The same on a second, more typical face (curves, a hole in `A`, `g`'s loops) when the
    // machine has one.
    if let Ok(arial) = std::fs::read("C:/Windows/Fonts/arial.ttf") {
        let score = ssim_of_ag_percent(&arial, "Arial");
        assert!(score >= 0.99, "SSIM {score} (Arial)");
    }
}

fn ssim_of_ag_percent(data: &[u8], label: &str) -> f64 {
    let mut db = FontDb::new();
    db.add_data(data.to_vec(), FontSource::Bundled).unwrap();
    let font = db.faces().next().unwrap().id;
    let face = ttf_parser::Face::parse(data, 0).unwrap();
    let upem = f64::from(face.units_per_em());
    let text = ['A', 'g', '@', '%'];
    let size = 216.0;
    let mut pen = 0.0;
    let mut placed: Vec<(GlyphKey, f64)> = Vec::new();
    for c in text {
        let g = face.glyph_index(c).unwrap();
        placed.push((GlyphKey::new(font, g.0), pen));
        pen += f64::from(face.glyph_hor_advance(g).unwrap()) / upem;
    }
    let mut atlas = Atlas::new(db, export_cfg());
    atlas.begin_frame();
    let keys: Vec<GlyphKey> = placed.iter().map(|p| p.0).collect();
    assert_eq!(atlas.ensure(&keys), Readiness::Ready);

    let base = (3840.0 / 2.0 - pen * size / 2.0, 2160.0 / 2.0 + size * 0.35);
    let region = (
        (base.0 - 32.0) as i32,
        (base.1 - size * 1.0 - 32.0) as i32,
        (pen * size + 64.0) as usize,
        (size * 1.3 + 64.0) as usize,
    );
    let glyphs: Vec<(u16, f64)> = placed.iter().map(|(k, p)| (k.glyph, *p)).collect();
    let reference = vector_reference(&face, &glyphs, size, base, region);
    let drawn = atlas_render(&atlas, &placed, size, base, region);
    let score = ssim(&reference, &drawn);
    let frame_area = 3840.0 * 2160.0;
    let region_area = (region.2 * region.3) as f64;
    println!(
        "SSIM(Ag@%, 4K, 216 px, {label}) over the text box + 32 px: {score:.5}; whole frame (flat area counted as 1.0): {:.6}",
        1.0 - (1.0 - score) * region_area / frame_area
    );
    score
}

/// Convex corners of the outline sharper than 30 degrees between edges of at least 0.02 em,
/// with the outward direction.
fn sharp_corners(o: &Outline) -> Vec<(V, V)> {
    let mut out = Vec::new();
    for c in &o.contours {
        let n = c.edges.len();
        for i in 0..n {
            let a = &c.edges[(i + n - 1) % n].seg;
            let b = &c.edges[i].seg;
            // A corner between features under 0.02 em (5 px at 256) is not a corner of the
            // letter's shape: Bebas Neue's A has a 0.002 em step at the crossbar.
            let chord = |s: &Segment| {
                let (p, q) = (s.point(0.0), s.point(1.0));
                (q.x - p.x).hypot(q.y - p.y)
            };
            if chord(a) < 0.02 || chord(b) < 0.02 {
                continue;
            }
            let (d1, d2) = (a.direction(1.0), b.direction(0.0));
            let (l1, l2) = ((d1.x.hypot(d1.y)), (d2.x.hypot(d2.y)));
            let (u1, u2) = (V::new(d1.x / l1, d1.y / l1), V::new(d2.x / l2, d2.y / l2));
            let cross = u1.x * u2.y - u1.y * u2.x;
            let dot = u1.x * u2.x + u1.y * u2.y;
            // Outer contours run clockwise (y up): a right turn (cross < 0) is convex.
            if cross < 0.0 && dot < 0.866 {
                let o = V::new(u1.x - u2.x, u1.y - u2.y);
                let l = o.x.hypot(o.y);
                out.push((b.point(0.0), V::new(o.x / l, o.y / l)));
            }
        }
    }
    out
}

/// Where along the outward axis through `p` the rendered coverage crosses one half (a signed
/// distance in output pixels from the true corner), sampled every 0.01 px.
fn crossing(
    atlas: &Atlas,
    key: GlyphKey,
    size: f64,
    p: V,
    out: V,
    alpha_only: bool,
) -> Option<f64> {
    let e = atlas.lookup(key);
    let pl = e.metrics.plane;
    let page = atlas.page_bytes(e.page);
    let ps = atlas.texture_desc().width;
    let pr = px_range(atlas.params(), size as f32);
    let cov = |t: f64| -> f32 {
        let (x, y) = (p.x + out.x * t / size, p.y + out.y * t / size);
        let u = e.uv[0]
            + ((x - f64::from(pl[0])) / f64::from(pl[2] - pl[0])) as f32 * (e.uv[2] - e.uv[0]);
        let v = e.uv[1]
            + ((f64::from(pl[3]) - y) / f64::from(pl[3] - pl[1])) as f32 * (e.uv[3] - e.uv[1]);
        let t = sample(page, ps, ps, u, v);
        if alpha_only {
            coverage([t[3]; 3], pr)
        } else {
            coverage([t[0], t[1], t[2]], pr)
        }
    };
    let mut t = -4.0;
    while t < 4.0 {
        if cov(t) < 0.5 {
            return Some(t);
        }
        t += 0.01;
    }
    None
}

/// Sharp corners survive: the rendered edge meets the outline's corner within 0.5 px at 256 px,
/// and the plain (single-channel) field, shown for contrast, does not.
#[test]
fn sharp_corners_preserved_at_256px() {
    let (db, font) = bebas_db();
    let face = ttf_parser::Face::parse(BEBAS, 0).unwrap();
    let mut atlas = Atlas::new(db, export_cfg());
    atlas.begin_frame();
    let mut worst = 0.0f64;
    let mut worst_plain = 0.0f64;
    let mut count = 0;
    for c in "ABEFHIKLMNTVWXYZ147".chars() {
        let g = face.glyph_index(c).unwrap().0;
        let key = GlyphKey::new(font, g);
        let _ = atlas.ensure(&[key]);
        let o = Outline::from_face(&face, g).unwrap();
        for (p, out) in sharp_corners(&o) {
            let t = crossing(&atlas, key, 256.0, p, out, false)
                .unwrap_or_else(|| panic!("no crossing: {c} at {p:?} out {out:?}"));
            let tp = crossing(&atlas, key, 256.0, p, out, true)
                .unwrap_or_else(|| panic!("no crossing (alpha): {c} at {p:?} out {out:?}"));
            worst = worst.max(t.abs());
            worst_plain = worst_plain.max(tp.abs());
            count += 1;
        }
    }
    println!(
        "corner error at 256 px: MSDF worst {worst:.3} px, true-SDF channel worst {worst_plain:.3} px over {count} corners"
    );
    assert!(count > 40, "found only {count} corners");
    assert!(worst <= 0.5, "corner error {worst} px");
    assert!(worst_plain > worst, "the plain field should be worse");
}

#[test]
fn glyph_shapes_are_flagged() {
    // A space has nothing to draw; a cell above the threshold is flagged oversize.
    let space = generate(BEBAS, 0, glyph_of(' '), 0, Params::default(), 96);
    assert_eq!(space.kind, GlyphKind::Empty);
    assert!(space.advance > 0.0);
    let big = generate(BEBAS, 0, glyph_of('A'), 0, Params::default(), 8);
    assert_eq!(big.kind, GlyphKind::Fallback(FallbackReason::Oversize));
    let ok = generate(BEBAS, 0, glyph_of('A'), 0, Params::default(), 96);
    assert_eq!(ok.kind, GlyphKind::Msdf);
    assert_eq!(ok.pixels.len(), (ok.width * ok.height * 4) as usize);
}

/// A colour face is flagged, not drawn. Uses Segoe UI Emoji (COLR) when the machine has it.
#[test]
fn colour_glyphs_are_flagged() {
    let Ok(data) = std::fs::read("C:/Windows/Fonts/seguiemj.ttf") else {
        eprintln!("skipped: no seguiemj.ttf");
        return;
    };
    let face = ttf_parser::Face::parse(&data, 0).unwrap();
    let g = face.glyph_index('\u{1F600}').expect("emoji glyph").0;
    let out = generate(&data, 0, g, 0, Params::default(), 96);
    assert_eq!(out.kind, GlyphKind::Fallback(FallbackReason::Colour));
    // And an ordinary letter of the same face is still an MSDF.
    let a = face.glyph_index('A').unwrap().0;
    assert_eq!(
        generate(&data, 0, a, 0, Params::default(), 96).kind,
        GlyphKind::Msdf
    );
}

// ----------------------------------------------------------------------------------------
// Acceptance: determinism, cache, eviction, modes.
// ----------------------------------------------------------------------------------------

fn atlas_bytes(a: &Atlas) -> Vec<u8> {
    (0..a.texture_desc().layers)
        .flat_map(|p| a.page_bytes(p).to_vec())
        .collect()
}

#[test]
fn same_atlas_bytes_twice() {
    let ids = all_glyph_ids();
    let run = |workers: usize| {
        let (db, font) = bebas_db();
        let mut a = Atlas::new(
            db,
            AtlasConfig {
                workers,
                ..export_cfg()
            },
        );
        a.begin_frame();
        let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();
        assert_eq!(a.ensure(&keys), Readiness::Ready);
        atlas_bytes(&a)
    };
    let one = run(4);
    assert_eq!(one, run(4), "two runs with 4 threads differ");
    assert_eq!(one, run(1), "1 thread and 4 threads differ");
    assert_eq!(one, run(0), "inline and threaded differ");
    assert!(one.iter().any(|b| *b != 0));
}

/// #323: a font id is a position, so a new font set used to mean a new atlas and every glyph
/// generated again. `set_fonts` remaps instead: the cells, the pixels and the texture stand.
#[test]
fn a_new_font_set_remaps_resident_glyphs_instead_of_regenerating_them() {
    let ids: Vec<u16> = all_glyph_ids().into_iter().take(40).collect();
    let (db, font) = bebas_db();
    let mut a = Atlas::new(db, export_cfg());
    a.begin_frame();
    let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();
    assert_eq!(a.ensure(&keys), Readiness::Ready);
    let before = a.stats();
    let pixels = atlas_bytes(&a);
    let desc = a.texture_desc();
    let cells: Vec<GlyphEntry> = keys.iter().map(|k| a.lookup(*k)).collect();
    assert!(before.generated >= 1);

    let (next, moved_font) = bebas_db_behind_a_project_font();
    assert_ne!(moved_font, font, "the bundled face should have moved");
    a.set_fonts(next);

    let moved: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(moved_font, *g)).collect();
    a.begin_frame();
    assert_eq!(
        a.ensure(&moved),
        Readiness::Ready,
        "every glyph should still be resident, under its new id"
    );
    let after = a.stats();
    assert_eq!(
        after.generated, before.generated,
        "no glyph should be generated a second time"
    );
    assert_eq!(after.resident, before.resident);
    assert_eq!(after.pages, before.pages);
    assert_eq!(a.texture_desc(), desc, "the page texture must stay valid");
    assert_eq!(atlas_bytes(&a), pixels, "no cell should move");
    for (k, cell) in moved.iter().zip(&cells) {
        assert_eq!(&a.lookup(*k), cell, "the cell of {k:?} changed");
    }
    assert_eq!(
        a.lookup(keys[0]).kind,
        GlyphKind::Placeholder,
        "the old id now names the project face, which has nothing resident"
    );
}

#[test]
fn a_font_set_without_the_face_forgets_its_glyphs() {
    let ids: Vec<u16> = all_glyph_ids().into_iter().take(20).collect();
    let (db, font) = bebas_db();
    let mut a = Atlas::new(db, export_cfg());
    a.begin_frame();
    let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();
    assert_eq!(a.ensure(&keys), Readiness::Ready);
    assert_eq!(a.stats().resident, ids.len());

    a.set_fonts(FontDb::new());
    assert_eq!(
        a.stats().resident,
        0,
        "a face the new set does not hold takes its glyphs with it"
    );
    assert_eq!(a.lookup(keys[0]).kind, GlyphKind::Placeholder);

    // And the atlas still answers: an unknown face is empty, not a panic or a hang.
    a.begin_frame();
    assert_eq!(a.ensure(&keys), Readiness::Ready);
    assert!(keys.iter().all(|k| a.lookup(*k).kind == GlyphKind::Empty));
}

#[test]
fn disk_cache_round_trips_and_ignores_garbage() {
    let dir = temp_dir("store");
    let ids: Vec<u16> = all_glyph_ids().into_iter().take(60).collect();
    let make = |dir: &std::path::Path| {
        let (db, font) = bebas_db();
        let cfg = AtlasConfig {
            store: Some(DirStore::new(dir)),
            ..export_cfg()
        };
        let mut a = Atlas::new(db, cfg);
        a.begin_frame();
        let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();
        assert_eq!(a.ensure(&keys), Readiness::Ready);
        a
    };
    let cold = make(&dir);
    let s = cold.stats();
    assert_eq!((s.generated, s.disk_hits), (60, 0));
    let warm = make(&dir);
    let s = warm.stats();
    assert_eq!(
        (s.generated, s.disk_hits),
        (0, 60),
        "second run should come from disk"
    );
    assert_eq!(
        atlas_bytes(&cold),
        atlas_bytes(&warm),
        "disk copy differs from generated"
    );

    // A truncated file is a miss, not an error or a wrong glyph.
    let mut victim = None;
    for sub in std::fs::read_dir(&dir).unwrap() {
        for f in std::fs::read_dir(sub.unwrap().path()).unwrap() {
            victim = Some(f.unwrap().path());
        }
    }
    let victim = victim.unwrap();
    let len = std::fs::metadata(&victim).unwrap().len();
    std::fs::write(&victim, vec![0xAB; (len / 2) as usize]).unwrap();
    let again = make(&dir);
    let s = again.stats();
    assert_eq!((s.generated, s.disk_hits), (1, 59));
    assert_eq!(atlas_bytes(&cold), atlas_bytes(&again));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_changes_with_params() {
    use cutweave_text::msdf::store_key;
    let h = [7u8; 32];
    let a = store_key(&h, 5, 0, Params::default(), 96);
    assert_ne!(a, store_key(&h, 6, 0, Params::default(), 96));
    assert_ne!(a, store_key(&h, 5, 400, Params::default(), 96));
    assert_ne!(
        a,
        store_key(
            &h,
            5,
            0,
            Params {
                em_px: 64,
                range_px: 4
            },
            96
        )
    );
    assert_ne!(
        a,
        store_key(
            &h,
            5,
            0,
            Params {
                em_px: 48,
                range_px: 6
            },
            96
        )
    );
    assert_ne!(a, store_key(&[8u8; 32], 5, 0, Params::default(), 96));
    let g =
        Generated::decode(&generate(BEBAS, 0, glyph_of('A'), 0, Params::default(), 96).encode());
    assert!(g.is_some());
}

/// Every glyph a frame asked for is intact after the frame's `ensure`, however small the budget:
/// a tiny budget forces eviction, and the frame's own glyphs are never the victims.
#[test]
fn eviction_never_drops_a_glyph_the_frame_needs() {
    let (db, font) = bebas_db();
    let ids = all_glyph_ids();
    let cfg = AtlasConfig {
        page_size: 256,
        // Exactly one page of budget.
        vram_budget: 256 * 256 * 4,
        ..export_cfg()
    };
    let mut atlas = Atlas::new(db, cfg);
    let mut seed = 0x1234_5678u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut max_pages = 0;
    for frame in 0..60 {
        atlas.begin_frame();
        // Frames of 3 to 40 glyphs; the big ones need more than one page (a 256 px page holds
        // about 20 cells), so the stack must grow past the budget for that frame.
        let n = 3 + (next() % 38) as usize;
        let keys: Vec<GlyphKey> = (0..n)
            .map(|_| GlyphKey::new(font, ids[(next() % ids.len() as u64) as usize]))
            .collect();
        assert_eq!(atlas.ensure(&keys), Readiness::Ready, "frame {frame}");
        for k in &keys {
            let e = atlas
                .entry(*k)
                .unwrap_or_else(|| panic!("frame {frame}: {k:?} evicted in its own frame"));
            if e.kind == GlyphKind::Msdf {
                let want = generate(BEBAS, 0, k.glyph, 0, Params::default(), 96);
                let page = atlas.page_bytes(e.page);
                let s = atlas.texture_desc().width as usize;
                let (x, y) = (
                    (e.uv[0] * s as f32).round() as usize,
                    (e.uv[1] * s as f32).round() as usize,
                );
                for j in 0..want.height as usize {
                    let row = &page
                        [((y + j) * s + x) * 4..((y + j) * s + x) * 4 + want.width as usize * 4];
                    assert_eq!(
                        row,
                        &want.pixels
                            [j * want.width as usize * 4..(j + 1) * want.width as usize * 4],
                        "frame {frame}: {k:?} overwritten"
                    );
                }
            }
        }
        max_pages = max_pages.max(atlas.stats().pages);
    }
    let s = atlas.stats();
    println!(
        "eviction: {} pages cleared, up to {max_pages} pages in a frame, {} at the end",
        s.evicted_pages, s.pages
    );
    assert!(s.evicted_pages > 0, "the test never evicted");
    assert!(max_pages > 1, "the test never outgrew the budget");
}

#[test]
fn pages_shrink_back_to_the_budget() {
    let (db, font) = bebas_db();
    let ids = all_glyph_ids();
    let cfg = AtlasConfig {
        page_size: 256,
        vram_budget: 256 * 256 * 4,
        ..export_cfg()
    };
    let mut atlas = Atlas::new(db, cfg);
    atlas.begin_frame();
    let keys: Vec<GlyphKey> = ids
        .iter()
        .take(80)
        .map(|g| GlyphKey::new(font, *g))
        .collect();
    assert_eq!(atlas.ensure(&keys), Readiness::Ready);
    let grown = atlas.stats().pages;
    assert!(grown > 1);
    // The frame was still using them all; the next one uses nothing.
    atlas.begin_frame();
    atlas.begin_frame();
    assert_eq!(atlas.stats().pages, 1);
}

/// Preview never waits: a missing glyph is a placeholder this frame and resident a later one.
/// Export waits: the same call returns with every glyph resident.
#[test]
fn preview_places_holders_and_export_blocks() {
    let ids = all_glyph_ids();
    let (db, font) = bebas_db();
    let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();

    let mut preview = Atlas::new(
        db.clone(),
        AtlasConfig {
            mode: Mode::Preview,
            workers: 2,
            ..AtlasConfig::default()
        },
    );
    preview.begin_frame();
    let t = Instant::now();
    let r = preview.ensure(&keys);
    let took = t.elapsed();
    assert_eq!(r, Readiness::Pending);
    assert_eq!(preview.lookup(keys[10]).kind, GlyphKind::Placeholder);
    assert!(preview.entry(keys[10]).is_none());
    // Generating them takes far longer than queueing them (measured below); the call must not
    // have done the work.
    let started = Instant::now();
    let mut frames = 0;
    while preview.ensure(&keys) == Readiness::Pending {
        frames += 1;
        preview.begin_frame();
        std::thread::sleep(Duration::from_millis(2));
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "never became ready"
        );
    }
    let total = started.elapsed() + took;
    println!(
        "preview: ensure({} glyphs) returned in {took:?} with Pending; all resident after {frames} frames, {total:?}",
        keys.len()
    );
    assert!(
        took < total / 4 || took < Duration::from_millis(5),
        "ensure took {took:?} of {total:?}"
    );
    assert_eq!(
        preview.lookup(keys[10]).kind,
        preview_kind(keys[10], &preview)
    );

    let mut export = Atlas::new(
        db,
        AtlasConfig {
            mode: Mode::Export,
            workers: 2,
            ..AtlasConfig::default()
        },
    );
    export.begin_frame();
    assert_eq!(export.ensure(&keys), Readiness::Ready);
    for k in &keys {
        assert!(export.entry(*k).is_some());
        assert_ne!(export.lookup(*k).kind, GlyphKind::Placeholder);
    }
    assert_eq!(export.stats().pending, 0);
    // Same pixels either way.
    for k in keys.iter().take(50) {
        let (a, b) = (preview.lookup(*k), export.lookup(*k));
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.metrics, b.metrics);
    }
}

fn preview_kind(k: GlyphKey, a: &Atlas) -> GlyphKind {
    a.entry(k).map_or(GlyphKind::Placeholder, |e| e.kind)
}

/// Without threads (wasm), preview still does not stall: a bounded number per call.
#[test]
fn threadless_preview_is_bounded_per_call() {
    let ids = all_glyph_ids();
    let (db, font) = bebas_db();
    let keys: Vec<GlyphKey> = ids
        .iter()
        .take(40)
        .map(|g| GlyphKey::new(font, *g))
        .collect();
    let mut a = Atlas::new(
        db,
        AtlasConfig {
            mode: Mode::Preview,
            workers: 0,
            inline_per_ensure: 8,
            ..AtlasConfig::default()
        },
    );
    a.begin_frame();
    assert_eq!(a.ensure(&keys), Readiness::Pending);
    assert_eq!(a.stats().resident, 8);
    let mut calls = 1;
    while a.ensure(&keys) == Readiness::Pending {
        calls += 1;
        assert!(calls < 20);
    }
    assert_eq!(
        calls, 4,
        "40 glyphs at 8 per call: four Pending answers, the fifth is Ready"
    );
}

#[test]
fn uploads_cover_what_changed_and_nothing_else() {
    let (db, font) = bebas_db();
    let mut a = Atlas::new(db, export_cfg());
    a.begin_frame();
    let first: Vec<GlyphKey> = "AB"
        .chars()
        .map(|c| GlyphKey::new(font, glyph_of(c)))
        .collect();
    assert_eq!(a.ensure(&first), Readiness::Ready);
    let up = a.take_uploads();
    assert_eq!(up.desc.layers, 1);
    // First call: the layer count changed from "nothing synced", so whole pages.
    assert_eq!(up.uploads.len(), 1);
    assert_eq!(
        (up.uploads[0].width, up.uploads[0].height),
        (up.desc.width, up.desc.height)
    );
    // A new glyph: one small rectangle, readable in place from the page.
    a.begin_frame();
    let c = GlyphKey::new(font, glyph_of('C'));
    assert_eq!(a.ensure(&[c]), Readiness::Ready);
    let up = a.take_uploads();
    assert_eq!(up.uploads.len(), 1);
    let u = up.uploads[0];
    let e = a.lookup(c);
    assert_eq!([u.width, u.height], e.metrics.size_px);
    let want = generate(BEBAS, 0, c.glyph, 0, Params::default(), 96);
    let page = a.page_bytes(u.page);
    for j in 0..u.height as usize {
        let at = u.offset + j * u.bytes_per_row;
        assert_eq!(
            &page[at..at + u.width as usize * 4],
            &want.pixels[j * u.width as usize * 4..(j + 1) * u.width as usize * 4]
        );
    }
    assert_eq!(a.take_uploads().uploads, Vec::new());
}

// ----------------------------------------------------------------------------------------
// Acceptance: speed.
// ----------------------------------------------------------------------------------------

/// Throughput: single thread and the atlas's pool, over every glyph of Bebas Neue (and Arial
/// when present, a more typical outline complexity). Prints the numbers; asserts the 2,000/s
/// floor on the pool only when built with optimisations (a debug build is not the product).
#[test]
fn generation_throughput() {
    let ids = all_glyph_ids();
    let measure = |data: &'static [u8], ids: &[u16], label: &str| {
        let t = Instant::now();
        let mut n = 0;
        for &g in ids {
            let r = generate(data, 0, g, 0, Params::default(), 96);
            n += usize::from(r.kind == GlyphKind::Msdf);
        }
        let single = t.elapsed();
        println!(
            "{label}: single thread {n} glyphs in {single:?} = {:.0}/s",
            n as f64 / single.as_secs_f64()
        );
        let mut db = FontDb::new();
        db.add_data(data.to_vec(), FontSource::Bundled).unwrap();
        let font = db.faces().next().unwrap().id;
        let mut atlas = Atlas::new(
            db,
            AtlasConfig {
                mode: Mode::Export,
                vram_budget: 512 << 20,
                ..AtlasConfig::default()
            },
        );
        let keys: Vec<GlyphKey> = ids.iter().map(|g| GlyphKey::new(font, *g)).collect();
        atlas.begin_frame();
        let t = Instant::now();
        assert_eq!(atlas.ensure(&keys), Readiness::Ready);
        let pooled = t.elapsed();
        println!(
            "{label}: pool of {} threads, {} glyphs in {pooled:?} = {:.0}/s",
            AtlasConfig::default().workers,
            keys.len(),
            keys.len() as f64 / pooled.as_secs_f64()
        );
        keys.len() as f64 / pooled.as_secs_f64()
    };
    let bebas_rate = measure(BEBAS, &ids, "Bebas Neue");
    if let Ok(arial) = std::fs::read("C:/Windows/Fonts/arial.ttf") {
        let arial: &'static [u8] = Box::leak(arial.into_boxed_slice());
        let face = ttf_parser::Face::parse(arial, 0).unwrap();
        let ids: Vec<u16> = (0..face.number_of_glyphs().min(1500)).collect();
        measure(arial, &ids, "Arial (first 1500 glyphs)");
    }
    if !cfg!(debug_assertions) {
        assert!(bebas_rate >= 2000.0, "{bebas_rate:.0} glyphs/s");
    }
}

// ----------------------------------------------------------------------------------------
// Overlapping contours (variable fonts keep them).
// ----------------------------------------------------------------------------------------

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> cutweave_text::msdf::Contour {
    use cutweave_text::msdf::{Contour, Edge};
    let p = [
        V::new(x0, y0),
        V::new(x0, y1),
        V::new(x1, y1),
        V::new(x1, y0),
    ];
    Contour {
        edges: (0..4)
            .map(|i| Edge {
                seg: Segment::Line(p[i], p[(i + 1) % 4]),
                color: 7,
            })
            .collect(),
    }
}

/// Two rectangles that overlap, as one contour each, give the field of their union: texels on an
/// edge that lies inside the other rectangle are still deep inside.
#[test]
fn overlapping_contours_give_the_union() {
    use cutweave_text::msdf::{CellGeometry, render_outline};
    let o = Outline::new(vec![rect(0.0, 0.0, 0.5, 0.4), rect(0.25, 0.0, 0.75, 0.4)]).unwrap();
    let params = Params::default();
    let geo = CellGeometry::of(o.bounds, params).unwrap();
    let px = render_outline(&o, geo, params);
    let at = |x: f64, y: f64| -> [u8; 4] {
        let i = (x * 48.0 - f64::from(geo.x0)).floor() as usize;
        let j = (f64::from(geo.y_top) - y * 48.0).floor() as usize;
        let o = (j * geo.w as usize + i) * 4;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    };
    // Beside the inner edge at x = 0.25 and x = 0.5, 0.2 em from the top and bottom.
    for x in [0.26, 0.49, 0.375] {
        let t = at(x, 0.2);
        assert!(t.iter().all(|v| *v >= 250), "x={x}: {t:?}");
    }
    // Outside the union is outside; the union's own edge is where the field says it is (by the median).
    let med = |t: [u8; 4]| {
        let mut c = [t[0], t[1], t[2]];
        c.sort_unstable();
        c[1]
    };
    assert!(med(at(-0.05, 0.2)) < 5);
    let edge = med(at(0.7499, 0.2));
    // The texel centre is half a texel inside: 0.5 + 0.5 / 4 = 0.625 of 255.
    assert!((157..=161).contains(&edge), "{edge}");
}
