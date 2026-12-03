// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene graph a composition's frame draws: the Rust form of `schema/scene-graph.json`
//! (WP-3B.02's contract with the renderer, WP-3B.04).
//!
//! Every value here has passed the schema: known node kinds and properties only, required
//! properties present, finite numbers, colours parsed (`#rrggbb[aa]`, [`Color`]), blend modes the
//! model's ([`BlendMode`]), effect references parsed ([`PluginRef`]), fonts split into family,
//! weight and style. Absent properties hold the schema's defaults. Coordinates are scene pixels
//! (see [`SceneSize`](crate::SceneSize)), +y down, angles in degrees clockwise.
//!
//! Nodes are shared (`Arc<Node>`) and carry a hash of their whole subtree ([`Node::hash`]): a
//! subtree that did not change between two frames has the same hash and, through the runtime's
//! subtree cache, is the same `Arc`, so the renderer can keep its layer.

use std::fmt;
use std::sync::Arc;

use cutweave_model::text::GradientStop;
use cutweave_model::{BlendMode, Color, PluginRef, Vec2};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

/// The scene-graph format version this crate reads (`schema/scene-graph.json`).
pub const SCENE_GRAPH_VERSION: u32 = 1;
/// The most nodes one frame can have (WBS 3B.03).
pub const MAX_NODES: usize = 5_000;
/// The deepest nesting of containers one frame can have.
pub const MAX_DEPTH: usize = 64;
/// The most gradient stops (and the fewest: 2).
pub const MAX_GRADIENT_STOPS: usize = 16;

/// A BLAKE3 hash of a subtree or of a whole frame (its binary encoding, version 1).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SceneHash(pub [u8; 32]);

impl SceneHash {
    /// The hash as lower-case hex.
    #[must_use]
    pub fn to_hex(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::with_capacity(64);
        for b in self.0 {
            let _ = write!(s, "{b:02x}");
        }
        s
    }
}

impl fmt::Debug for SceneHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SceneHash({})", &self.to_hex()[..16])
    }
}

impl fmt::Display for SceneHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// What one frame of a composition draws.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneGraph {
    nodes: Vec<Arc<Node>>,
    count: usize,
    hash: SceneHash,
}

impl SceneGraph {
    /// A scene of `nodes`, drawn in order (later on top).
    #[must_use]
    pub fn new(nodes: Vec<Arc<Node>>) -> SceneGraph {
        let count = nodes.iter().map(|n| n.count).sum();
        let mut h = blake3::Hasher::new();
        h.update(b"cutweave scene v1\0");
        h.update(&(nodes.len() as u64).to_le_bytes());
        for n in &nodes {
            h.update(&n.hash.0);
        }
        SceneGraph {
            nodes,
            count,
            hash: SceneHash(*h.finalize().as_bytes()),
        }
    }

    /// A scene with nothing in it.
    #[must_use]
    pub fn empty() -> SceneGraph {
        SceneGraph::new(Vec::new())
    }

    /// The top-level nodes.
    #[must_use]
    pub fn nodes(&self) -> &[Arc<Node>] {
        &self.nodes
    }

    /// How many nodes the scene has, at every depth (mask nodes included).
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.count
    }

    /// The hash of the whole frame: equal scenes have equal hashes, on any machine.
    #[must_use]
    pub fn hash(&self) -> SceneHash {
        self.hash
    }

    /// The scene as JSON in the schema's shape, with every default written out. The same
    /// scene always gives the same bytes (fixed key order, shortest round-trip numbers).
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

impl Serialize for SceneGraph {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("version", &SCENE_GRAPH_VERSION)?;
        m.serialize_entry("nodes", &Nodes(&self.nodes))?;
        m.end()
    }
}

/// Placement and look, on every node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Common {
    /// Horizontal position in the parent's space.
    pub x: f64,
    /// Vertical position in the parent's space (+y down).
    pub y: f64,
    /// Clockwise rotation in degrees around the anchor (a container: its local origin).
    pub rotation: f64,
    /// Size multiplier per axis (one number in the source sets both).
    pub scale: Vec2,
    /// 0 (transparent) to 1 (opaque), clamped when read.
    pub opacity: f64,
    /// How the node combines with what is below it.
    pub blend: BlendMode,
}

