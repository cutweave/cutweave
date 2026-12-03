// SPDX-License-Identifier: GPL-3.0-or-later
//! The executor of the text pass (WP-3A.05; child module of the compositor, which owns the
//! frame state it needs).
//!
//! Per text item and frame: the glyph keys are handed to the atlas
//! ([`Atlas::begin_frame`] once per frame, then [`Atlas::ensure`]; the mode is
//! [`CompositorOptions::text_mode`]), what the atlas changed is written into its 2D-array
//! texture straight from the atlas's page memory, and one render pass draws the item into a
//! transparent premultiplied linear texture. Each *layer* of the style (box, shadows, glow,
//! outlines, fill, over-outlines) is one instanced draw of every glyph, so a glyph's shadow
//! never lands on its neighbour's fill. The result is composited like any layer.
//!
//! The atlas lives with the device: after device loss it is rebuilt, and the glyphs are
//! generated again (from the disk store when the atlas has one).

#![allow(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::trivially_copy_pass_by_ref,
    reason = "one pass encoder: the matrix is a b c d, the atlas page and the unit are small integers, and               the timestamp ticks are far inside f64's range"
)]

use std::num::NonZeroU64;
use std::sync::Arc;

use cutweave_text::fonts::FontDb;
use cutweave_text::msdf::{Atlas, AtlasConfig, GlyphKey, GlyphKind, Mode};

use super::{
    Compositor, DeviceState, Frame, Held, RenderError, TexKey, TexKind, WORKING_FORMAT, extent,
    in_wgpu,
};
use crate::graph::{GraphError, Pass, RenderGraph, TextOp};
use crate::text::{ATLAS_PARAMS, FillSpec, Join, MAX_STOPS, TextPassInput};

const TEXT_WGSL: &str = include_str!("shaders/text.wgsl");

/// Bytes of one glyph instance (eight `vec4`s, see `vs_glyph`).
const INSTANCE_BYTES: u64 = 128;
/// Bytes between the layer parameter blocks in the uniform buffer (dynamic offsets).
const LAYER_STRIDE: u64 = 512;
/// Bytes of one layer block (`Layer` in `text.wgsl`).
const LAYER_BYTES: u64 = 400;
/// Bytes before the first layer: the globals, padded to the offset alignment.
const GLOBALS_BYTES: u64 = 256;
/// Bytes of the globals themselves (`Globals` in `text.wgsl`: six `vec4`s).
const GLOBALS_USED: u64 = 96;

/// The pipelines of the pass.
pub(super) struct TextPipes {
    glyph: wgpu::RenderPipeline,
    boxes: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

/// Creates the pipelines (inside the caller's validation scope and creation lock).
pub(super) fn create_pipes(device: &wgpu::Device) -> TextPipes {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("text"),
        source: wgpu::ShaderSource::Wgsl(TEXT_WGSL.into()),
    });
    let both = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("text"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: both,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(GLOBALS_USED),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: both,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(LAYER_BYTES),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("text"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let glyph_attrs = wgpu::vertex_attr_array![
        0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
        4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4
    ];
    let box_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
    let make = |label: &str, vs: &str, fs: &str, attrs: &[wgpu::VertexAttribute]| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vs),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: WORKING_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    TextPipes {
        glyph: make("text glyphs", "vs_glyph", "fs_glyph", &glyph_attrs),
        boxes: make("text boxes", "vs_box", "fs_box", &box_attrs),
        layout,
    }
}

/// Buffers of one text pass of a frame (by its position in the frame).
struct OpBuffers {
    instances: wgpu::Buffer,
    instance_cap: u64,
    uniforms: wgpu::Buffer,
    uniform_cap: u64,
}

/// The atlas texture on the device.
struct AtlasTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    layers: u32,
}

/// Everything the text pass keeps on the device.
pub(super) struct TextState {
    mode: Mode,
    atlas: Option<Atlas>,
    fonts: Option<Arc<FontDb>>,
    texture: Option<AtlasTexture>,
    /// The frame (`DeviceState::frame_no`) the atlas last began.
    begun: u64,
    ops: Vec<Option<OpBuffers>>,
    /// GPU timing of the last text pass (`CompositorOptions::text_timing`).
    timing: Option<Timing>,
}

