// SPDX-License-Identifier: GPL-3.0-or-later
//! The render graph (arch §8: "cull · order · allocate · cache keys"): a DAG of passes compiled
//! from a [`SceneDescription`] for one output target.
//!
//! * **Passes** read 0..n resources and write exactly one. A source frame lowers to a `Decode`
//!   pass producing a premultiplied, linear-light, Rec.709 `Rgba16Float` texture of the frame's
//!   size (plus the mip levels its layers need); a `Background` pass starts the canvas; each
//!   visible layer is a `Composite` pass placing a decoded texture over the canvas with its
//!   transform, crop, opacity and blend mode; `Output` encodes the canvas for CPU readback.
//!   Composites are written as new resources (a pure DAG); the executor aliases a backdrop to
//!   the composite that is its last reader, so compositing happens in place.
//! * **Cache keys** are Merkle hashes: `key = H(op, params, size, input keys)`. A still image's
//!   decode has the same key on every frame, so the executor reuses its texture; the output key
//!   identifies the whole frame, i.e. the `(subgraph hash, t)` frame-cache key of §8.
//! * **Culling** happens while building, before any frame is requested where possible: zero
//!   opacity, degenerate transforms, empty crops, layers entirely off the output, frames the
//!   source cannot provide (recorded in [`RenderGraph::missing`]; a layer whose media file is
//!   gone, [`FrameError::Offline`], is not culled: it shows the [`crate::slate`]), and **occlusion**: everything
//!   below an opaque (Y'CbCr), normal-blend, opacity-1 layer covering the whole output is never
//!   decoded. Compositing over such a cover is exact (`src + dst·0`), so culling never changes
//!   a pixel. Two layers showing the same frame share one decode.
//! * **Order** is a deterministic Kahn topological sort; the executor derives texture lifetimes
//!   (last readers) from it. Unreachable passes are pruned.
//!
//! * **Blend modes** (arch §8's core set, WP-2C.04): the `Composite` op carries the layer's
//!   [`BlendMode`] (formulas in its docs); a non-normal layer reads the canvas below, which the
//!   executor copies before drawing it. Only normal layers occlude: every other mode lets the
//!   backdrop through.
//! * **Background fill** (WP-2B.02; rules in [`crate::backdrop`]): an image is one more
//!   `Composite` at the bottom; a blur draws its layer's picture onto a small canvas
//!   (`Background` + `Composite`), runs two `Blur` passes on it and stretches the result over
//!   the canvas with a `Composite`; its `Output` dithers. Under an opaque cover none of it is
//!   built (nor its frame requested), and a scene without a fill compiles as before.
//! * **Filtering**: [`GraphOptions::filter`] picks the resampling of every layer: exact-weight
//!   bilinear, trilinear between mip levels when a layer is minified (the default: preview,
//!   agent frames and export alike, so preview equals export), or bicubic (Catmull-Rom) for an
//!   export that asks for it.
//!
//! * **Compound clips** (WP-2B.04): a layer carrying an inner scene is a sub-graph. Its own
//!   `Background` (with the inner scene's colour and background fill), one `Composite` per visible
//!   inner layer (recursively, to [`MAX_COMPOUND_DEPTH`]) and no `Output`: the result stays a
//!   texture, already premultiplied linear Rec.709 like a `Decode`, so the outer `Composite`
//!   places it with the same geometry as a decoded frame of the inner canvas's size and needs no
//!   input transform. The sub-canvas is drawn at the size the outer layer needs: the inner canvas,
//!   or, when the outer layer minifies it, the inner canvas divided by the footprint (a canvas has
//!   no mip chain, and a 1:1 or larger compound is rendered at its full inner size, pixel for
//!   pixel like the flattened layers). A compound layer is culled before its sub-scene is
//!   planned, and never occludes (its alpha is not known to be opaque). Its passes are not
//!   cacheable, so two outer layers showing the same inner scene run it twice.
//!
//! **Per-frame rebuilds of ordinary scenes allocate nothing** (arch §10 "Threads"): [`build_into`] compiles into a
//! graph and a [`BuildScratch`] kept across frames, pass inputs are stored inline
//! ([`PassInputs`]), and the executor's ordering helpers fill caller-owned buffers. Their
//! capacity grows to the largest frame seen and is then reused. [`build`] is the one-shot form.
//! A compound clip's sub-scene is planned into freshly allocated working memory every frame
//! (nesting is rare and its depth varies); that is the only allocation the nesting adds.

use std::fmt::Write as _;
use std::sync::Arc;

use cutweave_model::{ItemId, MAX_COMPOUND_DEPTH};

use crate::backdrop::{BlurPlan, blur_plan, cover_layer, image_layer, stretch_geometry};
use crate::color::{
    InputColor, InputTransform, OutputTransfer, ToneMap, merge_tags, srgb8_to_linear_premul,
};
use crate::frame::{FrameError, FrameSource, VideoFrame};
use crate::geometry::{LayerGeometry, fit_nested, mip_levels_for};
use crate::hash::{CacheKey, Fnv};
use crate::scene::{BackgroundNode, BlendMode, Layer, SceneDescription};
use crate::slate;
use crate::text::TextPassInput;

/// What a render produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Target {
    /// Read back 8-bit RGBA (straight alpha) encoded with `transfer`: preview frames, agent
    /// snapshots, PNG export.
    Rgba8Cpu {
        /// Output width in pixels.
        width: u32,
        /// Output height in pixels.
        height: u32,
        /// Output encoding.
        transfer: OutputTransfer,
    },
    /// Keep the composited canvas on the GPU: premultiplied linear-light `Rgba16Float` (for GPU
    /// consumers: NV12 conversion, encoders, further passes).
    Texture {
        /// Output width in pixels.
        width: u32,
        /// Output height in pixels.
        height: u32,
    },
}

impl Target {
    /// An sRGB RGBA8 readback of `width × height` (the preview default).
    #[must_use]
    pub const fn rgba8(width: u32, height: u32) -> Target {
        Target::Rgba8Cpu {
            width,
            height,
            transfer: OutputTransfer::Srgb,
        }
    }

    /// The output size.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        match *self {
            Target::Rgba8Cpu { width, height, .. } | Target::Texture { width, height } => {
                (width, height)
            }
        }
    }
}

/// Settings that change pixels (and are therefore part of every cache key they affect).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GraphOptions {
    /// HDR → SDR tone map.
    pub tone_map: ToneMap,
    /// How layers are resampled.
    pub filter: Filter,
}

/// How a layer's picture is resampled onto the output (arch §8, WP-2C.04). Both filters work
/// in premultiplied linear light, sample with clamp-to-edge, and blend trilinearly between the
/// two nearest mip levels (2×2 box chain) when a layer is minified, so a downscale does not
/// alias.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Filter {
    /// Exact-weight bilinear (`a + (b − a)·f`, texel centres at +0.5). Every preview, agent
    /// frame and default export uses it, so preview equals export bit for bit.
    #[default]
    Bilinear,
    /// Catmull-Rom cubic convolution (`a = −½`) over 4×4 texels: sharper magnification, an
    /// export option. Its negative lobes can ring at hard edges; the result is clamped to no
    /// negative light and alpha in `[0, 1]`.
    Bicubic,
}

impl Filter {
    /// The filter's id in the composite shader (`flags.w`).
    #[must_use]
    pub const fn shader_id(self) -> u32 {
        match self {
            Filter::Bilinear => 0,
            Filter::Bicubic => 1,
        }
    }
}

/// Why a graph could not be built or executed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphError {
    /// The target or the canvas has no pixels.
    #[error("empty {what}: {width}x{height}")]
    Empty {
        /// `"output"` or `"canvas"`.
        what: &'static str,
        /// Width.
        width: u32,
        /// Height.
        height: u32,
    },
    /// The graph is malformed (a bug in a builder).
    #[error("invalid render graph: {0}")]
    Invalid(String),
}

/// Index into [`RenderGraph::resources`].
pub type ResId = usize;

/// A 2D texture (or, for the output pass, the readback buffer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceDesc {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Mip levels.
    pub mip_levels: u32,
}

/// Upload + input colour transform of one source frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodeOp {
    /// Index into [`RenderGraph::frames`].
    pub frame: usize,
    /// The input transform constants.
    pub transform: InputTransform,
    /// Mip levels to generate (1 = none).
    pub mip_levels: u32,
}

/// One layer placed over the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositeOp {
    /// The item the layer comes from; `None` for a draw of the background fill.
    pub item: Option<ItemId>,
    /// Placement and sampling.
    pub geometry: LayerGeometry,
    /// Opacity in `(0, 1]`.
    pub opacity: f64,
    /// Blend mode.
    pub blend: BlendMode,
    /// Resampling filter.
    pub filter: Filter,
    /// Mip level of detail (0 = no minification).
    pub lod: f64,
    /// Output-pixel rectangle to rasterise `[x0, y0, x1, y1)`.
    pub rect: [u32; 4],
    /// The layer covers every output pixel completely ([`LayerGeometry::covers`]): coverage is
    /// exactly 1, not evaluated per pixel.
    pub full_cover: bool,
}

