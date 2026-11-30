// SPDX-License-Identifier: GPL-3.0-or-later
//! The generator: an outline in, an RGBA8 cell out (multi-channel signed distance in R, G and
//! B; the true signed distance in A, so a renderer that wants soft effects has a smooth field).
//!
//! Per texel, every contour keeps its own nearest edge per channel; the contours are then
//! combined the way the published method does for glyphs whose contours overlap (variable fonts
//! keep their overlaps). Distances are in em, turned into texels by the em size and into 0..1 by
//! the range. Every operation is `+ - * /` and `sqrt` on `f64` plus the root finder's `acos`,
//! `cos` and `cbrt`, in a fixed order, so the same outline gives the same bytes.

use super::Params;
use super::outline::{BLUE, GREEN, Outline, RED, Sd, V};

#[derive(Clone, Copy)]
struct Chan {
    sd: Sd,
    edge: u32,
    param: f64,
}

const NONE: u32 = u32::MAX;

impl Chan {
    const FAR: Chan = Chan {
        sd: Sd::FAR,
        edge: NONE,
        param: 0.0,
    };
}

#[derive(Clone, Copy)]
struct Sel {
    ch: [Chan; 3],
    a: Sd,
}

impl Sel {
    const FAR: Sel = Sel {
        ch: [Chan::FAR; 3],
        a: Sd::FAR,
    };

    fn merge(&mut self, o: &Sel) {
        for i in 0..3 {
            if o.ch[i].sd.nearer(self.ch[i].sd) {
                self.ch[i] = o.ch[i];
            }
        }
        if o.a.nearer(self.a) {
            self.a = o.a;
        }
    }
}

/// Three channel distances and the true one, in em.
#[derive(Clone, Copy)]
struct Multi {
    c: [f64; 3],
    a: f64,
}

fn median(a: f64, b: f64, c: f64) -> f64 {
    a.max(b).min(a.min(b).max(c))
}

impl Multi {
    const FAR: Multi = Multi {
        c: [-1e240; 3],
        a: -1e240,
    };
    fn resolve(&self) -> f64 {
        median(self.c[0], self.c[1], self.c[2])
    }
}

struct Flat {
    seg: super::outline::Segment,
    color: u8,
    bounds: [f64; 4],
}

struct Shape {
    edges: Vec<Flat>,
    /// `[start, end)` of each contour in `edges`.
    ranges: Vec<(usize, usize)>,
    windings: Vec<f64>,
}

impl Shape {
    fn new(o: &Outline) -> Shape {
        let mut edges = Vec::new();
        let mut ranges = Vec::new();
        let mut windings = Vec::new();
        for c in &o.contours {
            let s = edges.len();
            for e in &c.edges {
                edges.push(Flat {
                    seg: e.seg,
                    color: e.color,
                    bounds: e.seg.bounds(),
                });
            }
            ranges.push((s, edges.len()));
            windings.push(c.winding());
        }
        Shape {
            edges,
            ranges,
            windings,
        }
    }

    fn select(&self, range: (usize, usize), p: V) -> Sel {
        let mut sel = Sel::FAR;
        for (i, e) in self.edges.iter().enumerate().take(range.1).skip(range.0) {
            // Skip an edge whose bounding box is farther than every channel it could improve.
            let mut bound = 0.0f64;
            for (k, bit) in [RED, GREEN, BLUE].into_iter().enumerate() {
                if e.color & bit != 0 {
                    bound = bound.max(sel.ch[k].sd.d.abs());
                }
            }
            let b = e.bounds;
            let dx = (b[0] - p.x).max(p.x - b[2]).max(0.0);
            let dy = (b[1] - p.y).max(p.y - b[3]).max(0.0);
            if dx.hypot(dy) > bound {
                continue;
            }
            let (sd, param) = e.seg.signed_distance(p);
            for (k, bit) in [RED, GREEN, BLUE].into_iter().enumerate() {
                if e.color & bit != 0 && sd.nearer(sel.ch[k].sd) {
                    sel.ch[k] = Chan {
                        sd,
                        edge: u32::try_from(i).unwrap_or(NONE),
                        param,
                    };
                }
            }
            if sd.nearer(sel.a) {
                sel.a = sd;
            }
        }
        sel
    }

    fn distance(&self, s: &Sel, p: V) -> Multi {
        let mut m = Multi::FAR;
        for k in 0..3 {
            let c = s.ch[k];
            m.c[k] = if c.edge == NONE {
                c.sd.d
            } else {
                self.edges[c.edge as usize]
                    .seg
                    .to_pseudo(c.sd, p, c.param)
                    .d
            };
        }
        m.a = s.a.d;
        m
    }

