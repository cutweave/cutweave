// SPDX-License-Identifier: GPL-3.0-or-later
// The text pass (WP-3A.05): one instanced quad per glyph per layer, from the MSDF atlas
// (RGBA8 linear: R, G, B the multi-channel field, A the true signed distance, 0.5 the edge,
// `range_px` texels wide). Output is premultiplied linear light, "over"-blended in fixed
// function into a transparent texture that a composite then places. The coverage formula is
// `msdf::reference::coverage`: clamp((median(r, g, b) - 0.5) * px_range + 0.5, 0, 1).

struct Globals {
    // x' = a x + c y + tx ; y' = b x + d y + ty  (local px -> output px)
    m0: vec4<f32>,   // a, b, c, d
    m1: vec4<f32>,   // tx, ty, k (output px per local px), unit (range_px / em_px)
    size: vec4<f32>, // output width, height, 1 / width, 1 / height
    tbox: vec4<f32>, // text box x, y, w, h (local px)
};

struct Layer {
    head: vec4<u32>,  // kind, join, gradient kind, stop count
    color: vec4<f32>, // premultiplied linear
    p: vec4<f32>,     // width, blur or radius, intensity, over (1) or behind (0)
    shift: vec4<f32>, // x, y (local px)
    grad: vec4<f32>,  // linear: dir.xy; radial: centre.xy, radius
    at: array<vec4<f32>, 4>,
    stops: array<vec4<f32>, 16>, // sRGB-encoded straight RGBA
};

@group(0) @binding(0) var<uniform> G: Globals;
@group(0) @binding(1) var<uniform> L: Layer;
@group(0) @binding(2) var atlas: texture_2d_array<f32>;
@group(0) @binding(3) var samp: sampler;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local: vec2<f32>,
    @location(2) @interpolate(flat) urect: vec4<f32>,
    // page, screen px per atlas range, screen px per local px, opacity
    @location(3) @interpolate(flat) misc: vec4<f32>,
    @location(4) @interpolate(flat) tint: vec4<f32>,
    @location(5) @interpolate(flat) has_tint: f32,
};

fn corner(vi: u32) -> vec2<f32> {
    var c = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    return c[vi];
}

fn to_ndc(local: vec2<f32>) -> vec4<f32> {
    let x = G.m0.x * local.x + G.m0.z * local.y + G.m1.x;
    let y = G.m0.y * local.x + G.m0.w * local.y + G.m1.y;
    return vec4<f32>(x * G.size.z * 2.0 - 1.0, 1.0 - y * G.size.w * 2.0, 0.0, 1.0);
}

@vertex
fn vs_glyph(
    @builtin(vertex_index) vi: u32,
    @location(0) a: vec4<f32>,     // origin.xy, size, advance
    @location(1) plane: vec4<f32>, // l, b, r, t (em, y up)
    @location(2) uvr: vec4<f32>,   // u0, v0, u1, v1
    @location(3) an: vec4<f32>,    // offset.xy, scale.xy
    @location(4) rt: vec4<f32>,    // rotation, skew, opacity, page
    @location(5) col: vec4<f32>,   // fill override, premultiplied linear
    @location(6) fl: vec4<f32>,    // x: has override
    @location(7) ex: vec4<f32>,    // extra (animators)
) -> Out {
    let c = corner(vi);
    let origin = a.xy;
    let size = a.z;
    let x0 = origin.x + plane.x * size;
    let x1 = origin.x + plane.z * size;
    let yt = origin.y - plane.w * size;
    let yb = origin.y - plane.y * size;
    let p = vec2<f32>(mix(x0, x1, c.x), mix(yt, yb, c.y));
    let anchor = origin + vec2<f32>(a.w * 0.5, -size * 0.3333333);
    var q = p - anchor;
    q.x = q.x + rt.y * (size * 0.3333333 - q.y);
    q = q * an.zw;
    let cs = cos(rt.x);
    let sn = sin(rt.x);
    q = vec2<f32>(cs * q.x - sn * q.y, sn * q.x + cs * q.y);
    let local = anchor + q + an.xy + L.shift.xy;
    var o: Out;
    o.pos = to_ndc(local);
    o.uv = vec2<f32>(mix(uvr.x, uvr.z, c.x), mix(uvr.y, uvr.w, c.y));
    o.local = local;
    o.urect = uvr;
    let k = G.m1.z * sqrt(abs(an.z * an.w));
    o.misc = vec4<f32>(rt.w, G.m1.w * size * k, k, rt.z);
    o.tint = col;
    o.has_tint = fl.x;
    return o;
}

fn median3(r: f32, g: f32, b: f32) -> f32 {
    return max(min(r, g), min(max(r, g), b));
}

