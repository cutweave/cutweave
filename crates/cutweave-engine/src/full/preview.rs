// SPDX-License-Identifier: GPL-3.0-or-later
//! [`PreviewSource`]: the transport's frame source over the render core (WP-1I.05, R31;
//! arch §8, §10): the plan in `cutweave_playback::transport::source`.
//!
//! `render` takes the live document snapshot, evaluates the sequence the editor shows
//! ([`Shown`]: `view.set_active_sequence`, else the first one) at the requested
//! frame, applies the quality rung (the proxy toggle and each layer's drawn size), builds the render graph for the output
//! size with source pictures from [`PreviewFrames`] (decodes cancelled with the render's epoch),
//! composites it on the preview's own [`Compositor`] (the GPU device is shared with
//! `render.frame` and export, the compositor is not, so preview never waits on their lock) and
//! copies the RGBA8 readback into the ring slot layout. Without a GPU it renders with the CPU
//! reference renderer.
//!
//! **Sources (ADR-0022, WP-1H.04).** A request whose target is a media asset renders that asset
//! on its own: [`source_timeline`] builds a transient one-clip timeline from the asset's probe
//! (its picture and its sound, at its own frame rate; audio-only assets on a 30 fps grid over
//! the black background) in a project of its own, never in the document. It is indexed and
//! rendered exactly like the sequence, with the canvas set to the output size, so the picture is
//! fitted into the preview with the asset's aspect. [`DocSources`] answers `view.set_source`
//! from the same rules ([`source_info`]).
//!
//! **No per-frame allocation of its own** (arch §10 "Threads"): the sequence and the source
//! shown last are each indexed once per document revision ([`TimelineIndex`]: an edit costs one
//! re-index on the next frame, a switch to a new source one index; an edit that leaves a
//! source's asset alone costs it nothing), the scene, the render graph and its scratch are
//! reused, and the pixels go from the mapped readback straight into the ring slot. What still
//! allocates on the render thread is inside wgpu and inside the media layer when a picture the
//! preview does not hold must be decoded or fetched from the frame cache (see
//! [`PreviewFrames`]); the CPU fallback and error paths allocate too. The engine's
//! `preview_alloc` test holds it to that.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cutweave_commands::{CmdError, DocHandle, DocSnapshot, Rev};
use cutweave_media::DecodeMode;
use cutweave_model::{
    Clip, Duration, EntityKind, FrameRate, ItemId, MediaAsset, MediaId, MediaKind, Project,
    SampleRate, Sequence, SequenceFormat, SequenceId, StreamKind, Time, Track, TrackId, TrackKind,
};
use cutweave_ops::media::has_audio_stream;
use cutweave_playback::shm::{FrameLayout, PixelFormat};
use cutweave_playback::transport::{
    CancelToken, FrameSource, PlaybackTarget, PrefetchHint, RenderPurpose, RenderRequest, Rendered,
    SequenceTiming, SourceError, SourceInfo, SourceResolver,
};
use cutweave_render::alloc_scope::{self, Scope};
use cutweave_render::gpu::{Compositor, CompositorOptions, RenderError};
use cutweave_render::graph::{BuildScratch, GraphOptions, RenderGraph, build_into};
use cutweave_render::{SceneDescription, Target, TimelineIndex};

use super::frames::{MediaFrames, PreviewFrames};
use super::gpu::LateGpu;
use crate::subsystems::SubsystemEvents;

/// The sequence the editor shows (`view.set_active_sequence`, WP-2B.03), shared by everything
/// that plays "the sequence": the preview, the mixer's feed and the transport's timing.
///
/// The render thread reads [`generation`](Self::generation) (one atomic load) every frame and
/// takes the lock only after it moved.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    generation: AtomicU64,
    id: Mutex<Option<SequenceId>>,
}