impl Default for Common {
    fn default() -> Common {
        Common {
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            scale: Vec2 { x: 1.0, y: 1.0 },
            opacity: 1.0,
            blend: BlendMode::Normal,
        }
    }
}

/// How an area is painted.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// Not painted.
    None,
    /// One colour.
    Solid(Color),
    /// A straight gradient across the node's box (a path's: its bounds); the model's
    /// `Fill::Linear` shape.
    Linear {
        /// Direction in degrees, clockwise from left to right (0).
        angle: f64,
        /// Two to sixteen stops.
        stops: Vec<GradientStop>,
    },
    /// A circular gradient in the node's box; the model's `Fill::Radial` shape.
    Radial {
        /// Centre in box units.
        center: Vec2,
        /// Radius as a fraction of the box's larger side.
        radius: f64,
        /// Two to sixteen stops.
        stops: Vec<GradientStop>,
    },
}

impl Paint {
    /// White, the default fill.
    pub const WHITE: Paint = Paint::Solid(Color::rgb(255, 255, 255));
}

/// A font: `"Family [weight] [italic]"` in the source.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Font {
    /// The family name.
    pub family: String,
    /// 1 to 1000; 400 when the source gives none.
    pub weight: u16,
    /// Whether the source ends in `italic`.
    pub italic: bool,
}

impl Font {
    /// Parses `"Family [weight] [italic]"` from the end: a last word `italic`, then a last word
    /// that is a number, are taken off; the rest is the family.
    ///
    /// # Errors
    /// A message when the family is empty or the weight is outside 1 to 1000.
    pub fn parse(s: &str) -> Result<Font, String> {
        let mut words: Vec<&str> = s.split(' ').filter(|w| !w.is_empty()).collect();
        let italic = words.last() == Some(&"italic");
        if italic {
            words.pop();
        }
        let mut weight = 400;
        if let Some(last) = words.last()
            && last.bytes().all(|b| b.is_ascii_digit())
        {
            weight = match last.parse::<u16>() {
                Ok(w) if (1..=1000).contains(&w) => w,
                _ => return Err(format!("font weight {last} is not 1 to 1000")),
            };
            words.pop();
        }
        if words.is_empty() {
            return Err(format!("font \"{s}\" has no family"));
        }
        Ok(Font {
            family: words.join(" "),
            weight,
            italic,
        })
    }
}

impl fmt::Display for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.family, self.weight)?;
        if self.italic {
            f.write_str(" italic")?;
        }
        Ok(())
    }
}

/// A rectangle a group's children are clipped to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipRect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
    /// Corner radius.
    pub radius: f64,
}

macro_rules! names {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident = $s:literal,)+ }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vm])* $variant,)+
        }

        impl $name {
            /// The name as written in a scene.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $s,)+
                }
            }

            /// The value for a name, if it is one.
            #[must_use]
            pub fn from_name(s: &str) -> Option<$name> {
                match s {
                    $($s => Some($name::$variant),)+
                    _ => None,
                }
            }

            /// Every name, in schema order.
            pub(crate) const NAMES: &'static [&'static str] = &[$($s,)+];
        }
    };
}

names!(
    /// How text lines align in their box.
    TextAlign {
        /// Left (the default).
        #[default]
        Left = "left",
        /// Centred.
        Center = "center",
        /// Right.
        Right = "right",
        /// Both edges.
        Justify = "justify",
    }
);
names!(
    /// How a picture fits a box given both `w` and `h`.
    Fit {
        /// All of it shows (the default).
        #[default]
        Contain = "contain",
        /// It fills the box and is cropped.
        Cover = "cover",
        /// It is stretched.
        Fill = "fill",
    }
);
names!(
    /// The ends of open lines and dashes.
    LineCap {
        /// Square at the end point (the default).
        #[default]
        Butt = "butt",
        /// Round.
        Round = "round",
        /// Square, past the end point.
        Square = "square",
    }
);
names!(
    /// The corners of an outline.
    LineJoin {
        /// Sharp (the default).
        #[default]
        Miter = "miter",
        /// Round.
        Round = "round",
        /// Cut off.
        Bevel = "bevel",
    }
);
names!(
    /// Which areas of a self-crossing outline are inside.
    FillRule {
        /// Non-zero winding (the default).
        #[default]
        Nonzero = "nonzero",
        /// Even-odd.
        Evenodd = "evenodd",
    }
);
names!(
    /// What of a mask counts.
    MaskMode {
        /// Its alpha (the default).
        #[default]
        Alpha = "alpha",
        /// Its brightness.
        Luminance = "luminance",
    }
);

