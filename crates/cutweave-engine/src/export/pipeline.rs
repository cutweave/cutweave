// SPDX-License-Identifier: GPL-3.0-or-later
//! The export pipeline (WP-1E.03; arch §7, §8, §9): render every output frame of an
//! [`ExportPlan`], mix the range down, and encode both into the output file.
//!
//! ```text
//! decode thread:  for frame i: evaluate(snapshot, t_i) → render graph (decodes its pictures)
//!                 ──▶ bounded queue (PIPELINE_DEPTH frames)
//! render thread:  GPU (lock) → RGBA8 readback ──▶ bounded queue (PIPELINE_DEPTH frames)
//! job thread:     frame i ──▶ encoder.push_video(pts = i / fps)
//!                 mixdown samples up to the end of frame i ──▶ encoder.push_audio
//!                 … encoder.finish() (flush, faststart) → the file appears
//! ```
//!
//! - **Pictures** are rendered exactly like `render.frame` at full quality: the same
//!   [`evaluate`] → [`Quality::EXPORT`] → [`build`] for an sRGB RGBA8 target → the backend's
//!   `rasterize`, with the backend's graph options. On the same adapter the frame handed to the
//!   encoder is bit-identical to `render.frame` at that time (the "preview matches export"
//!   guarantee). The [`SharedBackend`] lock is the GPU budget shared with preview and agent
//!   frames: it is held for one frame at a time. The preview comes first (WP-2G.03a): before
//!   each frame the render thread asks the services' [`ExportPacer`], which in the full engine
//!   waits [`EXPORT_YIELD`] while the preview is serving pictures, so an export never takes the
//!   GPU from playback or scrubbing (it slows down instead).
//! - **Decode-ahead.** Decoding and GPU rendering run on threads of their own, each up to
//!   [`PIPELINE_DEPTH`] frames ahead of the next stage, so an export runs at the speed of its
//!   slowest stage rather than their sum; clips decode sequentially
//!   ([`DecoderFrameSource`](super::DecoderFrameSource)).
//! - **Sound** is the offline mixdown ([`mixdown_with`], the real-time mixer's lane and bus code:
//!   track gain, mute and solo, the master's true-peak limiter at −1 dBTP unless
//!   `advanced.audio.limiter` is false; WP-2E.02) of the exported range at
//!   [`EXPORT_SAMPLE_RATE`] stereo, gapless from sample 0, pushed in step with the pictures (up
//!   to the end of each frame).
//! - **Timestamps.** Frame `i` shows sequence time `start + i / fps` and gets pts `i / fps` in
//!   the file (output time from 0); flicks become codec time bases only inside the encoder.
//! - **Encoder** (WP-1E.02): the plan's `hw` becomes the encode spec's [`HwEncode`] (`auto`:
//!   the first hardware H.264 encoder that opens, else x264; `off`: x264; `force`: that encoder
//!   or fail), and its quality one [`RateControl::Crf`] value that `cutweave-media` maps onto
//!   each encoder's constant-quality scale ([`rate_control`]). The whole export runs inside
//!   [`encode_with_fallback`]: when a hardware encoder fails mid-stream under `auto`, its
//!   partial file is removed and the export **restarts from frame 0 in software** (fresh
//!   decoders, mixdown and progress). The job's closing message names the encoder used.
//! - **Cancellation** is polled per frame by both threads and, through the encoder's
//!   [`CancelCheck`], on every push, muxed packet and 32 KiB written (so `finish` stops too).
//!   A cancelled or failed export removes its partial file and leaves an existing file alone;
//!   a cancel is never retried.
//! - **Failures** carry a machine code beside their message (ADR-0038; the job's `error_code`):
//!   `output_exists` (the file appeared while the export waited and it may not replace it),
//!   `media_offline` (a file its range plays is gone and it does not allow that),
//!   `render_failed` (a frame could not be evaluated, compiled or drawn), `disk_full` (the drive
//!   filled up while the file was written), `output_unwritable` (the file could not be created,
//!   written or moved into place), `encoder_failed` (any other encoder error) and `failed` for
//!   the rest (the mixdown, a thread that could not start). The queue's runner adds
//!   `engine_unavailable`.
//! - **Progress** ([`JobProgress`]): the done fraction (the encoded length over the range),
//!   frames handed to the encoder, speed, time left and bytes written, reported when the
//!   fraction moved by 1 % or [`PROGRESS_INTERVAL`] passed (4 Hz for the queue panel).
//! - **Determinism.** Output depends only on the snapshot, the plan, the adapter and the
//!   encoder settings; in software (`hw: "off"`) with one encoder thread
//!   ([`ExportServices::with_encoder_threads`]) two exports of the same snapshot decode to
//!   identical frames. The only clock here measures the speed shown in progress messages.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, PoisonError};
use std::time::{Duration as StdDuration, Instant};

use cutweave_audio::{
    BusGraph, LimiterConfig, MasterParams, Mixdown, analyze_levels, mixdown_with, to_db,
};
use cutweave_jobs::{CancelToken, JobError, JobProgress, error_code};
use cutweave_media::{
    AudioChunk, AudioEncodeSpec, CancelCheck, EncodeSpec, EncodeSummary, Encoder, HwEncode,
    MediaBackend, MediaError, PixelFormat, Plane, ProgressSink, RateControl, SpeedPreset,
    VideoAdvanced, VideoEncodeSpec, VideoFrame, encode_with_fallback,
};
use cutweave_model::{ColorTags, Project, Rounding, SampleRate, SequenceId, Time};
use cutweave_model::{MAX_MASTER_GAIN_DB, MIN_MASTER_GAIN_DB};
use cutweave_ops::audio::plan_gain;
use cutweave_ops::export::offline::{describe as describe_offline, offline_media};
use cutweave_ops::export::presets::{AudioCodec, PlanRate, VideoCodec};
use cutweave_ops::export::{ExportHw, ExportPlan, ExportQuality};
use cutweave_render::graph::{GraphOptions, RenderGraph, build};
use cutweave_render::query::SharedBackend;
use cutweave_render::{
    FrameSource, Image, Quality, SceneDescription, Target, evaluate, evaluate_audio,
};

