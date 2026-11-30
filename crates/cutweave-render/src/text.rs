// SPDX-License-Identifier: GPL-3.0-or-later
//! The text pass's input (WP-3A.05; arch §8, §11): what the compositor needs to draw one text
//! item, as plain data. [`resolve`] lays a [`TextLayer`] out with the fonts of a
//! [`FrameSource`](crate::FrameSource) and turns the result and the item's style into a
//! [`TextPassInput`]; the executor (`gpu::text`) asks the glyph atlas for the glyphs, uploads
//! what is new and draws.
//!
//! # Coordinates
//!
//! Glyph positions are in **local** space: pixels of the sequence canvas (the layout's own
//! output), x right, y down, origin at the top left corner of the text box
//! ([`TextPassInput::text_box`]). [`TextPassInput::matrix`] maps local space to **output**
//! pixels: the item's animated position, scale, rotation and anchor, then the canvas to output
//! scale. The pass is drawn at the output's own resolution (a 4K export of a 1080p timeline
//! draws 4K glyphs from the atlas, it does not scale a 1080p picture), so text is as sharp as
//! the output.
//!
//! # The animator hook
//!
//! Every glyph is a [`GlyphInstance`]. Its `offset`, `scale`, `rotation`, `skew`, `opacity`
//! and `extra` start neutral and are what the text animators (WP-3C) write per glyph. They
//! act around the glyph's *anchor*, the middle of its advance on the baseline raised by a
//! third of the font size. `extra` is carried to the shader and unused today.
//!
//! # What is and is not drawn
//!
//! Fill (solid, linear and radial gradients over the text box, a solid per-run colour), up to
//! eight outlines in list order (mitre, round or bevel corners, behind or over the fill), drop
//! shadows, a glow and a background box (block or per-line pill). Effects are bounded by what
//! the atlas encodes: a glyph's field is `range_px / 2` texels wide on each side of the edge
//! ([`ATLAS_PARAMS`]), so an outline, blur or glow reaches at most
//! `range_px / 2 * size / em_px` pixels from the glyph; larger values are clamped
//! ([`TextPassInput::reach`]). Per-run size, letter spacing, outline and shadow overrides are
//! not drawn (the layout has one size; run fills are).

use std::sync::Arc;

use cutweave_model::text::{BackgroundMode, Fill, StrokeJoin, StrokeOrder};
use cutweave_text::fonts::FontDb;
use cutweave_text::layout::{LayoutBox, LayoutStyle, REFERENCE_HEIGHT, layout};
use cutweave_text::msdf::{GlyphKey, Params};

use crate::hash::Fnv;
use crate::scene::TextLayer;

/// The atlas parameters the pass is built for. The default atlas range (4 texels, so 2 on
/// each side) is too narrow for outlines, shadows and glow, which are drawn from the same
/// field; the pass asks for 16 (8 on each side: 1/6 em).
pub const ATLAS_PARAMS: Params = Params {
    em_px: 48,
    range_px: 16,
};

/// Most gradient stops.
pub const MAX_STOPS: usize = 16;

/// One glyph to draw, with the per-glyph transform the text animators write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphInstance {
    /// The glyph in the atlas.
    pub key: GlyphKey,
    /// The pen position on the baseline, local pixels.
    pub origin: [f32; 2],
    /// The font size in local pixels (1 em).
    pub size: f32,
    /// The glyph's advance in local pixels (its anchor is half of it along the baseline).
    pub advance: f32,
    /// A fill colour for this glyph alone (premultiplied linear RGBA), replacing the style's
    /// fill; `None`: the style's.
    pub color: Option<[f32; 4]>,
    /// Opacity of this glyph, `0..=1`, on top of the item's.
    pub opacity: f32,
    /// Translation in local pixels.
    pub offset: [f32; 2],
    /// Scale about the glyph's anchor.
    pub scale: [f32; 2],
    /// Rotation about the anchor, radians clockwise.
    pub rotation: f32,
    /// Horizontal shear about the anchor: `x += skew * (baseline - y)`, so `tan` of the slant.
    pub skew: f32,
    /// Free per-glyph values for animators; the shader carries them and does not read them.
    pub extra: [f32; 4],
}

impl GlyphInstance {
    /// A glyph at rest: no offset, no rotation, scale 1, opacity 1.
    #[must_use]
    pub fn new(key: GlyphKey, origin: [f32; 2], size: f32, advance: f32) -> GlyphInstance {
        GlyphInstance {
            key,
            origin,
            size,
            advance,
            color: None,
            opacity: 1.0,
            offset: [0.0; 2],
            scale: [1.0; 2],
            rotation: 0.0,
            skew: 0.0,
            extra: [0.0; 4],
        }
    }
}

