// SPDX-License-Identifier: GPL-3.0-or-later
//! The MSDF glyph atlas (WP-3A.04; arch §8, §11): sharp glyph shapes generated in the
//! background, packed into one GPU texture and cached on disk. It draws nothing: the text render
//! pass (WP-3A.05) binds the texture and reads [`GlyphEntry`]s.
//!
//! # What an entry texel holds
//!
//! RGBA8, **linear** (not sRGB). R, G and B are a multi-channel signed distance (the median of
//! the three is the distance, and a corner survives because the two edges that meet there never
//! share all three channels); A is the true signed distance, a smooth field for soft effects
//! (glow, shadow, outline) that do not need sharp corners. In every channel `0.5` is the glyph's
//! edge and the value runs from 0 (`-range/2` texels outside) to 1 (`+range/2` inside), measured
//! in texels at the em size ([`Params::em_px`], 48 by default; [`Params::range_px`], 4).
//!
//! # Drawing from it (what WP-3A.05 does per glyph)
//!
//! ```text
//! quad  = entry.metrics.plane * font_size_px      (em -> output pixels, y up, from the pen)
//! uv    = entry.uv                                (u0, v0, u1, v1) in the entry's page
//! px_range = params.range_px * font_size_px / params.em_px   (screen pixels per range)
//! d = median(r, g, b) - 0.5;  coverage = clamp(d * px_range + 0.5, 0, 1)
//! ```
//!
//! [`reference::coverage`] is that formula in Rust, so a test can compare the GPU with it.
//!
//! # Preview and export
//!
//! [`Atlas::ensure`] is how a frame says which glyphs it needs. In [`Mode::Preview`] it never
//! waits: a glyph that is not resident is queued for the generation threads, `ensure` says
//! [`Readiness::Pending`], and [`Atlas::lookup`] gives a [`GlyphKind::Placeholder`] entry for it
//! (the pass draws nothing, or a box) until a later frame finds it resident. In
//! [`Mode::Export`] `ensure` blocks until every glyph is generated and returns
//! [`Readiness::Ready`], so an exported frame is never missing a glyph.
//!
//! # Memory
//!
//! The atlas is a stack of square pages (layers of a 2D texture array), each packed with a
//! skyline. [`AtlasConfig::vram_budget`] caps the pages. When a new glyph does not fit and the
//! cap is reached, the page whose newest use is oldest is cleared, **but never a page used in
//! the current frame** (call [`Atlas::begin_frame`] once per frame): if every page was used this
//! frame the stack grows past the budget for that frame and is trimmed back on a later one.

#![allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::float_cmp,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "distance-field geometry: points are x/y/t/a/b/c/d as in the published formulas, and the               casts are texel counts and 0..=255 channel values, both far inside the types' range; the\n              exact float comparisons are the published tie rules (equal distances) and the combiner's\n              identity checks, where a tolerance would change which edge wins"
)]

mod atlas;
mod generate;
mod outline;
mod pack;
pub mod reference;
mod store;

pub use atlas::{
    Atlas, AtlasConfig, AtlasStats, FallbackReason, GlyphEntry, GlyphKey, GlyphKind, GlyphMetrics,
    Mode, Readiness, TextureDesc, TextureFormat, Upload, Uploads,
};
pub use generate::{CellGeometry, render as render_outline};
pub use outline::{Contour, Edge, Outline, Segment, V};
pub use pack::Skyline;
pub use store::{DirStore, GENERATOR_VERSION, Generated, GlyphStore, StoreKey, store_key};

/// What a texel means: the em size the glyphs are drawn at and the distance range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Params {
    /// Texels per em.
    pub em_px: u32,
    /// Width of the encoded distance range in texels (the field runs from `-range/2` to
    /// `+range/2`).
    pub range_px: u32,
}

impl Default for Params {
    fn default() -> Params {
        Params {
            em_px: 48,
            range_px: 4,
        }
    }
}

/// Generates one glyph from a font file's bytes: classifies it (empty, colour, bitmap, too big)
/// and renders the cell when it is plain outline. `weight` 0 keeps the font's default design;
/// otherwise it sets the `wght` axis of a variable font.
#[must_use]
pub fn generate(
    data: &[u8],
    face_index: u32,
    glyph: u16,
    weight: u16,
    params: Params,
    max_cell: u32,
) -> Generated {
    use ttf_parser::{Face, GlyphId, Tag};
    let empty = |kind: GlyphKind, advance: f32| Generated {
        kind,
        width: 0,
        height: 0,
        plane: [0.0; 4],
        advance,
        pixels: Vec::new(),
    };
    let Ok(mut face) = Face::parse(data, face_index) else {
        return empty(GlyphKind::Empty, 0.0);
    };
    if weight != 0 && face.is_variable() {
        let _ = face.set_variation(Tag::from_bytes(b"wght"), f32::from(weight));
    }
    let id = GlyphId(glyph);
    let upem = f32::from(face.units_per_em().max(1));
    let advance = face
        .glyph_hor_advance(id)
        .map_or(0.0, |a| f32::from(a) / upem);
    if face.tables().colr.is_some_and(|c| c.contains(id)) || face.glyph_svg_image(id).is_some() {
        return empty(GlyphKind::Fallback(FallbackReason::Colour), advance);
    }
    if face.glyph_raster_image(id, u16::MAX).is_some() {
        return empty(GlyphKind::Fallback(FallbackReason::Bitmap), advance);
    }
    let Some(outline) = Outline::from_face(&face, glyph) else {
        return empty(GlyphKind::Empty, advance);
    };
    let Some(geo) = CellGeometry::of(outline.bounds, params) else {
        return empty(GlyphKind::Fallback(FallbackReason::Oversize), advance);
    };
    if geo.w > max_cell || geo.h > max_cell {
        return empty(GlyphKind::Fallback(FallbackReason::Oversize), advance);
    }
    let pixels = render_outline(&outline, geo, params);
    let em = params.em_px as f32;
    #[allow(clippy::cast_precision_loss, reason = "texel counts are small")]
    let plane = [
        geo.x0 as f32 / em,
        (geo.y_top - geo.h as i32) as f32 / em,
        (geo.x0 + geo.w as i32) as f32 / em,
        geo.y_top as f32 / em,
    ];
    Generated {
        kind: GlyphKind::Msdf,
        width: geo.w,
        height: geo.h,
        plane,
        advance,
        pixels,
    }
}