use super::sources::ExportSources;

/// Frames rendered ahead of the encoder.
pub const PIPELINE_DEPTH: usize = 3;
/// The sample rate of exported audio (AAC, stereo).
pub const EXPORT_SAMPLE_RATE: SampleRate = SampleRate::HZ_48_000;
/// Channels of exported audio.
pub const EXPORT_CHANNELS: u16 = 2;
/// Longest time between two progress reports while frames are pushed.
pub const PROGRESS_INTERVAL: StdDuration = StdDuration::from_millis(250);
/// How long the export waits before a frame while the preview is busy (the full engine's
/// [`ExportPacer`]): at most about 50 exported frames a second during playback or scrubbing.
pub const EXPORT_YIELD: StdDuration = StdDuration::from_millis(20);

/// Paces an export's GPU work behind the preview (arch §7: preview above export).
pub trait ExportPacer: Send + Sync {
    /// Called by the render thread before each frame it renders; may wait to leave the GPU to
    /// the preview, returning early once `cancel` is cancelled.
    fn before_frame(&self, cancel: &CancelToken);
}

/// The rate control of each quality: one value on the x264 CRF scale (`high` is the encoder
/// default, 20). `cutweave-media` maps it onto every encoder's own constant-quality mode with
/// offsets measured to give x264's PSNR at the same CRF (NVENC `cq = c + 6`, AMF
/// `qp = c + 1`, …; docs/reference/export-quality.md), so a quality looks the same whichever
/// encoder `hw` picks.
#[must_use]
pub const fn rate_control(quality: ExportQuality) -> RateControl {
    RateControl::Crf(match quality {
        ExportQuality::Low => 28,
        ExportQuality::Medium => 23,
        ExportQuality::High => RateControl::DEFAULT_CRF,
    })
}

/// The encoder policy of an export's `hw`.
#[must_use]
pub fn hw_encode(hw: &ExportHw) -> HwEncode {
    match hw {
        ExportHw::Auto => HwEncode::Auto,
        ExportHw::Off => HwEncode::Off,
        ExportHw::Force(name) => HwEncode::Force(name.clone()),
    }
}

/// Sees every frame the pipeline hands to the encoder: its index, its sequence time and its
/// pixels (tests compare them with `render.frame`). After a hardware failure the frames come
/// again from index 0.
pub type FrameTap = Arc<dyn Fn(u32, Time, &Image) + Send + Sync>;

/// What exports render, decode and encode with: the media, render and audio subsystems'
/// share of the export (WP-1I.05 provides it through
/// [`Subsystems::export_services`](crate::Subsystems::export_services)).
#[derive(Clone)]
pub struct ExportServices {
    /// Opens the output encoder (H.264 + AAC in MP4).
    pub encoder: Arc<dyn MediaBackend>,
    /// Clip pictures and sound.
    pub sources: Arc<dyn ExportSources>,
    /// The renderer shared with `render.frame` and preview; its lock is the GPU budget.
    pub renderer: SharedBackend,
    /// Encoder threads (0: the encoder decides). One thread makes x264 output identical run to
    /// run (the determinism test).
    pub encoder_threads: u16,
    /// Encoder speed against compression (default `medium`; hardware encoders map it to their
    /// own presets).
    pub speed: SpeedPreset,
    /// Sees every frame before it is encoded (tests).
    pub frame_tap: Option<FrameTap>,
    /// Waits before each frame while the preview needs the GPU (WP-2G.03a).
    pub pacer: Option<Arc<dyn ExportPacer>>,
}

impl std::fmt::Debug for ExportServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportServices")
            .field("encoder_threads", &self.encoder_threads)
            .field("speed", &self.speed)
            .field("frame_tap", &self.frame_tap.is_some())
            .field("pacer", &self.pacer.is_some())
            .finish_non_exhaustive()
    }
}

impl ExportServices {
    /// Services with automatic encoder threads, the `medium` preset and no tap.
    #[must_use]
    pub fn new(
        encoder: Arc<dyn MediaBackend>,
        sources: Arc<dyn ExportSources>,
        renderer: SharedBackend,
    ) -> ExportServices {
        ExportServices {
            encoder,
            sources,
            renderer,
            encoder_threads: 0,
            speed: SpeedPreset::default(),
            frame_tap: None,
            pacer: None,
        }
    }

    /// The same services with `threads` encoder threads.
    #[must_use]
    pub fn with_encoder_threads(mut self, threads: u16) -> ExportServices {
        self.encoder_threads = threads;
        self
    }

    /// The same services with another encoder speed.
    #[must_use]
    pub fn with_speed(mut self, speed: SpeedPreset) -> ExportServices {
        self.speed = speed;
        self
    }

    /// The same services, showing every frame to `tap` before it is encoded.
    #[must_use]
    pub fn with_frame_tap(mut self, tap: FrameTap) -> ExportServices {
        self.frame_tap = Some(tap);
        self
    }

    /// The same services, pacing their GPU work with `pacer`.
    #[must_use]
    pub fn with_pacer(mut self, pacer: Arc<dyn ExportPacer>) -> ExportServices {
        self.pacer = Some(pacer);
        self
    }
}

/// Why an export stopped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    /// It was cancelled; the partial file is gone.
    #[error("cancelled")]
    Cancelled,
    /// It failed; the partial file is gone.
    #[error("{message}")]
    Failed {
        /// What kind of failure, for programs (one of [`cutweave_jobs::error_code`]).
        code: &'static str,
        /// Why, for people.
        message: String,
    },
}

impl ExportError {
    /// The machine code of a failure (`None` for a cancel).
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            ExportError::Cancelled => None,
            ExportError::Failed { code, .. } => Some(code),
        }
    }
}

impl From<ExportError> for JobError {
    fn from(e: ExportError) -> JobError {
        match e {
            ExportError::Cancelled => JobError::Cancelled,
            ExportError::Failed { code, message } => JobError::coded(code, message),
        }
    }
}