/// A gradient stop: position `0..=1` and an sRGB-encoded straight-alpha colour (mixed in that
/// space, as design tools do, then converted to linear light).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// Position along the gradient.
    pub at: f32,
    /// sRGB-encoded straight RGBA, `0..=1`.
    pub rgba: [f32; 4],
}

/// How the glyphs are filled.
#[derive(Clone, Debug, PartialEq)]
pub enum FillSpec {
    /// One colour, premultiplied linear RGBA.
    Solid([f32; 4]),
    /// A straight gradient over the text box.
    Linear {
        /// Unit direction in box space (x right, y down).
        dir: [f32; 2],
        /// The stops.
        stops: Vec<Stop>,
    },
    /// A circular gradient.
    Radial {
        /// Centre in local pixels.
        center: [f32; 2],
        /// Radius in local pixels.
        radius: f32,
        /// The stops.
        stops: Vec<Stop>,
    },
}

/// How an outline's corners are drawn (the model's join).
pub use cutweave_model::text::StrokeJoin as Join;

/// One outline (premultiplied linear colour).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeSpec {
    /// Width in local pixels, outward from the edge (`over`: centred on it).
    pub width: f32,
    /// Corner style.
    pub join: Join,
    /// Colour, premultiplied linear.
    pub color: [f32; 4],
    /// Drawn over the fill (a band centred on the edge) instead of behind it.
    pub over: bool,
}

/// One drop shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowSpec {
    /// Offset in local pixels.
    pub offset: [f32; 2],
    /// Blur radius in local pixels (the edge goes soft over twice this).
    pub blur: f32,
    /// Colour, premultiplied linear.
    pub color: [f32; 4],
}

/// A halo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowSpec {
    /// Radius in local pixels.
    pub radius: f32,
    /// Strength (1 is a plain halo).
    pub intensity: f32,
    /// Colour, premultiplied linear.
    pub color: [f32; 4],
}

/// The background box.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxSpec {
    /// Colour, premultiplied linear.
    pub color: [f32; 4],
    /// Corner radius in local pixels.
    pub radius: f32,
    /// The rectangles `[x0, y0, x1, y1]` in local pixels: one, or one per line.
    pub rects: Vec<[f32; 4]>,
}

/// Everything the compositor draws for one text item at one time.
#[derive(Clone, Debug)]
pub struct TextPassInput {
    /// The fonts the glyph keys refer to.
    pub fonts: Arc<FontDb>,
    /// The glyphs, line by line in visual order.
    pub glyphs: Vec<GlyphInstance>,
    /// The fill.
    pub fill: FillSpec,
    /// Outlines, in list order.
    pub strokes: Vec<StrokeSpec>,
    /// Drop shadows, in list order.
    pub shadows: Vec<ShadowSpec>,
    /// The glow.
    pub glow: Option<GlowSpec>,
    /// The background box.
    pub background: Option<BoxSpec>,
    /// The text box `[x, y, width, height]` in local pixels (what gradients span).
    pub text_box: [f32; 4],
    /// Local pixels to output pixels: `[a, b, c, d, tx, ty]` with `x' = a x + c y + tx` and
    /// `y' = b x + d y + ty`.
    pub matrix: [f32; 6],
    /// The output size in pixels.
    pub output: (u32, u32),
    /// What [`resolve`] hashed: the same value means the same pixels.
    pub hash: u64,
}

impl TextPassInput {
    /// Output pixels per local pixel, for antialiasing (`sqrt|det|` of the matrix).
    #[must_use]
    pub fn linear_scale(&self) -> f32 {
        let [a, b, c, d, ..] = self.matrix;
        (a * d - b * c).abs().sqrt()
    }

    /// The farthest an effect reaches from a glyph's edge at font size `size` (local pixels):
    /// half the atlas range, scaled to the size. Outline widths, blur and glow radii are
    /// clamped to it.
    #[must_use]
    pub fn reach(size: f32) -> f32 {
        // `range_px` and `em_px` are small integers.
        #[allow(clippy::cast_precision_loss)]
        let unit = ATLAS_PARAMS.range_px as f32 / ATLAS_PARAMS.em_px as f32;
        0.5 * unit * size * 0.98
    }
}