impl Shown {
    /// The chosen sequence; `None`: none chosen (the first one shows).
    #[must_use]
    pub(crate) fn get(&self) -> Option<SequenceId> {
        *self.id.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Chooses `id`; returns whether that is a change.
    pub(crate) fn set(&self, id: Option<SequenceId>) -> bool {
        let mut current = self.id.lock().unwrap_or_else(PoisonError::into_inner);
        if *current == id {
            return false;
        }
        *current = id;
        self.generation.fetch_add(1, Ordering::Release);
        true
    }

    /// Grows with every change of the choice.
    #[must_use]
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

/// The sequence of `doc` the editor shows: `shown` while the document has it, else the first
/// one (lowest id).
#[must_use]
pub(crate) fn active_sequence(doc: &Project, shown: Option<SequenceId>) -> Option<SequenceId> {
    shown
        .filter(|id| doc.sequences.contains_key(id))
        .or_else(|| doc.sequences.keys().next().copied())
}

/// The frame grid and extent of the sequence playback shows (30 fps and empty without one).
#[must_use]
pub(crate) fn timing_of(doc: &Project, shown: Option<SequenceId>) -> SequenceTiming {
    match active_sequence(doc, shown).and_then(|id| doc.sequences.get(&id)) {
        Some(seq) => SequenceTiming::new(seq.format.frame_rate, Time::from(seq.duration())),
        None => SequenceTiming::new(FrameRate::FPS_30, Time::ZERO),
    }
}

/// The sequence of a source's transient timeline ([`source_timeline`]); its own project holds
/// nothing else, so these ids cannot meet the document's.
pub(crate) const SOURCE_SEQUENCE: SequenceId = SequenceId::from_u128(0x5ce_0001);
const SOURCE_VIDEO_TRACK: TrackId = TrackId::from_u128(0x5ce_0002);
const SOURCE_AUDIO_TRACK: TrackId = TrackId::from_u128(0x5ce_0003);
const SOURCE_VIDEO_CLIP: ItemId = ItemId::from_u128(0x5ce_0004);
const SOURCE_AUDIO_CLIP: ItemId = ItemId::from_u128(0x5ce_0005);
/// The canvas of an asset without a picture size (its pictures are fitted to the output).
const DEFAULT_CANVAS: (u32, u32) = (1920, 1080);

/// The source that plays `media` of `doc` on its own (ADR-0022): its length and frame grid, the
/// asset's own frame rate (30 fps for audio-only assets).
///
/// # Errors
/// `NotFound` for an asset `doc` does not have; `Invalid` (at `/media`) for one that cannot play
/// on its own: a still image, a compound clip (open its sequence instead), a file without a
/// known length.
pub(crate) fn source_info(doc: &Project, media: MediaId) -> Result<SourceInfo, CmdError> {
    let asset = doc
        .media
        .get(&media)
        .ok_or_else(|| CmdError::not_found(EntityKind::Media, media))?;
    let fps = match asset.kind {
        MediaKind::Video | MediaKind::ImageSequence => asset.probe.fps.unwrap_or(FrameRate::FPS_30),
        MediaKind::Audio => FrameRate::FPS_30,
        MediaKind::Image => {
            return Err(CmdError::invalid(
                "/media",
                format!("media {media} is a still image: it has nothing to play"),
            ));
        }
        // A compound clip has no source of its own: what it plays is a sequence of this
        // project, and the way to watch or edit that is to open it (`view.enter_compound`,
        // WP-2B.04), not to load it into the source monitor, whose transient timeline holds
        // one asset and none of the project's sequences.
        MediaKind::SequenceRef => {
            return Err(CmdError::invalid(
                "/media",
                format!(
                    "media {media} is a compound clip: open the sequence it plays instead of \
                     playing it as a source"
                ),
            ));
        }
    };
    let duration = asset
        .probe
        .duration
        .filter(|d| *d > Duration::ZERO)
        .ok_or_else(|| {
            CmdError::invalid(
                "/media",
                format!("media {media} has no known length to play"),
            )
        })?;
    Ok(SourceInfo {
        media,
        duration,
        fps,
    })
}

/// The picture size of `asset` upright (the display rotation applied), if the probe knows it.
fn display_size(asset: &MediaAsset) -> Option<(u32, u32)> {
    let video = asset
        .probe
        .streams
        .iter()
        .find(|s| s.kind == StreamKind::Video)?;
    let (w, h) = (video.width?, video.height?);
    if w == 0 || h == 0 {
        return None;
    }
    Some(if asset.probe.rotation % 180 == 90 {
        (h, w)
    } else {
        (w, h)
    })
}

/// The transient one-clip timeline a source plays (ADR-0022): a project of its own holding the
/// asset and [`SOURCE_SEQUENCE`], whose clips cover the whole asset from 0: its picture on a
/// video track (video files) and its sound on an audio track (when it has some). `None` when
/// `media` cannot play ([`source_info`]). Never part of the document.
pub(crate) fn source_timeline(doc: &Project, media: MediaId) -> Option<Project> {
    let info = source_info(doc, media).ok()?;
    let asset = doc.media.get(&media)?;
    let (width, height) = display_size(asset).unwrap_or(DEFAULT_CANVAS);
    let format = SequenceFormat::new(width, height, info.fps, SampleRate::HZ_48_000);
    let mut sequence = Sequence::new(SOURCE_SEQUENCE, "Source", format);
    let clip = |id: ItemId| Clip::new(id, media, Time::ZERO, info.duration);
    let mut tracks = 0;
    if matches!(asset.kind, MediaKind::Video | MediaKind::ImageSequence) {
        sequence.insert_track(
            tracks,
            Track::new(SOURCE_VIDEO_TRACK, TrackKind::Video, "V1"),
        );
        let track = sequence.track_mut(&SOURCE_VIDEO_TRACK)?;
        track.items.insert(clip(SOURCE_VIDEO_CLIP).into());
        tracks += 1;
    }
    if asset.kind == MediaKind::Audio || has_audio_stream(asset) {
        sequence.insert_track(
            tracks,
            Track::new(SOURCE_AUDIO_TRACK, TrackKind::Audio, "A1"),
        );
        let track = sequence.track_mut(&SOURCE_AUDIO_TRACK)?;
        track.items.insert(clip(SOURCE_AUDIO_CLIP).into());
    }
    let mut project = Project::new("Source");
    project.media.insert(media, asset.clone());
    project.sequences.insert(SOURCE_SEQUENCE, sequence);
    Some(project)
}

/// Finds the media `view.set_source` names in the open document ([`source_info`]).
pub(crate) struct DocSources {
    doc: DocHandle,
}

impl DocSources {
    pub(crate) fn new(doc: DocHandle) -> DocSources {
        DocSources { doc }
    }
}

impl SourceResolver for DocSources {
    fn resolve(&self, media: MediaId) -> Result<SourceInfo, CmdError> {
        source_info(&self.doc.snapshot().doc, media)
    }
}

/// The preview compositor, lent to one playback session at a time (taken from the GPU once it
/// is open) and returned on drop.
pub(crate) struct CompositorSlot {
    compositor: Option<Compositor>,
    gpu: Arc<LateGpu>,
    /// The GPU settled without a device: render on the CPU.
    cpu: bool,
}

/// How a frame can be rendered right now.
enum Renderer<'a> {
    Gpu(&'a mut Compositor),
    Cpu,
    /// The GPU is still opening.
    Pending,
}

impl CompositorSlot {
    /// A slot for the preview compositor of `gpu` (taken when the device is open).
    pub(crate) fn new(gpu: Arc<LateGpu>) -> CompositorSlot {
        let mut slot = CompositorSlot {
            compositor: None,
            gpu,
            cpu: false,
        };
        let _ = slot.renderer();
        slot
    }

    fn renderer(&mut self) -> Renderer<'_> {
        if self.compositor.is_none() && !self.cpu {
            if !self.gpu.is_settled() {
                return Renderer::Pending;
            }
            self.compositor = self.gpu.take_preview();
            self.cpu = self.compositor.is_none() && !self.gpu.has_gpu();
        }
        match self.compositor.as_mut() {
            Some(c) => Renderer::Gpu(c),
            None if self.cpu => Renderer::Cpu,
            // The device exists but another session still holds the compositor.
            None => Renderer::Pending,
        }
    }
}

impl Drop for CompositorSlot {
    fn drop(&mut self) {
        if let Some(c) = self.compositor.take() {
            self.gpu.return_preview(c);
        }
    }
}

/// The shown sequence indexed at one document revision and one choice of sequence.
struct Indexed {
    rev: Rev,
    /// [`Shown::generation`] when it was indexed.
    shown: u64,
    /// `None`: the document has no sequence.
    index: Option<TimelineIndex>,
}

/// A source's transient timeline indexed for the asset as it was at `rev`.
struct SourceIndexed {
    media: MediaId,
    rev: Rev,
    /// The asset it was built from: an edit that leaves it alone needs no new index.
    asset: Option<MediaAsset>,
    /// `None`: the asset is gone or cannot play.
    index: Option<TimelineIndex>,
}

/// What a render reuses from the last one (see the module docs).
struct Reused {
    sequence: Option<Indexed>,
    source: Option<SourceIndexed>,
    scene: Option<SceneDescription>,
    graph: RenderGraph,
    scratch: BuildScratch,
}

/// The transport's frame source over the render core (see the module docs).
pub(crate) struct PreviewSource {
    doc: DocHandle,
    shown: Arc<Shown>,
    timing: SequenceTiming,
    compositor: CompositorSlot,
    frames: PreviewFrames,
    options: GraphOptions,
    events: SubsystemEvents,
    /// `engine.degraded{gpu}` was sent for a lost device.
    lost_reported: Arc<AtomicBool>,
    reused: Reused,
    /// The playback frame rendered ahead (`prefetch`), its pixels on their way back from the
    /// GPU.
    ahead: Option<Ahead>,
    /// The token of the last playback render: a render ahead stops with it (a newer request).
    playing: Option<CancelToken>,
    /// Frames rendered ahead that a render used, and that it let go (tests, diagnostics).
    ahead_counts: (u64, u64),
}

/// A playback frame rendered ahead of its request (issue #311): what it answers.
struct Ahead {
    request: RenderRequest,
    rev: Rev,
    /// [`Shown::generation`] when it was rendered.
    shown: u64,
    /// Whether a picture of it came from a proxy.
    proxy: bool,
}

impl std::fmt::Debug for PreviewSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewSource")
            .field("timing", &self.timing)
            .field("gpu", &self.compositor.compositor.is_some())
            .field("cpu", &self.compositor.cpu)
            .finish_non_exhaustive()
    }
}