/// A failure with the general code.
fn failed(msg: impl Into<String>) -> ExportError {
    coded(error_code::FAILED, msg)
}

/// A failure with its machine code.
fn coded(code: &'static str, msg: impl Into<String>) -> ExportError {
    ExportError::Failed {
        code,
        message: msg.into(),
    }
}

/// A frame that could not be evaluated, compiled or drawn.
fn render_failed(msg: impl Into<String>) -> ExportError {
    coded(error_code::RENDER_FAILED, msg)
}

/// The encoder did not do its part.
fn encoder_failed(msg: impl Into<String>) -> ExportError {
    coded(error_code::ENCODER_FAILED, msg)
}

/// The code of an encoder error: a full drive, a file that cannot be written, or the encoder
/// itself.
fn encoder_code(e: &MediaError) -> &'static str {
    match e {
        MediaError::DiskFull { .. } => error_code::DISK_FULL,
        MediaError::Io { .. } | MediaError::InvalidPath { .. } | MediaError::NotFound { .. } => {
            error_code::OUTPUT_UNWRITABLE
        }
        _ => error_code::ENCODER_FAILED,
    }
}

/// Why one encoding attempt stopped: an encoder error (which [`encode_with_fallback`] may
/// answer by retrying in software) or a failure of the pipeline itself.
enum Stop {
    Media(MediaError),
    Export(ExportError),
}

impl From<ExportError> for Stop {
    fn from(e: ExportError) -> Stop {
        Stop::Export(e)
    }
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSummary {
    /// What the encoder wrote.
    pub encoded: EncodeSummary,
    /// The video encoder that wrote the file (`h264_nvenc`, `libx264`, …), when the backend
    /// names it.
    pub video_encoder: Option<String>,
    /// The hardware encoder that failed during the export, after which it was encoded again
    /// in software.
    pub failed_encoder: Option<String>,
    /// Frames on which some layer's media was offline (drawn as the "media offline" slate) or
    /// could not be read (drawn without it).
    pub frames_missing_media: u32,
    /// Audio clips whose source failed (silent in the mix).
    pub audio_source_errors: u64,
    /// What `advanced.audio.normalize` did (ADR-0047); `None` when the export asked for no
    /// target.
    pub normalized: Option<Normalized>,
}

/// The gain an export applied to bring its programme to a loudness target (ADR-0047): always
/// reported, never silent.
#[derive(Clone, Debug, PartialEq)]
pub struct Normalized {
    /// The loudness asked for, in LUFS.
    pub target_lufs: f64,
    /// The programme's integrated loudness before the gain (with the sequence's own master gain),
    /// in LUFS; `None` when it is silent (nothing was changed).
    pub measured_lufs: Option<f64>,
    /// The gain added to the master, in dB (0 when silent).
    pub gain_db: f64,
    /// The gain asked for more than the true-peak ceiling or the master's range allows, so the
    /// programme ends below the target.
    pub limited: bool,
}

impl Normalized {
    fn describe(&self) -> String {
        match self.measured_lufs {
            None => format!(
                "asked for {} LUFS but the programme is silent, so the gain was left alone",
                self.target_lufs
            ),
            Some(measured) if self.limited => format!(
                "limited: asked for {} LUFS; measured {measured:.1} LUFS and added {:+.2} dB, \
                 the most the true-peak ceiling and the master's range allow, so the programme \
                 stays below the target",
                self.target_lufs, self.gain_db
            ),
            Some(measured) => format!(
                "normalized to {} LUFS: measured {measured:.1} LUFS and added {:+.2} dB",
                self.target_lufs, self.gain_db
            ),
        }
    }
}

impl ExportSummary {
    /// The job's closing status line.
    #[must_use]
    pub fn message(&self) -> String {
        let mut msg = format!(
            "exported {} frames ({:.2} s)",
            self.encoded.video_frames,
            self.encoded.duration.as_secs_f64()
        );
        if let Some(encoder) = &self.video_encoder {
            let _ = write!(msg, " with {encoder}");
        }
        if let Some(broken) = &self.failed_encoder {
            let _ = write!(
                msg,
                " ({broken} failed during the export, so it was encoded again in software)"
            );
        }
        if self.frames_missing_media > 0 {
            let _ = write!(
                msg,
                "; {} frames have offline or unreadable media (offline clips show the \"media \
                 offline\" slate)",
                self.frames_missing_media
            );
        }
        if let Some(normalized) = &self.normalized {
            let _ = write!(msg, "; {}", normalized.describe());
        }
        if self.audio_source_errors > 0 {
            let _ = write!(
                msg,
                "; {} audio clips could not be read and are silent",
                self.audio_source_errors
            );
        }
        msg
    }
}

/// The first half of rendering a frame, the part that decodes: the scene of `seq` at `t` at
/// export quality and its render graph for an sRGB RGBA8 target of `size` (frames resolved
/// through `source`).
pub fn prepare_frame(
    doc: &Project,
    seq: SequenceId,
    t: Time,
    size: (u32, u32),
    source: &dyn FrameSource,
    options: &GraphOptions,
) -> Result<(SceneDescription, RenderGraph), ExportError> {
    let mut scene =
        evaluate(doc, seq, t).map_err(|e| render_failed(format!("cannot evaluate {t}: {e}")))?;
    Quality::EXPORT.apply(&mut scene);
    let graph = build(&scene, Target::rgba8(size.0, size.1), source, options)
        .map_err(|e| render_failed(format!("cannot compile the frame at {t}: {e}")))?;
    Ok((scene, graph))
}

/// The second half: runs a prepared graph on the shared renderer (holding its lock for this
/// frame only) and reads the pixels back: `(pixels, layers whose media was unavailable)`.
pub fn rasterize_frame(
    backend: &SharedBackend,
    scene: &SceneDescription,
    graph: &RenderGraph,
) -> Result<(Image, usize), ExportError> {
    let t = scene.time;
    let size = graph.target.size();
    let image = backend
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .rasterize(scene, graph)
        .map_err(|e| render_failed(format!("rendering the frame at {t} failed: {e}")))?;
    if (image.width, image.height) != size || !image.is_valid() {
        return Err(render_failed(format!(
            "the renderer returned a {}x{} image for a {}x{} export",
            image.width, image.height, size.0, size.1
        )));
    }
    Ok((image, graph.missing.len()))
}

/// Renders the frame of `seq` at `t` as `render.frame` does at full quality
/// ([`prepare_frame`], then [`rasterize_frame`]).
pub fn render_frame(
    doc: &Project,
    seq: SequenceId,
    t: Time,
    size: (u32, u32),
    backend: &SharedBackend,
    source: &dyn FrameSource,
    options: &GraphOptions,
) -> Result<(Image, usize), ExportError> {
    let (scene, graph) = prepare_frame(doc, seq, t, size, source, options)?;
    rasterize_frame(backend, &scene, &graph)
}

/// A frame whose source pictures are decoded, on its way to the GPU.
struct Prepared {
    index: u32,
    scene: SceneDescription,
    graph: RenderGraph,
}

/// One rendered frame on its way to the encoder.
struct Picture {
    index: u32,
    time: Time,
    image: Image,
    missing: usize,
}

/// What the decode and render threads work with.
struct RenderInputs<'a> {
    plan: &'a ExportPlan,
    backend: &'a SharedBackend,
    source: &'a (dyn FrameSource + Send + Sync),
    options: GraphOptions,
    cancel: &'a CancelToken,
    pacer: Option<&'a dyn ExportPacer>,
}

