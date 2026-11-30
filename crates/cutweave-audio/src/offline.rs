// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline mixdown (export, analysis, tests): the same graph as the real-time mixer, driven
//! synchronously.
//!
//! Lanes come from the same [`LaneRenderer`] the workers run, buses from the same gain ramps and
//! the same ducking stage (delay and gain), and the master from the same gain and [`Limiter`], so a
//! real-time render with no underruns equals the mixdown of the same range.
//!
//! **Latency compensation.** The ducking window delays every bus and the limiter delays the
//! master by [`Limiter::latency`] frames, so the lanes run that far ahead of the output: before
//! its first chunk a mixdown feeds the master the first `latency` frames of the range (and drops
//! what comes out, the silence the delay lines start with), exactly as the real-time mixer does
//! after a seek. Output sample `n`
//! is therefore timeline sample `n`.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cutweave_model::{Rounding, SampleRate, Time, TimeError, TrackId};
use cutweave_render::AudioSegment;

use crate::bus::{BusGraph, MasterBus, StereoRamp};
use crate::dsp::{CHANNELS, Ramp};
use crate::duck::{CurveBuilder, DuckCurve, DuckStage};
use crate::error::MixError;
use crate::lane::LaneRenderer;
use crate::limiter::{Limiter, LimiterConfig};
use crate::plan::plan_buses;
use crate::source::SourceFactory;

/// Frames per [`AudioChunk`] of a [`Mixdown`].
pub const MIXDOWN_CHUNK_FRAMES: usize = 4096;

/// A run of mixed output: interleaved stereo `f32` at `rate`.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChunk {
    /// Output sample (timeline position at `rate`) of the first frame.
    pub start: i64,
    /// The sample rate.
    pub rate: SampleRate,
    /// Interleaved L, R samples.
    pub samples: Vec<f32>,
}

impl AudioChunk {
    /// Frames in the chunk.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.samples.len() / CHANNELS
    }

    /// Timeline time of the first frame.
    pub fn time(&self) -> Result<Time, TimeError> {
        self.rate.samples_to_time(self.start)
    }
}

struct OfflineBus {
    track: TrackId,
    gains: StereoRamp,
    lane: LaneRenderer,
}

/// The limiter of a mix: `limiter` with the switch and ceiling of `buses`' master.
fn mix_limiter(buses: &BusGraph, limiter: LimiterConfig) -> LimiterConfig {
    buses.master().limiter_config(limiter)
}

/// The lanes, buses and master of an offline mix, and where the lanes are.
pub(crate) struct OfflineGraph {
    buses: Vec<OfflineBus>,
    duck: DuckStage,
    master: MasterBus,
    /// Output sample of the lanes' next frame (`latency` ahead of the output once primed).
    lane_pos: i64,
    primed: bool,
    scratch: Vec<f32>,
}

impl OfflineGraph {
    /// The graph of `segments` with the bus settings of `buses` (its master included), its lanes
    /// starting at output sample `start`.
    pub fn new(
        sources: &Arc<dyn SourceFactory>,
        segments: &[AudioSegment],
        buses: &BusGraph,
        start: i64,
        rate: SampleRate,
        limiter: LimiterConfig,
        errors: &Arc<AtomicU64>,
    ) -> Result<OfflineGraph, MixError> {
        let (graph_buses, buses_master_gain) = (buses, buses.master().gain());
        let buses: Vec<OfflineBus> = plan_buses(segments, rate, buses)?
            .into_iter()
            .map(|bus| OfflineBus {
                track: bus.track,
                gains: StereoRamp::at(bus.gains),
                lane: LaneRenderer::new(bus.clips, sources.clone(), rate, start, errors.clone())
                    .with_track_gain(bus.envelope.as_ref()),
            })
            .collect();
        let duck = DuckStage::new(
            rate,
            MIXDOWN_CHUNK_FRAMES,
            buses.iter().map(|b| b.track),
            graph_buses.ducking(),
            false,
        );
        Ok(OfflineGraph {
            buses,
            duck,
            master: MasterBus {
                mix_gain: Ramp::at(buses_master_gain),
                limiter: Limiter::new(mix_limiter(graph_buses, limiter), rate)?,
                gain: Ramp::at(1.0),
            },
            lane_pos: start,
            primed: false,
            scratch: vec![0.0; MIXDOWN_CHUNK_FRAMES * CHANNELS],
        })
    }