/// A text item drawn at the output's resolution (WP-3A.05): the pass writes a premultiplied
/// linear texture of the canvas size that a `Composite` then places like a compound clip's
/// canvas, so opacity and blend mode need no special case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextOp {
    /// Index into [`RenderGraph::texts`].
    pub index: usize,
}

/// One direction of the background's separable Gaussian blur ([`crate::backdrop`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurOp {
    /// Along x (else along y).
    pub horizontal: bool,
    /// Standard deviation in texels.
    pub sigma: f64,
    /// Taps on each side of the centre (0: a copy).
    pub taps: u32,
    /// The share of the colour's light taken away after the blur, `0..=1`.
    pub dim: f64,
}

/// What a pass does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PassOp {
    /// Start a canvas filled with a premultiplied linear colour.
    Background {
        /// Premultiplied linear RGBA.
        color: [f64; 4],
    },
    /// Upload a frame and convert it to premultiplied linear Rec.709.
    Decode(DecodeOp),
    /// Place input 1 (a decoded frame, or a blurred canvas) over input 0 (the canvas).
    Composite(CompositeOp),
    /// Blur input 0 along one axis into a texture of the same size.
    Blur(BlurOp),
    /// Draw a text item (no inputs) into a new transparent texture of the canvas's size.
    Text(TextOp),
    /// Encode input 0 for readback.
    Output {
        /// Output encoding.
        transfer: OutputTransfer,
        /// Quantise with the ordered dither ([`crate::backdrop::dither_threshold`]) instead
        /// of rounding half up.
        dither: bool,
    },
}

impl PassOp {
    /// Short op name.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            PassOp::Background { .. } => "background",
            PassOp::Decode(_) => "decode",
            PassOp::Composite(_) => "composite",
            PassOp::Blur(_) => "blur",
            PassOp::Text(_) => "text",
            PassOp::Output { .. } => "output",
        }
    }
}

/// The resources a pass reads, stored inline (at most [`PassInputs::CAPACITY`]) so graphs can be
/// rebuilt every frame without allocating. Dereferences to a slice in reading order.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct PassInputs {
    ids: [ResId; PassInputs::CAPACITY],
    len: u8,
}

impl PassInputs {
    /// The most inputs a pass can read (a composite reads two).
    pub const CAPACITY: usize = 4;

    /// No inputs.
    #[must_use]
    pub const fn new() -> PassInputs {
        PassInputs {
            ids: [0; PassInputs::CAPACITY],
            len: 0,
        }
    }

    /// Inputs `ids`, in order.
    ///
    /// # Errors
    ///
    /// [`GraphError::Invalid`] for more than [`PassInputs::CAPACITY`].
    pub fn from_slice(ids: &[ResId]) -> Result<PassInputs, GraphError> {
        let mut inputs = PassInputs::new();
        for &id in ids {
            inputs.push(id)?;
        }
        Ok(inputs)
    }

    /// Appends `id`.
    ///
    /// # Errors
    ///
    /// [`GraphError::Invalid`] when the pass already reads [`PassInputs::CAPACITY`] resources.
    pub fn push(&mut self, id: ResId) -> Result<(), GraphError> {
        let slot = self
            .ids
            .get_mut(usize::from(self.len))
            .ok_or_else(|| GraphError::Invalid("a pass reads too many resources".into()))?;
        *slot = id;
        self.len += 1;
        Ok(())
    }
}

impl std::ops::Deref for PassInputs {
    type Target = [ResId];

    fn deref(&self) -> &[ResId] {
        &self.ids[..usize::from(self.len)]
    }
}

impl<'a> IntoIterator for &'a PassInputs {
    type Item = &'a ResId;
    type IntoIter = std::slice::Iter<'a, ResId>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl std::fmt::Debug for PassInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// One node of the DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    /// The operation.
    pub op: PassOp,
    /// Resources read.
    pub inputs: PassInputs,
    /// Resource written.
    pub output: ResId,
    /// Merkle key of the output.
    pub key: CacheKey,
    /// The output depends only on frame content and parameters and may be kept by the executor
    /// across frames.
    pub cacheable: bool,
}

/// Build statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildStats {
    /// Layers composited.
    pub layers_visible: usize,
    /// Layers dropped for zero opacity, degenerate geometry or being off the output.
    pub layers_culled: usize,
    /// Layers hidden under an opaque full-output layer (never decoded).
    pub layers_occluded: usize,
    /// Decode passes shared by more than one layer.
    pub decodes_shared: usize,
    /// Passes removed as unreachable from the output.
    pub passes_pruned: usize,
}

/// A compiled frame.
#[derive(Clone, Debug)]
pub struct RenderGraph {
    /// What the graph renders to.
    pub target: Target,
    /// The passes (in build order; execute in [`RenderGraph::topo_order`]).
    pub passes: Vec<Pass>,
    /// Resource descriptions.
    pub resources: Vec<ResourceDesc>,
    /// The resource holding the result.
    pub output: ResId,
    /// Frames referenced by decode passes.
    pub frames: Vec<Arc<VideoFrame>>,
    /// Text items referenced by text passes, laid out and styled.
    pub texts: Vec<Arc<TextPassInput>>,
    /// Layers whose frame was unavailable: skipped, or drawn as the "media offline" slate when
    /// the source said [`FrameError::Offline`].
    pub missing: Vec<(ItemId, FrameError)>,
    /// Build statistics.
    pub stats: BuildStats,
}

/// Working memory of the graph's ordering helpers ([`RenderGraph::prune`], the executor's
/// topological order), kept across frames so they allocate nothing once warm.
#[derive(Clone, Debug, Default)]
pub struct OrderScratch {
    producers: Vec<Option<usize>>,
    indegree: Vec<usize>,
    /// Consumers of each pass, flattened: those of pass `i` are
    /// `consumers[first[i]..first[i + 1]]`, in pass order.
    first: Vec<usize>,
    consumers: Vec<usize>,
    queue: Vec<usize>,
    live: Vec<bool>,
}

impl RenderGraph {
    /// An empty graph for `target` (no passes), to [`build_into`].
    #[must_use]
    pub fn new(target: Target) -> RenderGraph {
        RenderGraph {
            target,
            passes: Vec::new(),
            resources: Vec::new(),
            output: 0,
            frames: Vec::new(),
            texts: Vec::new(),
            missing: Vec::new(),
            stats: BuildStats::default(),
        }
    }

    /// Resource → index of the pass producing it. Errors on a resource written twice.
    pub fn producers(&self) -> Result<Vec<Option<usize>>, GraphError> {
        let mut prod = Vec::new();
        self.producers_into(&mut prod)?;
        Ok(prod)
    }

    fn producers_into(&self, prod: &mut Vec<Option<usize>>) -> Result<(), GraphError> {
        prod.clear();
        prod.resize(self.resources.len(), None);
        for (i, p) in self.passes.iter().enumerate() {
            let slot = prod
                .get_mut(p.output)
                .ok_or_else(|| GraphError::Invalid(format!("pass {i} writes unknown resource")))?;
            if slot.is_some() {
                return Err(GraphError::Invalid(format!(
                    "resource {} written twice",
                    p.output
                )));
            }
            *slot = Some(i);
        }
        Ok(())
    }

    /// Deterministic topological order (Kahn, ties broken by pass index).
    pub fn topo_order(&self) -> Result<Vec<usize>, GraphError> {
        let mut order = Vec::new();
        self.topo_order_into(&mut order, &mut OrderScratch::default())?;
        Ok(order)
    }

    /// [`RenderGraph::topo_order`] into `order`, with `scratch` as working memory (no allocation
    /// once both have grown to the graph's size).
    pub fn topo_order_into(
        &self,
        order: &mut Vec<usize>,
        scratch: &mut OrderScratch,
    ) -> Result<(), GraphError> {
        self.producers_into(&mut scratch.producers)?;
        let n = self.passes.len();
        let OrderScratch {
            producers,
            indegree,
            first,
            consumers,
            queue,
            ..
        } = scratch;
        indegree.clear();
        indegree.resize(n, 0);
        // Count each pass's consumers, then place them (pass order within each pass).
        first.clear();
        first.resize(n + 1, 0);
        for (i, p) in self.passes.iter().enumerate() {
            for &r in &p.inputs {
                let src = producers.get(r).copied().flatten().ok_or_else(|| {
                    GraphError::Invalid(format!(
                        "{} pass {i} reads unproduced resource {r}",
                        p.op.name()
                    ))
                })?;
                indegree[i] += 1;
                first[src + 1] += 1;
            }
        }
        for i in 0..n {
            first[i + 1] += first[i];
        }
        consumers.clear();
        consumers.resize(first[n], 0);
        // `queue` doubles as the fill cursor of each pass's consumer list here.
        queue.clear();
        queue.extend_from_slice(&first[..n]);
        for (i, p) in self.passes.iter().enumerate() {
            for &r in &p.inputs {
                if let Some(src) = producers.get(r).copied().flatten() {
                    consumers[queue[src]] = i;
                    queue[src] += 1;
                }
            }
        }
        // FIFO queue: a vector read from `head`.
        queue.clear();
        queue.extend((0..n).filter(|&i| indegree[i] == 0));
        order.clear();
        let mut head = 0;
        while let Some(&i) = queue.get(head) {
            head += 1;
            order.push(i);
            for &c in &consumers[first[i]..first[i + 1]] {
                indegree[c] -= 1;
                if indegree[c] == 0 {
                    queue.push(c);
                }
            }
        }
        if order.len() != n {
            return Err(GraphError::Invalid("cycle detected".into()));
        }
        Ok(())
    }

