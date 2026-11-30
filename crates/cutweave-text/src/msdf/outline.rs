// SPDX-License-Identifier: GPL-3.0-or-later
//! Glyph outlines as edge lists, and the geometry the generator needs on them: distance from a
//! point to an edge, edge colouring and contour orientation.
//!
//! The distance and colouring rules are those of Chlumsky's multi-channel signed distance
//! fields (the msdfgen method, MIT licensed; this is an independent implementation of the
//! published method, not a port of the code). Coordinates are in em, y up.

use std::ops::{Add, Mul, Sub};

use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// A point or vector.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V {
    /// Horizontal.
    pub x: f64,
    /// Vertical, up.
    pub y: f64,
}

impl Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        V::new(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f64> for V {
    type Output = V;
    fn mul(self, k: f64) -> V {
        V::new(self.x * k, self.y * k)
    }
}

impl V {
    /// A vector.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> V {
        V { x, y }
    }
    fn dot(self, o: V) -> f64 {
        self.x * o.x + self.y * o.y
    }
    fn cross(self, o: V) -> f64 {
        self.x * o.y - self.y * o.x
    }
    fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    /// Unit vector; the zero vector becomes (0, 1) as in the published method.
    fn unit(self) -> V {
        let l = self.len();
        if l == 0.0 {
            V::new(0.0, 1.0)
        } else {
            self * (1.0 / l)
        }
    }
    /// Unit normal; `left` is the counter-clockwise one.
    fn normal(self, left: bool) -> V {
        let u = self.unit();
        if left {
            V::new(-u.y, u.x)
        } else {
            V::new(u.y, -u.x)
        }
    }
}

fn mix(a: V, b: V, t: f64) -> V {
    a + (b - a) * t
}

/// Colour channels an edge contributes to (bit 0 red, 1 green, 2 blue).
pub const RED: u8 = 1;
/// Green channel bit.
pub const GREEN: u8 = 2;
/// Blue channel bit.
pub const BLUE: u8 = 4;
/// All three.
pub const WHITE: u8 = 7;

/// A path segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    /// A straight line.
    Line(V, V),
    /// A quadratic Bezier.
    Quad(V, V, V),
    /// A cubic Bezier.
    Cubic(V, V, V, V),
}

/// A signed distance with the tie-break value the published method uses (`dot` is how head-on
/// the point sits to the end of the edge: smaller is better).
#[derive(Clone, Copy, Debug)]
pub struct Sd {
    /// Signed distance, positive inside.
    pub d: f64,
    /// Tie-break.
    pub dot: f64,
}

impl Sd {
    /// "Infinitely far away" (the start of a minimum search).
    pub const FAR: Sd = Sd {
        d: -1e240,
        dot: 1.0,
    };
    /// Whether `self` is nearer than `o`.
    #[must_use]
    pub fn nearer(self, o: Sd) -> bool {
        self.d.abs() < o.d.abs() || (self.d.abs() == o.d.abs() && self.dot < o.dot)
    }
}

fn sign(x: f64) -> f64 {
    if x < 0.0 { -1.0 } else { 1.0 }
}

fn solve_quadratic(a: f64, b: f64, c: f64, out: &mut [f64; 3]) -> usize {
    if a.abs() < 1e-14 {
        if b.abs() < 1e-14 {
            return 0;
        }
        out[0] = -c / b;
        return 1;
    }
    let disc = b * b - 4.0 * a * c;
    if disc > 0.0 {
        let s = disc.sqrt();
        out[0] = (-b + s) / (2.0 * a);
        out[1] = (-b - s) / (2.0 * a);
        2
    } else if disc == 0.0 {
        out[0] = -b / (2.0 * a);
        1
    } else {
        0
    }
}