/// The blend mode names of the scene graph, which are the model's.
pub(crate) fn blend_from_name(s: &str) -> Option<BlendMode> {
    Some(match s {
        "normal" => BlendMode::Normal,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "add" => BlendMode::Add,
        "soft_light" => BlendMode::SoftLight,
        _ => return None,
    })
}

pub(crate) const BLEND_NAMES: &[&str] = &[
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "add",
    "soft_light",
];

fn blend_name(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        BlendMode::Add => "add",
        BlendMode::SoftLight => "soft_light",
    }
}

/// A rectangle with optional rounded corners; its box is (0, 0) to (w, h).
#[derive(Clone, Debug, PartialEq)]
pub struct Rect {
    /// The point of the box placed at (x, y), in box units.
    pub anchor: Vec2,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
    /// Corner radius.
    pub radius: f64,
    /// The inside.
    pub fill: Paint,
    /// The outline, centred on the edge.
    pub stroke: Paint,
    /// Outline width.
    pub stroke_width: f64,
}

/// An ellipse filling its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Ellipse {
    /// The point of the box placed at (x, y), in box units.
    pub anchor: Vec2,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
    /// The inside.
    pub fill: Paint,
    /// The outline.
    pub stroke: Paint,
    /// Outline width.
    pub stroke_width: f64,
}

/// A vector outline in SVG path syntax, in the node's own space.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// The path data, as given (the renderer parses it).
    pub d: String,
    /// The inside.
    pub fill: Paint,
    /// The outline.
    pub stroke: Paint,
    /// Outline width.
    pub stroke_width: f64,
    /// Dash and gap lengths, repeated; empty is solid.
    pub dash: Vec<f64>,
    /// How far into the dash pattern the line starts.
    pub dash_offset: f64,
    /// Line ends.
    pub cap: LineCap,
    /// Corners.
    pub join: LineJoin,
    /// Inside of self-crossing outlines.
    pub fill_rule: FillRule,
}

/// Text laid out by the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// The point of the box placed at (x, y), in box units.
    pub anchor: Vec2,
    /// The text.
    pub text: String,
    /// The font.
    pub font: Font,
    /// Font size in scene pixels.
    pub size: f64,
    /// How the glyphs are painted.
    pub fill: Paint,
    /// Line alignment.
    pub align: TextAlign,
    /// Box width (lines wrap to it); none: no wrapping.
    pub width: Option<f64>,
    /// Line height as a multiple of the size.
    pub line_height: f64,
    /// Extra space between letters, in em.
    pub letter_spacing: f64,
}

/// A still picture, or a video frame (with a time).
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The point of the box placed at (x, y), in box units.
    pub anchor: Vec2,
    /// The asset id the host resolves (a project media item or a pack asset).
    pub asset: String,
    /// Width; none: from the picture's own size (or aspect ratio, given `h`).
    pub w: Option<f64>,
    /// Height; none: from the picture's own size (or aspect ratio, given `w`).
    pub h: Option<f64>,
    /// How it fits a box given both `w` and `h`.
    pub fit: Fit,
}

/// A plugin effect applied to its children.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    /// The effect contribution.
    pub effect: PluginRef,
    /// Its parameters (the effect's own schema checks them).
    pub params: serde_json::Map<String, serde_json::Value>,
    /// The children, drawn as one layer.
    pub children: Vec<Arc<Node>>,
}

/// Children shown only where the mask nodes are opaque (or bright).
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    /// The mask, in the mask node's space.
    pub mask: Vec<Arc<Node>>,
    /// What of the mask counts.
    pub mode: MaskMode,
    /// Show the children where the mask is clear instead.
    pub invert: bool,
    /// The children.
    pub children: Vec<Arc<Node>>,
}

/// What a node is, with the properties of its kind.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// `group`: a container.
    Group {
        /// Clips the children to this rectangle.
        clip: Option<ClipRect>,
        /// The children, drawn in order.
        children: Vec<Arc<Node>>,
    },
    /// `rect`.
    Rect(Rect),
    /// `ellipse`.
    Ellipse(Ellipse),
    /// `path`.
    Path(Path),
    /// `text`.
    Text(Text),
    /// `image`.
    Image(Picture),
    /// `video`: a picture at a source time in seconds.
    Video {
        /// The picture.
        picture: Picture,
        /// Source time in seconds to show.
        time: f64,
    },
    /// `effect`.
    Effect(Effect),
    /// `mask`.
    Mask(Mask),
}