impl RenderInputs<'_> {
    /// The decode thread: evaluates and compiles every frame in order (which decodes its
    /// source pictures) into `out`, until done, cancelled, failed or the GPU side hangs up.
    fn prepare_all(&self, out: &SyncSender<Result<Prepared, ExportError>>) {
        let plan = self.plan;
        for index in 0..plan.frames {
            if self.cancel.is_cancelled() {
                return;
            }
            let prepared = plan
                .time_of(index)
                .map_err(|e| failed(e.message()))
                .and_then(|time| {
                    prepare_frame(
                        &plan.snapshot.doc,
                        plan.sequence,
                        time,
                        (plan.width, plan.height),
                        self.source,
                        &self.options,
                    )
                })
                .map(|(scene, graph)| Prepared {
                    index,
                    scene,
                    graph,
                });
            let stop = prepared.is_err();
            if out.send(prepared).is_err() || stop {
                return;
            }
        }
    }

    /// The render thread: runs each prepared frame on the GPU and passes its pixels on to
    /// `out`, until the decode side ends, the export is cancelled or the encoder hangs up.
    fn rasterize_all(
        &self,
        input: &Receiver<Result<Prepared, ExportError>>,
        out: &SyncSender<Result<Picture, ExportError>>,
    ) {
        while let Ok(prepared) = input.recv() {
            if self.cancel.is_cancelled() {
                return;
            }
            if let Some(pacer) = self.pacer {
                pacer.before_frame(self.cancel);
                if self.cancel.is_cancelled() {
                    return;
                }
            }
            let picture = prepared.and_then(|p| {
                rasterize_frame(self.backend, &p.scene, &p.graph).map(|(image, missing)| Picture {
                    index: p.index,
                    time: p.scene.time,
                    image,
                    missing,
                })
            });
            let stop = picture.is_err();
            if out.send(picture).is_err() || stop {
                return;
            }
        }
    }
}

/// The buses of an export: the sequence's track buses and master (`Sequence.mix`, ADR-0034),
/// with `limiter` (`advanced.audio.limiter`) switching the master limiter for this export only.
fn export_buses(
    doc: &Project,
    sequence: SequenceId,
    segments: &[cutweave_render::AudioSegment],
    limiter: Option<bool>,
) -> BusGraph {
    let mut buses = doc
        .sequences
        .get(&sequence)
        .map_or_else(|| BusGraph::from_segments(segments), BusGraph::of_sequence);
    if let Some(on) = limiter {
        buses.set_master(MasterParams {
            limiter: Some(on),
            ..buses.master()
        });
    }
    buses
}

/// Feeds the mixdown to the encoder in step with the pictures.
struct AudioFeed {
    mix: Mixdown,
    /// The rate of the mix and of the file (48 kHz unless `advanced.audio` says otherwise).
    rate: SampleRate,
    /// Channels of the file: the stereo mix is averaged down to one.
    channels: u16,
    /// The current mixdown chunk (interleaved stereo) and how many of its frames were pushed.
    chunk: Vec<f32>,
    head: usize,
    /// Samples pushed so far (output sample index).
    pushed: i64,
    /// What `advanced.audio.normalize` did, when it was asked for.
    normalized: Option<Normalized>,
}

/// Measures the programme the export is about to mix and adds one gain to the master so its
/// integrated loudness meets `target` (ADR-0047). The measurement is the mix as it will be heard
/// (tracks, pan, the sequence's own master gain) before the limiter, over the export's range; the
/// gain is held to what keeps the true peak under the master's ceiling and inside the master's
/// range (`limited`). A silent programme is left alone.
fn normalize_master(
    services: &ExportServices,
    doc: &Project,
    segments: &[cutweave_render::AudioSegment],
    buses: &mut BusGraph,
    range: std::ops::Range<Time>,
    rate: SampleRate,
    target: f64,
) -> Result<Normalized, ExportError> {
    let mut probe = buses.clone();
    probe.set_master(MasterParams {
        limiter: Some(false),
        ..probe.master()
    });
    let report = analyze_levels(
        &services.sources.audio(doc),
        segments,
        &probe,
        range,
        rate,
        LimiterConfig::default(),
    )
    .map_err(|e| failed(format!("cannot measure the loudness to normalize: {e}")))?;
    let levels = report.master;
    if !levels.integrated.is_finite() {
        return Ok(Normalized {
            target_lufs: target,
            measured_lufs: None,
            gain_db: 0.0,
            limited: false,
        });
    }
    let master = buses.master();
    let current = if master.gain_db.is_nan() {
        0.0
    } else {
        master.gain_db
    };
    let peak = to_db(f64::from(levels.true_peak[0].max(levels.true_peak[1])));
    let ceiling = master.ceiling_dbtp.unwrap_or(-1.0);
    let plan = plan_gain(
        levels.integrated,
        peak.is_finite().then_some(peak),
        target,
        ceiling,
        (MIN_MASTER_GAIN_DB - current, MAX_MASTER_GAIN_DB - current),
    );
    buses.set_master(MasterParams {
        gain_db: current + plan.gain_db,
        ..master
    });
    Ok(Normalized {
        target_lufs: target,
        measured_lufs: Some(levels.integrated),
        gain_db: plan.gain_db,
        limited: plan.limited,
    })
}