fn solve_cubic(a: f64, b: f64, c: f64, d: f64, out: &mut [f64; 3]) -> usize {
    if a.abs() < 1e-14 {
        return solve_quadratic(b, c, d, out);
    }
    let (a, b, c) = (b / a, c / a, d / a);
    let a2 = a * a;
    let q = (a2 - 3.0 * b) / 9.0;
    let r = (a * (2.0 * a2 - 9.0 * b) + 27.0 * c) / 54.0;
    let r2 = r * r;
    let q3 = q * q * q;
    if r2 < q3 {
        let t = (r / q3.sqrt()).clamp(-1.0, 1.0).acos();
        let a = a / 3.0;
        let q = -2.0 * q.sqrt();
        let tau = std::f64::consts::TAU;
        out[0] = q * (t / 3.0).cos() - a;
        out[1] = q * ((t + tau) / 3.0).cos() - a;
        out[2] = q * ((t - tau) / 3.0).cos() - a;
        3
    } else {
        let u = if r < 0.0 { 1.0 } else { -1.0 } * (r.abs() + (r2 - q3).sqrt()).cbrt();
        let v = if u == 0.0 { 0.0 } else { q / u };
        let a = a / 3.0;
        out[0] = (u + v) - a;
        if u == v || (u - v).abs() < 1e-12 * (u + v).abs() {
            out[1] = -0.5 * (u + v) - a;
            2
        } else {
            1
        }
    }
}

impl Segment {
    /// The point at `t` in 0..=1.
    #[must_use]
    pub fn point(&self, t: f64) -> V {
        match *self {
            Segment::Line(a, b) => mix(a, b, t),
            Segment::Quad(a, b, c) => mix(mix(a, b, t), mix(b, c, t), t),
            Segment::Cubic(a, b, c, d) => {
                let ab = mix(a, b, t);
                let bc = mix(b, c, t);
                let cd = mix(c, d, t);
                mix(mix(ab, bc, t), mix(bc, cd, t), t)
            }
        }
    }

    /// The tangent at `t` (not normalised).
    #[must_use]
    pub fn direction(&self, t: f64) -> V {
        match *self {
            Segment::Line(a, b) => b - a,
            Segment::Quad(a, b, c) => {
                let d = mix(b - a, c - b, t);
                if d.x == 0.0 && d.y == 0.0 { c - a } else { d }
            }
            Segment::Cubic(a, b, c, d) => {
                let tan = mix(mix(b - a, c - b, t), mix(c - b, d - c, t), t);
                if tan.x == 0.0 && tan.y == 0.0 {
                    if t == 0.0 {
                        return c - a;
                    }
                    if t == 1.0 {
                        return d - b;
                    }
                }
                tan
            }
        }
    }

    /// Control-point bounding box `[min_x, min_y, max_x, max_y]` (contains the curve).
    #[must_use]
    pub fn bounds(&self) -> [f64; 4] {
        let pts: &[V] = match self {
            Segment::Line(a, b) => &[*a, *b],
            Segment::Quad(a, b, c) => &[*a, *b, *c],
            Segment::Cubic(a, b, c, d) => &[*a, *b, *c, *d],
        };
        let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in pts {
            r[0] = r[0].min(p.x);
            r[1] = r[1].min(p.y);
            r[2] = r[2].max(p.x);
            r[3] = r[3].max(p.y);
        }
        r
    }

    fn reversed(&self) -> Segment {
        match *self {
            Segment::Line(a, b) => Segment::Line(b, a),
            Segment::Quad(a, b, c) => Segment::Quad(c, b, a),
            Segment::Cubic(a, b, c, d) => Segment::Cubic(d, c, b, a),
        }
    }