    /// Removes passes whose output does not reach [`RenderGraph::output`].
    pub fn prune(&mut self) -> Result<(), GraphError> {
        self.prune_with(&mut OrderScratch::default())
    }

    /// [`RenderGraph::prune`] with `scratch` as working memory.
    fn prune_with(&mut self, scratch: &mut OrderScratch) -> Result<(), GraphError> {
        self.producers_into(&mut scratch.producers)?;
        let OrderScratch {
            producers,
            queue: stack,
            live,
            ..
        } = scratch;
        live.clear();
        live.resize(self.passes.len(), false);
        stack.clear();
        stack.push(self.output);
        while let Some(r) = stack.pop() {
            if let Some(Some(p)) = producers.get(r).copied()
                && !live[p]
            {
                live[p] = true;
                stack.extend(self.passes[p].inputs.iter().copied());
            }
        }
        let before = self.passes.len();
        let mut it = live.iter();
        self.passes.retain(|_| it.next().copied().unwrap_or(false));
        self.stats.passes_pruned += before - self.passes.len();
        Ok(())
    }

    /// For each resource, the position (in `order`) of its last reader.
    #[must_use]
    pub fn last_uses(&self, order: &[usize]) -> Vec<Option<usize>> {
        let mut last = Vec::new();
        self.last_uses_into(order, &mut last);
        last
    }

    /// [`RenderGraph::last_uses`] into `last`.
    pub fn last_uses_into(&self, order: &[usize], last: &mut Vec<Option<usize>>) {
        last.clear();
        last.resize(self.resources.len(), None);
        for (pos, &p) in order.iter().enumerate() {
            for &r in &self.passes[p].inputs {
                last[r] = Some(pos);
            }
        }
    }

    /// Drops the graph's references to source frames (they belong to the frame source: a
    /// caller keeping the graph across frames releases them where it accounts for the source's
    /// heap use).
    pub fn release_frames(&mut self) {
        self.frames.clear();
    }

    /// Key of the pass producing the output: identifies the frame's whole subgraph.
    #[must_use]
    pub fn output_key(&self) -> CacheKey {
        self.passes
            .iter()
            .find(|p| p.output == self.output)
            .map_or(CacheKey::default(), |p| p.key)
    }

    /// Human-readable listing (debugging, `--graph` dumps).
    #[must_use]
    pub fn describe(&self) -> String {
        let mut s = String::new();
        for (i, p) in self.passes.iter().enumerate() {
            let r = self.resources[p.output];
            let what = match &p.op {
                PassOp::Composite(c) => match c.item {
                    Some(item) => format!("composite {item}"),
                    None => "composite background".to_string(),
                },
                PassOp::Decode(d) => format!(
                    "decode frame {:016x} ({} mips)",
                    self.frames[d.frame].id.0, d.mip_levels
                ),
                op => op.name().to_string(),
            };
            let _ = writeln!(
                s,
                "#{i:<3} {what:<48} {:?} -> r{} {}x{} key={}{}",
                p.inputs,
                p.output,
                r.width,
                r.height,
                p.key,
                if p.cacheable { " [cacheable]" } else { "" }
            );
        }
        let _ = writeln!(s, "stats: {:?}", self.stats);
        s
    }
}

/// A layer that survived culling.
#[derive(Clone, Debug)]
struct Visible {
    /// Index of the layer in the scene (of the blurred layer, for a blur's draw).
    index: usize,
    /// The layer's item; `None` for a draw of the background fill.
    item: Option<ItemId>,
    opacity: f64,
    blend: BlendMode,
    content: Content,
    geometry: LayerGeometry,
}

/// What a visible draw shows.
///
/// The frame variant is the larger one and stays unboxed on purpose: every visible layer of
/// every frame builds one, and the render thread allocates nothing per frame (arch §10).
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
enum Content {
    /// A decoded source frame and its input transform.
    Frame {
        frame: Arc<VideoFrame>,
        transform: InputTransform,
    },
    /// A compound clip's inner scene, composited to its own canvas.
    Nested(Box<Nested>),
    /// A text item, drawn by its own pass (index into [`RenderGraph::texts`]).
    Text(usize),
}

/// A planned inner scene: what [`push_canvas`] needs to compile it to a texture.
#[derive(Clone, Debug)]
struct Nested {
    /// The sub-canvas size in pixels.
    size: (u32, u32),
    /// The inner scene's background colour, premultiplied linear.
    bg: [f64; 4],
    /// Its layers and fill, planned like an outer scene's.
    plan: BuildScratch,
}

/// A blurred background being built: the draw of its picture onto the small canvas.
#[derive(Clone, Debug)]
struct BlurDraw {
    draw: Visible,
    plan: BlurPlan,
    dim: f64,
}

/// Working memory of [`build_into`], kept across frames (no allocation once it has grown to the
/// largest scene seen).
#[derive(Clone, Debug, Default)]
pub struct BuildScratch {
    /// Layers that survived culling, bottom first (an image background first of all).
    visible: Vec<Visible>,
    /// The blurred background's draw, if the scene has one that shows.
    blur: Option<BlurDraw>,
    /// Each visible layer's decode slot.
    decode_of: Vec<usize>,
    /// The decodes: `(frame index, input transform, mips)`.
    decodes: Vec<(usize, InputTransform, u32)>,
    /// Decode sharing: `(frame id + transform hash, decode slot)`.
    by_key: Vec<(u64, usize)>,
    /// The key of each resource.
    keys: Vec<CacheKey>,
    /// The resource of each decode.
    decode_res: Vec<ResId>,
    order: OrderScratch,
}

impl BuildScratch {
    /// Drops the source frames held from the last build (see [`RenderGraph::release_frames`]).
    pub fn release_frames(&mut self) {
        self.visible.clear();
        self.blur = None;
    }
}

/// Compiles `scene` for `target`, pulling frames from `source`.
pub fn build(
    scene: &SceneDescription,
    target: Target,
    source: &dyn FrameSource,
    options: &GraphOptions,
) -> Result<RenderGraph, GraphError> {
    let mut graph = RenderGraph::new(target);
    build_into(
        &mut graph,
        &mut BuildScratch::default(),
        scene,
        target,
        source,
        options,
    )?;
    Ok(graph)
}

/// [`build`] into `graph` (replacing what it held), with `scratch` as working memory: a render
/// thread keeps both across frames and allocates nothing per frame once they have grown to the
/// largest scene seen (arch §10 "Threads"). The graph is identical to [`build`]'s.
pub fn build_into(
    graph: &mut RenderGraph,
    scratch: &mut BuildScratch,
    scene: &SceneDescription,
    target: Target,
    source: &dyn FrameSource,
    options: &GraphOptions,
) -> Result<(), GraphError> {
    let g = graph;
    g.target = target;
    g.passes.clear();
    g.resources.clear();
    g.output = 0;
    g.frames.clear();
    g.texts.clear();
    g.missing.clear();
    g.stats = BuildStats::default();
    scratch.visible.clear();
    scratch.blur = None;
    let output = target.size();
    if output.0 == 0 || output.1 == 0 {
        return Err(GraphError::Empty {
            what: "output",
            width: output.0,
            height: output.1,
        });
    }
    let canvas = (scene.width, scene.height);
    if canvas.0 == 0 || canvas.1 == 0 {
        return Err(GraphError::Empty {
            what: "canvas",
            width: canvas.0,
            height: canvas.1,
        });
    }

    plan_scene(scene, output, source, options, g, scratch, 0);
    push_passes(g, scratch, scene, target, options.filter)
}

/// Plans `scene` drawn onto an `output`-sized canvas, `depth` compound clips deep: culls its
/// layers, then plans the background fill and the decodes into `scratch`.
fn plan_scene(
    scene: &SceneDescription,
    output: (u32, u32),
    source: &dyn FrameSource,
    options: &GraphOptions,
    g: &mut RenderGraph,
    scratch: &mut BuildScratch,
    depth: usize,
) {
    let covered = cull(
        scene,
        output,
        source,
        options,
        g,
        &mut scratch.visible,
        depth,
    );
    if !covered {
        plan_fill(scene, output, source, options, g, scratch, depth);
    }
    plan_decodes(scratch, g);
}

/// The scene's background colour, premultiplied linear.
fn background_color(scene: &SceneDescription) -> [f64; 4] {
    match scene.background_node {
        Some(BackgroundNode::Transparent) => [0.0; 4],
        _ => srgb8_to_linear_premul(scene.background),
    }
}