/// Timestamp queries around the text pass.
struct Timing {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f32,
    /// A pass was timed since the last read.
    pending: bool,
}

impl TextState {
    pub(super) fn new(ctx: &super::GpuContext, mode: Mode, timing: bool) -> TextState {
        let device = ctx.device();
        let timing = (timing && ctx.supports_timestamps()).then(|| Timing {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("text pass time"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("text pass time"),
                size: 16,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("text pass time"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            period: ctx.queue().get_timestamp_period(),
            pending: false,
        });
        TextState {
            timing,
            mode,
            atlas: None,
            fonts: None,
            texture: None,
            begun: 0,
            ops: Vec::new(),
        }
    }

    /// The atlas statistics (tests and benches).
    pub(super) fn stats(&self) -> Option<cutweave_text::msdf::AtlasStats> {
        self.atlas.as_ref().map(Atlas::stats)
    }

    /// Whether a missing glyph is waited for (`Export`) or drawn a frame later (`Preview`).
    pub(super) fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            if let Some(atlas) = self.atlas.as_mut() {
                atlas.set_mode(mode);
            }
        }
    }

    /// The atlas over `fonts`. A font id is a position in one set, so a new set has to be told
    /// to the atlas; it is **not** a reason to throw the atlas away. `Atlas::set_fonts` remaps
    /// every resident glyph onto the new ids, so the cells, the pages and this texture all stay
    /// valid and no glyph is generated a second time (#323). The pages do not change, so the
    /// texture is kept: `upload_atlas` recreates it only when the page count grows.
    fn atlas_for(&mut self, fonts: &Arc<FontDb>) -> &mut Atlas {
        let same =
            self.atlas.is_some() && self.fonts.as_ref().is_some_and(|f| Arc::ptr_eq(f, fonts));
        if !same {
            self.fonts = Some(Arc::clone(fonts));
            match &mut self.atlas {
                Some(atlas) => atlas.set_fonts((**fonts).clone()),
                None => {
                    self.atlas = Some(Atlas::new(
                        (**fonts).clone(),
                        AtlasConfig {
                            params: ATLAS_PARAMS,
                            mode: self.mode,
                            ..AtlasConfig::default()
                        },
                    ));
                }
            }
        }
        self.atlas
            .get_or_insert_with(|| Atlas::new(FontDb::new(), AtlasConfig::default()))
    }
}

/// Appends `v` as little-endian floats.
fn put(buf: &mut Vec<u8>, v: &[f32]) {
    for x in v {
        buf.extend_from_slice(&x.to_le_bytes());
    }
}

/// The bytes of one layer block (`Layer` in `text.wgsl`), padded to [`LAYER_STRIDE`].
#[derive(Clone)]
struct LayerBlock {
    kind: u32,
    join: u32,
    gradient: u32,
    stops: u32,
    color: [f32; 4],
    p: [f32; 4],
    shift: [f32; 2],
    /// How far the layer draws from a glyph's edge, in local pixels.
    reach: f32,
    grad: [f32; 4],
    at: [f32; MAX_STOPS],
    stop_colors: [[f32; 4]; MAX_STOPS],
}

