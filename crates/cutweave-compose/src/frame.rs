// SPDX-License-Identifier: GPL-3.0-or-later
//! What a frame evaluation takes and gives: [`FrameInput`], [`SceneSize`], [`item_seed`], and
//! [`Frame`], whose scene is the composition's or, when it failed, a placeholder with an error
//! overlay ([`placeholder`]).

use std::sync::Arc;

use cutweave_model::{Color, Duration, FrameRate, Rounding, Time, Vec2};

use crate::diagnostic::Diagnostic;
use crate::scene::{Common, Font, Node, NodeKind, Paint, Rect, SceneGraph, Text, TextAlign};

/// The canvas a composition draws on, in scene pixels.
///
/// **Scene pixels are reference pixels: the canvas's shorter side is 1080.** A 1920×1080 or
/// 3840×2160 sequence gives 1920×1080, a 1080×1920 one 1080×1920, a 1000×1000 one 1080×1080.
/// Preview (at any resolution) and export (at full size) of one sequence therefore get the same
/// `size`, so they draw the same scene, and a composition's `size={42}` text is as large as a
/// text item of size 42 (text model units, issue #327). The renderer maps scene pixels to output
/// pixels by `min(width, height) / 1080`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneSize {
    /// Width in scene pixels.
    pub w: f64,
    /// Height in scene pixels.
    pub h: f64,
}

impl SceneSize {
    /// The shorter side of every scene canvas, in scene pixels.
    pub const SHORT_SIDE: f64 = 1080.0;

    /// The scene canvas of a sequence canvas `width` × `height` (in pixels, both at least 1).
    #[must_use]
    pub fn for_canvas(width: u32, height: u32) -> SceneSize {
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let k = SceneSize::SHORT_SIDE / w.min(h);
        SceneSize { w: w * k, h: h * k }
    }

    /// Whether both sides are positive and finite.
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.w > 0.0 && self.h > 0.0 && self.w.is_finite() && self.h.is_finite()
    }
}

/// The seed of a composition instance, from its item id: the first 4 bytes, little-endian, of
/// the BLAKE3 hash of the id's UTF-8 bytes. `ctx.random` mixes it in, so two instances of one
/// composition differ while each stays the same on every frame and machine.
#[must_use]
pub fn item_seed(item_id: &str) -> u32 {
    let h = blake3::hash(item_id.as_bytes());
    let b = h.as_bytes();
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Everything a frame of a composition instance depends on.
#[derive(Clone, Copy, Debug)]
pub struct FrameInput<'a> {
    /// The frame, counted from 0 at the instance's start.
    pub frame: i64,
    /// The instance's length in whole frames, at least 1.
    pub frames: i64,
    /// The sequence's frame rate.
    pub rate: FrameRate,
    /// The scene canvas ([`SceneSize::for_canvas`] of the sequence canvas).
    pub size: SceneSize,
    /// The props at this frame (keyframes resolved); checked against the props schema.
    pub props: &'a serde_json::Value,
    /// The instance's seed ([`item_seed`] of its item id).
    pub seed: u32,
}

impl<'a> FrameInput<'a> {
    /// The input for the frame containing `offset` (flicks since the instance's start) of an
    /// instance `length` long: `frame` is the frame containing `offset`, `frames` the length in
    /// frames rounded to the nearest (at least 1).
    #[must_use]
    pub fn at(
        offset: Duration,
        length: Duration,
        rate: FrameRate,
        size: SceneSize,
        props: &'a serde_json::Value,
        seed: u32,
    ) -> FrameInput<'a> {
        let frame_of =
            |d: Duration, r| Time::from_flicks(d.flicks()).map_or(0, |t| rate.time_to_frame(t, r));
        FrameInput {
            frame: frame_of(offset, Rounding::Floor),
            frames: frame_of(length, Rounding::Nearest).max(1),
            rate,
            size,
            props,
            seed,
        }
    }
}

/// A line a composition wrote with `console.*`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LogLine {
    /// `log`, `info`, `warn`, `error` or `debug`.
    pub level: String,
    /// The text (at most 1,000 characters).
    pub message: String,
}

/// One evaluated frame. It always has a scene: when the composition failed, a placeholder with
/// an error overlay, and `error` says why (the caller decides whether, say, an export stops).
#[derive(Clone, Debug)]
pub struct Frame {
    /// What to draw.
    pub scene: Arc<SceneGraph>,
    /// Why the composition's own scene is not there, if it is not.
    pub error: Option<Diagnostic>,
    /// Warnings (a slow frame).
    pub warnings: Vec<Diagnostic>,
    /// The frame's `console.*` lines (at most 50).
    pub logs: Vec<LogLine>,
    /// Whether the scene came from the frame cache.
    pub cached: bool,
}

impl Frame {
    /// Whether the composition rendered this frame.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.error.is_none()
    }
}

// The overlay's colours are scene data drawn into the frame, not UI colours.
const SCRIM: Color = Color {
    r: 0x10,
    g: 0x10,
    b: 0x14,
    a: 0xc0,
};
const PANEL: Color = Color {
    r: 0x2a,
    g: 0x10,
    b: 0x12,
    a: 0xf0,
};
const ACCENT: Color = Color::rgb(0xff, 0x5a, 0x4f);
const INK: Color = Color::rgb(0xff, 0xff, 0xff);