impl NodeKind {
    /// The `type` tag.
    #[must_use]
    pub fn tag(&self) -> &'static str {
        match self {
            NodeKind::Group { .. } => "group",
            NodeKind::Rect(_) => "rect",
            NodeKind::Ellipse(_) => "ellipse",
            NodeKind::Path(_) => "path",
            NodeKind::Text(_) => "text",
            NodeKind::Image(_) => "image",
            NodeKind::Video { .. } => "video",
            NodeKind::Effect(_) => "effect",
            NodeKind::Mask(_) => "mask",
        }
    }

    /// The child lists of this node (children, and a mask's mask nodes).
    fn child_lists(&self) -> [&[Arc<Node>]; 2] {
        match self {
            NodeKind::Group { children, .. } | NodeKind::Effect(Effect { children, .. }) => {
                [children, &[]]
            }
            NodeKind::Mask(m) => [&m.mask, &m.children],
            _ => [&[], &[]],
        }
    }
}

/// One scene node: its placement, its kind and a hash of its subtree.
#[derive(Clone, Debug)]
pub struct Node {
    common: Common,
    kind: NodeKind,
    hash: SceneHash,
    count: usize,
}

impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        self.hash == other.hash
    }
}

impl Node {
    /// A node; computes its subtree hash.
    #[must_use]
    pub fn new(common: Common, kind: NodeKind) -> Node {
        let hash = ENCODE_BUFFER.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            let mut e = Encoder(&mut b);
            e.node(&common, &kind);
            SceneHash(*blake3::hash(&b).as_bytes())
        });
        let count = 1 + kind
            .child_lists()
            .iter()
            .flat_map(|l| l.iter())
            .map(|n| n.count)
            .sum::<usize>();
        Node {
            common,
            kind,
            hash,
            count,
        }
    }

    /// Placement and look.
    #[must_use]
    pub fn common(&self) -> &Common {
        &self.common
    }

    /// The kind and its properties.
    #[must_use]
    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }

    /// The hash of this node and everything under it: equal subtrees, equal hashes.
    #[must_use]
    pub fn hash(&self) -> SceneHash {
        self.hash
    }

    /// How many nodes this subtree has, itself included.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.count
    }

    /// The parts, to build a changed copy with [`Node::new`].
    #[must_use]
    pub fn into_parts(self) -> (Common, NodeKind) {
        (self.common, self.kind)
    }
}

/// -0.0 reads as 0.0, so equal scenes hash equally.
pub(crate) fn canonical(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// The binary encoding (version 1) a subtree's hash is taken over. Each node: its tag, its
/// common properties, its kind's properties in schema order, then its children's hashes.
/// It is written into a per-thread buffer and hashed in one call: a BLAKE3 update per field
/// costs more than the compression itself.
struct Encoder<'b>(&'b mut Vec<u8>);

thread_local! {
    static ENCODE_BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::with_capacity(512));
}