impl AudioFeed {
    /// The mixdown of `plan`'s range: exactly the pictures' length from the range start.
    fn new(plan: &ExportPlan, services: &ExportServices) -> Result<AudioFeed, ExportError> {
        let doc = &plan.snapshot.doc;
        let rate = audio_rate(plan)?;
        let end = plan
            .start
            .checked_add(plan.duration)
            .map_err(|e| failed(format!("the export range: {e}")))?;
        // The audible tracks only (nothing to decode for a muted track), with their buses and
        // the sequence's master (`Sequence.mix`, ADR-0034); `advanced.audio.limiter` switches
        // the limiter for this export only.
        let segments = evaluate_audio(doc, plan.sequence, plan.start, end)
            .map_err(|e| failed(format!("cannot evaluate the audio: {e}")))?;
        let mut buses = export_buses(
            doc,
            plan.sequence,
            &segments,
            plan.output.advanced.audio_limiter,
        );
        let normalized = plan
            .output
            .advanced
            .audio_normalize_centilufs
            .map(|centi| {
                normalize_master(
                    services,
                    doc,
                    &segments,
                    &mut buses,
                    plan.start..end,
                    rate,
                    f64::from(centi) / 100.0,
                )
            })
            .transpose()?;
        let mix = mixdown_with(
            &services.sources.audio(doc),
            &segments,
            &buses,
            plan.start..end,
            rate,
            LimiterConfig::default(),
        )
        .map_err(|e| failed(format!("cannot mix the audio down: {e}")))?;
        Ok(AudioFeed {
            mix,
            rate,
            channels: audio_channels(plan),
            chunk: Vec::new(),
            head: 0,
            pushed: 0,
            normalized,
        })
    }

    /// Pushes samples until `target` (exclusive) or the end of the mix.
    fn push_until(&mut self, target: i64, encoder: &mut dyn Encoder) -> Result<(), Stop> {
        // The mix is interleaved stereo; the file may take one channel.
        let channels = usize::from(EXPORT_CHANNELS);
        let out_channels = usize::from(self.channels);
        while self.pushed < target {
            let left = self.chunk.len() / channels - self.head;
            if left == 0 {
                let Some(next) = self.mix.next() else {
                    return Ok(());
                };
                self.chunk = next.samples;
                self.head = 0;
                continue;
            }
            let take = usize::try_from(target - self.pushed).map_or(left, |n| n.min(left));
            let span = &self.chunk[self.head * channels..(self.head + take) * channels];
            let mut planes = vec![Vec::with_capacity(take); out_channels];
            for frame in span.chunks_exact(channels) {
                if out_channels == 1 {
                    // The mix is stereo: the average of its two channels.
                    planes[0].push(frame.iter().sum::<f32>() * 0.5);
                } else {
                    for (plane, &s) in planes.iter_mut().zip(frame) {
                        plane.push(s);
                    }
                }
            }
            let pts = self
                .rate
                .samples_to_time(self.pushed)
                .map_err(|e| failed(format!("audio position: {e}")))?;
            encoder
                .push_audio(&AudioChunk {
                    pts,
                    rate: self.rate,
                    channels: self.channels,
                    planes,
                })
                .map_err(Stop::Media)?;
            self.head += take;
            self.pushed += i64::try_from(take).unwrap_or(i64::MAX);
        }
        Ok(())
    }
}

/// The sample rate of `plan`'s audio (48 kHz unless `advanced.audio.sample_rate` says otherwise).
fn audio_rate(plan: &ExportPlan) -> Result<SampleRate, ExportError> {
    match plan.output.advanced.audio_sample_rate {
        None => Ok(EXPORT_SAMPLE_RATE),
        Some(hz) => SampleRate::new(hz).map_err(|e| failed(format!("audio sample rate {hz}: {e}"))),
    }
}

/// The channels of `plan`'s audio (stereo unless `advanced.audio.channels` says mono).
fn audio_channels(plan: &ExportPlan) -> u16 {
    match plan.output.advanced.audio_channels {
        Some(1) => 1,
        _ => EXPORT_CHANNELS,
    }
}

/// The video codec-id name of an export (`hevc`).
#[must_use]
pub fn video_codec_id(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "h264",
        VideoCodec::Hevc => "hevc",
        VideoCodec::Av1 => "av1",
        VideoCodec::Prores => "prores",
        VideoCodec::Gif => "gif",
    }
}

/// The audio encoder name of an export: AAC, or PCM (24-bit unless `pcm_bits` is 16) for MOV.
#[must_use]
pub fn audio_codec_name(codec: AudioCodec, pcm_bits: Option<u8>) -> &'static str {
    match codec {
        AudioCodec::Pcm if pcm_bits == Some(16) => "pcm_s16le",
        AudioCodec::Pcm => "pcm_s24le",
        AudioCodec::Mp3 => "mp3",
        AudioCodec::Flac => "flac",
        AudioCodec::Opus => "opus",
        AudioCodec::Aac => "aac",
    }
}