impl PreviewSource {
    pub(crate) fn new(
        doc: DocHandle,
        shown: Arc<Shown>,
        compositor: CompositorSlot,
        frames: Arc<MediaFrames>,
        events: SubsystemEvents,
        lost_reported: Arc<AtomicBool>,
    ) -> PreviewSource {
        let timing = timing_of(&doc.snapshot().doc, shown.get());
        // The compositor's graph options (`CompositorOptions::default().graph`).
        let options = CompositorOptions::default().graph;
        PreviewSource {
            doc,
            shown,
            timing,
            compositor,
            frames: PreviewFrames::new(frames),
            options,
            events,
            lost_reported,
            reused: Reused {
                sequence: None,
                source: None,
                scene: None,
                graph: RenderGraph::new(Target::rgba8(1, 1)),
                scratch: BuildScratch::default(),
            },
            ahead: None,
            playing: None,
            ahead_counts: (0, 0),
        }
    }

    /// Frames rendered ahead that a render used, and that it let go (tests).
    #[cfg(test)]
    pub(crate) fn ahead_counts(&self) -> (u64, u64) {
        self.ahead_counts
    }

    /// The frame rendered ahead, if it answers `request` on `snapshot` exactly: its pixels are
    /// waited for (the GPU has usually finished them) and copied into `out`. Any other frame
    /// rendered ahead is let go.
    fn take_ahead(
        &mut self,
        request: &RenderRequest,
        snapshot: &DocSnapshot,
        out: &mut [u8],
    ) -> Option<Rendered> {
        let ahead = self.ahead.take()?;
        let generation = self.shown.generation();
        let Renderer::Gpu(c) = self.compositor.renderer() else {
            return None;
        };
        if ahead.request != *request || ahead.rev != snapshot.rev || ahead.shown != generation {
            c.discard_readbacks();
            self.ahead_counts.1 += 1;
            return None;
        }
        let layout = &request.layout;
        let received = c.receive(|frame, pixels| {
            copy_rgba(pixels, (frame.width, frame.height), layout, out);
        });
        if let Ok(Some(())) = received {
            self.ahead_counts.0 += 1;
            return Some(Rendered {
                rev: snapshot.rev.0,
                proxy: ahead.proxy,
            });
        }
        // Lost on the way (a device loss): render it the ordinary way.
        c.discard_readbacks();
        self.ahead_counts.1 += 1;
        None
    }
}