    /// The tracks of the buses, in mix order.
    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.buses.iter().map(|b| b.track)
    }

    /// Frames the mix is delayed by, the ducking window and the master (the lanes run this far
    /// ahead).
    pub fn latency(&self) -> usize {
        self.duck.delay_frames() + self.master.latency()
    }

    /// The limiter's smallest gain since the last call.
    pub fn take_min_gain(&mut self) -> f32 {
        self.master.limiter.take_min_gain()
    }

    /// Mixes the lanes' next `out.len() / 2` frames into `out` (overwritten, before the master)
    /// and advances them. `tap(bus, lane_pos, post_fader)` sees every bus's post-fader signal
    /// of the block, which starts at lane sample `lane_pos`; `gains(ducker, at, gains)` sees the
    /// linear gain applied to each frame of a ducked track, from timeline sample `at`.
    fn mix_lanes(
        &mut self,
        out: &mut [f32],
        tap: &mut dyn FnMut(usize, i64, &[f32]),
        gains: &mut dyn FnMut(usize, i64, &[f32]),
    ) {
        out.fill(0.0);
        for chunk in out.chunks_mut(MIXDOWN_CHUNK_FRAMES * CHANNELS) {
            let frames = chunk.len() / CHANNELS;
            let lane = &mut self.scratch[..chunk.len()];
            self.duck.begin(frames);
            for (i, bus) in self.buses.iter_mut().enumerate() {
                bus.lane.render(lane);
                bus.gains.apply(lane);
                tap(i, self.lane_pos, lane);
                self.duck.push(i, lane);
            }
            self.duck.finish(frames, chunk);
            for k in 0..self.duck.duckers() {
                // What leaves the stage now is the timeline `window` frames behind the lanes.
                let window = i64::try_from(self.duck.delay_frames()).unwrap_or(0);
                gains(k, self.lane_pos - window, self.duck.applied(k, frames));
            }
            self.lane_pos += i64::try_from(frames).unwrap_or(0);
        }
    }

    /// Writes the next `out.len() / 2` output frames into `out` (after the master): the first
    /// call first primes the master with `latency` frames of the lanes. `tap` and `gains` as in
    /// [`mix_lanes`](Self::mix_lanes), for every lane block (the priming one included).
    pub fn render(
        &mut self,
        out: &mut [f32],
        tap: &mut dyn FnMut(usize, i64, &[f32]),
        gains: &mut dyn FnMut(usize, i64, &[f32]),
    ) {
        if !self.primed {
            self.primed = true;
            let mut left = self.latency();
            let mut pre = vec![0.0; MIXDOWN_CHUNK_FRAMES * CHANNELS];
            while left > 0 {
                let n = left.min(MIXDOWN_CHUNK_FRAMES);
                let block = &mut pre[..n * CHANNELS];
                self.mix_lanes(block, tap, gains);
                self.master.process(block);
                left -= n;
            }
        }
        self.mix_lanes(out, tap, gains);
        self.master.process(out);
    }
}

/// The iterator returned by [`mixdown`]: [`MIXDOWN_CHUNK_FRAMES`]-frame chunks (the last one
/// shorter) covering the range.
pub struct Mixdown {
    rate: SampleRate,
    graph: OfflineGraph,
    pos: i64,
    end: i64,
    errors: Arc<AtomicU64>,
}

impl std::fmt::Debug for Mixdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mixdown")
            .field("rate", &self.rate)
            .field("buses", &self.graph.buses.len())
            .field("pos", &self.pos)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl Mixdown {
    /// Output samples `[start, end)` the mixdown covers.
    #[must_use]
    pub fn samples(&self) -> Range<i64> {
        self.pos..self.end
    }

    /// Clip sources that failed so far (those clips are silent in the mix).
    #[must_use]
    pub fn source_errors(&self) -> u64 {
        self.errors.load(Ordering::Relaxed)
    }

    /// Frames the master limiter delays (compensated: output sample `n` is timeline sample `n`).
    #[must_use]
    pub fn latency(&self) -> usize {
        self.graph.latency()
    }
}

/// `range` as output samples `[time_to_samples(start), time_to_samples(end))`, nearest sample.
pub(crate) fn sample_range(range: &Range<Time>, rate: SampleRate) -> (i64, i64) {
    let start = rate.time_to_samples(range.start, Rounding::Nearest);
    let end = rate
        .time_to_samples(range.end, Rounding::Nearest)
        .max(start);
    (start, end)
}

/// Mixes `segments` (the output of `evaluate_audio`) over the timeline `range` at `rate`,
/// lazily, chunk by chunk, with every track at its segments' track gain and the default master
/// limiter (on, −1 dBTP). Master gain is unity (the monitoring volume is never in a mixdown).
/// `range` maps to output samples `[time_to_samples(start), time_to_samples(end))`, nearest
/// sample. [`mixdown_with`] takes the bus settings and the limiter.
pub fn mixdown(
    sources: &Arc<dyn SourceFactory>,
    segments: &[AudioSegment],
    range: Range<Time>,
    rate: SampleRate,
) -> Result<Mixdown, MixError> {
    mixdown_with(
        sources,
        segments,
        &BusGraph::from_segments(segments),
        range,
        rate,
        LimiterConfig::default(),
    )
}