/// The text of `layer` laid out with `fonts` and styled, for an `output`-sized frame of a
/// `canvas`-sized sequence. `None` when there is nothing to draw (empty text, no face for it,
/// a collapsed transform).
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::too_many_lines,
    reason = "f64 layout to f32 GPU data; one linear mapping from the style"
)]
pub fn resolve(
    layer: &TextLayer,
    canvas: (u32, u32),
    output: (u32, u32),
    fonts: &Arc<FontDb>,
) -> Option<TextPassInput> {
    let text = &*layer.content;
    let style = text.resolved_style();
    let canvas_f = (f64::from(canvas.0), f64::from(canvas.1));
    let scale = canvas_f.1 / REFERENCE_HEIGHT;
    let resolved = LayoutStyle::at(&style, layer.time);
    let out = layout(
        fonts,
        &text.content,
        &resolved,
        LayoutBox::from_model(&text.text_box, canvas_f),
        scale,
    );
    if out.glyphs.is_empty() || canvas.0 == 0 || canvas.1 == 0 {
        return None;
    }
    let size = out.size as f32;
    let variable = |font| fonts.face(font).is_some_and(|f| f.record.variable);
    let weight = style.font.weight;
    let runs = &text.content.runs;
    let glyphs: Vec<GlyphInstance> = out
        .glyphs
        .iter()
        .map(|g| {
            let mut inst = GlyphInstance::new(
                GlyphKey {
                    font: g.font,
                    glyph: g.glyph_id,
                    weight: if variable(g.font) { weight } else { 0 },
                },
                [g.x as f32, g.y as f32],
                size,
                g.advance as f32,
            );
            if let Some(Fill::Solid { color }) = runs
                .get(g.run as usize)
                .and_then(|r| r.style.as_ref())
                .and_then(|s| s.fill.as_ref())
            {
                inst.color = Some(lin(color.eval(layer.time)));
            }
            inst
        })
        .collect();

    let tb = out.text_box;
    let text_box = [tb.x as f32, tb.y as f32, tb.width as f32, tb.height as f32];
    let reach = TextPassInput::reach(size);
    let s = scale as f32;
    let fill = fill_of(&style.fill, layer, text_box, s);
    let strokes = style
        .strokes
        .iter()
        .filter(|st| st.width > 0.0 && st.color.a > 0)
        .map(|st| StrokeSpec {
            width: (st.width as f32 * s).min(reach),
            join: st.join,
            color: premul(st.color),
            over: st.order == StrokeOrder::Over,
        })
        .collect();
    let shadows = style
        .shadows
        .iter()
        .filter(|sh| sh.color.a > 0)
        .map(|sh| ShadowSpec {
            offset: [sh.offset.x as f32 * s, sh.offset.y as f32 * s],
            blur: (sh.blur as f32 * s).min(reach),
            color: premul(sh.color),
        })
        .collect();
    let glow = style
        .glow
        .as_ref()
        .filter(|g| g.radius > 0.0 && g.intensity > 0.0 && g.color.a > 0)
        .map(|g| GlowSpec {
            radius: (g.radius as f32 * s).min(reach),
            intensity: g.intensity as f32,
            color: premul(g.color),
        });
    let background = style
        .background
        .as_ref()
        .filter(|b| b.color.a > 0)
        .map(|b| {
            let pad = b.padding as f32 * s;
            let widen = |x: f64, y: f64, w: f64, h: f64| {
                [
                    x as f32 - pad,
                    y as f32 - pad,
                    (x + w) as f32 + pad,
                    (y + h) as f32 + pad,
                ]
            };
            let rects: Vec<[f32; 4]> = match b.mode {
                BackgroundMode::Block => {
                    let r = out.bounds;
                    vec![widen(r.x, r.y, r.width, r.height)]
                }
                BackgroundMode::PerLine => out
                    .lines
                    .iter()
                    .filter(|l| l.glyph_end > l.glyph_start)
                    .map(|l| {
                        let r = l.rect();
                        widen(r.x, r.y, r.width, r.height)
                    })
                    .collect(),
            };
            BoxSpec {
                color: premul(b.color),
                radius: b.radius as f32 * s,
                rects,
            }
        });

    // The item's placement: the anchor (in text-box units) lands at the canvas centre plus
    // `position`; scale and rotation act about it.
    let t = &layer.transform;
    let (sin, cos) = t.rotation_deg.to_radians().sin_cos();
    let (sx, sy) = (t.scale.x, t.scale.y);
    let (ax, ay) = (t.anchor.x * tb.width, t.anchor.y * tb.height);
    let px = canvas_f.0 * 0.5 + t.position.x * canvas_f.0;
    let py = canvas_f.1 * 0.5 + t.position.y * canvas_f.1;
    let (ox, oy) = (
        f64::from(output.0) / canvas_f.0,
        f64::from(output.1) / canvas_f.1,
    );
    let matrix = [
        ox * cos * sx,
        oy * sin * sx,
        -ox * sin * sy,
        oy * cos * sy,
        ox * (px - cos * sx * ax + sin * sy * ay),
        oy * (py - sin * sx * ax - cos * sy * ay),
    ]
    .map(|v| v as f32);
    if matrix.iter().any(|v| !v.is_finite())
        || (matrix[0] * matrix[3] - matrix[1] * matrix[2]) == 0.0
    {
        return None;
    }
    let mut input = TextPassInput {
        fonts: Arc::clone(fonts),
        glyphs,
        fill,
        strokes,
        shadows,
        glow,
        background,
        text_box,
        matrix,
        output,
        hash: 0,
    };
    input.hash = hash_of(&input);
    Some(input)
}