/// The encode spec of `plan`: the plan's codec (H.264 unless a preset says otherwise: HEVC, AV1,
/// ProRes) from RGBA8 frames + AAC (or PCM in MOV) with the plan's encoder policy and quality,
/// cancelled by `cancel`, reporting the encoded length into `written` (flicks) and the file size
/// into `bytes`.
fn encode_spec(
    plan: &ExportPlan,
    services: &ExportServices,
    cancel: &CancelToken,
    written: &Arc<AtomicI64>,
    bytes: &Arc<AtomicU64>,
) -> EncodeSpec {
    let out = &plan.output;
    let mut video =
        VideoEncodeSpec::h264(plan.width, plan.height, plan.frame_rate, PixelFormat::Rgba8)
            .with_codec(video_codec_id(out.video_codec));
    video.bit_depth = out.bit_depth;
    video.profile.clone_from(&out.profile);
    video.alpha = out.alpha;
    video.rate_control = match plan.rate {
        // A preset's own rate control; an override's quality leaves `rate` empty.
        Some(PlanRate::Crf(crf)) => RateControl::Crf(crf.min(RateControl::MAX_CRF)),
        Some(PlanRate::BitrateKbps(kbps)) => RateControl::Bitrate(kbps.saturating_mul(1000)),
        Some(PlanRate::Cbr(kbps)) => RateControl::Cbr(kbps.saturating_mul(1000)),
        None => rate_control(plan.quality),
    };
    // The advanced settings (WP-2G.05). A preset's own `video.preset` is not applied: only an
    // explicit `advanced.video.preset`, so presets without `advanced` export as they always did.
    let adv = &out.advanced;
    video.preset = adv
        .preset
        .as_deref()
        .and_then(SpeedPreset::from_name)
        .unwrap_or(services.speed);
    video.threads = adv.threads.unwrap_or(services.encoder_threads);
    if let Some(tags) = &adv.color {
        video.color = tags.clone();
    }
    video.advanced = VideoAdvanced {
        max_bitrate: adv.max_bitrate_kbps.map(|k| k.saturating_mul(1000)),
        buffer_size: adv.buffer_kbit.map(|k| k.saturating_mul(1000)),
        keyint: adv.keyint,
        keyint_min: adv.keyint_min,
        bframes: adv.bframes,
        closed_gop: adv.closed_gop,
        scenecut: adv.scenecut,
        tune: adv.tune.clone(),
        level: adv.level.clone(),
        tag_only: adv.tag_only,
    };
    // The plan was checked, so the rate is one the encoder takes; a missing one is the default.
    let rate = audio_rate(plan).unwrap_or(EXPORT_SAMPLE_RATE);
    let mut audio = AudioEncodeSpec::aac(rate, audio_channels(plan));
    audio_codec_name(out.audio_codec, adv.pcm_bits).clone_into(&mut audio.codec);
    if let Some(kbps) = out.audio_bitrate_kbps.filter(|k| *k > 0) {
        audio.bitrate = kbps.saturating_mul(1000);
    } else if out.audio_codec == AudioCodec::Opus {
        audio.bitrate = 128_000;
    }
    let token = cancel.clone();
    let sink = Arc::clone(written);
    let size = Arc::clone(bytes);
    let mut spec = EncodeSpec::new(&plan.path)
        .with_hw(hw_encode(&plan.hw))
        .with_video(video)
        .with_audio(audio)
        .with_cancel(CancelCheck::new(move || token.is_cancelled()))
        .with_progress(ProgressSink::new(move |p| {
            sink.store(p.encoded.flicks(), Ordering::Relaxed);
            size.store(p.bytes, Ordering::Relaxed);
        }));
    spec.container = Some(out.extension().to_owned());
    spec
}

/// `m:ss` for status lines.
fn clock(secs: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Receives an export's progress (see the module docs).
pub type ProgressReport<'a> = &'a dyn Fn(JobProgress);

/// The progress of one attempt while frames are pushed.
struct Progress<'a> {
    report: ProgressReport<'a>,
    started: Instant,
    total: u32,
    duration: f64,
    written: Arc<AtomicI64>,
    bytes: Arc<AtomicU64>,
    last: f64,
    last_at: Instant,
    /// Appended to every status line (the retry after a hardware failure).
    note: String,
}

impl Progress<'_> {
    /// A report of `fraction` with `message` after `frame` frames.
    fn send(&self, fraction: f64, message: String, frame: u32, speed: Option<(f64, f64)>) {
        let (fps, eta) = speed.unzip();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let eta_ms = eta.map(|secs: f64| (secs.max(0.0) * 1000.0).round() as u64);
        (self.report)(JobProgress {
            fraction,
            message: Some(message),
            frame: Some(u64::from(frame)),
            frames: Some(u64::from(self.total)),
            fps,
            eta_ms,
            bytes: Some(self.bytes.load(Ordering::Relaxed)),
        });
    }

    /// Reports after frame `pushed` when the encoded fraction moved by at least 1 % or
    /// [`PROGRESS_INTERVAL`] passed.
    #[allow(clippy::cast_precision_loss)]
    fn frame(&mut self, pushed: u32) {
        let done = self.written.load(Ordering::Relaxed) as f64 / self.duration;
        let fraction = done.clamp(0.0, 0.99);
        if fraction - self.last < 0.01
            && pushed != self.total
            && self.last_at.elapsed() < PROGRESS_INTERVAL
        {
            return;
        }
        self.last = fraction;
        self.last_at = Instant::now();
        let elapsed = self.started.elapsed().as_secs_f64();
        let fps = if elapsed > 0.0 {
            f64::from(pushed) / elapsed
        } else {
            0.0
        };
        let eta = if fps > 0.0 {
            f64::from(self.total - pushed) / fps
        } else {
            0.0
        };
        let msg = format!(
            "frame {pushed} of {}, {fps:.1} fps, about {} left{}",
            self.total,
            clock(eta),
            self.note
        );
        self.send(fraction, msg, pushed, Some((fps, eta)));
    }
}

/// The encoder side of one attempt.
struct EncodeSide<'a> {
    plan: &'a ExportPlan,
    services: &'a ExportServices,
    cancel: &'a CancelToken,
    audio: AudioFeed,
    progress: Progress<'a>,
}