impl LayerBlock {
    fn new(kind: u32, color: [f32; 4]) -> LayerBlock {
        LayerBlock {
            kind,
            join: 0,
            gradient: 0,
            stops: 0,
            color,
            p: [0.0; 4],
            shift: [0.0; 2],
            reach: 0.0,
            grad: [0.0; 4],
            at: [0.0; MAX_STOPS],
            stop_colors: [[0.0; 4]; MAX_STOPS],
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let start = out.len();
        for v in [self.kind, self.join, self.gradient, self.stops] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        put(out, &self.color);
        put(out, &self.p);
        put(out, &[self.shift[0], self.shift[1], self.reach, 0.0]);
        put(out, &self.grad);
        put(out, &self.at);
        for c in &self.stop_colors {
            put(out, c);
        }
        out.resize(start + LAYER_STRIDE as usize, 0);
    }
}

/// One draw of the pass: a layer over a range of instances.
struct LayerDraw {
    block: LayerBlock,
    boxes: bool,
    instances: std::ops::Range<u32>,
}

/// The layers of `input` in drawing order, `glyphs` glyph instances and `boxes` box instances
/// (the boxes are stored after the glyphs).
fn layers(input: &TextPassInput, glyphs: u32, boxes: u32) -> Vec<LayerDraw> {
    let mut out = Vec::new();
    let g = 0..glyphs;
    let b = glyphs..glyphs + boxes;
    if let Some(bg) = &input.background {
        out.push(LayerDraw {
            block: LayerBlock::new(4, bg.color),
            boxes: true,
            instances: b,
        });
    }
    for s in &input.shadows {
        let mut l = LayerBlock::new(2, s.color);
        l.p[1] = s.blur;
        l.shift = s.offset;
        l.reach = s.blur;
        out.push(LayerDraw {
            block: l,
            boxes: false,
            instances: g.clone(),
        });
    }
    if let Some(glow) = &input.glow {
        let mut l = LayerBlock::new(3, glow.color);
        l.p[1] = glow.radius;
        l.p[2] = glow.intensity;
        l.reach = glow.radius;
        out.push(LayerDraw {
            block: l,
            boxes: false,
            instances: g.clone(),
        });
    }
    let stroke = |s: &crate::text::StrokeSpec| {
        let mut l = LayerBlock::new(1, s.color);
        l.join = match s.join {
            Join::Miter => 0,
            Join::Round => 1,
            Join::Bevel => 2,
        };
        l.p[0] = s.width;
        l.p[3] = f32::from(u8::from(s.over));
        l.reach = if s.over { s.width * 0.5 } else { s.width };
        LayerDraw {
            block: l,
            boxes: false,
            instances: g.clone(),
        }
    };
    out.extend(input.strokes.iter().filter(|s| !s.over).map(&stroke));
    let mut fill = LayerBlock::new(0, [1.0; 4]);
    let stops = |fill: &mut LayerBlock, stops: &[crate::text::Stop]| {
        fill.stops = u32::try_from(stops.len().min(MAX_STOPS)).unwrap_or(0);
        for (i, s) in stops.iter().take(MAX_STOPS).enumerate() {
            fill.at[i] = s.at;
            fill.stop_colors[i] = s.rgba;
        }
    };
    match &input.fill {
        FillSpec::Solid(c) => fill.color = *c,
        FillSpec::Linear { dir, stops: st } => {
            fill.gradient = 1;
            fill.grad = [dir[0], dir[1], 0.0, 0.0];
            stops(&mut fill, st);
        }
        FillSpec::Radial {
            center,
            radius,
            stops: st,
        } => {
            fill.gradient = 2;
            fill.grad = [center[0], center[1], *radius, 0.0];
            stops(&mut fill, st);
        }
    }
    if fill.gradient != 0 && fill.stops == 0 {
        fill.gradient = 0;
    }
    out.push(LayerDraw {
        block: fill,
        boxes: false,
        instances: g.clone(),
    });
    out.extend(input.strokes.iter().filter(|s| s.over).map(&stroke));
    out
}

impl Compositor {
    /// The GPU time of the last text pass in nanoseconds, when
    /// [`CompositorOptions::text_timing`] is on and the device can timestamp. Waits for the
    /// GPU to finish what it was given.
    pub fn last_text_gpu_ns(&mut self) -> Option<u64> {
        let device = self.ctx.device().clone();
        let t = self.dev.text.timing.as_mut()?;
        if !t.pending {
            return None;
        }
        t.pending = false;
        let (tx, rx) = std::sync::mpsc::channel();
        t.read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().ok()?.ok()?;
        let ticks = {
            let Ok(view) = t.read.slice(..).get_mapped_range() else {
                return None;
            };
            let at =
                |i: usize| u64::from_le_bytes(view[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
            at(1).saturating_sub(at(0))
        };
        t.read.unmap();
        Some((ticks as f64 * f64::from(t.period)) as u64)
    }

    /// Counters of the glyph atlas (`None` until the first text is drawn).
    #[must_use]
    pub fn text_atlas_stats(&self) -> Option<cutweave_text::msdf::AtlasStats> {
        self.dev.text.stats()
    }

    /// A text pass: lays the item's glyphs into a new transparent canvas texture.
    pub(super) fn run_text(
        &mut self,
        f: &mut Frame,
        graph: &RenderGraph,
        pass: &Pass,
        op: &TextOp,
        slot: usize,
    ) -> Result<(), RenderError> {
        let input = &graph.texts[op.index];
        let device = self.ctx.device().clone();
        let queue = self.ctx.queue().clone();
        let size = graph.resources[pass.output];
        let key = TexKey {
            kind: TexKind::Canvas,
            width: size.width,
            height: size.height,
        };
        let target = self.dev.take(&device, key, &mut f.stats);
        let target_view = self.dev.full_view(&target, key);
        let frame_no = self.dev.frame_no;
        let DeviceState { text, .. } = &mut self.dev;

        // The atlas: this frame's glyphs, and what it changed on the GPU.
        let new_frame = text.begun != frame_no;
        text.begun = frame_no;
        let mut keys: Vec<GlyphKey> = input.glyphs.iter().map(|g| g.key).collect();
        keys.sort_unstable();
        keys.dedup();
        {
            let atlas = text.atlas_for(&input.fonts);
            if new_frame {
                atlas.begin_frame();
            }
            let _ = atlas.ensure(&keys);
        }
        let mut glyph_bytes = Vec::with_capacity(input.glyphs.len() * INSTANCE_BYTES as usize);
        let mut glyph_count = 0u32;
        {
            let atlas = text.atlas.as_ref().ok_or_else(|| {
                GraphError::Invalid("the glyph atlas is missing after it was asked for".into())
            })?;
            for g in &input.glyphs {
                let e = atlas.lookup(g.key);
                if e.kind != GlyphKind::Msdf {
                    continue;
                }
                put(
                    &mut glyph_bytes,
                    &[
                        g.origin[0],
                        g.origin[1],
                        g.size,
                        g.advance,
                        e.metrics.plane[0],
                        e.metrics.plane[1],
                        e.metrics.plane[2],
                        e.metrics.plane[3],
                        e.uv[0],
                        e.uv[1],
                        e.uv[2],
                        e.uv[3],
                        g.offset[0],
                        g.offset[1],
                        g.scale[0],
                        g.scale[1],
                        g.rotation,
                        g.skew,
                        g.opacity,
                        e.page as f32,
                    ],
                );
                put(&mut glyph_bytes, &g.color.unwrap_or([0.0; 4]));
                put(
                    &mut glyph_bytes,
                    &[f32::from(u8::from(g.color.is_some())), 0.0, 0.0, 0.0],
                );
                put(&mut glyph_bytes, &g.extra);
                glyph_count += 1;
            }
        }
        // The boxes follow the glyphs (`vs_box`: radius, then the rectangle).
        let mut box_count = 0u32;
        if let Some(bg) = &input.background {
            for r in &bg.rects {
                put(&mut glyph_bytes, &[bg.radius, 0.0, 0.0, 0.0]);
                put(&mut glyph_bytes, r);
                glyph_bytes.resize(glyph_bytes.len() + 96, 0);
                box_count += 1;
            }
        }
        self.upload_atlas(&device, &queue);
        let DeviceState { pipes, text, .. } = &mut self.dev;

        let draws = layers(input, glyph_count, box_count);
        let mut uniforms = Vec::with_capacity(GLOBALS_BYTES as usize + draws.len() * 512);
        let [a, b, c, d, tx, ty] = input.matrix;
        let unit = ATLAS_PARAMS.range_px as f32 / ATLAS_PARAMS.em_px as f32;
        put(&mut uniforms, &[a, b, c, d]);
        put(&mut uniforms, &[tx, ty, input.linear_scale(), unit]);
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (size.width as f32, size.height as f32);
        put(&mut uniforms, &[w, h, 1.0 / w, 1.0 / h]);
        put(&mut uniforms, &input.text_box);
        // The cell's margin around an outline: half the range, rounded up, plus a texel (the
        // atlas's `CellGeometry`), in em.
        let pad = (ATLAS_PARAMS.range_px.div_ceil(2) + 1) as f32 / ATLAS_PARAMS.em_px as f32;
        put(&mut uniforms, &[pad, 0.0, 0.0, 0.0]);
        // What the crop leaves visible (#376).
        put(&mut uniforms, &input.clip);
        uniforms.resize(GLOBALS_BYTES as usize, 0);
        for l in &draws {
            l.block.write(&mut uniforms);
        }

        // Buffers for this pass (kept per position in the frame, grown on demand).
        if text.ops.len() <= slot {
            text.ops.resize_with(slot + 1, || None);
        }
        let need_i = (glyph_bytes.len() as u64)
            .max(INSTANCE_BYTES)
            .next_power_of_two();
        let need_u = (uniforms.len() as u64).next_power_of_two();
        let ok = text.ops[slot]
            .as_ref()
            .is_some_and(|o| o.instance_cap >= need_i && o.uniform_cap >= need_u);
        if !ok {
            let (ic, uc) = text.ops[slot].as_ref().map_or((need_i, need_u), |o| {
                (o.instance_cap.max(need_i), o.uniform_cap.max(need_u))
            });
            text.ops[slot] = Some(in_wgpu(|| OpBuffers {
                instances: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("text instances"),
                    size: ic,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                instance_cap: ic,
                uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("text uniforms"),
                    size: uc,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                uniform_cap: uc,
            }));
        }
        let bufs = text.ops[slot]
            .as_ref()
            .ok_or_else(|| GraphError::Invalid("text buffers missing".into()))?;
        in_wgpu(|| {
            if !glyph_bytes.is_empty() {
                queue.write_buffer(&bufs.instances, 0, &glyph_bytes);
            }
            queue.write_buffer(&bufs.uniforms, 0, &uniforms);
        });

        let atlas_view = &text
            .texture
            .as_ref()
            .ok_or_else(|| GraphError::Invalid("the atlas texture is missing".into()))?
            .view;
        let bind = in_wgpu(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("text"),
                layout: &pipes.text.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &bufs.uniforms,
                            offset: 0,
                            size: NonZeroU64::new(GLOBALS_USED),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &bufs.uniforms,
                            offset: GLOBALS_BYTES,
                            size: NonZeroU64::new(LAYER_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(atlas_view),
                    },
                ],
            })
        });
        let timing = text.timing.as_ref();
        in_wgpu(|| {
            let mut rp = f.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("text"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timing.map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if glyph_count + box_count > 0 {
                rp.set_vertex_buffer(0, bufs.instances.slice(..));
                for (i, l) in draws.iter().enumerate() {
                    if l.instances.is_empty() {
                        continue;
                    }
                    let pipeline = if l.boxes {
                        &pipes.text.boxes
                    } else {
                        &pipes.text.glyph
                    };
                    rp.set_pipeline(pipeline);
                    #[allow(clippy::cast_possible_truncation)]
                    rp.set_bind_group(0, &bind, &[(i as u32) * LAYER_STRIDE as u32]);
                    rp.draw(0..6, l.instances.clone());
                }
            }
            drop(rp);
            if let Some(t) = timing {
                f.encoder.resolve_query_set(&t.queries, 0..2, &t.resolve, 0);
                f.encoder
                    .copy_buffer_to_buffer(&t.resolve, 0, &t.read, 0, 16);
            }
        });
        if let Some(t) = text.timing.as_mut() {
            t.pending = true;
        }
        f.scratch.held[pass.output] = Some(Held {
            texture: target,
            key,
            transient: true,
            clear: None,
        });
        f.stats.passes_run += 1;
        Ok(())
    }

    /// Writes what the atlas changed into its texture (recreating the array when it grew).
    fn upload_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let text = &mut self.dev.text;
        let Some(atlas) = text.atlas.as_mut() else {
            return;
        };
        let up = atlas.take_uploads();
        let layers = up.desc.layers.max(1);
        if text.texture.as_ref().is_none_or(|t| t.layers != layers) {
            // The atlas answers a changed layer count with every page in full.
            let texture = in_wgpu(|| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("glyph atlas"),
                    size: wgpu::Extent3d {
                        width: up.desc.width,
                        height: up.desc.height,
                        depth_or_array_layers: layers,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..wgpu::TextureViewDescriptor::default()
            });
            text.texture = Some(AtlasTexture {
                texture,
                view,
                layers,
            });
        }
        let Some(tex) = text.texture.as_ref() else {
            return;
        };
        in_wgpu(|| {
            for u in &up.uploads {
                let bytes = atlas.page_bytes(u.page);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &tex.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: u.x,
                            y: u.y,
                            z: u.page,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &bytes[u.offset..],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: u32::try_from(u.bytes_per_row).ok(),
                        rows_per_image: Some(u.height),
                    },
                    extent(u.width, u.height),
                );
            }
        });
    }
}