    /// The piece between `t0` and `t1` (de Casteljau).
    fn sub(&self, t0: f64, t1: f64) -> Segment {
        match *self {
            Segment::Line(..) => Segment::Line(self.point(t0), self.point(t1)),
            Segment::Quad(..) => {
                // The sub-curve's control point is where its end tangents meet; `direction` is
                // half the derivative, so p1 = p0 + (t1 - t0) * direction(t0).
                let p0 = self.point(t0);
                let p2 = self.point(t1);
                let p1 = p0 + self.direction(t0) * (t1 - t0);
                Segment::Quad(p0, p1, p2)
            }
            Segment::Cubic(..) => {
                let p0 = self.point(t0);
                let p3 = self.point(t1);
                // `direction` is a third of the derivative.
                let k = t1 - t0;
                let p1 = p0 + self.direction(t0) * k;
                let p2 = p3 - self.direction(t1) * k;
                Segment::Cubic(p0, p1, p2, p3)
            }
        }
    }

    /// Signed distance from `p` to the segment (positive on the inside of a clockwise contour)
    /// and the curve parameter of the nearest point, which lies outside 0..1 when an endpoint
    /// is the nearest.
    #[must_use]
    pub fn signed_distance(&self, p: V) -> (Sd, f64) {
        match *self {
            Segment::Line(a, b) => {
                let aq = p - a;
                let ab = b - a;
                let t = aq.dot(ab) / ab.dot(ab);
                let eq = (if t > 0.5 { b } else { a }) - p;
                let end = eq.len();
                if t > 0.0 && t < 1.0 {
                    let ortho = ab.normal(false).dot(aq);
                    if ortho.abs() < end {
                        return (Sd { d: ortho, dot: 0.0 }, t);
                    }
                }
                (
                    Sd {
                        d: sign(aq.cross(ab)) * end,
                        dot: ab.unit().dot(eq.unit()).abs(),
                    },
                    t,
                )
            }
            Segment::Quad(p0, p1, p2) => {
                let qa = p0 - p;
                let ab = p1 - p0;
                let br = p2 - p1 - ab;
                let a = br.dot(br);
                let b = 3.0 * ab.dot(br);
                let c = 2.0 * ab.dot(ab) + qa.dot(br);
                let d = qa.dot(ab);
                let mut roots = [0.0; 3];
                let n = solve_cubic(a, b, c, d, &mut roots);
                let mut min = sign(ab.cross(qa)) * qa.len();
                let mut param = -qa.dot(ab) / ab.dot(ab);
                {
                    let e = p2 - p;
                    let dist = sign((p2 - p1).cross(e)) * e.len();
                    if dist.abs() < min.abs() {
                        min = dist;
                        param = (p - p1).dot(p2 - p1) / (p2 - p1).dot(p2 - p1);
                    }
                }
                for &t in &roots[..n] {
                    if t > 0.0 && t < 1.0 {
                        let end = p0 + ab * (2.0 * t) + br * (t * t);
                        let dist = sign((p2 - p0).cross(end - p)) * (end - p).len();
                        if dist.abs() <= min.abs() {
                            min = dist;
                            param = t;
                        }
                    }
                }
                if (0.0..=1.0).contains(&param) {
                    (Sd { d: min, dot: 0.0 }, param)
                } else if param < 0.5 {
                    (
                        Sd {
                            d: min,
                            dot: ab.unit().dot(qa.unit()).abs(),
                        },
                        param,
                    )
                } else {
                    (
                        Sd {
                            d: min,
                            dot: (p2 - p1).unit().dot((p2 - p).unit()).abs(),
                        },
                        param,
                    )
                }
            }
            Segment::Cubic(p0, p1, p2, p3) => {
                let qa = p0 - p;
                let ab = p1 - p0;
                let br = p2 - p1 - ab;
                let sv = (p3 - p2) - (p2 - p1) - br;
                let mut ep = self.direction(0.0);
                let mut min = sign(ep.cross(qa)) * qa.len();
                let mut param = -qa.dot(ep) / ep.dot(ep);
                {
                    ep = self.direction(1.0);
                    let e = p3 - p;
                    let dist = e.len();
                    if dist < min.abs() {
                        min = sign(ep.cross(e)) * dist;
                        param = (ep - e).dot(ep) / ep.dot(ep);
                    }
                }
                for i in 0..=4 {
                    let mut t = f64::from(i) / 4.0;
                    let at = |t: f64| qa + ab * (3.0 * t) + br * (3.0 * t * t) + sv * (t * t * t);
                    let mut qe = at(t);
                    for _ in 0..4 {
                        let d1 = ab * 3.0 + br * (6.0 * t) + sv * (3.0 * t * t);
                        let d2 = br * 6.0 + sv * (6.0 * t);
                        t -= qe.dot(d1) / (d1.dot(d1) + qe.dot(d2));
                        if t <= 0.0 || t >= 1.0 {
                            break;
                        }
                        qe = at(t);
                        let dist = qe.len();
                        if dist < min.abs() {
                            min = sign(d1.cross(qe)) * dist;
                            param = t;
                        }
                    }
                }
                if (0.0..=1.0).contains(&param) {
                    (Sd { d: min, dot: 0.0 }, param)
                } else if param < 0.5 {
                    (
                        Sd {
                            d: min,
                            dot: self.direction(0.0).unit().dot(qa.unit()).abs(),
                        },
                        param,
                    )
                } else {
                    (
                        Sd {
                            d: min,
                            dot: self.direction(1.0).unit().dot((p3 - p).unit()).abs(),
                        },
                        param,
                    )
                }
            }
        }
    }

