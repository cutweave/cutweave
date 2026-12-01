// SPDX-License-Identifier: GPL-3.0-or-later
//! The input and output types of [`layout`](super::layout).

use cutweave_model::Time;
use cutweave_model::text::{
    AutoFit, CaseTransform, FontSpec, TextAlign, TextBox, TextDirection, TextStyle, VerticalAlign,
};
use serde::Serialize;

use crate::fonts::FontId;

/// The reference canvas's shorter side: a size of 1 reference pixel is 1 pixel on a canvas whose
/// shorter side is this long (WP-3A.01, issue #327). `scale` is
/// `min(canvas_width, canvas_height) / REFERENCE_SHORT_SIDE` ([`reference_scale`]), so a 16:9
/// canvas scales by its height and a 9:16 one by its width, and a style takes the same share of
/// the frame's shorter side in both.
pub const REFERENCE_SHORT_SIDE: f64 = 1080.0;

/// The scale from reference pixels to output pixels for a canvas of `canvas` pixels: its shorter
/// side over [`REFERENCE_SHORT_SIDE`]. `1.0` for a canvas with an empty side.
#[must_use]
pub fn reference_scale(canvas: (f64, f64)) -> f64 {
    let short = canvas.0.min(canvas.1);
    if short > 0.0 {
        short / REFERENCE_SHORT_SIDE
    } else {
        1.0
    }
}

/// Everything [`layout`](super::layout) reads from a [`TextStyle`], with the animatable numbers
/// already resolved to one value. The fields the layout does not use (fill, strokes, shadows,
/// glow, background) stay in the style for the render pass.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutStyle {
    /// The font the item asks for.
    pub font: FontSpec,
    /// Font size in reference pixels.
    pub size: f64,
    /// Extra space after each cluster, in em.
    pub letter_spacing: f64,
    /// Line height as a multiple of the size.
    pub line_height: f64,
    /// Horizontal alignment.
    pub align: TextAlign,
    /// Vertical alignment in the box.
    pub v_align: VerticalAlign,
    /// Case applied while laying out (the stored text is unchanged).
    pub case_transform: CaseTransform,
    /// What to do when the text does not fit the box.
    pub auto_fit: AutoFit,
    /// The paragraph's base direction.
    pub direction: TextDirection,
}

impl LayoutStyle {
    /// The style with each animatable number at its base value (the static value, or the first
    /// keyframe's).
    #[must_use]
    pub fn from_style(style: &TextStyle) -> LayoutStyle {
        LayoutStyle {
            font: style.font.clone(),
            size: *style.size.value(),
            letter_spacing: *style.letter_spacing.value(),
            line_height: *style.line_height.value(),
            align: style.align,
            v_align: style.v_align,
            case_transform: style.case_transform,
            auto_fit: style.auto_fit,
            direction: style.direction,
        }
    }

    /// The style at `t`, item-relative (keyframe times are item-relative, WP-3A.01).
    #[must_use]
    pub fn at(style: &TextStyle, t: Time) -> LayoutStyle {
        LayoutStyle {
            size: style.size.eval(t),
            letter_spacing: style.letter_spacing.eval(t),
            line_height: style.line_height.eval(t),
            ..LayoutStyle::from_style(style)
        }
    }
}

/// The rectangle the text lays out in, in **reference pixels** (the model stores canvas units;
/// [`from_model`](LayoutBox::from_model) converts). `None` is automatic: no wrapping, or as high
/// as the text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutBox {
    /// Wrapping width.
    pub width: Option<f64>,
    /// Height the block is aligned in.
    pub height: Option<f64>,
}

impl LayoutBox {
    /// No wrapping and no height: the text is as wide and as high as it needs to be.
    #[must_use]
    pub const fn unbounded() -> LayoutBox {
        LayoutBox {
            width: None,
            height: None,
        }
    }

    /// A box of `width` x `height` reference pixels.
    #[must_use]
    pub const fn new(width: f64, height: f64) -> LayoutBox {
        LayoutBox {
            width: Some(width),
            height: Some(height),
        }
    }

    /// The model's box (canvas units) in reference pixels, for a canvas of `canvas` device
    /// pixels. The reference canvas is `canvas` divided by [`reference_scale`] (its shorter side
    /// is [`REFERENCE_SHORT_SIDE`] long), so a box of 0.5 canvas widths is half the reference
    /// width and, once scaled, half the canvas in output pixels at every aspect.
    #[must_use]
    pub fn from_model(text_box: &TextBox, canvas: (f64, f64)) -> LayoutBox {
        let scale = reference_scale(canvas);
        LayoutBox {
            width: text_box.width.map(|w| w * canvas.0 / scale),
            height: text_box.height.map(|h| h * canvas.1 / scale),
        }
    }
}