fn rect(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    fill: Color,
    stroke: Option<Color>,
) -> Arc<Node> {
    Arc::new(Node::new(
        Common {
            x,
            y,
            ..Common::default()
        },
        NodeKind::Rect(Rect {
            anchor: Vec2::ZERO,
            w,
            h,
            radius,
            fill: Paint::Solid(fill),
            stroke: stroke.map_or(Paint::None, Paint::Solid),
            stroke_width: 4.0,
        }),
    ))
}

fn text(x: f64, y: f64, width: f64, size: f64, weight: u16, s: String) -> Arc<Node> {
    Arc::new(Node::new(
        Common {
            x,
            y,
            ..Common::default()
        },
        NodeKind::Text(Text {
            anchor: Vec2::ZERO,
            text: s,
            font: Font {
                family: "Inter".into(),
                weight,
                italic: false,
            },
            size,
            fill: Paint::Solid(INK),
            align: TextAlign::Left,
            width: Some(width),
            line_height: 1.3,
            letter_spacing: 0.0,
        }),
    ))
}

/// The scene drawn instead of a failed frame: a dimmed canvas and a panel saying what failed
/// (the code, the message and where), sized to `size`. Plain scene nodes, so the renderer draws
/// it like any frame.
#[must_use]
pub fn placeholder(size: SceneSize, error: &Diagnostic) -> SceneGraph {
    let size = if size.is_valid() {
        size
    } else {
        SceneSize::for_canvas(1920, 1080)
    };
    let margin = 48.0;
    let width = (size.w - 2.0 * margin).max(1.0);
    let height = (size.h * 0.4).clamp(1.0, (size.h - 2.0 * margin).max(1.0));
    let top = (size.h - height) / 2.0;
    let mut message: String = error.message.chars().take(400).collect();
    if error.message.chars().count() > 400 {
        message.push_str("...");
    }
    let place = match (&error.file, error.line, error.col) {
        (Some(f), Some(l), Some(c)) => format!("{f}:{l}:{c}"),
        (Some(f), _, _) => f.clone(),
        _ => String::new(),
    };
    let title = format!("Composition error {}", error.code);
    SceneGraph::new(vec![
        rect(0.0, 0.0, size.w, size.h, 0.0, SCRIM, None),
        rect(margin, top, width, height, 16.0, PANEL, Some(ACCENT)),
        text(margin + 32.0, top + 28.0, width - 64.0, 40.0, 700, title),
        text(margin + 32.0, top + 92.0, width - 64.0, 30.0, 400, message),
        text(
            margin + 32.0,
            top + height - 60.0,
            width - 64.0,
            26.0,
            400,
            place,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::codes;

    #[test]
    fn scene_size_is_reference_pixels() {
        let s = |w, h| {
            let s = SceneSize::for_canvas(w, h);
            (s.w, s.h)
        };
        assert_eq!(s(1920, 1080), (1920.0, 1080.0));
        assert_eq!(s(3840, 2160), (1920.0, 1080.0));
        assert_eq!(s(1280, 720), (1920.0, 1080.0));
        assert_eq!(s(1080, 1920), (1080.0, 1920.0));
        assert_eq!(s(720, 1280), (1080.0, 1920.0));
        assert_eq!(s(1000, 1000), (1080.0, 1080.0));
        assert!(SceneSize::for_canvas(0, 0).is_valid());
    }

    #[test]
    fn item_seeds_are_stable() {
        assert_eq!(item_seed("item-1"), item_seed("item-1"));
        assert_ne!(item_seed("item-1"), item_seed("item-2"));
        // Pinned: a change here changes every instance's random numbers.
        let h = blake3::hash(b"item-1");
        let b = h.as_bytes();
        assert_eq!(
            item_seed("item-1"),
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        );
    }

    #[test]
    fn input_from_flicks() {
        let rate = FrameRate::new(30, 1).expect("rate");
        let props = serde_json::json!({});
        let sec = |s: i64| Duration::from_secs(s).expect("duration");
        let half = Duration::from_flicks(sec(1).flicks() / 60).expect("half a frame");
        let i = FrameInput::at(
            sec(2).saturating_add(half),
            sec(4),
            rate,
            SceneSize::for_canvas(1920, 1080),
            &props,
            7,
        );
        assert_eq!((i.frame, i.frames, i.seed), (60, 120, 7));
        let zero = FrameInput::at(sec(0), sec(0), rate, i.size, &props, 0);
        assert_eq!((zero.frame, zero.frames), (0, 1));
    }

    #[test]
    fn the_placeholder_fits_the_canvas_and_says_what_failed() {
        let e = Diagnostic::error(codes::TIMEOUT, "frame took too long").at("index.tsx", 3, 7);
        let s = placeholder(SceneSize::for_canvas(1080, 1920), &e);
        assert_eq!(s.node_count(), 5);
        let json = s.to_json();
        assert!(json.contains("Composition error CW0302"), "{json}");
        assert!(json.contains("index.tsx:3:7"), "{json}");
        let back =
            SceneGraph::from_json(&serde_json::from_str(&json).expect("json")).expect("valid");
        assert_eq!(back.hash(), s.hash());
    }
}
