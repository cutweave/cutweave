// SPDX-License-Identifier: GPL-3.0-or-later
//! The shader's arithmetic on the CPU: what a fragment does with the atlas. Tests use it to
//! compare the render pass with the atlas (WP-3A.05) and the atlas with a vector reference.

/// The median of three.
#[must_use]
pub fn median(r: f32, g: f32, b: f32) -> f32 {
    r.max(g).min(r.min(g).max(b))
}

/// Coverage (0..1) of a texel value `rgb` (each 0..1) when one atlas range is `px_range` screen
/// pixels wide: `clamp((median - 0.5) * px_range + 0.5, 0, 1)`.
#[must_use]
pub fn coverage(rgb: [f32; 3], px_range: f32) -> f32 {
    ((median(rgb[0], rgb[1], rgb[2]) - 0.5) * px_range + 0.5).clamp(0.0, 1.0)
}

/// Screen pixels per atlas range at a font size: `range_px * size_px / em_px`.
#[must_use]
#[allow(clippy::cast_precision_loss, reason = "small integers")]
pub fn px_range(params: super::Params, size_px: f32) -> f32 {
    params.range_px as f32 * size_px / params.em_px as f32
}

/// Bilinear sample of an RGBA8 page of `width` x `height` at normalised `(u, v)` (v down),
/// clamped at the page edge, as a GPU's linear sampler does. Returns RGBA in 0..1.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "texel coordinates"
)]
pub fn sample(pixels: &[u8], width: u32, height: u32, u: f32, v: f32) -> [f32; 4] {
    let x = u * width as f32 - 0.5;
    let y = v * height as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |ix: i64, iy: i64| -> [f32; 4] {
        let cx = ix.clamp(0, i64::from(width) - 1) as usize;
        let cy = iy.clamp(0, i64::from(height) - 1) as usize;
        let o = (cy * width as usize + cx) * 4;
        [0, 1, 2, 3].map(|k| f32::from(pixels[o + k]) / 255.0)
    };
    let (ix, iy) = (x0 as i64, y0 as i64);
    let (a, b, c, d) = (
        at(ix, iy),
        at(ix + 1, iy),
        at(ix, iy + 1),
        at(ix + 1, iy + 1),
    );
    [0, 1, 2, 3].map(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        top + (bottom - top) * fy
    })
}