/// A rectangle in layout coordinates: x to the right, y down, the origin at the box's top left
/// corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Rect {
    /// The rectangle holding both.
    #[must_use]
    pub fn union(self, other: Rect) -> Rect {
        if self.width <= 0.0 && self.height <= 0.0 {
            return other;
        }
        if other.width <= 0.0 && other.height <= 0.0 {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// How the text ended up in the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// It fits at the size asked for (or nothing asked it to fit).
    AsAsked,
    /// `auto_fit: shrink` lowered the size until the text fit.
    Shrunk,
    /// `auto_fit: grow_box` kept the size and the bounds are larger than the box.
    Grown,
    /// The text does not fit, and shrinking to the smallest size would not have made it fit.
    Overflows,
}

/// One positioned glyph. `x` and `y` are where the glyph is drawn (`y` is the baseline plus the
/// shaper's vertical offset); `advance` is this glyph's own advance.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GlyphPos {
    /// The glyph in its font.
    pub glyph_id: u16,
    /// The face the glyph comes from (a position in [`FontDb`](crate::fonts::FontDb)'s order).
    pub font: FontId,
    /// Byte offset of this glyph's cluster in the item's plain text (`RichText::to_plain`), so a
    /// caret and a selection can be placed on the stored characters.
    pub cluster: u32,
    /// Where the glyph is drawn, x.
    pub x: f64,
    /// Where the glyph is drawn, y (the baseline, plus the shaper's offset).
    pub y: f64,
    /// The glyph's advance.
    pub advance: f64,
    /// The line it is on.
    pub line: u32,
    /// The word it belongs to.
    pub word: u32,
    /// The run of [`RichText`](cutweave_model::text::RichText) its characters come from.
    pub run: u32,
    /// Whether its bidi level is right-to-left.
    pub rtl: bool,
}

/// One laid-out line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayoutLine {
    /// Its index.
    pub index: u32,
    /// Byte range of the line in the item's plain text.
    pub start: u32,
    /// End of that range.
    pub end: u32,
    /// Left edge of the line's glyphs after alignment.
    pub x: f64,
    /// The baseline's y.
    pub baseline: f64,
    /// Width of the line's glyphs (trailing spaces not counted).
    pub width: f64,
    /// Largest ascent of the faces on the line.
    pub ascent: f64,
    /// Largest descent of the faces on the line.
    pub descent: f64,
    /// The distance to the next line's baseline (`line_height` x size).
    pub height: f64,
    /// First glyph of the line in [`TextLayout::glyphs`].
    pub glyph_start: u32,
    /// One past its last glyph.
    pub glyph_end: u32,
    /// First word of the line in [`TextLayout::words`].
    pub word_start: u32,
    /// One past its last word.
    pub word_end: u32,
    /// Whether the line's base direction is right-to-left.
    pub rtl: bool,
}

impl LayoutLine {
    /// The line's box: from its left edge over its full height.
    #[must_use]
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.baseline - self.ascent,
            width: self.width,
            height: self.ascent + self.descent,
        }
    }
}

/// One word, for the text animators (WP-3C.01) and caption highlighting (WP-3E.04). A word that
/// bidi split into several pieces on its line gets the box holding all of them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayoutWord {
    /// Its index.
    pub index: u32,
    /// The line it is on.
    pub line: u32,
    /// Byte range of the word in the item's plain text.
    pub start: u32,
    /// End of that range.
    pub end: u32,
    /// Its box.
    pub rect: Rect,
    /// First glyph of the word in [`TextLayout::glyphs`].
    pub glyph_start: u32,
    /// One past its last glyph.
    pub glyph_end: u32,
}

/// A face the layout used.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FontUse {
    /// Its id.
    pub font: FontId,
    /// The family the face belongs to.
    pub family: String,
    /// The family the style asked for, when it was not this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
}

/// The result of [`layout`](super::layout): positioned glyphs with their line, word and run, the
/// lines, the words and the bounds, in layout coordinates (x right, y down, origin at the box's
/// top left corner).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextLayout {
    /// The font size actually used, in output pixels (the asked-for size x `scale`, lowered by
    /// `auto_fit: shrink`).
    pub size: f64,
    /// The reference-pixel-to-output-pixel factor the layout was asked for.
    pub scale: f64,
    /// How the text ended up in the box.
    pub fit: Fit,
    /// How many layout passes the auto-fit search needed (1 when nothing had to shrink).
    pub fit_passes: u32,
    /// The lines, top to bottom.
    pub lines: Vec<LayoutLine>,
    /// The glyphs, line by line in visual order.
    pub glyphs: Vec<GlyphPos>,
    /// The words, in logical order.
    pub words: Vec<LayoutWord>,
    /// The box the glyphs occupy.
    pub bounds: Rect,
    /// The box the text was laid out in, in output pixels (the automatic sides resolved to the
    /// bounds).
    pub text_box: Rect,
    /// The faces used, in the order they were first needed.
    pub fonts: Vec<FontUse>,
}

impl TextLayout {
    /// An empty layout (no text, or no font to draw it with).
    #[must_use]
    pub fn empty(size: f64, scale: f64) -> TextLayout {
        TextLayout {
            size,
            scale,
            fit: Fit::AsAsked,
            fit_passes: 1,
            lines: Vec::new(),
            glyphs: Vec::new(),
            words: Vec::new(),
            bounds: Rect::default(),
            text_box: Rect::default(),
            fonts: Vec::new(),
        }
    }

    /// The glyphs of line `line`.
    #[must_use]
    pub fn line_glyphs(&self, line: &LayoutLine) -> &[GlyphPos] {
        let start = line.glyph_start as usize;
        let end = (line.glyph_end as usize).min(self.glyphs.len());
        self.glyphs.get(start..end).unwrap_or(&[])
    }

    /// The box of one glyph: its advance over its line's height. This is what the editor places
    /// a caret and a selection with (`text.layout`).
    #[must_use]
    pub fn glyph_rect(&self, index: usize) -> Option<Rect> {
        let glyph = self.glyphs.get(index)?;
        let line = self.lines.get(glyph.line as usize)?;
        Some(Rect {
            x: glyph.x.min(glyph.x + glyph.advance),
            y: line.baseline - line.ascent,
            width: glyph.advance.abs(),
            height: line.ascent + line.descent,
        })
    }
}