/// [`mixdown`] with the track buses of `buses` (gain, pan, mute and solo, keyframed gains;
/// tracks it does not know play at their segments' track gain), its master gain, and the master
/// limiter `limiter` with the switch and ceiling `buses`' master gives
/// ([`MasterParams::limiter_config`](crate::MasterParams::limiter_config)).
pub fn mixdown_with(
    sources: &Arc<dyn SourceFactory>,
    segments: &[AudioSegment],
    buses: &BusGraph,
    range: Range<Time>,
    rate: SampleRate,
    limiter: LimiterConfig,
) -> Result<Mixdown, MixError> {
    let (start, end) = sample_range(&range, rate);
    let errors = Arc::new(AtomicU64::new(0));
    let graph = OfflineGraph::new(sources, segments, buses, start, rate, limiter, &errors)?;
    Ok(Mixdown {
        rate,
        graph,
        pos: start,
        end,
        errors,
    })
}

/// The gain reduction `buses`' ducker of `track` applies over `range`, as breakpoints (the
/// shading of the gain-reduction lane, `audio.get_duck_curve`). It runs the same stage as the
/// mixdown on the source tracks' audio alone, so it is the gain the mixdown applies to the
/// track, to within [`DuckCurve::TOLERANCE_DB`] of the breakpoint fit. A track with no ducker has
/// a flat curve at 0 dB. Allocates per call; runs on the calling thread.
pub fn duck_curve(
    sources: &Arc<dyn SourceFactory>,
    segments: &[AudioSegment],
    buses: &BusGraph,
    track: TrackId,
    range: Range<Time>,
    rate: SampleRate,
) -> Result<DuckCurve, MixError> {
    let (start, end) = sample_range(&range, rate);
    let mut curve = CurveBuilder::new();
    let Some(params) = buses.ducking_of(track) else {
        curve.add(start, 1.0);
        return Ok(curve.finish(rate, start..end));
    };
    // Only what the sidechain hears is rendered; the ducked track's own audio is not needed.
    let heard: Vec<AudioSegment> = segments
        .iter()
        .filter(|s| s.track != track && params.sources.contains(&s.track))
        .cloned()
        .collect();
    let errors = Arc::new(AtomicU64::new(0));
    let mut graph = OfflineGraph::new(
        sources,
        &heard,
        &buses.for_duck_curve(track),
        start,
        rate,
        LimiterConfig::disabled(),
        &errors,
    )?;
    let mut out = vec![0.0f32; MIXDOWN_CHUNK_FRAMES * CHANNELS];
    let mut pos = start;
    while pos < end {
        let frames = usize::try_from(end - pos)
            .unwrap_or(usize::MAX)
            .min(MIXDOWN_CHUNK_FRAMES);
        graph.render(
            &mut out[..frames * CHANNELS],
            &mut |_, _, _| {},
            &mut |_, at, gains| {
                // The stage's first output is the window before the range, and the priming
                // delivers some of the range early; only the range counts.
                for (j, g) in gains.iter().enumerate() {
                    let sample = at + i64::try_from(j).unwrap_or(0);
                    if (start..end).contains(&sample) {
                        curve.add(sample, *g);
                    }
                }
            },
        );
        pos += i64::try_from(frames).unwrap_or(0);
    }
    Ok(curve.finish(rate, start..end))
}

impl Iterator for Mixdown {
    type Item = AudioChunk;

    fn next(&mut self) -> Option<AudioChunk> {
        let left = usize::try_from(self.end - self.pos).unwrap_or(0);
        let frames = left.min(MIXDOWN_CHUNK_FRAMES);
        if frames == 0 {
            return None;
        }
        let mut samples = vec![0.0; frames * CHANNELS];
        self.graph
            .render(&mut samples, &mut |_, _, _| {}, &mut |_, _, _| {});
        let chunk = AudioChunk {
            start: self.pos,
            rate: self.rate,
            samples,
        };
        self.pos += i64::try_from(frames).unwrap_or(0);
        Some(chunk)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = usize::try_from(self.end - self.pos).unwrap_or(0);
        let n = left.div_ceil(MIXDOWN_CHUNK_FRAMES);
        (n, Some(n))
    }
}

impl ExactSizeIterator for Mixdown {}