    /// The combined distance at `p` over all contours.
    fn combine(&self, sels: &[Sel], p: V) -> Multi {
        let mut shape = Sel::FAR;
        let mut inner = Sel::FAR;
        let mut outer = Sel::FAR;
        let per: Vec<Multi> = sels.iter().map(|s| self.distance(s, p)).collect();
        for (i, s) in sels.iter().enumerate() {
            let r = per[i].resolve();
            shape.merge(s);
            if self.windings[i] > 0.0 && r >= 0.0 {
                inner.merge(s);
            }
            if self.windings[i] < 0.0 && r <= 0.0 {
                outer.merge(s);
            }
        }
        let shape_d = self.distance(&shape, p);
        let inner_d = self.distance(&inner, p);
        let outer_d = self.distance(&outer, p);
        let (is, os) = (inner_d.resolve(), outer_d.resolve());
        let mut dist;
        let winding;
        if is >= 0.0 && is.abs() <= os.abs() {
            dist = inner_d;
            winding = 1.0;
            for (i, m) in per.iter().enumerate() {
                if self.windings[i] > 0.0 {
                    let cs = m.resolve();
                    if cs.abs() < os.abs() && cs > dist.resolve() {
                        dist = *m;
                    }
                }
            }
        } else if os <= 0.0 && os.abs() < is.abs() {
            dist = outer_d;
            winding = -1.0;
            for (i, m) in per.iter().enumerate() {
                if self.windings[i] < 0.0 {
                    let cs = m.resolve();
                    if cs.abs() < is.abs() && cs < dist.resolve() {
                        dist = *m;
                    }
                }
            }
        } else {
            return shape_d;
        }
        for (i, m) in per.iter().enumerate() {
            if (self.windings[i] - winding).abs() > f64::EPSILON {
                let cs = m.resolve();
                if cs * dist.resolve() >= 0.0 && cs.abs() < dist.resolve().abs() {
                    dist = *m;
                }
            }
        }
        if dist.resolve() == shape_d.resolve() {
            dist = shape_d;
        }
        dist
    }
}

/// Where a glyph's texel cell sits, in texels at the em size (y up) and the cell's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellGeometry {
    /// Left edge, in texels from the origin.
    pub x0: i32,
    /// Top edge, in texels above the baseline.
    pub y_top: i32,
    /// Width in texels.
    pub w: u32,
    /// Height in texels.
    pub h: u32,
}

impl CellGeometry {
    /// The cell for an outline's bounds `[min_x, min_y, max_x, max_y]` (em): the box, grown by
    /// half the range plus one texel so the field reaches its limit before the cell ends.
    /// `None` for a degenerate box.
    #[must_use]
    pub fn of(bounds: [f64; 4], params: Params) -> Option<CellGeometry> {
        let em = f64::from(params.em_px);
        let pad = f64::from(params.range_px.div_ceil(2) + 1);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "a glyph box is a few hundred texels"
        )]
        let (x0, x1, y0, y1) = (
            (bounds[0] * em - pad).floor() as i32,
            (bounds[2] * em + pad).ceil() as i32,
            (bounds[1] * em - pad).floor() as i32,
            (bounds[3] * em + pad).ceil() as i32,
        );
        let (w, h) = (x1 - x0, y1 - y0);
        if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
            return None;
        }
        #[allow(clippy::cast_sign_loss, reason = "checked positive above")]
        Some(CellGeometry {
            x0,
            y_top: y1,
            w: w as u32,
            h: h as u32,
        })
    }
}

/// Renders `outline` into an RGBA8 cell of `geometry` (rows top to bottom).
#[must_use]
pub fn render(outline: &Outline, geometry: CellGeometry, params: Params) -> Vec<u8> {
    let shape = Shape::new(outline);
    let em = f64::from(params.em_px);
    let range = f64::from(params.range_px);
    let (w, h) = (geometry.w as usize, geometry.h as usize);
    let mut pixels = vec![0u8; w * h * 4];
    let mut sels = vec![Sel::FAR; shape.ranges.len()];
    // A texel whose rendered side disagrees with the true field by more than this is an
    // artefact of the channel split and falls back to the true field.
    let fallback = 0.5 / em;
    let enc = |d: f64| -> u8 {
        let v = (d * em / range + 0.5).clamp(0.0, 1.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "0..=255 after clamp"
        )]
        {
            (v * 255.0 + 0.5) as u8
        }
    };
    for j in 0..h {
        let y = (f64::from(geometry.y_top) - j as f64 - 0.5) / em;
        for i in 0..w {
            let x = (f64::from(geometry.x0) + i as f64 + 0.5) / em;
            let p = V::new(x, y);
            for (k, range) in shape.ranges.iter().enumerate() {
                sels[k] = shape.select(*range, p);
            }
            let mut m = shape.combine(&sels, p);
            if (m.resolve() > 0.0) != (m.a > 0.0) && m.a.abs() > fallback {
                m.c = [m.a; 3];
            }
            let o = (j * w + i) * 4;
            pixels[o] = enc(m.c[0]);
            pixels[o + 1] = enc(m.c[1]);
            pixels[o + 2] = enc(m.c[2]);
            pixels[o + 3] = enc(m.a);
        }
    }
    pixels
}