impl EncodeSide<'_> {
    /// Takes the pictures in order and pushes each with the sound up to its end. Returns the
    /// number of frames drawn with unavailable media.
    fn run(
        &mut self,
        pictures: &Receiver<Result<Picture, ExportError>>,
        sink: &mut dyn Encoder,
    ) -> Result<u32, Stop> {
        let plan = self.plan;
        let at = |i: i64| {
            plan.frame_rate
                .frame_to_time(i)
                .map_err(|e| failed(format!("frame {i}: {e}")))
        };
        let mut missing = 0u32;
        for expected in 0..plan.frames {
            let Ok(picture) = pictures.recv() else {
                return Err(Stop::Export(if self.cancel.is_cancelled() {
                    ExportError::Cancelled
                } else {
                    render_failed("the render thread stopped")
                }));
            };
            let picture = picture?;
            if picture.index != expected {
                return Err(render_failed("frames arrived out of order").into());
            }
            if self.cancel.is_cancelled() {
                return Err(ExportError::Cancelled.into());
            }
            if let Some(tap) = &self.services.frame_tap {
                tap(picture.index, picture.time, &picture.image);
            }
            if picture.missing > 0 {
                missing += 1;
            }
            let Image {
                width,
                height,
                data,
            } = picture.image;
            sink.push_video(&VideoFrame {
                pts: at(i64::from(expected))?,
                width,
                height,
                format: PixelFormat::Rgba8,
                planes: vec![Plane {
                    data,
                    stride: width * 4,
                }],
                color: ColorTags::default(),
                // Rendered, not decoded: nothing here can be damaged.
                damaged: false,
            })
            .map_err(Stop::Media)?;
            let frame_end = at(i64::from(expected) + 1)?;
            self.audio.push_until(
                self.audio
                    .rate
                    .time_to_samples(frame_end, Rounding::Nearest),
                sink,
            )?;
            self.progress.frame(expected + 1);
        }
        Ok(missing)
    }
}

/// What one attempt pushed.
struct Pushed {
    missing: u32,
    audio_source_errors: u64,
    normalized: Option<Normalized>,
}

/// One complete pass: renders and mixes everything from frame 0 into `sink` (fresh decoders,
/// mixdown and progress), up to `finish`, which the caller does.
fn push_everything(
    plan: &ExportPlan,
    services: &ExportServices,
    cancel: &CancelToken,
    report: ProgressReport<'_>,
    (written, bytes): (&Arc<AtomicI64>, &Arc<AtomicU64>),
    note: &str,
    sink: &mut dyn Encoder,
) -> Result<Pushed, Stop> {
    written.store(0, Ordering::Relaxed);
    bytes.store(0, Ordering::Relaxed);
    let source = services.sources.video(&plan.snapshot.doc);
    let inputs = RenderInputs {
        plan,
        backend: &services.renderer,
        source: &*source,
        options: services
            .renderer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .graph_options(),
        cancel,
        pacer: services.pacer.as_deref(),
    };
    #[allow(clippy::cast_precision_loss)]
    let mut side = EncodeSide {
        plan,
        services,
        cancel,
        audio: AudioFeed::new(plan, services)?,
        progress: Progress {
            report,
            started: Instant::now(),
            total: plan.frames,
            duration: (plan.duration.flicks() as f64).max(1.0),
            written: Arc::clone(written),
            bytes: Arc::clone(bytes),
            last: -1.0,
            last_at: Instant::now(),
            note: note.to_owned(),
        },
    };
    side.progress
        .send(0.0, format!("frame 0 of {}{note}", plan.frames), 0, None);
    let missing = std::thread::scope(|scope| {
        let (prepared_tx, prepared_rx) = sync_channel(PIPELINE_DEPTH);
        let (picture_tx, picture_rx) = sync_channel(PIPELINE_DEPTH);
        let inputs = &inputs;
        let cannot = |name: &str, e: std::io::Error| {
            failed(format!("cannot start the export's {name} thread: {e}"))
        };
        std::thread::Builder::new()
            .name("cutweave-export-decode".into())
            .spawn_scoped(scope, move || inputs.prepare_all(&prepared_tx))
            .map_err(|e| cannot("decode", e))?;
        std::thread::Builder::new()
            .name("cutweave-export-render".into())
            .spawn_scoped(scope, move || {
                inputs.rasterize_all(&prepared_rx, &picture_tx);
            })
            .map_err(|e| cannot("render", e))?;
        // Returning drops `picture_rx`; the render thread then stops, dropping `prepared_rx`,
        // which stops the decode thread: neither stays blocked on a full queue.
        side.run(&picture_rx, sink)
    })?;
    side.audio.push_until(i64::MAX, sink)?;
    side.progress
        .send(0.99, format!("finishing the file{note}"), plan.frames, None);
    Ok(Pushed {
        missing,
        audio_source_errors: side.audio.mix.source_errors(),
        normalized: side.audio.normalized.clone(),
    })
}

/// Fails an export that did not allow offline media (WP-2F.03c) when a file its range plays is
/// gone now: the request was checked when it was queued, and a file can go missing while it
/// waits its turn.
fn refuse_offline(plan: &ExportPlan, services: &ExportServices) -> Result<(), ExportError> {
    if plan.allow_offline {
        return Ok(());
    }
    let doc = &plan.snapshot.doc;
    let missing = doc
        .sequences
        .get(&plan.sequence)
        .map_or_else(Vec::new, |seq| {
            offline_media(doc, seq, &[(plan.start, plan.end)], &|asset| {
                services.sources.offline(asset)
            })
        });
    if missing.is_empty() {
        return Ok(());
    }
    Err(coded(
        error_code::MEDIA_OFFLINE,
        format!(
            "{}; relink them and export again, or export with allow_offline: true to get a \
             \"media offline\" slate in their place",
            describe_offline(&missing)
        ),
    ))
}