// The atlas texel at `uv`, or "far outside" (0) beyond the glyph's cell: the neighbouring
// cells hold other glyphs.
fn field(uv: vec2<f32>, urect: vec4<f32>, page: i32) -> vec4<f32> {
    if (uv.x < urect.x || uv.y < urect.y || uv.x > urect.z || uv.y > urect.w) {
        return vec4<f32>(0.0);
    }
    let ts = 1.0 / vec2<f32>(textureDimensions(atlas).xy);
    let c = clamp(uv, urect.xy + 0.5 * ts, urect.zw - 0.5 * ts);
    return textureSampleLevel(atlas, samp, c, page, 0.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn stop_at(i: u32) -> f32 {
    return L.at[i >> 2u][i & 3u];
}

fn fill_color(local: vec2<f32>) -> vec4<f32> {
    if (L.head.z == 0u) {
        return L.color;
    }
    var t: f32;
    if (L.head.z == 1u) {
        let w = G.tbox.z;
        let h = G.tbox.w;
        let dir = L.grad.xy;
        let ext = abs(dir.x) * w + abs(dir.y) * h;
        let centre = vec2<f32>(G.tbox.x + w * 0.5, G.tbox.y + h * 0.5);
        t = dot(local - centre, dir) / max(ext, 0.001) + 0.5;
    } else {
        t = length(local - L.grad.xy) / max(L.grad.z, 0.001);
    }
    t = clamp(t, 0.0, 1.0);
    let n = L.head.w;
    var col = L.stops[0];
    if (t > stop_at(0u)) {
        col = L.stops[n - 1u];
        for (var i = 1u; i < n; i = i + 1u) {
            let hi = stop_at(i);
            if (t <= hi) {
                let lo = stop_at(i - 1u);
                let f = clamp((t - lo) / max(hi - lo, 0.00001), 0.0, 1.0);
                col = mix(L.stops[i - 1u], L.stops[i], f);
                break;
            }
        }
    }
    return vec4<f32>(srgb_to_linear(col.rgb) * col.a, col.a);
}

@fragment
fn fs_glyph(in: Out) -> @location(0) vec4<f32> {
    let f = field(in.uv, in.urect, i32(in.misc.x + 0.5));
    let pxr = in.misc.y; // screen px per atlas range
    let ks = in.misc.z;  // screen px per local px
    let opacity = in.misc.w;
    let dm = (median3(f.r, f.g, f.b) - 0.5) * pxr; // screen px, positive inside
    let da = (f.a - 0.5) * pxr;
    var cov = 0.0;
    var color = L.color;
    switch (L.head.x) {
        case 0u: { // fill
            cov = clamp(dm + 0.5, 0.0, 1.0);
            if (in.has_tint > 0.5) {
                color = in.tint;
            } else {
                color = fill_color(in.local);
            }
        }
        case 1u: { // stroke
            let w = L.p.x * ks;
            // The multi-channel field keeps a convex corner sharp (a mitre) but shows false
            // regions away from the edge, so it may only add a little to the true distance
            // (0.45 of the width: the apex of a right angle is 0.41 beyond the round one) and
            // never takes coverage away from it.
            let gain = clamp(dm - da, 0.0, 0.45 * w);
            let sharp = da + gain;
            var d = sharp;
            if (L.head.y == 1u) {
                d = da;
            } else if (L.head.y == 2u) {
                d = 0.5 * (sharp + da);
            }
            if (L.p.w < 0.5) {
                cov = clamp(d + w + 0.5, 0.0, 1.0);
            } else {
                cov = clamp(w * 0.5 - abs(d) + 0.5, 0.0, 1.0);
            }
        }
        case 2u: { // shadow
            let blur = L.p.y * ks;
            if (blur < 0.5) {
                cov = clamp(dm + 0.5, 0.0, 1.0);
            } else {
                let t = clamp(da / (2.0 * blur) + 0.5, 0.0, 1.0);
                cov = t * t * (3.0 - 2.0 * t);
            }
        }
        default: { // glow
            let e = -da;
            let r = max(L.p.y * ks, 0.001);
            let g = 1.0 - clamp(e / r, 0.0, 1.0);
            cov = clamp(L.p.z * g * g, 0.0, 1.0);
        }
    }
    return color * (cov * opacity);
}

// ----- the background box: one rounded rectangle per instance ---------------------------------

struct BoxOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) radius: f32,
};

@vertex
fn vs_box(
    @builtin(vertex_index) vi: u32,
    @location(0) a: vec4<f32>,     // radius in x
    @location(1) rect: vec4<f32>,  // x0, y0, x1, y1 (local px)
) -> BoxOut {
    let c = corner(vi);
    let grow = 2.0 / max(G.m1.z, 0.001);
    let local = vec2<f32>(
        mix(rect.x - grow, rect.z + grow, c.x),
        mix(rect.y - grow, rect.w + grow, c.y),
    );
    var o: BoxOut;
    o.pos = to_ndc(local);
    o.local = local;
    o.rect = rect;
    o.radius = a.x;
    return o;
}

@fragment
fn fs_box(in: BoxOut) -> @location(0) vec4<f32> {
    let centre = 0.5 * (in.rect.xy + in.rect.zw);
    let half_size = 0.5 * (in.rect.zw - in.rect.xy);
    let r = min(in.radius, min(half_size.x, half_size.y));
    let q = abs(in.local - centre) - half_size + vec2<f32>(r);
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let cov = clamp(0.5 - d * G.m1.z, 0.0, 1.0);
    return L.color * cov;
}