/// Emits the passes of a planned frame (decodes, the background and its fill, one composite per
/// visible layer, the output) and prunes what does not reach the output.
fn push_passes(
    g: &mut RenderGraph,
    scratch: &mut BuildScratch,
    scene: &SceneDescription,
    target: Target,
    filter: Filter,
) -> Result<(), GraphError> {
    let output = target.size();
    // The keys are indexed by resource, so every sub-graph shares them: they are taken out of
    // the scratch for `push_canvas`, which borrows the rest of it.
    let mut keys = std::mem::take(&mut scratch.keys);
    keys.clear();
    let canvas = push_canvas(
        g,
        &mut keys,
        scratch,
        background_color(scene),
        output,
        filter,
    );
    scratch.keys = keys;
    let mut cur = canvas?;
    if let Target::Rgba8Cpu { transfer, .. } = target {
        let desc = ResourceDesc {
            width: output.0,
            height: output.1,
            mip_levels: 1,
        };
        cur = push_pass(
            g,
            &mut scratch.keys,
            PassOp::Output {
                transfer,
                dither: scratch.blur.is_some(),
            },
            PassInputs::from_slice(&[cur])?,
            desc,
        );
    }
    g.output = cur;
    g.prune_with(&mut scratch.order)
}

/// The passes of one planned scene up to its finished canvas (the decodes, an `output`-sized
/// `Background`, its fill, one composite per visible layer): the frame's own, or a compound
/// clip's inner scene, whose sub-graph is emitted just before the composite that reads it.
/// Returns the canvas resource.
fn push_canvas(
    g: &mut RenderGraph,
    keys: &mut Vec<CacheKey>,
    plan: &mut BuildScratch,
    bg: [f64; 4],
    output: (u32, u32),
    filter: Filter,
) -> Result<ResId, GraphError> {
    let BuildScratch {
        visible,
        blur,
        decode_of,
        decodes,
        decode_res,
        ..
    } = plan;
    decode_res.clear();
    for &(frame, transform, mip_levels) in decodes.iter() {
        let f = &g.frames[frame];
        let size = ResourceDesc {
            width: f.width,
            height: f.height,
            mip_levels,
        };
        let op = PassOp::Decode(DecodeOp {
            frame,
            transform,
            mip_levels,
        });
        decode_res.push(push_pass(g, keys, op, PassInputs::new(), size));
    }

    let canvas_desc = ResourceDesc {
        width: output.0,
        height: output.1,
        mip_levels: 1,
    };
    // A blurred background is ready before the canvas starts: its decode slot is the one
    // after the layers'.
    let blurred = match blur.as_mut() {
        Some(b) => {
            let content = match &mut b.draw.content {
                Content::Nested(n) => push_nested(g, keys, n, filter)?,
                Content::Frame { .. } => decode_res[decode_of[visible.len()]],
                Content::Text(i) => push_text(g, keys, *i, output),
            };
            Some(push_blur(g, keys, b, bg, content, filter)?)
        }
        None => None,
    };
    let mut cur = push_pass(
        g,
        keys,
        PassOp::Background { color: bg },
        PassInputs::new(),
        canvas_desc,
    );
    if let (Some(b), Some(res)) = (blur.as_ref(), blurred) {
        let geometry = stretch_geometry(b.plan.size, output);
        let op = PassOp::Composite(CompositeOp {
            item: None,
            geometry,
            opacity: 1.0,
            blend: BlendMode::Normal,
            filter: Filter::Bilinear,
            lod: 0.0,
            rect: [0, 0, output.0, output.1],
            full_cover: true,
        });
        cur = push_pass(
            g,
            keys,
            op,
            PassInputs::from_slice(&[cur, res])?,
            canvas_desc,
        );
    }
    for (v, &slot) in visible.iter_mut().zip(decode_of.iter()) {
        let content = match &mut v.content {
            Content::Nested(n) => push_nested(g, keys, n, filter)?,
            Content::Frame { .. } => decode_res[slot],
            Content::Text(i) => push_text(g, keys, *i, output),
        };
        cur = push_pass(
            g,
            keys,
            PassOp::Composite(composite_of(v, output, filter)),
            PassInputs::from_slice(&[cur, content])?,
            canvas_desc,
        );
    }
    Ok(cur)
}

/// The sub-graph of a compound clip's inner scene: its canvas, which stays on the GPU.
fn push_nested(
    g: &mut RenderGraph,
    keys: &mut Vec<CacheKey>,
    n: &mut Nested,
    filter: Filter,
) -> Result<ResId, GraphError> {
    push_canvas(g, keys, &mut n.plan, n.bg, n.size, filter)
}

/// The pass drawing text `index` into an `output`-sized texture.
fn push_text(
    g: &mut RenderGraph,
    keys: &mut Vec<CacheKey>,
    index: usize,
    output: (u32, u32),
) -> ResId {
    let size = ResourceDesc {
        width: output.0,
        height: output.1,
        mip_levels: 1,
    };
    push_pass(
        g,
        keys,
        PassOp::Text(TextOp { index }),
        PassInputs::new(),
        size,
    )
}

/// The composite of a visible draw onto an `output`-sized canvas.
fn composite_of(v: &Visible, output: (u32, u32), filter: Filter) -> CompositeOp {
    CompositeOp {
        item: v.item,
        geometry: v.geometry,
        opacity: v.opacity,
        blend: v.blend,
        filter,
        // A nested canvas is drawn at the size it is needed at and has no mip chain.
        lod: match v.content {
            Content::Frame { .. } => v.geometry.lod(),
            Content::Nested(_) | Content::Text(_) => 0.0,
        },
        rect: v.geometry.pixel_rect(output),
        full_cover: v.geometry.covers(output),
    }
}

/// The passes of a blurred background up to its blurred small canvas (which the caller
/// stretches over the output): the colour, the picture drawn to cover it, then the horizontal
/// and vertical Gaussian passes. Returns the blurred resource.
fn push_blur(
    g: &mut RenderGraph,
    keys: &mut Vec<CacheKey>,
    b: &BlurDraw,
    bg: [f64; 4],
    content: ResId,
    filter: Filter,
) -> Result<ResId, GraphError> {
    let small = ResourceDesc {
        width: b.plan.size.0,
        height: b.plan.size.1,
        mip_levels: 1,
    };
    let mut cur = push_pass(
        g,
        keys,
        PassOp::Background { color: bg },
        PassInputs::new(),
        small,
    );
    cur = push_pass(
        g,
        keys,
        PassOp::Composite(composite_of(&b.draw, b.plan.size, filter)),
        PassInputs::from_slice(&[cur, content])?,
        small,
    );
    for (axis, horizontal) in [(0, true), (1, false)] {
        let op = PassOp::Blur(BlurOp {
            horizontal,
            sigma: b.plan.sigma[axis],
            taps: b.plan.taps[axis],
            dim: if horizontal { 0.0 } else { b.dim },
        });
        cur = push_pass(g, keys, op, PassInputs::from_slice(&[cur])?, small);
    }
    Ok(cur)
}

/// A frame's input transform for the layer requesting it.
fn input_transform(frame: &VideoFrame, layer: &Layer, options: &GraphOptions) -> InputTransform {
    let height = layer.request.source_size.map_or(frame.height, |s| s.1);
    let color = InputColor::resolve(
        &merge_tags(&frame.color, &layer.request.color),
        frame.format.is_yuv(),
        height,
    );
    InputTransform::new(&color, frame.format.bit_depth(), &options.tone_map)
}

/// Plans the scene's background fill (the layers are culled and none covers the output): an
/// image becomes the bottom draw of `scratch.visible`, a blur fills `scratch.blur`. A fill
/// whose frame is unavailable, or that cannot be placed, draws nothing: the colour shows.
fn plan_fill(
    scene: &SceneDescription,
    output: (u32, u32),
    source: &dyn FrameSource,
    options: &GraphOptions,
    g: &mut RenderGraph,
    scratch: &mut BuildScratch,
    depth: usize,
) {
    let canvas = (scene.width, scene.height);
    let valid = |f: Arc<VideoFrame>| f.validate().map(|()| f);
    match &scene.background_node {
        None | Some(BackgroundNode::Transparent) => {}
        Some(BackgroundNode::Image { request, fit }) => {
            let Ok(frame) = source.frame(request).and_then(valid) else {
                return;
            };
            let size = (frame.width, frame.height);
            let layer = image_layer(request, *fit, size, canvas);
            let Some(geometry) =
                LayerGeometry::new(&layer, canvas, output, size).filter(|g| !g.offscreen(output))
            else {
                return;
            };
            let transform = input_transform(&frame, &layer, options);
            scratch.visible.insert(
                0,
                Visible {
                    index: 0,
                    item: None,
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    content: Content::Frame { frame, transform },
                    geometry,
                },
            );
        }
        Some(BackgroundNode::Blur { layer, radius, dim }) => {
            let Some(blurred) = scene.layers.get(*layer) else {
                return;
            };
            let plan = blur_plan(*radius, output);
            if let Some(inner) = blurred.inner.as_deref() {
                // A compound clip's picture is its inner scene drawn once more, at the (small)
                // size the blur needs, instead of the texture its own layer draws.
                let cover = cover_layer(blurred, (inner.width, inner.height), canvas);
                let Some((size, geometry)) = fit_nested(&cover, inner, canvas, plan.size) else {
                    return;
                };
                let nested = build_nested(inner, size, source, options, g, depth);
                scratch.blur = Some(BlurDraw {
                    draw: Visible {
                        index: *layer,
                        item: None,
                        opacity: 1.0,
                        blend: BlendMode::Normal,
                        content: Content::Nested(Box::new(nested)),
                        geometry,
                    },
                    plan,
                    dim: *dim,
                });
                return;
            }
            // The layer's own frame when it is drawn; else (hidden by its opacity or off the
            // canvas) the source is asked for it. An offline one blurs its slate.
            let drawn = scratch.visible.iter().find(|v| v.index == *layer);
            let frame = match drawn.map(|v| &v.content) {
                Some(Content::Frame { frame, .. }) => Arc::clone(frame),
                // Not reachable: a compound layer took the branch above.
                Some(Content::Nested(_) | Content::Text(_)) => return,
                None => match source.frame(&blurred.request).and_then(valid) {
                    Ok(f) => f,
                    Err(FrameError::Offline(_)) => slate::frame(),
                    Err(_) => return,
                },
            };
            let size = (frame.width, frame.height);
            let cover = cover_layer(blurred, size, canvas);
            let Some(geometry) = LayerGeometry::new(&cover, canvas, plan.size, size) else {
                return;
            };
            let transform = input_transform(&frame, &cover, options);
            scratch.blur = Some(BlurDraw {
                draw: Visible {
                    index: *layer,
                    item: None,
                    opacity: 1.0,
                    blend: BlendMode::Normal,
                    content: Content::Frame { frame, transform },
                    geometry,
                },
                plan,
                dim: *dim,
            });
        }
    }
}