/// The scene of `request` evaluated into `reused` for the shown sequence or the source it
/// names, with the quality rung applied; `None` when there is nothing to draw (no sequence, an
/// asset that cannot play).
fn evaluate<'a>(
    (sequence, source): (&mut Option<Indexed>, &mut Option<SourceIndexed>),
    scene: &'a mut Option<SceneDescription>,
    frames: &PreviewFrames,
    snapshot: &DocSnapshot,
    shown: &Shown,
    request: &RenderRequest,
) -> Option<&'a mut SceneDescription> {
    let index = match request.target {
        PlaybackTarget::Sequence => indexed(sequence, frames, snapshot, shown),
        PlaybackTarget::Media(media) => source_indexed(source, frames, snapshot, media),
    }?;
    let scene = match scene {
        Some(scene) => {
            index.evaluate_into(request.t, scene);
            scene
        }
        None => scene.insert(index.evaluate(request.t)),
    };
    if request.target != PlaybackTarget::Sequence {
        // A source fills the preview with the asset's own aspect (letterboxed): its canvas is
        // the output.
        scene.width = request.layout.width();
        scene.height = request.layout.height();
    }
    // Proxies as the preview's toggle says, each layer with the size it is drawn at: the media
    // layer serves a proxy only when it holds those pixels (WP-2F.02).
    request
        .quality
        .apply_for_output(scene, (request.layout.width(), request.layout.height()));
    Some(scene)
}

