// SPDX-License-Identifier: GPL-3.0-or-later
//! Shaping and rich-text layout (WP-3A.03; arch §8, §11; ADR-0007).
//!
//! [`layout`] turns a [`RichText`] and the style in effect into positioned glyphs with their
//! line, word and run, plus the lines, the words and the bounds. It draws nothing: the MSDF
//! atlas (WP-3A.04) and the text render pass (WP-3A.05) consume this, the text animators
//! (WP-3C.01) and caption highlighting (WP-3E.04) use the glyph, word and line metrics, and the
//! `text.layout` query hands the editor the glyph rectangles its caret and selection sit on.
//!
//! # What happens, in order
//!
//! 1. **Flattening** (`flatten`): the runs are joined and the case transform applied, with
//!    every character remembering its byte offset in the stored plain text.
//! 2. **Shaping** (`shape`), once, in font units: bidi levels (UAX #9), itemisation into
//!    stretches of one run, one level and one script, cluster parsing (a ZWJ emoji sequence is
//!    one cluster), per-cluster font fallback down the documented chain, then `swash` shaping
//!    with the variable-font axes the style asks for.
//! 3. **Segmentation** (`breaks`): line-break opportunities (UAX #14, strict, ICU dictionary
//!    models for Thai and its neighbours) with the Japanese prohibitions applied, and word
//!    boundaries (UAX #29).
//! 4. **Placement** (`place`) at one size: greedy line filling, display reordering (rule L2),
//!    letter spacing, alignment and the baselines.
//! 5. **Auto-fit**: `shrink` searches the size, `grow_box` lets the bounds leave the box.
//!
//! # Determinism
//!
//! The result depends only on the arguments. There is no wall clock, no randomness, no system
//! font (the [`FontDb`] decides what exists), no hash-map iteration in the output and no
//! floating-point segmentation model. Every length is quantised to 1/64 px as it leaves the
//! font, so all later sums are exact in `f64` and no coordinate depends on the order of
//! addition. Shaping happens once in font units and is only scaled afterwards, so the layout at
//! one size is the layout at another, scaled.

mod breaks;
mod flatten;
mod place;
mod shape;
mod types;

pub use breaks::{NOT_AT_LINE_END, NOT_AT_LINE_START, line_breaks, words};
pub use types::{
    Fit, FontUse, GlyphPos, LayoutBox, LayoutLine, LayoutStyle, LayoutWord, REFERENCE_SHORT_SIDE,
    Rect, TextLayout, reference_scale,
};

use cutweave_model::text::{AutoFit, RichText, SIZE_RANGE};

use crate::fonts::FontDb;
use place::Prepared;

/// Most layout passes the auto-fit search may make. Shrinking searches whole reference pixels
/// (plus the size asked for), at most 4,000 candidates, which a binary search settles in 12
/// probes; nothing else makes more than one pass.
pub const MAX_FIT_PASSES: u32 = 12;

/// Lays `rich` out in `text_box` and returns the positioned glyphs.
///
/// `style` is the style in effect with its animatable numbers already resolved
/// ([`LayoutStyle::at`]); `text_box` is in reference pixels ([`LayoutBox::from_model`] converts
/// the model's canvas units); `scale` turns reference pixels into output pixels (the canvas
/// shorter side over [`REFERENCE_SHORT_SIDE`], see [`reference_scale`]). The result is in output pixels, x to the right, y down,
/// with the origin at the box's top left corner.
///
/// Fonts come only from `fonts`: nothing here reads the operating system's fonts, so a
/// [`FontDb`] built from bundled font bytes lays text out the same way everywhere.
#[must_use]
pub fn layout(
    fonts: &FontDb,
    rich: &RichText,
    style: &LayoutStyle,
    text_box: LayoutBox,
    scale: f64,
) -> TextLayout {
    let size = style.size.clamp(SIZE_RANGE.0, SIZE_RANGE.1);
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let plain_len = u32::try_from(rich.to_plain().len()).unwrap_or(u32::MAX);
    let flat = flatten::flatten(rich, style.case_transform);
    if flat.chars.is_empty() {
        return TextLayout::empty(place::q(size * scale), scale);
    }
    let prepared = prepare(fonts, &flat, rich, style);
    let run = |size: f64| {
        place::place(
            &prepared,
            &flat,
            style,
            text_box,
            scale,
            place::q(size * scale),
            plain_len,
        )
    };
    match style.auto_fit {
        AutoFit::None => run(size),
        AutoFit::GrowBox => grow(run(size), text_box, scale),
        AutoFit::Shrink => shrink(&run, size, text_box, scale),
    }
}