/// Culls layers top-down, so that nothing under an opaque cover is ever requested from the
/// source; leaves the visible layers in `visible`, bottom-up. Returns whether the lowest of
/// them hides everything below it (the background included).
fn cull(
    scene: &SceneDescription,
    output: (u32, u32),
    source: &dyn FrameSource,
    options: &GraphOptions,
    g: &mut RenderGraph,
    visible: &mut Vec<Visible>,
    depth: usize,
) -> bool {
    let canvas = (scene.width, scene.height);
    let mut covered = false;
    // A compound clip's inner scene is culled while this loop runs, into the same lists: only
    // this scene's own part of them is turned around at the end.
    let first_missing = g.missing.len();
    visible.clear();
    // Texts are drawn right after `below` layers: walking down, the ones above layer `index`
    // come before it. `next_text` counts those not yet planned.
    let mut next_text = scene.texts.len();
    for (index, layer) in scene.layers.iter().enumerate().rev() {
        plan_texts(scene, output, source, g, visible, &mut next_text, index + 1);
        if layer.opacity.is_nan() || layer.opacity <= 0.0 {
            g.stats.layers_culled += 1;
            continue;
        }
        if let Some(inner) = layer.inner.as_deref() {
            // Past the depth limit the layer draws nothing, as in evaluation.
            let fit = (depth < MAX_COMPOUND_DEPTH)
                .then(|| fit_nested(layer, inner, canvas, output))
                .flatten()
                .filter(|(_, geo)| !geo.offscreen(output));
            let Some((size, geometry)) = fit else {
                g.stats.layers_culled += 1;
                continue;
            };
            let nested = build_nested(inner, size, source, options, g, depth);
            visible.push(Visible {
                index,
                item: Some(layer.item),
                opacity: layer.opacity.min(1.0),
                blend: layer.blend,
                content: Content::Nested(Box::new(nested)),
                geometry,
            });
            continue;
        }
        let frame = match source
            .frame(&layer.request)
            .and_then(|f| f.validate().map(|()| f))
        {
            Ok(f) => f,
            // The file is gone: the "media offline" slate stands in for the picture.
            Err(e @ FrameError::Offline(_)) => {
                g.missing.push((layer.item, e));
                slate::frame()
            }
            Err(e) => {
                g.missing.push((layer.item, e));
                continue;
            }
        };
        let Some(geometry) = LayerGeometry::new(layer, canvas, output, (frame.width, frame.height))
            .filter(|geo| !geo.offscreen(output))
        else {
            g.stats.layers_culled += 1;
            continue;
        };
        let transform = input_transform(&frame, layer, options);
        let cover = layer.blend == BlendMode::Normal
            && layer.opacity >= 1.0
            && frame.format.is_opaque()
            && geometry.covers(output);
        visible.push(Visible {
            index,
            item: Some(layer.item),
            opacity: layer.opacity.min(1.0),
            blend: layer.blend,
            content: Content::Frame { frame, transform },
            geometry,
        });
        if cover {
            g.stats.layers_occluded += index;
            covered = true;
            break;
        }
    }
    if !covered {
        plan_texts(scene, output, source, g, visible, &mut next_text, 0);
    }
    visible.reverse();
    g.missing[first_missing..].reverse();
    g.stats.layers_visible += visible.len();
    covered
}

/// Plans the texts of `scene` that are drawn after `min_below` or more layers and are not
/// planned yet (top first), as visible draws.
fn plan_texts(
    scene: &SceneDescription,
    output: (u32, u32),
    source: &dyn FrameSource,
    g: &mut RenderGraph,
    visible: &mut Vec<Visible>,
    next: &mut usize,
    min_below: usize,
) {
    while *next > 0 && scene.texts[*next - 1].below >= min_below {
        *next -= 1;
        let layer = &scene.texts[*next];
        if layer.opacity.is_nan() || layer.opacity <= 0.0 {
            g.stats.layers_culled += 1;
            continue;
        }
        // An empty set is no set: the layout would be empty and the title would read as
        // offscreen, when it is the fonts that are missing (#429).
        let Some(fonts) = source.fonts().filter(|f| !f.is_empty()) else {
            g.missing.push((
                layer.item,
                FrameError::Unavailable("no fonts are available to draw text".into()),
            ));
            continue;
        };
        let Some(input) = crate::text::resolve(layer, (scene.width, scene.height), output, &fonts)
        else {
            g.stats.layers_culled += 1;
            continue;
        };
        g.texts.push(Arc::new(input));
        visible.push(Visible {
            index: usize::MAX,
            item: Some(layer.item),
            opacity: layer.opacity.min(1.0),
            blend: layer.blend,
            content: Content::Text(g.texts.len() - 1),
            geometry: stretch_geometry(output, output),
        });
    }
}

/// Plans a compound clip's inner scene for a sub-canvas of `size` pixels, one level below
/// `depth`: a [`Nested`] with its own culled layers, fill and decodes.
fn build_nested(
    inner: &SceneDescription,
    size: (u32, u32),
    source: &dyn FrameSource,
    options: &GraphOptions,
    g: &mut RenderGraph,
    depth: usize,
) -> Nested {
    let mut plan = BuildScratch::default();
    plan_scene(inner, size, source, options, g, &mut plan, depth + 1);
    Nested {
        size,
        bg: background_color(inner),
        plan,
    }
}

/// One decode per distinct (frame, input transform), with the most mips any of its layers
/// needs: fills the scratch's decode slot of each visible layer (then of the blurred
/// background's draw, if any) and the decodes `(frame, transform, mips)`.
fn plan_decodes(scratch: &mut BuildScratch, g: &mut RenderGraph) {
    let BuildScratch {
        visible,
        blur,
        decode_of,
        decodes,
        by_key,
        ..
    } = scratch;
    decode_of.clear();
    decodes.clear();
    by_key.clear();
    for v in visible.iter().chain(blur.as_ref().map(|b| &b.draw)) {
        let Content::Frame { frame, transform } = &v.content else {
            // A compound clip has no decode; the slot keeps the layers' indices aligned.
            decode_of.push(usize::MAX);
            continue;
        };
        let mut h = Fnv::new();
        h.u64(frame.id.0);
        hash_transform(transform, &mut h);
        let mips = mip_levels_for(v.geometry.lod(), frame.width, frame.height);
        let key = h.finish();
        let slot = if let Some(&(_, slot)) = by_key.iter().find(|(k, _)| *k == key) {
            slot
        } else {
            let frame_ix = g.frames.len();
            g.frames.push(Arc::clone(frame));
            decodes.push((frame_ix, *transform, 1));
            by_key.push((key, decodes.len() - 1));
            decodes.len() - 1
        };
        if decode_of.contains(&slot) {
            g.stats.decodes_shared += 1;
        }
        decodes[slot].2 = decodes[slot].2.max(mips);
        decode_of.push(slot);
    }
}

// `op` is moved into the graph, so it is taken by value.
#[allow(clippy::large_types_passed_by_value)]
fn push_pass(
    g: &mut RenderGraph,
    keys: &mut Vec<CacheKey>,
    op: PassOp,
    inputs: PassInputs,
    size: ResourceDesc,
) -> ResId {
    let mut h = Fnv::new();
    h.str(op.name());
    match &op {
        PassOp::Background { color } => {
            h.f64s(color);
        }
        PassOp::Decode(d) => {
            let f = &g.frames[d.frame];
            h.u64(f.id.0)
                .str(f.format.debug_name())
                .f64s(&f.chroma_siting.offset())
                .u32(d.mip_levels);
            hash_transform(&d.transform, &mut h);
        }
        PassOp::Composite(c) => {
            let geo = &c.geometry;
            h.f64s(&geo.from_output)
                .f64s(&geo.to_texel)
                .f64s(&geo.visible)
                .f64s(&geo.edge_scale)
                .f64(c.opacity)
                .f64(c.lod)
                .u32(u32::from(c.full_cover))
                .str(c.blend.debug_name())
                .u32(c.filter.shader_id());
            for v in c.rect {
                h.u32(v);
            }
        }
        PassOp::Text(t) => {
            h.u64(g.texts[t.index].hash);
        }
        PassOp::Blur(b) => {
            h.u32(u32::from(b.horizontal))
                .f64(b.sigma)
                .u32(b.taps)
                .f64(b.dim);
        }
        PassOp::Output { transfer, dither } => {
            h.u32(transfer.transfer().shader_id());
            // Hashed only when set, so frames without a blurred background keep their keys.
            if *dither {
                h.str("dither");
            }
        }
    }
    h.u32(size.width).u32(size.height).u32(size.mip_levels);
    for &i in &inputs {
        h.u64(keys[i].0);
    }
    let id = g.resources.len();
    g.resources.push(size);
    keys.push(h.key());
    g.passes.push(Pass {
        cacheable: matches!(op, PassOp::Decode(_)),
        op,
        inputs,
        output: id,
        key: h.key(),
    });
    id
}