/// How the text pass treats a glyph the atlas has not generated yet (#429). A playback or scrub
/// frame never waits for one: the glyph is drawn a frame or two later, by the frames that
/// follow. A paused frame waits for it, as `render.frame` and exports do: no frame follows it,
/// so a glyph skipped there stayed missing for as long as the preview was paused. The wait is
/// the generation of the glyphs the still shows for the first time, on the atlas's threads
/// (a few milliseconds for a title).
fn text_mode(purpose: RenderPurpose) -> cutweave_text::msdf::Mode {
    match purpose {
        RenderPurpose::Playback | RenderPurpose::Scrub => cutweave_text::msdf::Mode::Preview,
        RenderPurpose::Still => cutweave_text::msdf::Mode::Export,
    }
}

/// Copies straight RGBA8 `pixels` (`width × height`, tightly packed rows) into `out` laid out
/// as `layout` (RGBA8; other formats or sizes get an opaque black frame).
fn copy_rgba(pixels: &[u8], (width, height): (u32, u32), layout: &FrameLayout, out: &mut [u8]) {
    let plane = layout.planes()[0];
    let row = (layout.width() as usize) * 4;
    let stride = plane.stride as usize;
    if layout.format() != PixelFormat::Rgba8 || width != layout.width() || height != layout.height()
    {
        fill_black(layout, out);
        return;
    }
    for (y, src) in pixels.chunks_exact(row).enumerate() {
        let start = plane.offset + y * stride;
        if let Some(dst) = out.get_mut(start..start + row) {
            dst.copy_from_slice(src);
        }
    }
}

