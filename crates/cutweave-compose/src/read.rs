// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads a frame's scene graph and checks it against the schema: from the QuickJS heap (the
//! playback path, no JSON round trip: S4b finding 3) or from JSON (declarative scenes, tests).
//! Both go through the one validator below, generic over [`Source`].
//!
//! `undefined` reads as absent (a JS object may hold a key whose value is `undefined`); `null`,
//! a wrong type, a non-finite number, an unknown property or node kind, or a missing required
//! property is an error naming the node (`nodes/0/children/2 (rect)/fill`).

use std::sync::Arc;

use cutweave_model::text::GradientStop;
use cutweave_model::{Color, PluginRef, Vec2};

use crate::scene::{
    BLEND_NAMES, ClipRect, Common, Effect, Ellipse, FillRule, Fit, Font, LineCap, LineJoin,
    MAX_DEPTH, MAX_GRADIENT_STOPS, MAX_NODES, Mask, MaskMode, Node, NodeKind, Paint, Path, Picture,
    Rect, SCENE_GRAPH_VERSION, SceneGraph, Text, TextAlign, blend_from_name, canonical,
};

macro_rules! fields {
    ($($variant:ident = $name:literal,)+) => {
        /// Every property name the scene graph has, at any level.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Field {
            $($variant,)+
        }

        impl Field {
            pub(crate) const ALL: &'static [Field] = &[$(Field::$variant,)+];

            pub(crate) const fn name(self) -> &'static str {
                match self {
                    $(Field::$variant => $name,)+
                }
            }

            pub(crate) fn from_name(s: &str) -> Option<Field> {
                match s {
                    $($name => Some(Field::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

fields! {
    Type = "type",
    X = "x",
    Y = "y",
    W = "w",
    H = "h",
    Fill = "fill",
    Children = "children",
    Opacity = "opacity",
    Rotation = "rotation",
    Scale = "scale",
    Anchor = "anchor",
    Blend = "blend",
    Radius = "radius",
    Stroke = "stroke",
    StrokeWidth = "strokeWidth",
    Text = "text",
    Font = "font",
    Size = "size",
    Align = "align",
    Width = "width",
    LineHeight = "lineHeight",
    LetterSpacing = "letterSpacing",
    Clip = "clip",
    D = "d",
    Dash = "dash",
    DashOffset = "dashOffset",
    Cap = "cap",
    Join = "join",
    FillRule = "fillRule",
    Asset = "asset",
    Fit = "fit",
    Time = "time",
    Effect = "effect",
    Params = "params",
    Mask = "mask",
    Mode = "mode",
    Invert = "invert",
    Kind = "kind",
    Angle = "angle",
    Stops = "stops",
    At = "at",
    Color = "color",
    Center = "center",
    Version = "version",
    Nodes = "nodes",
}

/// A property name as a source gives it.
pub(crate) enum Key {
    Known(Field),
    Unknown(String),
}

impl Key {
    fn name(&self) -> &str {
        match self {
            Key::Known(f) => f.name(),
            Key::Unknown(s) => s,
        }
    }
}

/// A value as the validator sees it.
pub(crate) enum View<V> {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<V>),
    Object(Vec<(Key, V)>),
    /// Anything else (a function, a symbol, a bigint): named for the error.
    Other(&'static str),
}

/// Where scene values come from.
pub(crate) trait Source {
    type Value;
    /// Why reading stopped (an engine error, not a schema error).
    type Abort;
    fn view(&mut self, value: Self::Value) -> Result<View<Self::Value>, Self::Abort>;
    /// The shared form of a node just read (the runtime's subtree cache swaps in an equal one).
    fn intern(&mut self, node: Node) -> Arc<Node> {
        Arc::new(node)
    }
}

/// Why a scene could not be read.
#[derive(Debug)]
pub(crate) enum ReadError<A> {
    /// The scene does not match the schema: where and what.
    Invalid { path: String, message: String },
    /// More than [`MAX_NODES`] nodes.
    TooMany,
    /// Nested deeper than [`MAX_DEPTH`].
    TooDeep { path: String },
    /// The source failed.
    Abort(A),
}

enum Seg {
    Key(&'static str),
    Index(usize),
    Node(&'static str),
}

/// The validator: a source, the path to the current value, and the node count.
struct Reader<'s, S: Source> {
    source: &'s mut S,
    path: Vec<Seg>,
    count: usize,
    max_nodes: usize,
}

type R<T, A> = Result<T, ReadError<A>>;

fn type_name<V>(v: &View<V>) -> &'static str {
    match v {
        View::Undefined => "undefined",
        View::Null => "null",
        View::Bool(_) => "a boolean",
        View::Number(_) => "a number",
        View::String(_) => "a string",
        View::Array(_) => "an array",
        View::Object(_) => "an object",
        View::Other(t) => t,
    }
}

impl<S: Source> Reader<'_, S> {
    fn path(&self) -> String {
        let mut out = String::new();
        for seg in &self.path {
            match seg {
                Seg::Key(k) => {
                    if !out.is_empty() {
                        out.push('/');
                    }
                    out.push_str(k);
                }
                Seg::Index(i) => {
                    out.push('/');
                    out.push_str(&i.to_string());
                }
                Seg::Node(tag) => {
                    out.push_str(" (");
                    out.push_str(tag);
                    out.push(')');
                }
            }
        }
        out
    }

    fn invalid<T>(&self, message: impl Into<String>) -> R<T, S::Abort> {
        Err(ReadError::Invalid {
            path: self.path(),
            message: message.into(),
        })
    }

    fn view(&mut self, v: S::Value) -> R<View<S::Value>, S::Abort> {
        self.source.view(v).map_err(ReadError::Abort)
    }

    fn expected<T>(&self, what: &str, got: &View<S::Value>) -> R<T, S::Abort> {
        self.invalid(format!("expected {what}, got {}", type_name(got)))
    }

    /// Runs `f` with `key` on the path.
    fn at<T>(
        &mut self,
        key: &'static str,
        f: impl FnOnce(&mut Self) -> R<T, S::Abort>,
    ) -> R<T, S::Abort> {
        self.path.push(Seg::Key(key));
        let r = f(self);
        self.path.pop();
        r
    }

    fn number(&mut self, v: S::Value) -> R<f64, S::Abort> {
        match self.view(v)? {
            View::Number(n) if n.is_finite() => Ok(canonical(n)),
            View::Number(n) => self.invalid(format!("expected a finite number, got {n}")),
            other => self.expected("a number", &other),
        }
    }

    fn string(&mut self, v: S::Value) -> R<String, S::Abort> {
        match self.view(v)? {
            View::String(s) => Ok(s),
            other => self.expected("a string", &other),
        }
    }

    fn boolean(&mut self, v: S::Value) -> R<bool, S::Abort> {
        match self.view(v)? {
            View::Bool(b) => Ok(b),
            other => self.expected("a boolean", &other),
        }
    }

    fn name<T>(
        &mut self,
        v: S::Value,
        names: &[&str],
        parse: impl Fn(&str) -> Option<T>,
    ) -> R<T, S::Abort> {
        let s = self.string(v)?;
        match parse(&s) {
            Some(t) => Ok(t),
            None => self.invalid(format!("\"{s}\" is not one of {}", names.join(", "))),
        }
    }

    /// An object's present entries (`undefined` values dropped).
    fn object(&mut self, v: S::Value, what: &str) -> R<Vec<(Key, S::Value)>, S::Abort> {
        match self.view(v)? {
            View::Object(entries) => Ok(entries),
            other => self.expected(what, &other),
        }
    }

    fn array(&mut self, v: S::Value, what: &str) -> R<Vec<S::Value>, S::Abort> {
        match self.view(v)? {
            View::Array(items) => Ok(items),
            other => self.expected(what, &other),
        }
    }

    fn unknown<T>(&self, key: &Key, on: &str) -> R<T, S::Abort> {
        self.invalid(format!("unknown property \"{}\" on {on}", key.name()))
    }

    fn vec2(&mut self, v: S::Value) -> R<Vec2, S::Abort> {
        let (mut x, mut y) = (None, None);
        for (key, value) in self.object(v, "an {x, y} object")? {
            match key {
                Key::Known(Field::X) => x = Some(self.at("x", |r| r.number(value))?),
                Key::Known(Field::Y) => y = Some(self.at("y", |r| r.number(value))?),
                other => return self.unknown(&other, "{x, y}"),
            }
        }
        match (x, y) {
            (Some(x), Some(y)) => Ok(Vec2 { x, y }),
            _ => self.invalid("an {x, y} object needs both x and y"),
        }
    }

    fn scale(&mut self, v: S::Value) -> R<Vec2, S::Abort> {
        match self.view(v)? {
            View::Number(n) if n.is_finite() => Ok(Vec2 {
                x: canonical(n),
                y: canonical(n),
            }),
            View::Object(entries) => {
                let (mut x, mut y) = (None, None);
                for (key, value) in entries {
                    match key {
                        Key::Known(Field::X) => x = Some(self.at("x", |r| r.number(value))?),
                        Key::Known(Field::Y) => y = Some(self.at("y", |r| r.number(value))?),
                        other => return self.unknown(&other, "{x, y}"),
                    }
                }
                match (x, y) {
                    (Some(x), Some(y)) => Ok(Vec2 { x, y }),
                    _ => self.invalid("an {x, y} scale needs both x and y"),
                }
            }
            View::Number(n) => self.invalid(format!("expected a finite number, got {n}")),
            other => self.expected("a number or an {x, y} object", &other),
        }
    }

    fn color(&mut self, s: &str) -> R<Color, S::Abort> {
        // The schema's pattern: `#rrggbb` or `#rrggbbaa` (the model also accepts nothing else).
        match s.parse::<Color>() {
            Ok(c) => Ok(c),
            Err(_) => self.invalid(format!(
                "\"{s}\" is not a colour like \"#rrggbb\" or \"#rrggbbaa\""
            )),
        }
    }

    fn stops(&mut self, v: S::Value) -> R<Vec<GradientStop>, S::Abort> {
        let items = self.array(v, "an array of stops")?;
        if !(2..=MAX_GRADIENT_STOPS).contains(&items.len()) {
            return self.invalid(format!(
                "a gradient has 2 to {MAX_GRADIENT_STOPS} stops, not {}",
                items.len()
            ));
        }
        let mut stops = Vec::with_capacity(items.len());
        for (i, item) in items.into_iter().enumerate() {
            self.path.push(Seg::Index(i));
            let (mut at, mut color) = (None, None);
            for (key, value) in self.object(item, "a {at, color} stop")? {
                match key {
                    Key::Known(Field::At) => at = Some(self.at("at", |r| r.number(value))?),
                    Key::Known(Field::Color) => {
                        let s = self.at("color", |r| r.string(value))?;
                        color = Some(self.at("color", |r| r.color(&s))?);
                    }
                    other => return self.unknown(&other, "a gradient stop"),
                }
            }
            let (Some(at), Some(color)) = (at, color) else {
                return self.invalid("a gradient stop needs at and color");
            };
            self.path.pop();
            stops.push(GradientStop { at, color });
        }
        Ok(stops)
    }

    fn paint(&mut self, v: S::Value) -> R<Paint, S::Abort> {
        match self.view(v)? {
            View::String(s) if s == "none" => Ok(Paint::None),
            View::String(s) => Ok(Paint::Solid(self.color(&s)?)),
            View::Object(entries) => {
                let (mut kind, mut angle, mut center, mut radius, mut stops) =
                    (None, None, None, None, None);
                for (key, value) in entries {
                    match key {
                        Key::Known(Field::Kind) => {
                            kind = Some(self.at("kind", |r| {
                                r.name(value, &["linear", "radial"], |s| match s {
                                    "linear" => Some(true),
                                    "radial" => Some(false),
                                    _ => None,
                                })
                            })?);
                        }
                        Key::Known(Field::Angle) => {
                            angle = Some(self.at("angle", |r| r.number(value))?);
                        }
                        Key::Known(Field::Center) => {
                            center = Some(self.at("center", |r| r.vec2(value))?);
                        }
                        Key::Known(Field::Radius) => {
                            radius = Some(self.at("radius", |r| r.number(value))?);
                        }
                        Key::Known(Field::Stops) => {
                            stops = Some(self.at("stops", |r| r.stops(value))?);
                        }
                        other => return self.unknown(&other, "a gradient"),
                    }
                }
                match (kind, angle, center, radius, stops) {
                    (Some(true), Some(angle), None, None, Some(stops)) => {
                        Ok(Paint::Linear { angle, stops })
                    }
                    (Some(false), None, Some(center), Some(radius), Some(stops)) => {
                        Ok(Paint::Radial {
                            center,
                            radius,
                            stops,
                        })
                    }
                    (Some(true), ..) => {
                        self.invalid("a linear gradient has exactly kind, angle and stops")
                    }
                    (Some(false), ..) => {
                        self.invalid("a radial gradient has exactly kind, center, radius and stops")
                    }
                    (None, ..) => self.invalid("a gradient needs a kind: \"linear\" or \"radial\""),
                }
            }
            other => self.expected("a colour, \"none\" or a gradient", &other),
        }
    }

    fn clip(&mut self, v: S::Value) -> R<ClipRect, S::Abort> {
        let mut clip = ClipRect {
            x: 0.0,
            y: 0.0,
            w: f64::NAN,
            h: f64::NAN,
            radius: 0.0,
        };
        for (key, value) in self.object(v, "a {x, y, w, h, radius} rectangle")? {
            match key {
                Key::Known(Field::X) => clip.x = self.at("x", |r| r.number(value))?,
                Key::Known(Field::Y) => clip.y = self.at("y", |r| r.number(value))?,
                Key::Known(Field::W) => clip.w = self.at("w", |r| r.number(value))?,
                Key::Known(Field::H) => clip.h = self.at("h", |r| r.number(value))?,
                Key::Known(Field::Radius) => {
                    clip.radius = self.at("radius", |r| r.number(value))?;
                }
                other => return self.unknown(&other, "a clip rectangle"),
            }
        }
        if clip.w.is_nan() || clip.h.is_nan() {
            return self.invalid("a clip rectangle needs w and h");
        }
        Ok(clip)
    }

    fn json(&mut self, v: S::Value, depth: usize) -> R<serde_json::Value, S::Abort> {
        if depth > MAX_DEPTH {
            return Err(ReadError::TooDeep { path: self.path() });
        }
        Ok(match self.view(v)? {
            View::Null => serde_json::Value::Null,
            View::Bool(b) => serde_json::Value::Bool(b),
            View::Number(n) => match serde_json::Number::from_f64(canonical(n)) {
                Some(n) => serde_json::Value::Number(n),
                None => return self.invalid(format!("expected a finite number, got {n}")),
            },
            View::String(s) => serde_json::Value::String(s),
            View::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.into_iter().enumerate() {
                    self.path.push(Seg::Index(i));
                    out.push(self.json(item, depth + 1)?);
                    self.path.pop();
                }
                serde_json::Value::Array(out)
            }
            View::Object(entries) => {
                let mut out = serde_json::Map::new();
                for (key, value) in entries {
                    let name = key.name().to_string();
                    self.path.push(Seg::Key("params"));
                    let v = self.json(value, depth + 1)?;
                    self.path.pop();
                    out.insert(name, v);
                }
                serde_json::Value::Object(out)
            }
            other @ (View::Undefined | View::Other(_)) => {
                return self.expected("JSON data", &other);
            }
        })
    }

    fn nodes(&mut self, v: S::Value, depth: usize) -> R<Vec<Arc<Node>>, S::Abort> {
        let items = self.array(v, "an array of nodes")?;
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.into_iter().enumerate() {
            self.path.push(Seg::Index(i));
            let node = self.node(item, depth)?;
            out.push(self.source.intern(node));
            self.path.pop();
        }
        Ok(out)
    }

    /// One node and its subtree.
    #[allow(clippy::too_many_lines)] // One match per property, in schema order.
    fn node(&mut self, v: S::Value, depth: usize) -> R<Node, S::Abort> {
        if depth >= MAX_DEPTH {
            return Err(ReadError::TooDeep { path: self.path() });
        }
        self.count += 1;
        if self.count > self.max_nodes {
            return Err(ReadError::TooMany);
        }
        let mut entries = self.object(v, "a scene node")?;
        let Some(at) = entries
            .iter()
            .position(|(k, _)| matches!(k, Key::Known(Field::Type)))
        else {
            return self.invalid("a node needs a `type`");
        };
        let (_, type_value) = entries.remove(at);
        let tag = self.at("type", |r| r.string(type_value))?;
        let kind = match tag.as_str() {
            "group" => "group",
            "rect" => "rect",
            "ellipse" => "ellipse",
            "path" => "path",
            "text" => "text",
            "image" => "image",
            "video" => "video",
            "effect" => "effect",
            "mask" => "mask",
            other => {
                return self.invalid(format!(
                    "unknown node type \"{other}\" (group, rect, ellipse, path, text, image, video, effect or mask)"
                ));
            }
        };
        self.path.push(Seg::Node(kind));
        let node = self.node_of(kind, entries, depth);
        self.path.pop();
        node
    }

    // `w`, `h` and `d` are the schema's own property names.
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)]
    fn node_of(
        &mut self,
        kind: &'static str,
        entries: Vec<(Key, S::Value)>,
        depth: usize,
    ) -> R<Node, S::Abort> {
        let mut common = Common::default();
        let mut anchor = Vec2::ZERO;
        let (mut w, mut h) = (None, None);
        let mut radius = 0.0;
        let (mut fill, mut stroke, mut stroke_width) = (Paint::WHITE, Paint::None, 1.0);
        let mut clip = None;
        let mut children = Vec::new();
        let (mut d, mut dash, mut dash_offset) = (None, Vec::new(), 0.0);
        let (mut cap, mut join, mut fill_rule) =
            (LineCap::Butt, LineJoin::Miter, FillRule::Nonzero);
        // The default font is built only for a text node that has none (it allocates).
        let (mut text, mut font, mut size, mut align, mut width) =
            (None, None, 48.0, TextAlign::Left, None);
        let (mut line_height, mut letter_spacing) = (1.2, 0.0);
        let (mut asset, mut fit, mut time) = (None, Fit::Contain, None);
        let (mut effect, mut params) = (None, serde_json::Map::new());
        let (mut mask, mut mode, mut invert) = (None, MaskMode::Alpha, false);

        let boxed = matches!(kind, "rect" | "ellipse" | "text" | "image" | "video");
        let painted = matches!(kind, "rect" | "ellipse" | "path");
        let container = matches!(kind, "group" | "effect" | "mask");
        let picture = matches!(kind, "image" | "video");

        for (key, value) in entries {
            let Key::Known(field) = key else {
                return self.unknown(&key, &format!("a {kind} node"));
            };
            let name = field.name();
            self.path.push(Seg::Key(name));
            match field {
                Field::X => common.x = self.number(value)?,
                Field::Y => common.y = self.number(value)?,
                Field::Rotation => common.rotation = self.number(value)?,
                Field::Scale => common.scale = self.scale(value)?,
                Field::Opacity => common.opacity = self.number(value)?.clamp(0.0, 1.0),
                Field::Blend => {
                    common.blend = self.name(value, BLEND_NAMES, blend_from_name)?;
                }
                Field::Anchor if boxed => anchor = self.vec2(value)?,
                Field::W if boxed => w = Some(self.number(value)?),
                Field::H if boxed => h = Some(self.number(value)?),
                Field::Radius if kind == "rect" => radius = self.number(value)?,
                Field::Fill if painted || kind == "text" => fill = self.paint(value)?,
                Field::Stroke if painted => stroke = self.paint(value)?,
                Field::StrokeWidth if painted => stroke_width = self.number(value)?,
                Field::Clip if kind == "group" => clip = Some(self.clip(value)?),
                Field::Children if container => children = self.nodes(value, depth + 1)?,
                Field::D if kind == "path" => d = Some(self.string(value)?),
                Field::Dash if kind == "path" => {
                    let items = self.array(value, "an array of lengths")?;
                    dash = Vec::with_capacity(items.len());
                    for (i, item) in items.into_iter().enumerate() {
                        self.path.push(Seg::Index(i));
                        dash.push(self.number(item)?);
                        self.path.pop();
                    }
                }
                Field::DashOffset if kind == "path" => dash_offset = self.number(value)?,
                Field::Cap if kind == "path" => {
                    cap = self.name(value, LineCap::NAMES, LineCap::from_name)?;
                }
                Field::Join if kind == "path" => {
                    join = self.name(value, LineJoin::NAMES, LineJoin::from_name)?;
                }
                Field::FillRule if kind == "path" => {
                    fill_rule = self.name(value, FillRule::NAMES, FillRule::from_name)?;
                }
                Field::Text if kind == "text" => text = Some(self.string(value)?),
                Field::Font if kind == "text" => {
                    let s = self.string(value)?;
                    font = match Font::parse(&s) {
                        Ok(f) => Some(f),
                        Err(e) => return self.invalid(e),
                    };
                }
                Field::Size if kind == "text" => size = self.number(value)?,
                Field::Align if kind == "text" => {
                    align = self.name(value, TextAlign::NAMES, TextAlign::from_name)?;
                }
                Field::Width if kind == "text" => width = Some(self.number(value)?),
                Field::LineHeight if kind == "text" => line_height = self.number(value)?,
                Field::LetterSpacing if kind == "text" => letter_spacing = self.number(value)?,
                Field::Asset if picture => {
                    let s = self.string(value)?;
                    if s.is_empty() {
                        return self.invalid("an asset id is not empty");
                    }
                    asset = Some(s);
                }
                Field::Fit if picture => fit = self.name(value, Fit::NAMES, Fit::from_name)?,
                Field::Time if kind == "video" => time = Some(self.number(value)?),
                Field::Effect if kind == "effect" => {
                    let s = self.string(value)?;
                    effect = match PluginRef::parse(&s) {
                        Ok(r) => Some(r),
                        Err(_) => {
                            return self.invalid(format!(
                                "\"{s}\" is not an effect reference like \"cutweave.fx.gaussian-blur@1\""
                            ));
                        }
                    };
                }
                Field::Params if kind == "effect" => match self.json(value, depth + 1)? {
                    serde_json::Value::Object(map) => params = map,
                    _ => return self.invalid("expected an object of parameters"),
                },
                Field::Mask if kind == "mask" => mask = Some(self.nodes(value, depth + 1)?),
                Field::Mode if kind == "mask" => {
                    mode = self.name(value, MaskMode::NAMES, MaskMode::from_name)?;
                }
                Field::Invert if kind == "mask" => invert = self.boolean(value)?,
                _ => {
                    self.path.pop();
                    return self.unknown(&Key::Known(field), &format!("a {kind} node"));
                }
            }
            self.path.pop();
        }

        let required = |name: &str, present: bool| {
            if present {
                Ok(())
            } else {
                self.invalid(format!("a {kind} node needs `{name}`"))
            }
        };
        let kind = match kind {
            "group" => NodeKind::Group { clip, children },
            "rect" | "ellipse" => {
                required("w", w.is_some())?;
                required("h", h.is_some())?;
                let (w, h) = (w.unwrap_or_default(), h.unwrap_or_default());
                if kind == "rect" {
                    NodeKind::Rect(Rect {
                        anchor,
                        w,
                        h,
                        radius,
                        fill,
                        stroke,
                        stroke_width,
                    })
                } else {
                    NodeKind::Ellipse(Ellipse {
                        anchor,
                        w,
                        h,
                        fill,
                        stroke,
                        stroke_width,
                    })
                }
            }
            "path" => {
                required("d", d.is_some())?;
                NodeKind::Path(Path {
                    d: d.unwrap_or_default(),
                    fill,
                    stroke,
                    stroke_width,
                    dash,
                    dash_offset,
                    cap,
                    join,
                    fill_rule,
                })
            }
            "text" => {
                required("text", text.is_some())?;
                NodeKind::Text(Text {
                    anchor,
                    text: text.unwrap_or_default(),
                    font: font.unwrap_or_else(|| Font {
                        family: "Inter".into(),
                        weight: 400,
                        italic: false,
                    }),
                    size,
                    fill,
                    align,
                    width,
                    line_height,
                    letter_spacing,
                })
            }
            "image" | "video" => {
                required("asset", asset.is_some())?;
                let picture = Picture {
                    anchor,
                    asset: asset.unwrap_or_default(),
                    w,
                    h,
                    fit,
                };
                if kind == "image" {
                    NodeKind::Image(picture)
                } else {
                    required("time", time.is_some())?;
                    NodeKind::Video {
                        picture,
                        time: time.unwrap_or_default(),
                    }
                }
            }
            "effect" => {
                required("effect", effect.is_some())?;
                let Some(effect) = effect else {
                    return self.invalid("an effect node needs `effect`");
                };
                NodeKind::Effect(Effect {
                    effect,
                    params,
                    children,
                })
            }
            _ => {
                required("mask", mask.is_some())?;
                NodeKind::Mask(Mask {
                    mask: mask.unwrap_or_default(),
                    mode,
                    invert,
                    children,
                })
            }
        };
        Ok(Node::new(common, kind))
    }

    fn scene(&mut self, v: S::Value) -> R<Vec<Arc<Node>>, S::Abort> {
        let mut version = None;
        let mut nodes = None;
        for (key, value) in self.object(v, "a scene graph {version, nodes}")? {
            match key {
                Key::Known(Field::Version) => {
                    version = Some(self.at("version", |r| r.number(value))?);
                }
                Key::Known(Field::Nodes) => {
                    self.path.push(Seg::Key("nodes"));
                    nodes = Some(self.nodes(value, 0)?);
                    self.path.pop();
                }
                other => return self.unknown(&other, "a scene graph"),
            }
        }
        if version != Some(f64::from(SCENE_GRAPH_VERSION)) {
            return self.invalid(format!(
                "a scene graph has `version: {SCENE_GRAPH_VERSION}`, not {version:?}"
            ));
        }
        match nodes {
            Some(nodes) => Ok(nodes),
            None => self.invalid("a scene graph needs `nodes`"),
        }
    }
}

/// Reads and checks a whole frame `{version, nodes}`.
pub(crate) fn read_scene<S: Source>(
    source: &mut S,
    value: S::Value,
    max_nodes: usize,
) -> Result<Vec<Arc<Node>>, ReadError<S::Abort>> {
    let mut reader = Reader {
        source,
        path: Vec::new(),
        count: 0,
        max_nodes: max_nodes.min(MAX_NODES),
    };
    reader.scene(value)
}

/// `serde_json` values as a [`Source`].
pub(crate) struct JsonSource;

impl<'a> Source for &'a JsonSource {
    type Value = &'a serde_json::Value;
    type Abort = std::convert::Infallible;

    fn view(
        &mut self,
        v: &'a serde_json::Value,
    ) -> Result<View<&'a serde_json::Value>, Self::Abort> {
        Ok(match v {
            serde_json::Value::Null => View::Null,
            serde_json::Value::Bool(b) => View::Bool(*b),
            serde_json::Value::Number(n) => View::Number(n.as_f64().unwrap_or(f64::NAN)),
            serde_json::Value::String(s) => View::String(s.clone()),
            serde_json::Value::Array(a) => View::Array(a.iter().collect()),
            serde_json::Value::Object(o) => View::Object(
                o.iter()
                    .map(|(k, v)| {
                        let key =
                            Field::from_name(k).map_or_else(|| Key::Unknown(k.clone()), Key::Known);
                        (key, v)
                    })
                    .collect(),
            ),
        })
    }
}