impl Encoder<'_> {
    fn f(&mut self, v: f64) {
        self.0
            .extend_from_slice(&canonical(v).to_bits().to_le_bytes());
    }

    fn u(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn s(&mut self, v: &str) {
        self.u(v.len() as u64);
        self.0.extend_from_slice(v.as_bytes());
    }

    fn opt(&mut self, v: Option<f64>) {
        match v {
            Some(v) => {
                self.u(1);
                self.f(v);
            }
            None => self.u(0),
        }
    }

    fn vec2(&mut self, v: Vec2) {
        self.f(v.x);
        self.f(v.y);
    }

    fn color(&mut self, c: Color) {
        self.0.extend_from_slice(&[c.r, c.g, c.b, c.a]);
    }

    fn stops(&mut self, stops: &[GradientStop]) {
        self.u(stops.len() as u64);
        for s in stops {
            self.f(s.at);
            self.color(s.color);
        }
    }

    fn paint(&mut self, p: &Paint) {
        match p {
            Paint::None => self.u(0),
            Paint::Solid(c) => {
                self.u(1);
                self.color(*c);
            }
            Paint::Linear { angle, stops } => {
                self.u(2);
                self.f(*angle);
                self.stops(stops);
            }
            Paint::Radial {
                center,
                radius,
                stops,
            } => {
                self.u(3);
                self.vec2(*center);
                self.f(*radius);
                self.stops(stops);
            }
        }
    }

    fn json(&mut self, v: &serde_json::Map<String, serde_json::Value>) {
        // Canonical JSON text of the parameters (keys in insertion order, as read).
        self.s(&serde_json::to_string(v).unwrap_or_default());
    }

    fn children(&mut self, nodes: &[Arc<Node>]) {
        self.u(nodes.len() as u64);
        for n in nodes {
            self.0.extend_from_slice(&n.hash.0);
        }
    }

    fn picture(&mut self, p: &Picture) {
        self.vec2(p.anchor);
        self.s(&p.asset);
        self.opt(p.w);
        self.opt(p.h);
        self.s(p.fit.as_str());
    }

    fn node(&mut self, c: &Common, kind: &NodeKind) {
        self.s(kind.tag());
        self.f(c.x);
        self.f(c.y);
        self.f(c.rotation);
        self.vec2(c.scale);
        self.f(c.opacity);
        self.s(blend_name(c.blend));
        match kind {
            NodeKind::Group { clip, children } => {
                match clip {
                    Some(r) => {
                        self.u(1);
                        for v in [r.x, r.y, r.w, r.h, r.radius] {
                            self.f(v);
                        }
                    }
                    None => self.u(0),
                }
                self.children(children);
            }
            NodeKind::Rect(r) => {
                self.vec2(r.anchor);
                self.f(r.w);
                self.f(r.h);
                self.f(r.radius);
                self.paint(&r.fill);
                self.paint(&r.stroke);
                self.f(r.stroke_width);
            }
            NodeKind::Ellipse(e) => {
                self.vec2(e.anchor);
                self.f(e.w);
                self.f(e.h);
                self.paint(&e.fill);
                self.paint(&e.stroke);
                self.f(e.stroke_width);
            }
            NodeKind::Path(p) => {
                self.s(&p.d);
                self.paint(&p.fill);
                self.paint(&p.stroke);
                self.f(p.stroke_width);
                self.u(p.dash.len() as u64);
                for d in &p.dash {
                    self.f(*d);
                }
                self.f(p.dash_offset);
                self.s(p.cap.as_str());
                self.s(p.join.as_str());
                self.s(p.fill_rule.as_str());
            }
            NodeKind::Text(t) => {
                self.vec2(t.anchor);
                self.s(&t.text);
                self.s(&t.font.family);
                self.u(u64::from(t.font.weight));
                self.u(u64::from(t.font.italic));
                self.f(t.size);
                self.paint(&t.fill);
                self.s(t.align.as_str());
                self.opt(t.width);
                self.f(t.line_height);
                self.f(t.letter_spacing);
            }
            NodeKind::Image(p) => self.picture(p),
            NodeKind::Video { picture, time } => {
                self.picture(picture);
                self.f(*time);
            }
            NodeKind::Effect(e) => {
                self.s(&e.effect.to_string());
                self.json(&e.params);
                self.children(&e.children);
            }
            NodeKind::Mask(m) => {
                self.children(&m.mask);
                self.s(m.mode.as_str());
                self.u(u64::from(m.invert));
                self.children(&m.children);
            }
        }
    }
}

// ----- canonical JSON -------------------------------------------------------------------------------

struct Nodes<'a>(&'a [Arc<Node>]);

impl Serialize for Nodes<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for n in self.0 {
            seq.serialize_element(n.as_ref())?;
        }
        seq.end()
    }
}

struct Num(f64);

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(canonical(self.0))
    }
}

struct V2(Vec2);

impl Serialize for V2 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("x", &Num(self.0.x))?;
        m.serialize_entry("y", &Num(self.0.y))?;
        m.end()
    }
}

struct Stops<'a>(&'a [GradientStop]);

impl Serialize for Stops<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for stop in self.0 {
            seq.serialize_element(&StopJson(stop))?;
        }
        seq.end()
    }
}

struct StopJson<'a>(&'a GradientStop);

impl Serialize for StopJson<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("at", &Num(self.0.at))?;
        m.serialize_entry("color", &self.0.color)?;
        m.end()
    }
}