/// An opaque black frame in `layout`'s format.
fn fill_black(layout: &FrameLayout, out: &mut [u8]) {
    match layout.format() {
        PixelFormat::Rgba8 => {
            for px in out.as_chunks_mut::<4>().0 {
                *px = [0, 0, 0, 255];
            }
        }
        PixelFormat::Nv12 => {
            let planes = layout.planes();
            let luma_end = planes[1].offset.min(out.len());
            out[..luma_end].fill(16);
            out[luma_end..].fill(128);
        }
    }
}

/// The shown sequence of `snapshot` indexed for rendering (re-indexed when the revision moved
/// or another sequence was chosen).
fn indexed<'a>(
    slot: &'a mut Option<Indexed>,
    frames: &PreviewFrames,
    snapshot: &DocSnapshot,
    shown: &Shown,
) -> Option<&'a TimelineIndex> {
    let generation = shown.generation();
    if slot
        .as_ref()
        .is_none_or(|i| i.rev != snapshot.rev || i.shown != generation)
    {
        // An edit, or another sequence: index it (allocates, once) and let go of media the
        // document dropped.
        let index = active_sequence(&snapshot.doc, shown.get())
            .and_then(|seq| TimelineIndex::new(&snapshot.doc, seq).ok());
        frames.retain_current(&snapshot.doc);
        *slot = Some(Indexed {
            rev: snapshot.rev,
            shown: generation,
            index,
        });
    }
    slot.as_ref().and_then(|i| i.index.as_ref())
}

/// The transient timeline of the source `media` in `snapshot`, indexed for rendering: built
/// when the source is new or its asset changed (allocates, once), kept across other edits.
fn source_indexed<'a>(
    slot: &'a mut Option<SourceIndexed>,
    frames: &PreviewFrames,
    snapshot: &DocSnapshot,
    media: MediaId,
) -> Option<&'a TimelineIndex> {
    let asset = snapshot.doc.media.get(&media);
    let fresh = match slot.as_mut() {
        Some(s) if s.media == media && s.rev == snapshot.rev => true,
        Some(s) if s.media == media && s.asset.as_ref() == asset => {
            // An edit elsewhere: the same picture and sound.
            s.rev = snapshot.rev;
            frames.retain_current(&snapshot.doc);
            true
        }
        _ => false,
    };
    if !fresh {
        let index = source_timeline(&snapshot.doc, media)
            .and_then(|project| TimelineIndex::new(&project, SOURCE_SEQUENCE).ok());
        frames.retain_current(&snapshot.doc);
        *slot = Some(SourceIndexed {
            media,
            rev: snapshot.rev,
            asset: asset.cloned(),
            index,
        });
    }
    slot.as_ref().and_then(|s| s.index.as_ref())
}

impl FrameSource for PreviewSource {
    fn timing(&self) -> SequenceTiming {
        self.timing
    }