    /// Replaces an endpoint distance with the perpendicular distance to the edge's tangent line
    /// when that is nearer (the "pseudo-distance" that keeps corners sharp).
    #[must_use]
    pub fn to_pseudo(&self, mut sd: Sd, p: V, param: f64) -> Sd {
        if param < 0.0 {
            let dir = self.direction(0.0).unit();
            let aq = p - self.point(0.0);
            if aq.dot(dir) < 0.0 {
                let pd = aq.cross(dir);
                if pd.abs() <= sd.d.abs() {
                    sd = Sd { d: pd, dot: 0.0 };
                }
            }
        } else if param > 1.0 {
            let dir = self.direction(1.0).unit();
            let bq = p - self.point(1.0);
            if bq.dot(dir) > 0.0 {
                let pd = bq.cross(dir);
                if pd.abs() <= sd.d.abs() {
                    sd = Sd { d: pd, dot: 0.0 };
                }
            }
        }
        sd
    }
}

/// A segment and the channels it feeds.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    /// The geometry.
    pub seg: Segment,
    /// Channel bits (`RED`, `GREEN`, `BLUE`).
    pub color: u8,
}

/// One closed path.
#[derive(Clone, Debug, Default)]
pub struct Contour {
    /// Its edges in order.
    pub edges: Vec<Edge>,
}

impl Contour {
    /// The sign of the contour's turning: +1 for the outer contour of a clockwise (y up) shape.
    #[must_use]
    pub fn winding(&self) -> f64 {
        sign_nz(self.shoelace())
    }

    fn shoelace(&self) -> f64 {
        let sh = |a: V, b: V| (b.x - a.x) * (a.y + b.y);
        let e = &self.edges;
        match e.len() {
            0 => 0.0,
            1 => {
                let (a, b, c) = (
                    e[0].seg.point(0.0),
                    e[0].seg.point(1.0 / 3.0),
                    e[0].seg.point(2.0 / 3.0),
                );
                sh(a, b) + sh(b, c) + sh(c, a)
            }
            2 => {
                let (a, b) = (e[0].seg.point(0.0), e[0].seg.point(0.5));
                let (c, d) = (e[1].seg.point(0.0), e[1].seg.point(0.5));
                sh(a, b) + sh(b, c) + sh(c, d) + sh(d, a)
            }
            _ => {
                let mut prev = e[e.len() - 1].seg.point(0.0);
                let mut total = 0.0;
                for edge in e {
                    let cur = edge.seg.point(0.0);
                    total += sh(prev, cur);
                    prev = cur;
                }
                total
            }
        }
    }