/// Why a scene from JSON is not a scene.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SceneError {
    /// The scene does not match the schema.
    #[error("{message} (at {path})")]
    Invalid {
        /// The node path.
        path: String,
        /// What is wrong.
        message: String,
    },
    /// More than [`MAX_NODES`] nodes.
    #[error("the scene has more than {MAX_NODES} nodes")]
    TooMany,
    /// Nested deeper than [`MAX_DEPTH`].
    #[error("the scene nests deeper than {MAX_DEPTH} levels (at {path})")]
    TooDeep {
        /// Where.
        path: String,
    },
}

impl SceneGraph {
    /// A scene from its JSON form (`{"version": 1, "nodes": [...]}`), checked against the
    /// schema: the declarative path, and how tests and fixtures build scenes.
    ///
    /// # Errors
    /// [`SceneError`] when the JSON is not a valid scene.
    pub fn from_json(value: &serde_json::Value) -> Result<SceneGraph, SceneError> {
        let mut source = &JsonSource;
        match read_scene(&mut source, value, MAX_NODES) {
            Ok(nodes) => Ok(SceneGraph::new(nodes)),
            Err(ReadError::Invalid { path, message }) => Err(SceneError::Invalid { path, message }),
            Err(ReadError::TooMany) => Err(SceneError::TooMany),
            Err(ReadError::TooDeep { path }) => Err(SceneError::TooDeep { path }),
            Err(ReadError::Abort(never)) => match never {},
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[allow(clippy::needless_pass_by_value)] // Called with json!(...) literals.
    fn scene(nodes: serde_json::Value) -> Result<SceneGraph, SceneError> {
        SceneGraph::from_json(&json!({ "version": 1, "nodes": nodes }))
    }

    #[allow(clippy::needless_pass_by_value)] // Called with json!(...) literals.
    fn invalid(nodes: serde_json::Value) -> (String, String) {
        match scene(nodes) {
            Err(SceneError::Invalid { path, message }) => (path, message),
            other => panic!("expected invalid, got {other:?}"),
        }
    }

    #[test]
    fn defaults_fill_absent_properties() {
        let s = scene(json!([{ "type": "text", "text": "Hi" }])).expect("valid");
        let NodeKind::Text(t) = s.nodes()[0].kind() else {
            panic!("text")
        };
        assert_eq!(t.font.family, "Inter");
        assert_eq!(t.size.to_bits(), 48f64.to_bits());
        assert_eq!(t.fill, Paint::WHITE);
        assert_eq!(t.line_height.to_bits(), 1.2f64.to_bits());
        assert_eq!(*s.nodes()[0].common(), Common::default());
    }

    #[test]
    fn a_full_scene_round_trips_through_json() {
        let source = json!([{
            "type": "group", "x": 10, "opacity": 0.5, "blend": "soft_light",
            "clip": { "w": 100, "h": 50, "radius": 4 },
            "children": [
                { "type": "rect", "w": 10, "h": 5, "radius": 2, "scale": { "x": 2, "y": 3 },
                  "fill": { "kind": "linear", "angle": 90,
                            "stops": [{ "at": 0, "color": "#000000" }, { "at": 1, "color": "#ffffff80" }] },
                  "stroke": "#7c5cff", "strokeWidth": 2 },
                { "type": "ellipse", "w": 4, "h": 4, "anchor": { "x": 0.5, "y": 0.5 },
                  "fill": { "kind": "radial", "center": { "x": 0.5, "y": 0.5 }, "radius": 0.5,
                            "stops": [{ "at": 0, "color": "#ff0000" }, { "at": 1, "color": "#0000ff" }] } },
                { "type": "path", "d": "M0 0L10 10", "dash": [4, 2], "cap": "round", "join": "bevel",
                  "fillRule": "evenodd", "fill": "none", "stroke": "#ffffff" },
                { "type": "text", "text": "Hello", "font": "Inter 700 italic", "align": "center",
                  "width": 300, "size": 42 },
                { "type": "image", "asset": "logo", "w": 96, "fit": "cover" },
                { "type": "video", "asset": "clip-1", "time": 1.5 },
                { "type": "effect", "effect": "cutweave.fx.gaussian-blur@1",
                  "params": { "radius": 4, "tags": ["a", null] }, "children": [] },
                { "type": "mask", "mask": [{ "type": "rect", "w": 1, "h": 1 }], "mode": "luminance",
                  "invert": true, "children": [{ "type": "rect", "w": 2, "h": 2 }] }
            ]
        }]);
        let s = scene(source).expect("valid");
        assert_eq!(s.node_count(), 11);
        let again: serde_json::Value = serde_json::from_str(&s.to_json()).expect("json");
        let s2 = SceneGraph::from_json(&again).expect("its own JSON is valid");
        assert_eq!(s.hash(), s2.hash());
        assert_eq!(s.to_json(), s2.to_json());
    }

    #[test]
    fn schema_violations_name_the_node() {
        assert_eq!(
            invalid(
                json!([{ "type": "group", "children": [{ "type": "rect", "w": 1, "h": 1, "colour": "#fff" }] }])
            ),
            (
                "nodes/0 (group)/children/0 (rect)".to_string(),
                "unknown property \"colour\" on a rect node".to_string()
            )
        );
        assert_eq!(
            invalid(json!([{ "type": "rect", "w": 1 }])).1,
            "a rect node needs `h`"
        );
        assert_eq!(
            invalid(json!([{ "type": "circle" }])).1,
            "unknown node type \"circle\" (group, rect, ellipse, path, text, image, video, effect or mask)"
        );
        assert_eq!(
            invalid(json!([{ "type": "rect", "w": 1, "h": 1, "fill": "red" }])),
            (
                "nodes/0 (rect)/fill".to_string(),
                "\"red\" is not a colour like \"#rrggbb\" or \"#rrggbbaa\"".to_string()
            )
        );
        assert_eq!(
            invalid(json!([{ "type": "rect", "w": 1, "h": 1, "blend": "hard_light" }])).0,
            "nodes/0 (rect)/blend"
        );
        assert_eq!(
            invalid(json!([{ "type": "rect", "w": null, "h": 1 }])).1,
            "expected a number, got null"
        );
        assert_eq!(
            invalid(json!([{ "type": "group", "radius": 3 }])).1,
            "unknown property \"radius\" on a group node"
        );
        assert_eq!(
            invalid(json!([{ "type": "text", "text": "x", "font": "Inter 2000" }])).1,
            "font weight 2000 is not 1 to 1000"
        );
        assert_eq!(
            invalid(json!([{ "type": "image", "asset": "" }])).1,
            "an asset id is not empty"
        );
        assert_eq!(
            invalid(json!([{ "type": "effect", "effect": "blur" }])).0,
            "nodes/0 (effect)/effect"
        );
        assert_eq!(
            invalid(json!([{ "type": "rect", "w": 1, "h": 1, "fill": { "kind": "linear", "angle": 0, "stops": [{ "at": 0, "color": "#000000" }] } }])).1,
            "a gradient has 2 to 16 stops, not 1"
        );
        assert!(SceneGraph::from_json(&json!({ "version": 2, "nodes": [] })).is_err());
        assert!(SceneGraph::from_json(&json!({ "version": 1, "nodes": [], "extra": 1 })).is_err());
    }

    #[test]
    fn opacity_is_clamped() {
        let s = scene(json!([{ "type": "rect", "w": 1, "h": 1, "opacity": 3 }])).expect("valid");
        assert_eq!(s.nodes()[0].common().opacity.to_bits(), 1f64.to_bits());
    }

    #[test]
    fn caps_hold() {
        let many: Vec<_> = (0..=MAX_NODES)
            .map(|_| json!({ "type": "rect", "w": 1, "h": 1 }))
            .collect();
        assert_eq!(scene(json!(many)), Err(SceneError::TooMany));
        let mut deep = json!({ "type": "rect", "w": 1, "h": 1 });
        for _ in 0..MAX_DEPTH {
            deep = json!({ "type": "group", "children": [deep] });
        }
        assert!(matches!(
            scene(json!([deep])),
            Err(SceneError::TooDeep { .. })
        ));
    }

    #[test]
    fn every_field_name_round_trips() {
        for f in Field::ALL {
            assert_eq!(Field::from_name(f.name()), Some(*f));
        }
    }
}