/// The fill of a style at the layer's time.
#[allow(clippy::cast_possible_truncation)]
fn fill_of(fill: &Fill, layer: &TextLayer, text_box: [f32; 4], scale: f32) -> FillSpec {
    let stops = |stops: &[cutweave_model::text::GradientStop]| -> Vec<Stop> {
        stops
            .iter()
            .take(MAX_STOPS)
            .map(|s| Stop {
                at: s.at as f32,
                rgba: [
                    f32::from(s.color.r) / 255.0,
                    f32::from(s.color.g) / 255.0,
                    f32::from(s.color.b) / 255.0,
                    f32::from(s.color.a) / 255.0,
                ],
            })
            .collect()
    };
    match fill {
        Fill::Solid { color } => FillSpec::Solid(lin(color.eval(layer.time))),
        Fill::Linear { angle, stops: st } => {
            let (sin, cos) = angle.to_radians().sin_cos();
            FillSpec::Linear {
                dir: [cos as f32, sin as f32],
                stops: stops(st),
            }
        }
        Fill::Radial {
            center,
            radius,
            stops: st,
        } => FillSpec::Radial {
            center: [
                text_box[0] + center.x as f32 * text_box[2],
                text_box[1] + center.y as f32 * text_box[3],
            ],
            radius: (*radius as f32 * text_box[2].max(text_box[3])).max(scale * 0.01),
            stops: stops(st),
        },
    }
}

/// An sRGB-encoded straight-alpha colour as premultiplied linear light.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn premul(c: cutweave_model::Color) -> [f32; 4] {
    crate::color::srgb8_to_linear_premul(c).map(|v| v as f32)
}

/// An evaluated animatable colour (premultiplied linear light) as GPU floats.
#[allow(clippy::cast_possible_truncation)]
fn lin(c: cutweave_model::LinearRgba) -> [f32; 4] {
    [c.r as f32, c.g as f32, c.b as f32, c.a as f32]
}

/// The content hash of an input (everything that changes a pixel).
fn hash_of(i: &TextPassInput) -> u64 {
    let mut h = Fnv::new();
    let f = |h: &mut Fnv, v: &[f32]| {
        for x in v {
            h.u32(x.to_bits());
        }
    };
    h.u32(i.output.0).u32(i.output.1);
    f(&mut h, &i.matrix);
    f(&mut h, &i.text_box);
    for g in &i.glyphs {
        h.u32(g.key.font.0)
            .u32(u32::from(g.key.glyph))
            .u32(u32::from(g.key.weight));
        f(&mut h, &g.origin);
        f(&mut h, &[g.size, g.advance, g.opacity, g.rotation, g.skew]);
        f(&mut h, &g.offset);
        f(&mut h, &g.scale);
        f(&mut h, &g.extra);
        f(&mut h, &g.color.unwrap_or([-1.0; 4]));
    }
    match &i.fill {
        FillSpec::Solid(c) => {
            h.str("solid");
            f(&mut h, c);
        }
        FillSpec::Linear { dir, stops } => {
            h.str("linear");
            f(&mut h, dir);
            for s in stops {
                f(&mut h, &[s.at]);
                f(&mut h, &s.rgba);
            }
        }
        FillSpec::Radial {
            center,
            radius,
            stops,
        } => {
            h.str("radial");
            f(&mut h, center);
            f(&mut h, &[*radius]);
            for s in stops {
                f(&mut h, &[s.at]);
                f(&mut h, &s.rgba);
            }
        }
    }
    for s in &i.strokes {
        h.u32(match s.join {
            StrokeJoin::Miter => 0,
            StrokeJoin::Round => 1,
            StrokeJoin::Bevel => 2,
        })
        .u32(u32::from(s.over));
        f(&mut h, &[s.width]);
        f(&mut h, &s.color);
    }
    for s in &i.shadows {
        f(&mut h, &s.offset);
        f(&mut h, &[s.blur]);
        f(&mut h, &s.color);
    }
    if let Some(g) = &i.glow {
        h.str("glow");
        f(&mut h, &[g.radius, g.intensity]);
        f(&mut h, &g.color);
    }
    if let Some(b) = &i.background {
        h.str("box");
        f(&mut h, &[b.radius]);
        f(&mut h, &b.color);
        for r in &b.rects {
            f(&mut h, r);
        }
    }
    h.finish()
}