/// Shapes and segments the text once, so the auto-fit search only re-places it.
fn prepare(fonts: &FontDb, flat: &flatten::Flat, rich: &RichText, style: &LayoutStyle) -> Prepared {
    let shaped = shape::shape(fonts, flat, rich, style);
    let mut prepared = Prepared {
        breaks: Vec::with_capacity(flat.paragraphs.len()),
        cluster_word: vec![u32::MAX; shaped.clusters.len()],
        word_ranges: Vec::new(),
        shaped,
    };
    for (p, &(start, end)) in flat.paragraphs.iter().enumerate() {
        let text = &flat.text[start as usize..end as usize];
        prepared.breaks.push(
            breaks::line_breaks(text, true)
                .iter()
                .map(|b| b + start)
                .collect(),
        );
        let first = u32::try_from(prepared.word_ranges.len()).unwrap_or(u32::MAX);
        prepared.word_ranges.extend(
            breaks::words(text)
                .into_iter()
                .map(|(a, b)| (a + start, b + start)),
        );
        let range = prepared.shaped.paragraphs.get(p).copied().unwrap_or((0, 0));
        let ranges = &prepared.word_ranges[first as usize..];
        for i in range.0..range.1 {
            let at = prepared.shaped.clusters[i as usize].start;
            // The word ranges of a paragraph are disjoint and ascending, so one search finds it.
            let found = match ranges.binary_search_by(|(a, b)| {
                if *b <= at {
                    std::cmp::Ordering::Less
                } else if *a > at {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            }) {
                Ok(n) => first + u32::try_from(n).unwrap_or(0),
                Err(_) => u32::MAX,
            };
            prepared.cluster_word[i as usize] = found;
        }
    }
    prepared
}

/// `auto_fit: grow_box`: the size stays and the box takes the bounds' size.
fn grow(mut out: TextLayout, text_box: LayoutBox, scale: f64) -> TextLayout {
    let wide = text_box
        .width
        .is_some_and(|w| out.bounds.width > place::q_limit(w * scale));
    let high = text_box
        .height
        .is_some_and(|h| out.bounds.height > place::q_limit(h * scale));
    out.text_box.width = out.text_box.width.max(out.bounds.width);
    out.text_box.height = out.text_box.height.max(out.bounds.height);
    out.fit = if wide || high {
        Fit::Grown
    } else {
        Fit::AsAsked
    };
    out
}

/// Whether a layout stays inside the box it was given.
fn fits(out: &TextLayout, text_box: LayoutBox, scale: f64) -> bool {
    let wide = text_box
        .width
        .is_some_and(|w| out.bounds.width > place::q_limit(w * scale));
    let high = text_box
        .height
        .is_some_and(|h| out.bounds.height > place::q_limit(h * scale));
    !wide && !high
}

/// The sizes the shrink search may pick, ascending: every whole reference pixel up to the size
/// asked for, and the size itself.
fn candidates(size: f64) -> Vec<f64> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the size is clamped to 1..=4000 before this"
    )]
    let top = size.floor().clamp(SIZE_RANGE.0, SIZE_RANGE.1) as u32;
    let mut out: Vec<f64> = (1..=top).map(f64::from).collect();
    if out.last().is_none_or(|last| *last < size) {
        out.push(size);
    }
    out
}

/// `auto_fit: shrink`: a binary search for the largest candidate size that fits. The invariant
/// is that the size returned was measured and found to fit, so the text never overflows unless
/// even the smallest size does not fit, which the result says ([`Fit::Overflows`]).
fn shrink(
    run: &impl Fn(f64) -> TextLayout,
    size: f64,
    text_box: LayoutBox,
    scale: f64,
) -> TextLayout {
    let sizes = candidates(size);
    let mut low = 0usize;
    let mut high = sizes.len() - 1;
    let top = sizes.len() - 1;
    let mut best: Option<(usize, TextLayout)> = None;
    let mut passes = 0u32;
    loop {
        let mid = low + (high - low) / 2;
        let out = run(sizes[mid]);
        passes += 1;
        if fits(&out, text_box, scale) {
            best = Some((mid, out));
            if mid == top {
                break;
            }
            low = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            high = mid - 1;
        }
        if low > high || passes >= MAX_FIT_PASSES {
            break;
        }
    }
    if let Some((index, mut out)) = best {
        out.fit = if index == top {
            Fit::AsAsked
        } else {
            Fit::Shrunk
        };
        out.fit_passes = passes;
        return out;
    }
    let mut out = run(sizes[0]);
    out.fit = Fit::Overflows;
    out.fit_passes = passes + 1;
    out
}