impl Serialize for Paint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Paint::None => s.serialize_str("none"),
            Paint::Solid(c) => c.serialize(s),
            Paint::Linear { angle, stops } => {
                let mut m = s.serialize_map(Some(3))?;
                m.serialize_entry("kind", "linear")?;
                m.serialize_entry("angle", &Num(*angle))?;
                m.serialize_entry("stops", &Stops(stops))?;
                m.end()
            }
            Paint::Radial {
                center,
                radius,
                stops,
            } => {
                let mut m = s.serialize_map(Some(4))?;
                m.serialize_entry("kind", "radial")?;
                m.serialize_entry("center", &V2(*center))?;
                m.serialize_entry("radius", &Num(*radius))?;
                m.serialize_entry("stops", &Stops(stops))?;
                m.end()
            }
        }
    }
}

fn picture_entries<M: SerializeMap>(m: &mut M, p: &Picture) -> Result<(), M::Error> {
    m.serialize_entry("anchor", &V2(p.anchor))?;
    m.serialize_entry("asset", &p.asset)?;
    if let Some(w) = p.w {
        m.serialize_entry("w", &Num(w))?;
    }
    if let Some(h) = p.h {
        m.serialize_entry("h", &Num(h))?;
    }
    m.serialize_entry("fit", p.fit.as_str())
}