fn hash_transform(t: &InputTransform, h: &mut Fnv) {
    match t.kr_kb {
        Some((kr, kb)) => h.u32(1).f64(kr).f64(kb),
        None => h.u32(0),
    };
    h.f64(t.range.y_off)
        .f64(t.range.y_scale)
        .f64(t.range.c_off)
        .f64(t.range.c_scale)
        .u32(t.transfer.shader_id())
        .f64(t.linear_scale);
    match t.hlg_ootf {
        Some((luma, g)) => h.u32(1).f64s(&luma).f64(g),
        None => h.u32(0),
    };
    for row in &t.primaries {
        h.f64s(row);
    }
    match &t.tone_map {
        Some(e) => h
            .u32(1)
            .f64(e.src_min_pq)
            .f64(e.src_max_pq)
            .f64(e.min_lum)
            .f64(e.max_lum)
            .f64(e.ks)
            .f64(e.sdr_white_nits),
        None => h.u32(0),
    };
}

#[cfg(test)]
mod tests {
    #![allow(clippy::many_single_char_names)]

    use std::cell::RefCell;
    use std::collections::HashMap;

    use cutweave_model::{Color, ColorTags, FrameRate, MediaId, SequenceId, Time, TrackId, Vec2};

    use super::*;
    use crate::frame::PixelFormat;
    use crate::scene::{Crop, Flip, FrameRequest, Layer, LayerTransform};
    use crate::testcard::{Alpha, Pattern, SyntheticSource, TestCard};

    fn layer(n: u128, media: u128, size: (u32, u32)) -> Layer {
        Layer {
            item: ItemId::from_u128(n),
            track: TrackId::from_u128(n),
            request: FrameRequest {
                media: MediaId::from_u128(media),
                stream: Some(0),
                source_time: Time::ZERO,
                source_size: Some(size),
                rotation: 0,
                color: ColorTags::default(),
                still: false,
                proxy: false,
                drawn_long_edge: None,
            },
            transform: LayerTransform {
                position: Vec2::ZERO,
                scale: Vec2::ONE,
                rotation_deg: 0.0,
                anchor: Vec2::new(0.5, 0.5),
            },
            opacity: 1.0,
            blend: BlendMode::Normal,
            crop: Crop::default(),
            flip: Flip::default(),
            effects: Vec::new(),
            inner: None,
        }
    }

    fn scene(layers: Vec<Layer>) -> SceneDescription {
        SceneDescription {
            sequence: SequenceId::from_u128(1),
            time: Time::ZERO,
            width: 64,
            height: 36,
            frame_rate: FrameRate::FPS_24,
            background: Color::rgb(10, 20, 30),
            background_node: None,
            layers,
            texts: Vec::new(),
            audio: Vec::new(),
        }
    }

    fn card(format: PixelFormat) -> TestCard {
        TestCard::new(64, 36, Pattern::ColorBars, format, ColorTags::default())
    }

    fn source() -> SyntheticSource {
        SyntheticSource::new()
            .with(MediaId::from_u128(10), card(PixelFormat::Nv12))
            .with(MediaId::from_u128(11), card(PixelFormat::Yuv420p))
            .with(
                MediaId::from_u128(12),
                TestCard {
                    alpha: Alpha::RampX,
                    ..card(PixelFormat::Rgba8)
                },
            )
    }