    fn reverse(&mut self) {
        self.edges.reverse();
        for e in &mut self.edges {
            e.seg = e.seg.reversed();
        }
    }
}

fn sign_nz(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// A glyph's outline.
#[derive(Clone, Debug, Default)]
pub struct Outline {
    /// The closed paths.
    pub contours: Vec<Contour>,
    /// `[min_x, min_y, max_x, max_y]` of the control points, in em.
    pub bounds: [f64; 4],
}

struct Builder {
    contours: Vec<Contour>,
    cur: Vec<Edge>,
    start: V,
    pos: V,
    scale: f64,
}

impl Builder {
    fn pt(&self, x: f32, y: f32) -> V {
        V::new(f64::from(x) * self.scale, f64::from(y) * self.scale)
    }
    fn push(&mut self, seg: Segment) {
        self.cur.push(Edge { seg, color: WHITE });
    }
    fn flush(&mut self) {
        if self.pos != self.start {
            let (a, b) = (self.pos, self.start);
            self.push(Segment::Line(a, b));
        }
        if !self.cur.is_empty() {
            self.contours.push(Contour {
                edges: std::mem::take(&mut self.cur),
            });
        }
    }
}

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        self.start = self.pt(x, y);
        self.pos = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        if p != self.pos {
            let a = self.pos;
            self.push(Segment::Line(a, p));
            self.pos = p;
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.pt(x1, y1), self.pt(x, y));
        if p != self.pos || c != self.pos {
            let a = self.pos;
            self.push(Segment::Quad(a, c, p));
            self.pos = p;
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, p) = (self.pt(x1, y1), self.pt(x2, y2), self.pt(x, y));
        if p != self.pos || c1 != self.pos || c2 != self.pos {
            let a = self.pos;
            self.push(Segment::Cubic(a, c1, c2, p));
            self.pos = p;
        }
    }
    fn close(&mut self) {
        self.flush();
        self.pos = self.start;
    }
}

impl Outline {
    /// The outline of `glyph` in `face` (variations already set on the face), in em. `None`
    /// when the glyph has no outline (a space, or a bitmap or colour glyph).
    #[must_use]
    pub fn from_face(face: &Face<'_>, glyph: u16) -> Option<Outline> {
        let upem = f64::from(face.units_per_em().max(1));
        let mut b = Builder {
            contours: Vec::new(),
            cur: Vec::new(),
            start: V::default(),
            pos: V::default(),
            scale: 1.0 / upem,
        };
        face.outline_glyph(GlyphId(glyph), &mut b)?;
        b.flush();
        Outline::new(b.contours)
    }

    /// An outline from contours; `None` when there is no edge.
    #[must_use]
    pub fn new(mut contours: Vec<Contour>) -> Option<Outline> {
        contours.retain(|c| !c.edges.is_empty());
        if contours.is_empty() {
            return None;
        }
        // Fonts draw outer contours clockwise (y up); flip the lot if this one does not.
        let total: f64 = contours.iter().map(Contour::shoelace).sum();
        if total < 0.0 {
            for c in &mut contours {
                c.reverse();
            }
        }
        let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for c in &contours {
            for e in &c.edges {
                let b = e.seg.bounds();
                bounds[0] = bounds[0].min(b[0]);
                bounds[1] = bounds[1].min(b[1]);
                bounds[2] = bounds[2].max(b[2]);
                bounds[3] = bounds[3].max(b[3]);
            }
        }
        let mut o = Outline { contours, bounds };
        o.color_edges(3.0, 0);
        Some(o)
    }

    /// The number of edges.
    #[must_use]
    pub fn edge_count(&self) -> usize {
        self.contours.iter().map(|c| c.edges.len()).sum()
    }