    fn render(
        &mut self,
        request: &RenderRequest,
        cancel: &CancelToken,
        out: &mut [u8],
    ) -> Result<Rendered, SourceError> {
        let snapshot = self.doc.snapshot();
        if request.purpose == RenderPurpose::Playback {
            self.playing = Some(cancel.clone());
        }
        // A playback frame rendered ahead for exactly this request: collect it (issue #311).
        if let Some(rendered) = self.take_ahead(request, &snapshot, out) {
            if cancel.is_cancelled() {
                return Err(SourceError::Cancelled);
            }
            return Ok(rendered);
        }
        let mut rendered = Rendered {
            rev: snapshot.rev.0,
            proxy: false,
        };
        let PreviewSource {
            compositor,
            frames,
            options,
            events,
            lost_reported,
            reused,
            shown,
            ..
        } = self;
        if cancel.is_cancelled() {
            return Err(SourceError::Cancelled);
        }
        let Some(scene) = evaluate(
            (&mut reused.sequence, &mut reused.source),
            &mut reused.scene,
            frames,
            &snapshot,
            shown,
            request,
        ) else {
            fill_black(&request.layout, out);
            return Ok(rendered);
        };
        let target = Target::rgba8(request.layout.width(), request.layout.height());
        let mode = match request.purpose {
            RenderPurpose::Playback => DecodeMode::Sequential,
            RenderPurpose::Scrub | RenderPurpose::Still => DecodeMode::Seek,
        };
        let source = frames.request(&snapshot, cancel, mode);
        let result = build_into(
            &mut reused.graph,
            &mut reused.scratch,
            scene,
            target,
            &source,
            options,
        )
        .map_err(|e| SourceError::Failed(format!("cannot compile the frame: {e}")))
        .and_then(|()| {
            if cancel.is_cancelled() {
                return Err(SourceError::Cancelled);
            }
            let layout = &request.layout;
            match compositor.renderer() {
                Renderer::Gpu(c) => {
                    c.set_text_mode(text_mode(request.purpose));
                    match c.execute_with(&reused.graph, |pixels| {
                        copy_rgba(pixels, target.size(), layout, out);
                    }) {
                        Ok(((), _stats)) => Ok(()),
                        Err(RenderError::Gpu(e)) if e.is_device_lost() => {
                            // The compositor already recreated the device once; tell the clients.
                            if !lost_reported.swap(true, Ordering::AcqRel) {
                                events.degraded("gpu", &format!("preview: {e}"));
                            }
                            Err(SourceError::Failed(e.to_string()))
                        }
                        Err(e) => Err(SourceError::Failed(e.to_string())),
                    }
                }
                Renderer::Cpu => {
                    cutweave_render::reference::render(scene, target, &source, options)
                        .map(|image| copy_rgba(&image.data, target.size(), layout, out))
                        .map_err(|e| SourceError::Failed(e.to_string()))
                }
                // Black until the device is open (it then re-renders the current frame).
                Renderer::Pending => {
                    fill_black(layout, out);
                    Ok(())
                }
            }
        });
        // The pictures belong to the media layer: let go of them where it is accounted for.
        alloc_scope::within(Scope::Media, || {
            reused.graph.release_frames();
            reused.scratch.release_frames();
        });
        rendered.proxy = source.showed_proxy();
        result?;
        if cancel.is_cancelled() {
            return Err(SourceError::Cancelled);
        }
        Ok(rendered)
    }