    /// Counts the frames requested from an inner source.
    struct Counting<'a>(&'a dyn FrameSource, RefCell<Vec<MediaId>>);

    impl FrameSource for Counting<'_> {
        fn frame(&self, request: &FrameRequest) -> Result<Arc<VideoFrame>, FrameError> {
            self.1.borrow_mut().push(request.media);
            self.0.frame(request)
        }
    }

    fn ops(g: &RenderGraph) -> Vec<&'static str> {
        let order = g.topo_order().unwrap();
        order.iter().map(|&i| g.passes[i].op.name()).collect()
    }

    fn assert_topological(g: &RenderGraph) {
        let order = g.topo_order().expect("acyclic");
        let prod = g.producers().expect("producers");
        let pos: HashMap<usize, usize> = order.iter().enumerate().map(|(i, &p)| (p, i)).collect();
        for (i, p) in g.passes.iter().enumerate() {
            for &r in &p.inputs {
                assert!(
                    pos[&prod[r].unwrap()] < pos[&i],
                    "input produced before use"
                );
            }
        }
        assert_eq!(g.passes[*order.last().unwrap()].output, g.output);
    }

    #[test]
    fn single_layer_graph_shape_and_stable_keys() {
        let s = scene(vec![layer(1, 10, (64, 36))]);
        let g = build(
            &s,
            Target::rgba8(64, 36),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        assert_topological(&g);
        assert_eq!(ops(&g), ["decode", "background", "composite", "output"]);
        assert!(
            g.passes
                .iter()
                .filter(|p| p.cacheable)
                .all(|p| p.op.name() == "decode")
        );
        let again = build(
            &s,
            Target::rgba8(64, 36),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        assert_eq!(g.output_key(), again.output_key());
        // Another encoding, size or tone map changes the frame key.
        let bt709 = Target::Rgba8Cpu {
            width: 64,
            height: 36,
            transfer: OutputTransfer::Bt709,
        };
        let other = build(&s, bt709, &source(), &GraphOptions::default()).unwrap();
        assert_ne!(g.output_key(), other.output_key());
        assert_eq!(
            g.passes[0].key, other.passes[0].key,
            "decode key is target-independent"
        );
        let half = build(
            &s,
            Target::rgba8(32, 18),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        assert_ne!(g.output_key(), half.output_key());
        assert!(g.describe().contains("composite"));
    }

    #[test]
    fn texture_targets_have_no_output_pass() {
        let s = scene(vec![layer(1, 10, (64, 36))]);
        let t = Target::Texture {
            width: 64,
            height: 36,
        };
        let g = build(&s, t, &source(), &GraphOptions::default()).unwrap();
        assert_eq!(ops(&g), ["decode", "background", "composite"]);
        let empty = build(&scene(vec![]), t, &source(), &GraphOptions::default()).unwrap();
        assert_eq!(ops(&empty), ["background"]);
    }

    #[test]
    fn an_offline_layer_shows_the_slate_at_the_clips_place() {
        let offline = MediaId::from_u128(77);
        let src = source().with_offline(offline);
        // A 32x36 picture aspect-fit into the 64x36 canvas: pillarboxed, x from 16 to 48.
        let s = scene(vec![layer(1, 10, (64, 36)), layer(2, 77, (32, 36))]);
        let g = build(&s, Target::rgba8(64, 36), &src, &GraphOptions::default()).unwrap();
        assert_eq!(
            ops(&g),
            [
                "decode",
                "decode",
                "background",
                "composite",
                "composite",
                "output"
            ]
        );
        assert_eq!(g.stats.layers_visible, 2);
        assert_eq!(g.stats.layers_culled, 0);
        // It is still reported, as offline.
        assert_eq!(g.missing.len(), 1);
        assert_eq!(g.missing[0].0, ItemId::from_u128(2));
        assert!(matches!(g.missing[0].1, FrameError::Offline(_)));
        let slates: Vec<&Arc<VideoFrame>> =
            g.frames.iter().filter(|f| slate::is_slate(f)).collect();
        assert_eq!(slates.len(), 1);
        assert!(Arc::ptr_eq(slates[0], &slate::frame()), "the shared frame");
        let top = g
            .passes
            .iter()
            .find_map(|p| match &p.op {
                PassOp::Composite(c) if c.item == Some(ItemId::from_u128(2)) => Some(c),
                _ => None,
            })
            .unwrap();
        // The rectangle of the picture plus its one-pixel soft edges.
        assert_eq!(top.rect, [15, 0, 49, 36]);
        assert!(!top.full_cover);

        // Two offline clips share one decode of the slate, and the graph is the same every
        // time (the slate's identity is fixed).
        let two = scene(vec![layer(2, 77, (64, 36)), layer(3, 77, (64, 36))]);
        let a = build(&two, Target::rgba8(64, 36), &src, &GraphOptions::default()).unwrap();
        let b = build(&two, Target::rgba8(64, 36), &src, &GraphOptions::default()).unwrap();
        assert_eq!(a.stats.decodes_shared, 1);
        assert_eq!(a.passes.last().unwrap().key, b.passes.last().unwrap().key);
        assert_eq!(a.missing.len(), 2);
    }

    #[test]
    fn invisible_and_missing_layers_are_culled() {
        let mut faded = layer(1, 10, (64, 36));
        faded.opacity = 0.0;
        let mut nan = layer(2, 10, (64, 36));
        nan.opacity = f64::NAN;
        let mut away = layer(3, 11, (64, 36));
        away.transform.position = Vec2::new(3.0, 0.0);
        let mut flat = layer(4, 11, (64, 36));
        flat.transform.scale = Vec2::new(1.0, 0.0);
        let offline = layer(5, 99, (64, 36));
        let s = scene(vec![faded, nan, away, flat, offline]);
        let g = build(
            &s,
            Target::rgba8(64, 36),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        assert_eq!(ops(&g), ["background", "output"]);
        assert_eq!(g.stats.layers_culled, 4);
        assert_eq!(g.missing.len(), 1);
        assert_eq!(g.missing[0].0, ItemId::from_u128(5));
    }

    #[test]
    fn cropped_away_transparent_and_offscreen_layers_are_culled_whatever_their_blend() {
        let inner = source();
        let counting = Counting(&inner, RefCell::new(Vec::new()));
        let mut layers = Vec::new();
        for (n, mode) in (10u128..).step_by(10).zip(BlendMode::ALL) {
            let mut cropped = layer(n, 11, (64, 36));
            cropped.crop.left = 0.5;
            cropped.crop.right = 0.5;
            cropped.flip.horizontal = true;
            let mut faded = layer(n + 1, 11, (64, 36));
            faded.opacity = 0.0;
            let mut away = layer(n + 2, 11, (64, 36));
            away.transform.position = Vec2::new(0.0, -1.2);
            for mut l in [cropped, faded, away] {
                l.blend = mode;
                layers.push(l);
            }
        }
        let g = build(
            &scene(layers),
            Target::rgba8(64, 36),
            &counting,
            &GraphOptions::default(),
        )
        .unwrap();
        assert_eq!(ops(&g), ["background", "output"]);
        assert_eq!(g.stats.layers_culled, 24);
        // Zero opacity is culled before its frame is even requested.
        assert_eq!(counting.1.borrow().len(), 16);
    }

    #[test]
    fn only_normal_layers_occlude() {
        let bottom = layer(1, 11, (64, 36));
        for mode in BlendMode::ALL {
            let mut top = layer(2, 10, (64, 36));
            top.blend = mode;
            let g = build(
                &scene(vec![bottom.clone(), top]),
                Target::rgba8(64, 36),
                &source(),
                &GraphOptions::default(),
            )
            .unwrap();
            let normal = mode == BlendMode::Normal;
            assert_eq!(g.stats.layers_occluded, usize::from(normal), "{mode:?}");
            assert_eq!(g.stats.layers_visible, if normal { 1 } else { 2 });
            let blends: Vec<BlendMode> = g
                .passes
                .iter()
                .filter_map(|p| match p.op {
                    PassOp::Composite(c) => Some(c.blend),
                    _ => None,
                })
                .collect();
            assert_eq!(blends.last(), Some(&mode));
        }
    }

    #[test]
    fn flip_blend_and_filter_change_the_frame_key() {
        let s = scene(vec![layer(1, 11, (64, 36))]);
        let key = |s: &SceneDescription, filter| {
            build(
                s,
                Target::rgba8(64, 36),
                &source(),
                &GraphOptions {
                    filter,
                    ..GraphOptions::default()
                },
            )
            .unwrap()
            .output_key()
        };
        let base = key(&s, Filter::Bilinear);
        assert_eq!(GraphOptions::default().filter, Filter::Bilinear);
        assert_ne!(base, key(&s, Filter::Bicubic));
        let mut flipped = s.clone();
        flipped.layers[0].flip.vertical = true;
        assert_ne!(base, key(&flipped, Filter::Bilinear));
        let mut screened = s.clone();
        screened.layers[0].blend = BlendMode::Screen;
        assert_ne!(base, key(&screened, Filter::Bilinear));
        assert_eq!(base, key(&s.clone(), Filter::Bilinear));
    }

    #[test]
    fn opaque_full_frame_layers_occlude_everything_below() {
        let bottom = layer(1, 11, (64, 36));
        let middle = layer(2, 12, (64, 36));
        let top = layer(3, 10, (64, 36));
        let inner = source();
        let counting = Counting(&inner, RefCell::new(Vec::new()));
        let s = scene(vec![bottom.clone(), middle.clone(), top.clone()]);
        let g = build(
            &s,
            Target::rgba8(64, 36),
            &counting,
            &GraphOptions::default(),
        )
        .unwrap();
        assert_eq!(ops(&g), ["decode", "background", "composite", "output"]);
        assert_eq!(g.stats.layers_occluded, 2);
        assert_eq!(
            *counting.1.borrow(),
            [MediaId::from_u128(10)],
            "nothing below is decoded"
        );

        // An RGBA top layer, a smaller one, or one at partial opacity occludes nothing.
        let mut half = top.clone();
        half.opacity = 0.5;
        let mut small = top.clone();
        small.transform.scale = Vec2::new(0.9, 0.9);
        for top in [middle, half, small] {
            let s = scene(vec![bottom.clone(), top]);
            let g = build(
                &s,
                Target::rgba8(64, 36),
                &source(),
                &GraphOptions::default(),
            )
            .unwrap();
            assert_eq!(g.stats.layers_visible, 2);
            assert_eq!(g.stats.layers_occluded, 0);
        }
    }

    #[test]
    fn layers_showing_the_same_frame_share_one_decode() {
        let mut a = layer(1, 11, (64, 36));
        a.transform.scale = Vec2::new(0.5, 0.5);
        a.transform.position = Vec2::new(-0.25, 0.0);
        let mut b = a.clone();
        b.item = ItemId::from_u128(2);
        b.transform.position = Vec2::new(0.25, 0.0);
        let s = scene(vec![a, b]);
        let g = build(
            &s,
            Target::rgba8(64, 36),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        assert_eq!(
            ops(&g),
            ["decode", "background", "composite", "composite", "output"]
        );
        assert_eq!(g.stats.decodes_shared, 1);
        assert_eq!(g.frames.len(), 1);
        // Half size → LOD 1 → the decode carries a mip chain for trilinear sampling.
        let PassOp::Decode(d) = g.passes[0].op else {
            panic!("decode first")
        };
        assert_eq!(d.mip_levels, 3);
        assert_eq!(g.resources[g.passes[0].output].mip_levels, 3);
    }

    #[test]
    fn decode_keys_follow_content_not_time() {
        // A still keeps its decode key whatever the evaluated time; an animated card does not.
        let still = scene(vec![layer(1, 10, (64, 36))]);
        let mut later = still.clone();
        later.time = Time::from_secs(5).unwrap();
        later.layers[0].request.source_time = Time::from_secs(5).unwrap();
        let src = source();
        let k = |s: &SceneDescription, src: &dyn FrameSource| {
            build(s, Target::rgba8(64, 36), src, &GraphOptions::default())
                .unwrap()
                .passes[0]
                .key
        };
        assert_eq!(k(&still, &src), k(&later, &src));
        let animated = SyntheticSource::new().with(
            MediaId::from_u128(10),
            TestCard {
                animated: true,
                ..card(PixelFormat::Nv12)
            },
        );
        assert_ne!(k(&still, &animated), k(&later, &animated));
    }

    #[test]
    fn pruning_and_cycles() {
        let s = scene(vec![layer(1, 10, (64, 36))]);
        let mut g = build(
            &s,
            Target::rgba8(64, 36),
            &source(),
            &GraphOptions::default(),
        )
        .unwrap();
        // A dangling pass is pruned.
        let dangling = g.passes[1].clone();
        g.resources.push(g.resources[dangling.output]);
        g.passes.push(Pass {
            output: g.resources.len() - 1,
            ..dangling
        });
        g.prune().unwrap();
        assert_eq!(g.passes.len(), 4);
        assert_eq!(g.stats.passes_pruned, 1);
        // A cycle is detected.
        let last = g.passes[g.passes.len() - 1].output;
        g.passes[0].inputs.push(last).unwrap();
        assert!(matches!(g.topo_order(), Err(GraphError::Invalid(_))));
    }

    #[test]
    fn hashed_names_match_debug_so_keys_stay_stable() {
        for f in [
            PixelFormat::Nv12,
            PixelFormat::P010,
            PixelFormat::Yuv420p,
            PixelFormat::Rgba8,
        ] {
            assert_eq!(f.debug_name(), format!("{f:?}"));
        }
        for mode in BlendMode::ALL {
            assert_eq!(mode.debug_name(), format!("{mode:?}"));
        }
    }

    #[test]
    fn rebuilding_into_a_kept_graph_matches_a_fresh_build() {
        let mut graph = RenderGraph::new(Target::rgba8(1, 1));
        let mut scratch = BuildScratch::default();
        let mut a = layer(1, 11, (64, 36));
        a.transform.scale = Vec2::new(0.5, 0.5);
        let scenes = [
            scene(vec![layer(1, 10, (64, 36))]),
            scene(vec![a.clone(), layer(2, 12, (64, 36))]),
            scene(vec![]),
            scene(vec![a, layer(5, 99, (64, 36))]),
        ];
        for s in &scenes {
            let fresh = build(
                s,
                Target::rgba8(64, 36),
                &source(),
                &GraphOptions::default(),
            );
            let kept = build_into(
                &mut graph,
                &mut scratch,
                s,
                Target::rgba8(64, 36),
                &source(),
                &GraphOptions::default(),
            );
            let fresh = fresh.unwrap();
            kept.unwrap();
            assert_eq!(graph.passes, fresh.passes);
            assert_eq!(graph.resources, fresh.resources);
            assert_eq!(graph.output, fresh.output);
            assert_eq!(graph.frames.len(), fresh.frames.len());
            assert_eq!(graph.missing, fresh.missing);
            assert_eq!(graph.stats, fresh.stats);
            assert_eq!(graph.topo_order().unwrap(), fresh.topo_order().unwrap());
        }
        assert!(PassInputs::from_slice(&[0; PassInputs::CAPACITY + 1]).is_err());
    }

    #[test]
    fn empty_targets_are_rejected() {
        let s = scene(vec![]);
        assert!(matches!(
            build(
                &s,
                Target::rgba8(0, 10),
                &source(),
                &GraphOptions::default()
            ),
            Err(GraphError::Empty { what: "output", .. })
        ));
        let mut s = scene(vec![]);
        s.width = 0;
        assert!(matches!(
            build(
                &s,
                Target::rgba8(10, 10),
                &source(),
                &GraphOptions::default()
            ),
            Err(GraphError::Empty { what: "canvas", .. })
        ));
    }

    /// A compound clip (media 99, which nothing can decode) showing `inner`.
    fn compound(n: u128, inner: SceneDescription) -> Layer {
        let mut l = layer(n, 99, (inner.width, inner.height));
        l.inner = Some(Box::new(inner));
        l
    }

    fn build_target(s: &SceneDescription, src: &dyn FrameSource) -> RenderGraph {
        build(s, Target::rgba8(64, 36), src, &GraphOptions::default()).unwrap()
    }

    fn count(g: &RenderGraph, op: &str) -> usize {
        g.passes.iter().filter(|p| p.op.name() == op).count()
    }

    #[test]
    fn a_compound_clip_is_a_sub_graph_without_an_output() {
        let inner = scene(vec![layer(2, 10, (64, 36)), layer(3, 12, (64, 36))]);
        let s = scene(vec![compound(1, inner)]);
        let g = build_target(&s, &source());
        assert_topological(&g);
        // Two backgrounds (the outer and the inner canvas), two decodes, two inner composites
        // and the compound's own, and one output: the inner canvas stays a texture.
        assert_eq!(count(&g, "background"), 2);
        assert_eq!(count(&g, "decode"), 2);
        assert_eq!(count(&g, "composite"), 3);
        assert_eq!(count(&g, "output"), 1);
        assert_eq!(g.stats.layers_visible, 3);
        // The compound's composite reads the inner canvas, a resource of the inner size.
        let top = &g.passes[g.passes.iter().position(|p| p.output == g.output).unwrap()];
        let canvas = g.passes[g
            .passes
            .iter()
            .position(|p| p.output == top.inputs[0])
            .unwrap()]
        .clone();
        let PassOp::Composite(c) = canvas.op else {
            panic!("{:?}", canvas.op)
        };
        assert_eq!(c.item, Some(ItemId::from_u128(1)));
        let sub = g.resources[canvas.inputs[1]];
        assert_eq!((sub.width, sub.height, sub.mip_levels), (64, 36, 1));
    }

    #[test]
    fn the_inner_scenes_background_is_drawn_on_its_own_canvas() {
        let mut inner = scene(vec![layer(2, 12, (64, 36))]);
        inner.background = Color::rgb(200, 0, 0);
        let outer = scene(vec![compound(1, inner.clone())]);
        let g = build_target(&outer, &source());
        let inner_bg = srgb8_to_linear_premul(Color::rgb(200, 0, 0));
        let colors: Vec<_> = g
            .passes
            .iter()
            .filter_map(|p| match p.op {
                PassOp::Background { color } => Some(color),
                _ => None,
            })
            .collect();
        assert!(
            colors.contains(&inner_bg)
                && colors.contains(&srgb8_to_linear_premul(outer.background))
        );
        // A transparent inner canvas is cleared, not filled with its colour.
        inner.background_node = Some(BackgroundNode::Transparent);
        let g = build_target(&scene(vec![compound(1, inner)]), &source());
        assert!(g.passes.iter().any(
            |p| matches!(p.op, PassOp::Background { color } if color.iter().all(|c| *c == 0.0))
        ));
    }

    #[test]
    fn building_the_same_nested_scene_twice_gives_the_same_graph() {
        let inner = scene(vec![layer(2, 10, (64, 36)), layer(3, 12, (64, 36))]);
        let s = scene(vec![layer(4, 11, (64, 36)), compound(1, inner)]);
        let src = source();
        let (a, b) = (build_target(&s, &src), build_target(&s, &src));
        assert_eq!(a.passes, b.passes);
        assert_eq!(a.resources, b.resources);
        assert_eq!(a.output_key(), b.output_key());
        assert_eq!(ops(&a), ops(&b));
        // Kept scratch and graph agree with a fresh build, however often they are reused.
        let (mut g, mut scratch) = (
            RenderGraph::new(Target::rgba8(64, 36)),
            BuildScratch::default(),
        );
        for _ in 0..3 {
            build_into(
                &mut g,
                &mut scratch,
                &s,
                Target::rgba8(64, 36),
                &src,
                &GraphOptions::default(),
            )
            .unwrap();
            assert_eq!(g.passes, a.passes);
            assert_eq!(g.stats, a.stats);
        }
        // The inner content is part of the key: other inner pictures, another frame key.
        let other = scene(vec![
            layer(4, 11, (64, 36)),
            compound(1, scene(vec![layer(2, 10, (64, 36))])),
        ]);
        assert_ne!(build_target(&other, &src).output_key(), a.output_key());
    }

    #[test]
    fn nested_compound_clips_build_and_a_runaway_chain_terminates() {
        let mut inner = scene(vec![layer(9, 10, (64, 36))]);
        let s = scene(vec![compound(1, scene(vec![compound(2, inner.clone())]))]);
        let g = build_target(&s, &source());
        assert_topological(&g);
        assert_eq!(count(&g, "background"), 3);
        assert_eq!(count(&g, "decode"), 1);
        assert_eq!(count(&g, "composite"), 3);
        // Far deeper than evaluation ever nests: the chain stops at the depth limit.
        for n in 0..MAX_COMPOUND_DEPTH + 3 {
            inner = scene(vec![compound(100 + n as u128, inner)]);
        }
        let g = build_target(&inner, &source());
        assert_topological(&g);
        assert_eq!(count(&g, "background"), MAX_COMPOUND_DEPTH + 1);
    }

    #[test]
    fn a_culled_compound_clip_plans_and_builds_nothing() {
        let inner = scene(vec![layer(2, 10, (64, 36))]);
        let hidden = |edit: &dyn Fn(&mut Layer)| {
            let mut c = compound(1, inner.clone());
            edit(&mut c);
            let src = source();
            let counting = Counting(&src, RefCell::new(Vec::new()));
            let g = build_target(&scene(vec![c]), &counting);
            assert_eq!(
                counting.1.borrow().len(),
                0,
                "the inner layers were requested"
            );
            assert_eq!((count(&g, "background"), count(&g, "composite")), (1, 0));
            assert_eq!(g.stats.layers_culled, 1);
        };
        hidden(&|c| c.opacity = 0.0);
        hidden(&|c| c.transform.position = Vec2::new(5.0, 0.0));
        hidden(&|c| {
            c.crop = Crop {
                left: 0.6,
                right: 0.6,
                top: 0.0,
                bottom: 0.0,
            }
        });
        // Under an opaque cover: nothing below is requested either.
        let src = source();
        let counting = Counting(&src, RefCell::new(Vec::new()));
        let s = scene(vec![compound(1, inner.clone()), layer(5, 10, (64, 36))]);
        let g = build_target(&s, &counting);
        assert_eq!(counting.1.borrow().as_slice(), &[MediaId::from_u128(10)]);
        assert_eq!((count(&g, "background"), g.stats.layers_occluded), (1, 1));
    }

    #[test]
    fn a_minified_compound_clip_is_drawn_at_the_size_it_is_needed_at() {
        let inner = scene(vec![layer(2, 10, (64, 36))]);
        let mut half = compound(1, inner.clone());
        half.transform.scale = Vec2::new(0.5, 0.5);
        let g = build_target(&scene(vec![half]), &source());
        let sizes: Vec<_> = g
            .passes
            .iter()
            .filter(|p| matches!(p.op, PassOp::Background { .. }))
            .map(|p| (g.resources[p.output].width, g.resources[p.output].height))
            .collect();
        assert!(sizes.contains(&(32, 18)), "{sizes:?}");
        // Drawn 1:1 or larger it keeps the inner canvas, so it matches the flattened layers.
        let mut big = compound(1, inner);
        big.transform.scale = Vec2::new(2.0, 2.0);
        let g = build_target(&scene(vec![big]), &source());
        assert!(g.passes.iter().any(|p| {
            matches!(p.op, PassOp::Background { .. }) && g.resources[p.output].width == 64
        }));
        assert_eq!(count(&g, "background"), 2);
    }
}