impl Serialize for Node {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let c = &self.common;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("type", self.kind.tag())?;
        m.serialize_entry("x", &Num(c.x))?;
        m.serialize_entry("y", &Num(c.y))?;
        m.serialize_entry("rotation", &Num(c.rotation))?;
        if c.scale.x.to_bits() == c.scale.y.to_bits() {
            m.serialize_entry("scale", &Num(c.scale.x))?;
        } else {
            m.serialize_entry("scale", &V2(c.scale))?;
        }
        m.serialize_entry("opacity", &Num(c.opacity))?;
        m.serialize_entry("blend", blend_name(c.blend))?;
        match &self.kind {
            NodeKind::Group { clip, children } => {
                if let Some(r) = clip {
                    let clip = serde_json::json!({
                        "x": canonical(r.x), "y": canonical(r.y), "w": canonical(r.w),
                        "h": canonical(r.h), "radius": canonical(r.radius),
                    });
                    m.serialize_entry("clip", &clip)?;
                }
                m.serialize_entry("children", &Nodes(children))?;
            }
            NodeKind::Rect(r) => {
                m.serialize_entry("anchor", &V2(r.anchor))?;
                m.serialize_entry("w", &Num(r.w))?;
                m.serialize_entry("h", &Num(r.h))?;
                m.serialize_entry("radius", &Num(r.radius))?;
                m.serialize_entry("fill", &r.fill)?;
                m.serialize_entry("stroke", &r.stroke)?;
                m.serialize_entry("strokeWidth", &Num(r.stroke_width))?;
            }
            NodeKind::Ellipse(e) => {
                m.serialize_entry("anchor", &V2(e.anchor))?;
                m.serialize_entry("w", &Num(e.w))?;
                m.serialize_entry("h", &Num(e.h))?;
                m.serialize_entry("fill", &e.fill)?;
                m.serialize_entry("stroke", &e.stroke)?;
                m.serialize_entry("strokeWidth", &Num(e.stroke_width))?;
            }
            NodeKind::Path(p) => {
                m.serialize_entry("d", &p.d)?;
                m.serialize_entry("fill", &p.fill)?;
                m.serialize_entry("stroke", &p.stroke)?;
                m.serialize_entry("strokeWidth", &Num(p.stroke_width))?;
                let dash: Vec<Num> = p.dash.iter().map(|d| Num(*d)).collect();
                m.serialize_entry("dash", &dash)?;
                m.serialize_entry("dashOffset", &Num(p.dash_offset))?;
                m.serialize_entry("cap", p.cap.as_str())?;
                m.serialize_entry("join", p.join.as_str())?;
                m.serialize_entry("fillRule", p.fill_rule.as_str())?;
            }
            NodeKind::Text(t) => {
                m.serialize_entry("anchor", &V2(t.anchor))?;
                m.serialize_entry("font", &t.font.to_string())?;
                m.serialize_entry("size", &Num(t.size))?;
                m.serialize_entry("fill", &t.fill)?;
                m.serialize_entry("align", t.align.as_str())?;
                if let Some(w) = t.width {
                    m.serialize_entry("width", &Num(w))?;
                }
                m.serialize_entry("lineHeight", &Num(t.line_height))?;
                m.serialize_entry("letterSpacing", &Num(t.letter_spacing))?;
                m.serialize_entry("text", &t.text)?;
            }
            NodeKind::Image(p) => picture_entries(&mut m, p)?,
            NodeKind::Video { picture, time } => {
                picture_entries(&mut m, picture)?;
                m.serialize_entry("time", &Num(*time))?;
            }
            NodeKind::Effect(e) => {
                m.serialize_entry("effect", &e.effect.to_string())?;
                m.serialize_entry("params", &e.params)?;
                m.serialize_entry("children", &Nodes(&e.children))?;
            }
            NodeKind::Mask(k) => {
                m.serialize_entry("mask", &Nodes(&k.mask))?;
                m.serialize_entry("mode", k.mode.as_str())?;
                m.serialize_entry("invert", &k.invert)?;
                m.serialize_entry("children", &Nodes(&k.children))?;
            }
        }
        m.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f64) -> Arc<Node> {
        Arc::new(Node::new(
            Common::default(),
            NodeKind::Rect(Rect {
                anchor: Vec2::ZERO,
                w,
                h: 10.0,
                radius: 0.0,
                fill: Paint::WHITE,
                stroke: Paint::None,
                stroke_width: 1.0,
            }),
        ))
    }

    #[test]
    fn fonts_parse_from_the_end() {
        let f = |s: &str| Font::parse(s);
        assert_eq!(
            f("Inter").expect("ok"),
            Font {
                family: "Inter".into(),
                weight: 400,
                italic: false
            }
        );
        assert_eq!(
            f("Noto Sans JP 700 italic").expect("ok"),
            Font {
                family: "Noto Sans JP".into(),
                weight: 700,
                italic: true
            }
        );
        assert_eq!(f("Inter italic").expect("ok").weight, 400);
        assert_eq!(f("Bebas Neue 1000").expect("ok").weight, 1000);
        assert!(f("700").is_err());
        assert!(f("Inter 0").is_err());
        assert!(f("Inter 1001").is_err());
        assert!(f("italic").is_err());
        assert_eq!(
            f("Inter 700 italic").expect("ok").to_string(),
            "Inter 700 italic"
        );
    }

    #[test]
    fn equal_subtrees_hash_equally_and_differences_show() {
        let group = |children| {
            Node::new(
                Common::default(),
                NodeKind::Group {
                    clip: None,
                    children,
                },
            )
        };
        let a = group(vec![rect(1.0), rect(2.0)]);
        let b = group(vec![rect(1.0), rect(2.0)]);
        let c = group(vec![rect(2.0), rect(1.0)]);
        assert_eq!(a.hash(), b.hash());
        assert_ne!(a.hash(), c.hash());
        assert_eq!(a.node_count(), 3);
        // -0 and 0 are the same number in a scene.
        assert_eq!(rect(0.0).hash(), rect(-0.0).hash());
        let scene = SceneGraph::new(vec![Arc::new(a)]);
        assert_eq!(scene.node_count(), 3);
        assert_eq!(scene.hash(), SceneGraph::new(vec![Arc::new(b)]).hash());
    }

    #[test]
    fn json_writes_every_default() {
        let scene = SceneGraph::new(vec![rect(4.0)]);
        assert_eq!(
            scene.to_json(),
            "{\"version\":1,\"nodes\":[{\"type\":\"rect\",\"x\":0.0,\"y\":0.0,\"rotation\":0.0,\
             \"scale\":1.0,\"opacity\":1.0,\"blend\":\"normal\",\"anchor\":{\"x\":0.0,\"y\":0.0},\
             \"w\":4.0,\"h\":10.0,\"radius\":0.0,\"fill\":\"#ffffff\",\"stroke\":\"none\",\
             \"strokeWidth\":1.0}]}"
        );
    }

    #[test]
    fn blend_names_are_the_models() {
        for name in BLEND_NAMES {
            let b = blend_from_name(name).expect("known");
            assert_eq!(blend_name(b), *name);
            assert_eq!(
                serde_json::to_value(b).expect("serializes"),
                serde_json::json!(name)
            );
        }
    }
}