    /// Renders the next playback frame ahead (issue #311): its scene and graph now, while the
    /// render thread would otherwise wait for its deadline, and its GPU work submitted without
    /// waiting for the pixels, so the GPU runs while the thread waits. The render that asks for
    /// exactly this frame on the same document collects it (`take_ahead`); any other lets it go.
    /// Same graph, same compositor, same pixels: only earlier. Stops with the token of the last
    /// playback render. Nothing is rendered ahead while playback is behind (the hint names no
    /// request: the next one skips that frame).
    fn prefetch(&mut self, hint: &PrefetchHint) {
        if self.ahead.take().is_some()
            && let Renderer::Gpu(c) = self.compositor.renderer()
        {
            c.discard_readbacks();
            self.ahead_counts.1 += 1;
        }
        let Some(request) = hint.request else {
            return;
        };
        let Some(cancel) = self.playing.clone() else {
            return;
        };
        if request.purpose != RenderPurpose::Playback || cancel.is_cancelled() {
            return;
        }
        if !matches!(self.compositor.renderer(), Renderer::Gpu(_)) {
            return;
        }
        let snapshot = self.doc.snapshot();
        let generation = self.shown.generation();
        let PreviewSource {
            compositor,
            frames,
            options,
            reused,
            shown,
            ahead,
            ..
        } = self;
        let Some(scene) = evaluate(
            (&mut reused.sequence, &mut reused.source),
            &mut reused.scene,
            frames,
            &snapshot,
            shown,
            &request,
        ) else {
            return;
        };
        let target = Target::rgba8(request.layout.width(), request.layout.height());
        let source = frames.request(&snapshot, &cancel, DecodeMode::Sequential);
        let built = build_into(
            &mut reused.graph,
            &mut reused.scratch,
            scene,
            target,
            &source,
            options,
        );
        let submitted = built.is_ok()
            && !cancel.is_cancelled()
            && match compositor.renderer() {
                Renderer::Gpu(c) => {
                    c.set_text_mode(text_mode(RenderPurpose::Playback));
                    c.submit_graph(&reused.graph).is_ok()
                }
                Renderer::Cpu | Renderer::Pending => false,
            };
        alloc_scope::within(Scope::Media, || {
            reused.graph.release_frames();
            reused.scratch.release_frames();
        });
        if submitted {
            *ahead = Some(Ahead {
                request,
                rev: snapshot.rev,
                shown: generation,
                proxy: source.showed_proxy(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn rgba_frames_land_in_the_slot_rows() {
        let layout = FrameLayout::aligned(3, 2, PixelFormat::Rgba8, 256).unwrap();
        let mut out = vec![0u8; layout.len()];
        let pixels: Vec<u8> = (0..24).collect();
        copy_rgba(&pixels, (3, 2), &layout, &mut out);
        let stride = layout.planes()[0].stride as usize;
        assert_eq!(&out[..12], &pixels[..12]);
        assert_eq!(&out[stride..stride + 12], &pixels[12..]);
        // A size mismatch gives an opaque black frame, never garbage.
        copy_rgba(&[9; 4], (1, 1), &layout, &mut out);
        assert_eq!(&out[..4], &[0, 0, 0, 255]);
    }

    fn two_sequences() -> (Project, SequenceId, SequenceId) {
        let (a, b) = (SequenceId::from_u128(1), SequenceId::from_u128(2));
        let mut doc = Project::new("Two");
        let wide = SequenceFormat::new(1920, 1080, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let tall = SequenceFormat::new(1080, 1920, FrameRate::FPS_24, SampleRate::HZ_48_000);
        doc.sequences.insert(a, Sequence::new(a, "Wide", wide));
        doc.sequences.insert(b, Sequence::new(b, "Tall", tall));
        (doc, a, b)
    }

    #[test]
    fn the_shown_sequence_is_the_chosen_one_while_the_document_has_it() {
        let (mut doc, a, b) = two_sequences();
        // None chosen: the first one, as before there were tabs.
        assert_eq!(active_sequence(&doc, None), Some(a));
        assert_eq!(active_sequence(&doc, Some(b)), Some(b));
        assert_eq!(timing_of(&doc, None).rate, FrameRate::FPS_30);
        assert_eq!(timing_of(&doc, Some(b)).rate, FrameRate::FPS_24);
        // The chosen one was deleted (or belongs to the project open before): the first one.
        doc.sequences.remove(&b);
        assert_eq!(active_sequence(&doc, Some(b)), Some(a));
        assert_eq!(active_sequence(&Project::new("Empty"), Some(b)), None);
    }

    #[test]
    fn choosing_another_sequence_moves_the_generation_once() {
        let shown = Shown::default();
        let b = SequenceId::from_u128(2);
        let before = shown.generation();
        assert!(shown.set(Some(b)));
        assert_eq!(shown.get(), Some(b));
        assert_eq!(shown.generation(), before + 1);
        // The same choice again is no change: nothing is re-indexed.
        assert!(!shown.set(Some(b)));
        assert_eq!(shown.generation(), before + 1);
        assert!(shown.set(None));
        assert_eq!(shown.get(), None);
    }
}