/// Fails an export that may not replace a file when its output appeared while it waited its
/// turn: the request was checked when it was queued.
fn refuse_existing(plan: &ExportPlan) -> Result<(), ExportError> {
    if plan.overwrite || !plan.path.exists() {
        return Ok(());
    }
    Err(coded(
        error_code::OUTPUT_EXISTS,
        format!(
            "`{}` was created after the export was requested; not replacing it (export again \
             with overwrite: true)",
            plan.path.display()
        ),
    ))
}

/// Runs the export of `plan` (see the module docs): renders, mixes and encodes it into
/// `plan.path`, reporting its progress to `report`, until done or `cancel`. After a mid-stream
/// hardware-encoder failure (`hw: auto`) it starts over in software from frame 0, reporting
/// from zero again.
pub fn run_export(
    plan: &ExportPlan,
    services: &ExportServices,
    cancel: &CancelToken,
    report: ProgressReport<'_>,
) -> Result<ExportSummary, ExportError> {
    let started = Instant::now();
    if cancel.is_cancelled() {
        return Err(ExportError::Cancelled);
    }
    refuse_existing(plan)?;
    refuse_offline(plan, services)?;
    let written = Arc::new(AtomicI64::new(0));
    let bytes = Arc::new(AtomicU64::new(0));
    let spec = encode_spec(plan, services, cancel, &written, &bytes);
    tracing::info!(
        path = %plan.path.display(),
        frames = plan.frames,
        width = plan.width,
        height = plan.height,
        fps = %plan.frame_rate,
        hw = ?plan.hw,
        "export started"
    );
    // The video encoder of each attempt, the pipeline's own failure, the last attempt's result.
    let mut encoders: Vec<Option<String>> = Vec::new();
    let mut failure: Option<ExportError> = None;
    let mut pushed: Option<Pushed> = None;
    let result = encode_with_fallback(&*services.encoder, &spec, |sink| {
        let encoder = sink.video_encoder().map(str::to_owned);
        let note = match encoders.last() {
            None => String::new(),
            Some(broken) => {
                let broken = broken.as_deref().unwrap_or("the hardware encoder");
                tracing::warn!(
                    path = %plan.path.display(),
                    failed = broken,
                    now = encoder.as_deref().unwrap_or("software"),
                    "the hardware encoder failed during the export; exporting again from frame 0"
                );
                format!(" (again in software: {broken} failed)")
            }
        };
        encoders.push(encoder);
        match push_everything(
            plan,
            services,
            cancel,
            report,
            (&written, &bytes),
            &note,
            sink,
        ) {
            Ok(p) => {
                pushed = Some(p);
                Ok(())
            }
            Err(Stop::Media(e)) => Err(e),
            Err(Stop::Export(ExportError::Cancelled)) => Err(MediaError::Cancelled),
            Err(Stop::Export(e)) => {
                failure = Some(e);
                Err(MediaError::Invalid {
                    message: "the export pipeline stopped".into(),
                })
            }
        }
    });
    let encoded = match result {
        Ok(encoded) => encoded,
        Err(MediaError::Cancelled) => return Err(ExportError::Cancelled),
        Err(e) => {
            return Err(
                failure.unwrap_or_else(|| coded(encoder_code(&e), format!("encoding failed: {e}")))
            );
        }
    };
    let pushed = pushed.ok_or_else(|| encoder_failed("the encoder finished without frames"))?;
    let failed_encoder = (encoders.len() > 1).then(|| {
        encoders
            .first()
            .cloned()
            .flatten()
            .unwrap_or_else(|| "the hardware encoder".to_owned())
    });
    let summary = ExportSummary {
        encoded,
        video_encoder: encoders.last().cloned().flatten(),
        failed_encoder,
        frames_missing_media: pushed.missing,
        audio_source_errors: pushed.audio_source_errors,
        normalized: pushed.normalized,
    };
    let elapsed = started.elapsed().as_secs_f64();
    tracing::info!(
        path = %plan.path.display(),
        frames = summary.encoded.video_frames,
        encoder = summary.video_encoder.as_deref().unwrap_or("unknown"),
        seconds = elapsed,
        realtime = summary.encoded.duration.as_secs_f64() / elapsed.max(f64::EPSILON),
        "export finished"
    );
    Ok(summary)
}

#[cfg(test)]
mod mix_tests {
    #![allow(clippy::unwrap_used, clippy::float_cmp)]

    use cutweave_model::{
        FrameRate, LimiterSettings, MixSettings, Sequence, SequenceFormat, Track, TrackId,
        TrackKind,
    };

    use super::*;

    /// WP-2E.02b: an export mixes with the sequence's master; `advanced.audio.limiter` switches
    /// only the limiter, for that export.
    #[test]
    fn an_export_reads_the_sequences_master_and_the_limiter_override() {
        let id = SequenceId::from_u128(1);
        let format = SequenceFormat::new(640, 360, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut seq = Sequence::new(id, "S", format);
        let mut a1 = Track::new(TrackId::from_u128(2), TrackKind::Audio, "A1");
        a1.pan = 0.5;
        seq.insert_track(0, a1);
        seq.mix = Some(MixSettings {
            master_gain_db: -4.0,
            limiter: LimiterSettings {
                enabled: false,
                ceiling_dbtp: -2.0,
                ..LimiterSettings::default()
            },
            ..MixSettings::default()
        });
        let mut doc = Project::new("Export");
        doc.sequences.insert(id, seq);
        let buses = export_buses(&doc, id, &[], None);
        let master = buses.master();
        assert_eq!(master.gain_db, -4.0);
        assert_eq!(master.limiter, Some(false));
        assert_eq!(master.ceiling_dbtp, Some(-2.0));
        assert_eq!(buses.get(TrackId::from_u128(2)).unwrap().pan, 0.5);
        let forced = export_buses(&doc, id, &[], Some(true)).master();
        assert_eq!(forced.limiter, Some(true));
        assert_eq!((forced.gain_db, forced.ceiling_dbtp), (-4.0, Some(-2.0)));
        let limiter = forced.limiter_config(LimiterConfig::default());
        assert!(limiter.enabled);
        assert_eq!(limiter.ceiling_dbtp, -2.0);
    }
}