    /// Colours the edges so that corners (turns sharper than `angle` radians) separate
    /// channels: at a corner the two edges meeting there never share all three channels, so the
    /// median of the channels keeps the point.
    pub fn color_edges(&mut self, angle: f64, mut seed: u64) {
        let cross_threshold = angle.sin();
        for contour in &mut self.contours {
            let n = contour.edges.len();
            if n == 0 {
                continue;
            }
            let mut corners: Vec<usize> = Vec::new();
            let mut prev = contour.edges[n - 1].seg.direction(1.0).unit();
            for (i, e) in contour.edges.iter().enumerate() {
                let d0 = e.seg.direction(0.0).unit();
                if prev.dot(d0) <= 0.0 || prev.cross(d0).abs() > cross_threshold {
                    corners.push(i);
                }
                prev = e.seg.direction(1.0).unit();
            }
            if corners.is_empty() {
                for e in &mut contour.edges {
                    e.color = WHITE;
                }
            } else if corners.len() == 1 {
                let mut colors = [WHITE, WHITE, WHITE];
                switch_color(&mut colors[0], &mut seed, 0);
                colors[2] = colors[0];
                switch_color(&mut colors[2], &mut seed, 0);
                let corner = corners[0];
                if n >= 3 {
                    let m = n;
                    for i in 0..m {
                        // 0.0 -> colors[0], 0.5 -> colors[1], 1.0 -> colors[2]
                        let v = (3.0 + 2.875 * i as f64 / (m as f64 - 1.0) - 1.4375 + 0.5) as usize;
                        contour.edges[(corner + i) % m].color = colors[v.saturating_sub(2).min(2)];
                    }
                } else {
                    // One or two edges: split into thirds so each colour gets a piece.
                    let mut parts: Vec<Segment> = Vec::new();
                    let order: Vec<usize> = if n == 1 {
                        vec![0]
                    } else if corner == 0 {
                        vec![0, 1]
                    } else {
                        vec![1, 0]
                    };
                    for &i in &order {
                        let s = contour.edges[i].seg;
                        parts.push(s.sub(0.0, 1.0 / 3.0));
                        parts.push(s.sub(1.0 / 3.0, 2.0 / 3.0));
                        parts.push(s.sub(2.0 / 3.0, 1.0));
                    }
                    contour.edges = parts
                        .iter()
                        .enumerate()
                        .map(|(i, &seg)| {
                            let per = parts_len_color(i, parts.len());
                            Edge {
                                seg,
                                color: colors[per],
                            }
                        })
                        .collect();
                }
            } else {
                let mut spline = 0usize;
                let start = corners[0];
                let mut color = WHITE;
                switch_color(&mut color, &mut seed, 0);
                let initial = color;
                for i in 0..n {
                    let index = (start + i) % n;
                    if spline + 1 < corners.len() && corners[spline + 1] == index {
                        spline += 1;
                        let banned = if spline == corners.len() - 1 {
                            initial
                        } else {
                            0
                        };
                        switch_color(&mut color, &mut seed, banned);
                    }
                    contour.edges[index].color = color;
                }
            }
        }
    }
}

/// Which of the three colours piece `i` of `len` gets when a one- or two-edge contour is cut
/// into thirds.
fn parts_len_color(i: usize, len: usize) -> usize {
    (i * 3 / len.max(1)).min(2)
}

const CYAN: u8 = GREEN | BLUE;
const MAGENTA: u8 = RED | BLUE;
const YELLOW: u8 = RED | GREEN;

fn switch_color(color: &mut u8, seed: &mut u64, banned: u8) {
    let combined = *color & banned;
    if combined == RED || combined == GREEN || combined == BLUE {
        *color = combined ^ WHITE;
        return;
    }
    if *color == 0 || *color == WHITE {
        const START: [u8; 3] = [CYAN, MAGENTA, YELLOW];
        *color = START[(*seed % 3) as usize];
        *seed /= 3;
        return;
    }
    let shifted = u32::from(*color) << (1 + (*seed & 1));
    *color = u8::try_from((shifted | (shifted >> 3)) & u32::from(WHITE)).unwrap_or(WHITE);
    *seed >>= 1;
}
