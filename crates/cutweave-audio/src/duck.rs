// SPDX-License-Identifier: GPL-3.0-or-later
//! Auto-ducking (WP-2E.06, arch §9): a sidechain ducker that pulls a track bus (the music) down
//! while other track buses (the voice) are louder than a threshold.
//!
//! ```text
//! lane ─▶ bus gain, pan, mute, solo ─┬──────────────────────────────▶ delay W ─▶ × duck gain (target) ─▶ Σ
//!                                    └─ source of a ducker: Σ ─▶ RMS follower ─▶ gate (hold) ─▶ dB ramp ─┘
//! ```
//!
//! **What the detector hears.** The sum of the source buses *after* their fader, so a muted
//! voice track does not duck and a quiet one ducks less. The follower is the mean square of the
//! two channels (a one-pole average with a 10 ms time constant, [`DETECTOR_MS`]), compared with
//! the threshold in the same unit: a sine of peak `A` reads `A² / 2`, that is −3 dB below its peak
//! in dBFS. It is a gate: above the threshold the target is pulled down by the whole
//! `reduction_db`, below it the target is left alone (this is ducking, not compression).
//!
//! **Attack, hold and release, in numbers.** The reduction moves in dB at a constant slope, so
//! the times are exact and do not depend on how loud the voice is:
//!
//! * *attack*: `reduction_db / attack_ms` per millisecond (defaults: 12 dB in 50 ms, 0.24 dB/ms);
//!   the detector adds about 0.4 ms for a voice 14 dB over the threshold;
//! * *hold*: the reduction stays for `hold_ms` (100 ms) after the follower falls under the
//!   threshold; the follower itself takes about 3.2 time constants (32 ms) to fall 14 dB;
//! * *release*: `reduction_db / release_ms` per millisecond (12 dB in 400 ms, 0.03 dB/ms).
//!
//! A gap between two phrases therefore costs the music nothing it cannot take back: a gap
//! shorter than about `hold_ms` plus the follower's fall (about 130 ms) leaves the music fully
//! down; a longer one lets it rise for the rest of the gap (a 400 ms gap: about 270 ms of
//! release, 8 dB of the 12), and the next phrase pulls it down again from there at the attack
//! slope.
//!
//! **Lookahead is a delay, and only while ducking is in use.** The follower runs on the sources
//! as they are mixed, and every bus is heard [`DUCK_WINDOW_MS`] (20 ms) later through a delay
//! line. The duck gain applied to a sample of the target is the one the follower reached
//! `lookahead_ms` after it (0 to 20 ms), so the music is already on its way down when the voice
//! arrives. With no enabled ducker in the mix there is no delay and no cost: `latency()` is the
//! limiter's alone. When a ducker is switched on (or added) while playing, the delay of every
//! bus glides from 0 to 20 ms at 1/32 frame per frame with linear interpolation (a 3 % pitch
//! drop for 0.64 s, no step), and the mixer's position follows it, so output sample `n` is still
//! timeline sample `n`; switching off glides back once the reduction has been released. A seek
//! starts at the delay its plan calls for. A cleared ducker stays in the plan, off, until the next
//! seek, so that it releases instead of stepping.
//!
//! **Real time.** Everything here is built off the audio thread ([`DuckStage::new`] allocates
//! every buffer: one delay line per bus, per ducker a sidechain and a gain scratch and the gain
//! history) and travels in the plan. [`begin`](DuckStage::begin), [`push`](DuckStage::push) and
//! [`finish`](DuckStage::finish) allocate nothing, take no lock and call no system function.
//! When a plan replaces another, [`adopt`](DuckStage::adopt) swaps the old state in (the delay
//! lines, the follower, the reduction, the hold counter) so the audio does not notice; the old
//! plan goes back to a worker through the garbage ring and is freed there. Settings travel in the
//! plan as plain numbers and are read every sample, so a change during playback is continuous by
//! construction: a new threshold or reduction moves the target of a ramp whose position is kept
//! (no step in the gain), a new attack or release only changes the slope, switching a ducker off
//! lets it release at its release slope, new sources change the sidechain (smoothed by the
//! follower and the ramp), and a new lookahead moves the gain tap one sample per eight samples
//! until it is there (a 10 ms change takes 80 ms and is a smooth, slightly stretched gain curve,
//! not a step).
//!
//! **Determinism.** The follower and the ramp are per-sample recurrences in `f64` whose result
//! does not depend on how the samples are split into blocks, and the same stage runs in the
//! real-time mixer and the offline mixdown, so playback and export produce the same samples.
//! With the sources silent (or the ducker off) the gain is exactly 1.0 and every sample passes
//! unchanged.

use std::ops::Range;

use cutweave_model::{SampleRate, TrackId};

use crate::dsp::CHANNELS;

/// The time constant of the sidechain's mean-square follower, in milliseconds.
pub const DETECTOR_MS: f64 = 10.0;

/// How fast the delay of the buses moves when ducking is switched on or off, in frames per
/// frame (1/32: a pitch change of 3 % for 0.64 s).
const DELAY_GLIDE: f64 = 1.0 / 32.0;

/// The window every bus is delayed by so that a ducker can look ahead, and the largest
/// `lookahead_ms`.
pub const DUCK_WINDOW_MS: u32 = 20;

/// The default threshold, in dB of the sidechain's RMS (a sine at −32 dBFS reads −35 dB).
pub const DEFAULT_THRESHOLD_DB: f64 = -35.0;
/// The default reduction, in dB.
pub const DEFAULT_REDUCTION_DB: f64 = -12.0;
/// The default attack: the time to pull down the whole reduction, in milliseconds.
pub const DEFAULT_ATTACK_MS: f64 = 50.0;
/// The default release: the time to give back the whole reduction, in milliseconds.
pub const DEFAULT_RELEASE_MS: f64 = 400.0;
/// The default hold, in milliseconds.
pub const DEFAULT_HOLD_MS: f64 = 100.0;
/// The default lookahead, in milliseconds.
pub const DEFAULT_LOOKAHEAD_MS: f64 = 10.0;

/// The ducking of one track (the target): which tracks duck it and how.
#[derive(Clone, Debug, PartialEq)]
pub struct DuckParams {
    /// The track that is pulled down (the music).
    pub target: TrackId,
    /// Off: the ducker releases and then passes the target unchanged.
    pub enabled: bool,
    /// The tracks whose level ducks the target (the voices); the target itself is ignored.
    pub sources: Vec<TrackId>,
    /// The level, in dB of the sidechain's RMS, above which the target is ducked (−80 to 0).
    pub threshold_db: f64,
    /// The gain reduction, in dB (a negative number; the sign is ignored; 0 to −60).
    pub reduction_db: f64,
    /// Milliseconds to pull the whole reduction down (0 to 2000).
    pub attack_ms: f64,
    /// Milliseconds to give the whole reduction back (0 to 5000).
    pub release_ms: f64,
    /// Milliseconds the reduction stays after the sidechain falls under the threshold (0 to 2000).
    pub hold_ms: f64,
    /// Milliseconds the gain is applied before the sidechain reaches the target (0 to
    /// [`DUCK_WINDOW_MS`]).
    pub lookahead_ms: f64,
}

impl DuckParams {
    /// An enabled ducker of `target` under `sources` with the defaults (−35 dB, −12 dB, 50 ms
    /// attack, 400 ms release, 100 ms hold, 10 ms lookahead).
    #[must_use]
    pub fn new(target: TrackId, sources: Vec<TrackId>) -> DuckParams {
        DuckParams {
            target,
            enabled: true,
            sources,
            threshold_db: DEFAULT_THRESHOLD_DB,
            reduction_db: DEFAULT_REDUCTION_DB,
            attack_ms: DEFAULT_ATTACK_MS,
            release_ms: DEFAULT_RELEASE_MS,
            hold_ms: DEFAULT_HOLD_MS,
            lookahead_ms: DEFAULT_LOOKAHEAD_MS,
        }
    }

    /// The numbers the audio thread runs with: every value inside its range (NaN takes the
    /// default), converted to frames and per-frame steps at `rate`.
    fn resolve(&self, rate: SampleRate) -> Resolved {
        let hz = f64::from(rate.hz());
        let pick = |v: f64, default: f64, lo: f64, hi: f64| {
            if v.is_nan() { default } else { v.clamp(lo, hi) }
        };
        let threshold_db = pick(self.threshold_db, DEFAULT_THRESHOLD_DB, -80.0, 0.0);
        let reduction_db = -pick(self.reduction_db.abs(), -DEFAULT_REDUCTION_DB, 0.0, 60.0);
        let frames = |ms: f64| (ms * hz / 1000.0).round();
        let step = |ms: f64| {
            let n = frames(ms);
            if n < 1.0 {
                -reduction_db
            } else {
                -reduction_db / n
            }
        };
        let hold = frames(pick(self.hold_ms, DEFAULT_HOLD_MS, 0.0, 2000.0));
        let ahead = frames(pick(
            self.lookahead_ms,
            DEFAULT_LOOKAHEAD_MS,
            0.0,
            f64::from(DUCK_WINDOW_MS),
        ));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Resolved {
            enabled: self.enabled,
            threshold_power: 10f64.powf(threshold_db / 10.0),
            reduction_db,
            attack_step: step(pick(self.attack_ms, DEFAULT_ATTACK_MS, 0.0, 2000.0)),
            release_step: step(pick(self.release_ms, DEFAULT_RELEASE_MS, 0.0, 5000.0)),
            hold_frames: hold as u32,
            ahead: ahead as usize,
            detector: 1.0 - (-1.0 / (DETECTOR_MS * hz / 1000.0)).exp(),
        }
    }
}

/// [`DuckParams`] as the sample loop reads them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Resolved {
    enabled: bool,
    /// The threshold as a mean square (full-scale square wave: 1).
    threshold_power: f64,
    reduction_db: f64,
    /// dB the reduction moves per frame down and back up.
    attack_step: f64,
    release_step: f64,
    hold_frames: u32,
    /// Frames the gain is applied ahead of the sidechain.
    ahead: usize,
    /// The follower's smoothing coefficient per frame.
    detector: f64,
}

/// A ring of whole frames that the newest block is written to and any recent block read back
/// from, in at most two slices.
#[derive(Debug)]
struct DelayLine {
    buf: Vec<f32>,
    stride: usize,
    /// Capacity in frames.
    cap: usize,
    /// Index of the frame the next write starts at.
    head: usize,
}

impl DelayLine {
    /// A line of `cap` frames of `stride` samples, all `fill`.
    fn new(cap: usize, stride: usize, fill: f32) -> DelayLine {
        DelayLine {
            buf: vec![fill; cap.max(1) * stride],
            stride,
            cap: cap.max(1),
            head: 0,
        }
    }

    /// Appends `block` (whole frames, at most the capacity).
    fn push(&mut self, block: &[f32]) {
        let frames = block.len() / self.stride;
        debug_assert!(frames <= self.cap);
        let first = frames.min(self.cap - self.head);
        let s = self.stride;
        self.buf[self.head * s..(self.head + first) * s].copy_from_slice(&block[..first * s]);
        self.buf[..(frames - first) * s].copy_from_slice(&block[first * s..frames * s]);
        self.head = (self.head + frames) % self.cap;
    }

    /// The `frames` frames that start `back` frames before the head (`back` ≤ capacity), oldest
    /// first, as two slices (the second is empty unless the ring wraps).
    fn read(&self, back: usize, frames: usize) -> (&[f32], &[f32]) {
        debug_assert!(back <= self.cap && frames <= back);
        let s = self.stride;
        let start = (self.head + self.cap - back) % self.cap;
        let first = frames.min(self.cap - start);
        (
            &self.buf[start * s..(start + first) * s],
            &self.buf[..(frames - first) * s],
        )
    }

    /// The stereo frame `back` frames before the head (1: the newest).
    #[inline]
    fn frame(&self, back: usize) -> [f32; 2] {
        let i = ((self.head + self.cap - back) % self.cap) * 2;
        [self.buf[i], self.buf[i + 1]]
    }

    /// The stereo frame `back` frames before the head, `back` fractional (linear interpolation).
    #[inline]
    fn frame_at(&self, back: f64) -> [f32; 2] {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let (whole, t) = (back as usize, (back - back.floor()) as f32);
        let (a, b) = (self.frame(whole), self.frame(whole + 1));
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    /// The single sample of a one-sample frame `back` frames before the head (1: the newest).
    #[inline]
    fn at(&self, back: usize) -> f32 {
        debug_assert!(self.stride == 1 && back >= 1 && back <= self.cap);
        self.buf[(self.head + self.cap - back) % self.cap]
    }
}

/// What a ducker remembers between blocks (and between plans).
#[derive(Debug)]
struct DuckState {
    /// The sidechain's smoothed mean square.
    power: f64,
    /// The reduction now, in dB (0 or negative).
    reduction_db: f64,
    /// Frames left of the hold.
    hold_left: u32,
    /// The gains the follower produced, newest last (a one-sample-frame line).
    history: DelayLine,
    /// Frames the applied gain trails the follower now (glides to the setting).
    tap: usize,
    /// Counts frames, to move `tap` one frame in eight.
    tick: u32,
    /// The smallest applied gain since the meter last took it.
    min_gain: f32,
}

/// One ducker of a stage.
#[derive(Debug)]
struct Ducker {
    target: TrackId,
    params: Resolved,
    /// Taps (indices into the stage) whose post-fader signal is summed into the sidechain.
    sources: Vec<usize>,
    /// The sidechain of the block in progress (interleaved stereo).
    side: Vec<f32>,
    /// The gain applied to each output frame of the block in progress.
    applied: Vec<f32>,
    /// The gains the follower produced for the block in progress.
    produced: Vec<f32>,
    state: DuckState,
}

/// A bus's delay line and the ducker (if any) that pulls it down.
#[derive(Debug)]
struct Tap {
    track: TrackId,
    line: DelayLine,
    ducker: Option<usize>,
}

/// The ducking half of a mix: one delay line per bus and the duckers, shared by the real-time
/// mixer and the offline mixdown (see the module docs).
#[derive(Debug)]
pub(crate) struct DuckStage {
    /// The delay the lines can hold, in frames: the window when a ducker can be (or has been)
    /// in the mix, otherwise nothing.
    window: usize,
    /// The delay every bus has now, in frames. 0 with no ducker in use; it moves towards the
    /// window (when one is) or back to 0 at [`DELAY_GLIDE`] frames per frame, with linear
    /// interpolation, so switching ducking on or off while playing does not step.
    delay: f64,
    taps: Vec<Tap>,
    duckers: Vec<Ducker>,
}

impl DuckStage {
    /// A stage with no buses (the plan before the first).
    pub fn empty() -> DuckStage {
        DuckStage {
            window: 0,
            delay: 0.0,
            taps: Vec::new(),
            duckers: Vec::new(),
        }
    }

    /// The window in frames at `rate`.
    pub fn window_frames(rate: SampleRate) -> usize {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = (f64::from(rate.hz()) * f64::from(DUCK_WINDOW_MS) / 1000.0).round() as usize;
        frames
    }

    /// A stage for the buses of `tracks` (in mix order) with the duckers `params`, mixing blocks
    /// of up to `max_frames` frames. Allocates everything it will ever use. With no ducker (and
    /// `keep_room` false) the lines hold no delay and the stage is a plain sum; `keep_room`
    /// gives them the window anyway, for a plan that follows one that had a ducker and has to
    /// let the delay glide away. A stage starts at the delay its duckers call for.
    pub fn new(
        rate: SampleRate,
        max_frames: usize,
        tracks: impl IntoIterator<Item = TrackId>,
        params: &[DuckParams],
        keep_room: bool,
    ) -> DuckStage {
        let window = if keep_room || !params.is_empty() {
            Self::window_frames(rate)
        } else {
            0
        };
        let mut taps: Vec<Tap> = tracks
            .into_iter()
            .map(|track| Tap {
                track,
                line: DelayLine::new(max_frames + window + 1, CHANNELS, 0.0),
                ducker: None,
            })
            .collect();
        let mut duckers: Vec<Ducker> = Vec::new();
        for p in params {
            // One ducker per target; the first setting of a track wins.
            if duckers.iter().any(|d| d.target == p.target) {
                continue;
            }
            let resolved = p.resolve(rate);
            let target_tap = taps.iter().position(|t| t.track == p.target);
            let sources = p
                .sources
                .iter()
                .filter(|s| **s != p.target)
                .filter_map(|s| taps.iter().position(|t| t.track == *s))
                .collect();
            if let Some(i) = target_tap {
                taps[i].ducker = Some(duckers.len());
            }
            duckers.push(Ducker {
                target: p.target,
                params: resolved,
                sources,
                side: vec![0.0; max_frames * CHANNELS],
                applied: vec![1.0; max_frames],
                produced: vec![1.0; max_frames],
                state: DuckState {
                    power: 0.0,
                    reduction_db: 0.0,
                    hold_left: 0,
                    history: DelayLine::new(max_frames + window + 1, 1, 1.0),
                    tap: window.saturating_sub(resolved.ahead),
                    tick: 0,
                    min_gain: 1.0,
                },
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let delay = if params.iter().any(|p| p.enabled) {
            window as f64
        } else {
            0.0
        };
        DuckStage {
            window,
            delay,
            taps,
            duckers,
        }
    }

    /// Takes over the running state of `old` (a plan being replaced): each bus's delay line and
    /// each ducker's follower, reduction and history, matched by track. Swaps buffers; allocates
    /// and frees nothing.
    pub fn adopt(&mut self, old: &mut DuckStage) {
        #[allow(clippy::cast_precision_loss)]
        {
            self.delay = old.delay.min(self.window as f64);
        }
        for tap in &mut self.taps {
            if let Some(o) = old.taps.iter_mut().find(|o| o.track == tap.track)
                && o.line.cap == tap.line.cap
            {
                std::mem::swap(&mut tap.line, &mut o.line);
            }
        }
        for d in &mut self.duckers {
            if let Some(o) = old.duckers.iter_mut().find(|o| o.target == d.target)
                && o.state.history.cap == d.state.history.cap
            {
                std::mem::swap(&mut d.state, &mut o.state);
            }
        }
    }

    /// Frames every bus is delayed by now.
    pub fn delay_frames(&self) -> usize {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = self.delay.round() as usize;
        frames
    }

    /// The delay the duckers call for: the window while one is on or still holding a reduction,
    /// otherwise none.
    #[allow(clippy::cast_precision_loss)]
    fn goal(&self) -> f64 {
        if self
            .duckers
            .iter()
            .any(|d| d.params.enabled || d.state.reduction_db != 0.0)
        {
            self.window as f64
        } else {
            0.0
        }
    }

    /// Starts a block of `frames` frames.
    pub fn begin(&mut self, frames: usize) {
        for d in &mut self.duckers {
            d.side[..frames * CHANNELS].fill(0.0);
        }
    }

    /// Adds the post-fader signal of bus `bus` (an index in mix order) to the block: into its
    /// delay line, and into the sidechain of every ducker it is a source of.
    pub fn push(&mut self, bus: usize, block: &[f32]) {
        if let Some(tap) = self.taps.get_mut(bus) {
            tap.line.push(block);
        }
        for d in &mut self.duckers {
            if d.sources.contains(&bus) {
                for (s, x) in d.side.iter_mut().zip(block) {
                    *s += *x;
                }
            }
        }
    }

    /// Ends the block of `frames` frames: runs the duckers and adds every bus, delayed and (the
    /// targets) ducked, to `out` in mix order.
    pub fn finish(&mut self, frames: usize, out: &mut [f32]) {
        let (start, goal) = (self.delay, self.goal());
        let delay_now = self.delay_frames();
        for d in &mut self.duckers {
            d.run(frames, delay_now);
        }
        #[allow(clippy::float_cmp)] // both are whole numbers of frames, or the goal reached exactly
        if start == goal {
            let back = frames + delay_now;
            for tap in &self.taps {
                let (a, b) = tap.line.read(back, frames);
                let gains = tap.ducker.map(|k| &self.duckers[k].applied[..frames]);
                match gains {
                    None => {
                        for (o, x) in out.iter_mut().zip(a.iter().chain(b)) {
                            *o += *x;
                        }
                    }
                    Some(gains) => {
                        let samples = a.as_chunks::<CHANNELS>().0.iter();
                        let samples = samples.chain(b.as_chunks::<CHANNELS>().0);
                        for ((o, x), g) in out
                            .as_chunks_mut::<CHANNELS>()
                            .0
                            .iter_mut()
                            .zip(samples)
                            .zip(gains)
                        {
                            o[0] += x[0] * *g;
                            o[1] += x[1] * *g;
                        }
                    }
                }
            }
            return;
        }
        // The delay is on its way to the goal: every frame is read at its own fractional delay.
        let step = if goal > start {
            DELAY_GLIDE
        } else {
            -DELAY_GLIDE
        };
        let at = |j: usize| {
            #[allow(clippy::cast_precision_loss)]
            let d = start + step * (j + 1) as f64;
            if step > 0.0 { d.min(goal) } else { d.max(goal) }
        };
        for tap in &self.taps {
            let gains = tap.ducker.map(|k| &self.duckers[k].applied[..frames]);
            for (j, o) in out
                .as_chunks_mut::<CHANNELS>()
                .0
                .iter_mut()
                .enumerate()
                .take(frames)
            {
                #[allow(clippy::cast_precision_loss)]
                let x = tap.line.frame_at((frames - j) as f64 + at(j));
                let g = gains.map_or(1.0, |g| g[j]);
                o[0] += x[0] * g;
                o[1] += x[1] * g;
            }
        }
        self.delay = at(frames.saturating_sub(1));
    }

    /// The gain applied to the target of ducker `k` over the block just finished (linear, one
    /// per output frame).
    pub fn applied(&self, k: usize, frames: usize) -> &[f32] {
        &self.duckers[k].applied[..frames]
    }

    /// Duckers in the stage.
    pub fn duckers(&self) -> usize {
        self.duckers.len()
    }

    /// The smallest gain applied to `track` since the last call (1.0: not ducked), and starts
    /// again. Allocation-free.
    pub fn take_min_gain(&mut self, track: TrackId) -> f32 {
        self.duckers
            .iter_mut()
            .find(|d| d.target == track)
            .map_or(1.0, |d| std::mem::replace(&mut d.state.min_gain, 1.0))
    }
}

impl Ducker {
    /// Runs the follower, the gate and the dB ramp over the sidechain of the block, and
    /// leaves in `applied` the gain for each output frame of it.
    fn run(&mut self, frames: usize, delay: usize) {
        let p = self.params;
        let st = &mut self.state;
        let ln10_20 = std::f64::consts::LN_10 / 20.0;
        for j in 0..frames {
            let l = f64::from(self.side[j * CHANNELS]);
            let r = f64::from(self.side[j * CHANNELS + 1]);
            st.power += p.detector * (f64::midpoint(l * l, r * r) - st.power);
            let engaged = if !p.enabled {
                st.hold_left = 0;
                false
            } else if st.power > p.threshold_power {
                st.hold_left = p.hold_frames;
                true
            } else if st.hold_left > 0 {
                st.hold_left -= 1;
                true
            } else {
                false
            };
            let goal = if engaged { p.reduction_db } else { 0.0 };
            if goal < st.reduction_db {
                st.reduction_db = (st.reduction_db - p.attack_step).max(goal);
            } else if goal > st.reduction_db {
                st.reduction_db = (st.reduction_db + p.release_step).min(goal);
            }
            // Exactly unity while nothing is reduced, so a silent sidechain changes no sample.
            #[allow(clippy::cast_possible_truncation)]
            let gain = if st.reduction_db == 0.0 {
                1.0
            } else {
                (st.reduction_db * ln10_20).exp() as f32
            };
            self.produced[j] = gain;
        }
        st.history.push(&self.produced[..frames]);
        // Output frame `j` gets the gain the follower produced `tap` frames before the newest
        // frame of its own position: `window - lookahead` frames before frame `j`'s sidechain
        // time, which is `frames - j` frames behind the head.
        let want = delay.saturating_sub(p.ahead);
        for (j, applied) in self.applied[..frames].iter_mut().enumerate() {
            st.tick = st.tick.wrapping_add(1);
            if st.tap != want && st.tick.is_multiple_of(8) {
                st.tap = if st.tap < want {
                    st.tap + 1
                } else {
                    st.tap - 1
                };
            }
            let g = st.history.at(frames - j + st.tap);
            *applied = g;
            st.min_gain = st.min_gain.min(g);
        }
    }
}

/// A point of a [`DuckCurve`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckPoint {
    /// The timeline sample (at the curve's rate) the target's gain has this reduction at.
    pub sample: i64,
    /// The reduction in dB (0 or negative).
    pub gr_db: f64,
}

/// The gain reduction of one ducked track over a range, as breakpoints: the gain at a sample
/// between two points is the straight line between them in dB.
#[derive(Clone, Debug, PartialEq)]
pub struct DuckCurve {
    /// The rate the samples are at.
    pub rate: SampleRate,
    /// The timeline samples `[start, end)` the curve covers.
    pub samples: Range<i64>,
    /// The breakpoints, first at the start, last at the final sample; within
    /// [`DuckCurve::TOLERANCE_DB`] of the gain the mixer applies.
    pub points: Vec<DuckPoint>,
}

impl DuckCurve {
    /// How far a straight line between breakpoints may be from the applied gain, in dB.
    pub const TOLERANCE_DB: f64 = 0.05;

    /// The reduction at `sample` (clamped to the range), by linear interpolation in dB.
    #[must_use]
    pub fn gr_db_at(&self, sample: i64) -> f64 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        if sample <= first.sample {
            return first.gr_db;
        }
        for w in self.points.windows(2) {
            if sample <= w[1].sample {
                #[allow(clippy::cast_precision_loss)]
                let t = (sample - w[0].sample) as f64 / (w[1].sample - w[0].sample).max(1) as f64;
                return w[0].gr_db + t * (w[1].gr_db - w[0].gr_db);
            }
        }
        self.points.last().map_or(0.0, |p| p.gr_db)
    }
}

/// Builds a [`DuckCurve`] from the applied gain sample by sample, with a swing filter: it keeps
/// the widest range of slopes that stay within the tolerance of every sample since the last
/// breakpoint, and emits one when that range closes. Constant memory.
pub(crate) struct CurveBuilder {
    points: Vec<DuckPoint>,
    anchor: Option<(i64, f64)>,
    last: (i64, f64),
    lo: f64,
    hi: f64,
}

impl CurveBuilder {
    pub fn new() -> CurveBuilder {
        CurveBuilder {
            points: Vec::new(),
            anchor: None,
            last: (0, 0.0),
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
        }
    }

    /// The next sample's linear gain.
    #[allow(clippy::cast_precision_loss)]
    pub fn add(&mut self, sample: i64, gain: f32) {
        let y = 20.0 * f64::from(gain).log10();
        let Some((x0, y0)) = self.anchor else {
            self.anchor = Some((sample, y));
            self.points.push(DuckPoint { sample, gr_db: y });
            self.last = (sample, y);
            return;
        };
        let eps = DuckCurve::TOLERANCE_DB;
        let dx = (sample - x0) as f64;
        let lo = self.lo.max((y - eps - y0) / dx);
        let hi = self.hi.min((y + eps - y0) / dx);
        if lo > hi {
            // The line through the last breakpoint can no longer follow: end it at the previous
            // sample, on the middle slope, and start again from there.
            let slope = f64::midpoint(self.lo, self.hi);
            let (xp, _) = self.last;
            let yp = y0 + slope * (xp - x0) as f64;
            self.points.push(DuckPoint {
                sample: xp,
                gr_db: yp,
            });
            self.anchor = Some((xp, yp));
            let dx = (sample - xp) as f64;
            self.lo = (y - eps - yp) / dx;
            self.hi = (y + eps - yp) / dx;
        } else {
            self.lo = lo;
            self.hi = hi;
        }
        self.last = (sample, y);
    }

    /// The curve over `samples`.
    pub fn finish(mut self, rate: SampleRate, samples: Range<i64>) -> DuckCurve {
        if let Some((x0, y0)) = self.anchor {
            let (xl, yl) = self.last;
            let slope = if self.lo.is_finite() && self.hi.is_finite() {
                f64::midpoint(self.lo, self.hi)
            } else {
                0.0
            };
            #[allow(clippy::cast_precision_loss)]
            let y = if xl > x0 {
                y0 + slope * (xl - x0) as f64
            } else {
                yl
            };
            if xl > x0 {
                self.points.push(DuckPoint {
                    sample: xl,
                    gr_db: y,
                });
            }
        }
        if self.points.is_empty() {
            self.points.push(DuckPoint {
                sample: samples.start,
                gr_db: 0.0,
            });
        }
        DuckCurve {
            rate,
            samples,
            points: self.points,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::float_cmp,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation
    )]

    use super::*;

    const RATE: SampleRate = SampleRate::HZ_48_000;

    fn t(n: u128) -> TrackId {
        TrackId::from_u128(n)
    }

    #[test]
    fn a_delay_line_reads_back_what_was_pushed_across_the_wrap() {
        let mut line = DelayLine::new(10, 1, 0.0);
        // Everything pushed so far, after the ten zeros the line starts with.
        let mut all = vec![0.0f32; 10];
        let mut next = 0.0f32;
        for n in [3usize, 4, 5, 2, 6] {
            let block: Vec<f32> = (0..n)
                .map(|_| {
                    next += 1.0;
                    next
                })
                .collect();
            all.extend_from_slice(&block);
            line.push(&block);
            let (a, b) = line.read(n, n);
            assert_eq!(a.iter().chain(b).copied().collect::<Vec<_>>(), block);
            // The same number of frames, 3 frames earlier.
            let (a, b) = line.read(n + 3, n);
            let end = all.len() - 3;
            assert_eq!(
                a.iter().chain(b).copied().collect::<Vec<_>>(),
                all[end - n..end]
            );
            assert_eq!(line.at(1), *block.last().unwrap());
        }
    }

    #[test]
    fn parameters_are_clamped_and_resolved_to_frames() {
        let mut p = DuckParams::new(t(1), vec![t(2)]);
        let r = p.resolve(RATE);
        assert_eq!(r.hold_frames, 4800);
        assert!((r.attack_step - 12.0 / 2400.0).abs() < 1e-12);
        assert!((r.release_step - 12.0 / 19_200.0).abs() < 1e-12);
        assert_eq!(r.ahead, 480);
        assert!((r.threshold_power - 10f64.powf(-3.5)).abs() < 1e-12);
        // A positive reduction counts as a reduction; NaN takes the defaults; ranges clamp.
        p.reduction_db = 6.0;
        p.threshold_db = f64::NAN;
        p.lookahead_ms = 500.0;
        p.attack_ms = -3.0;
        let r = p.resolve(RATE);
        assert_eq!(r.reduction_db, -6.0);
        assert!((r.threshold_power - 10f64.powf(-3.5)).abs() < 1e-12);
        assert_eq!(r.ahead, 960, "lookahead is at most the window");
        assert_eq!(
            r.attack_step, 6.0,
            "no attack time: the whole reduction at once"
        );
    }

    /// Feeds a stage a constant-amplitude sidechain for `on` frames, silence for `off` frames,
    /// in blocks of `block`, and returns the applied gain of every frame in dB.
    fn run(params: &DuckParams, amplitude: f32, on: usize, off: usize, block: usize) -> Vec<f64> {
        let mut stage = DuckStage::new(
            RATE,
            4096,
            [t(1), t(2)],
            std::slice::from_ref(params),
            false,
        );
        let total = on + off;
        let mut db = Vec::new();
        let mut done = 0;
        while done < total {
            let n = block.min(total - done);
            stage.begin(n);
            // Source on track 2, target on track 1 (a constant that shows the gain).
            let voice: Vec<f32> = (done..done + n)
                .flat_map(|i| if i < on { [amplitude; 2] } else { [0.0; 2] })
                .collect();
            stage.push(0, &vec![1.0; n * 2]);
            stage.push(1, &voice);
            let mut out = vec![0.0; n * 2];
            stage.finish(n, &mut out);
            db.extend(
                stage
                    .applied(0, n)
                    .iter()
                    .map(|&g| 20.0 * f64::from(g).log10()),
            );
            done += n;
        }
        db
    }

    #[test]
    fn the_reduction_follows_the_attack_hold_and_release_slopes() {
        let p = DuckParams {
            lookahead_ms: 0.0,
            ..DuckParams::new(t(1), vec![t(2)])
        };
        // 1 s of a loud constant sidechain (a DC level of 0.1 is -20 dB), then 1.5 s of silence.
        let on = 48_000;
        let db = run(&p, 0.1, on, 72_000, 512);
        // With no lookahead the applied gain trails the follower by the whole window (20 ms).
        let w = DuckStage::window_frames(RATE);
        // The follower crosses -35 dB (power 10^-3.5 of a 0.01 power) after
        // -tau ln(1 - 10^-1.5) = 0.0321 tau = 0.32 ms: about 15 frames.
        let crossing = 15 + w;
        // 12 dB in 50 ms, linear: 0.24 dB/ms. Check a point in the middle of the ramp.
        let mid = crossing + 1200;
        assert!((db[mid] + 6.0).abs() < 0.05, "mid-attack {}", db[mid]);
        assert!((db[crossing + 2400 + 10] + 12.0).abs() < 1e-4, "fully down");
        // The sidechain ends at `on`; the follower needs -tau ln(10^-1.5) = 3.45 tau = 33 ms to
        // fall under the threshold, then the hold keeps the reduction for 100 ms.
        let fall = 1658usize; // 3.4539 time constants of 480 frames
        let released_from = on + w + fall + 4800;
        assert!((db[released_from - 50] + 12.0).abs() < 1e-4, "held");
        // 12 dB in 400 ms: 0.03 dB/ms, so 6 dB after 200 ms.
        let half = released_from + 9600;
        assert!((db[half] + 6.0).abs() < 0.05, "mid-release {}", db[half]);
        assert_eq!(*db.last().unwrap(), 0.0);
    }

    #[test]
    fn the_result_does_not_depend_on_the_block_size() {
        let p = DuckParams::new(t(1), vec![t(2)]);
        let a = run(&p, 0.05, 20_000, 40_000, 4096);
        let b = run(&p, 0.05, 20_000, 40_000, 37);
        let c = run(&p, 0.05, 20_000, 40_000, 1);
        assert_eq!(a, b);
        assert_eq!(a, c);
    }

    #[test]
    fn a_silent_sidechain_changes_no_sample() {
        let p = DuckParams::new(t(1), vec![t(2)]);
        let db = run(&p, 0.0, 10_000, 10_000, 480);
        assert!(db.iter().all(|&d| d == 0.0));
        // And below the threshold: 0.001 is -60 dB.
        let db = run(&p, 0.001, 20_000, 10_000, 480);
        assert!(db.iter().all(|&d| d == 0.0));
    }

    #[test]
    fn a_short_gap_keeps_the_music_down_and_a_long_one_lets_it_rise() {
        let p = DuckParams {
            lookahead_ms: 0.0,
            ..DuckParams::new(t(1), vec![t(2)])
        };
        let gap = |ms: usize| {
            // Phrase of 500 ms, gap, phrase of 500 ms; report the deepest point of the gap.
            let mut stage =
                DuckStage::new(RATE, 4096, [t(1), t(2)], std::slice::from_ref(&p), false);
            let phrase = 24_000;
            let gap = ms * 48;
            let total = phrase * 2 + gap;
            let mut db = Vec::new();
            for start in (0..total).step_by(480) {
                let n = 480.min(total - start);
                stage.begin(n);
                let voice: Vec<f32> = (start..start + n)
                    .flat_map(|i| {
                        if i < phrase || i >= phrase + gap {
                            [0.1; 2]
                        } else {
                            [0.0; 2]
                        }
                    })
                    .collect();
                stage.push(0, &vec![1.0; n * 2]);
                stage.push(1, &voice);
                let mut out = vec![0.0; n * 2];
                stage.finish(n, &mut out);
                db.extend(
                    stage
                        .applied(0, n)
                        .iter()
                        .map(|&g| 20.0 * f64::from(g).log10()),
                );
            }
            let w = DuckStage::window_frames(RATE);
            // The lowest the reduction got back to (its shallowest) between the phrases.
            db[phrase + w..phrase + gap + w]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max)
        };
        assert!((gap(100) + 12.0).abs() < 1e-4, "a 100 ms gap: stays down");
        // 400 ms gap: hold ends 100 ms + 33 ms after the phrase, so the music gets (400 - 133)
        // ms of release at 0.03 dB/ms = 8.0 dB back.
        let back = gap(400);
        assert!((back + 4.0).abs() < 0.2, "a 400 ms gap rises to {back}");
        assert!(gap(2000) > -0.001, "a long gap: all the way back");
    }

    #[test]
    fn a_new_setting_in_the_middle_moves_the_gain_without_a_step() {
        // Pull down 12 dB, then change the reduction to 6 dB while ducked, then the threshold
        // above the signal: the gain moves by at most one slope step per frame.
        let mut p = DuckParams {
            lookahead_ms: 0.0,
            ..DuckParams::new(t(1), vec![t(2)])
        };
        let mut stage = DuckStage::new(RATE, 4096, [t(1), t(2)], std::slice::from_ref(&p), false);
        let mut db = Vec::new();
        for block in 0..300 {
            if block == 100 {
                p.reduction_db = -6.0;
                let mut next =
                    DuckStage::new(RATE, 4096, [t(1), t(2)], std::slice::from_ref(&p), false);
                next.adopt(&mut stage);
                stage = next;
            }
            if block == 200 {
                p.threshold_db = -10.0;
                p.lookahead_ms = 20.0;
                let mut next =
                    DuckStage::new(RATE, 4096, [t(1), t(2)], std::slice::from_ref(&p), false);
                next.adopt(&mut stage);
                stage = next;
            }
            stage.begin(480);
            stage.push(0, &vec![1.0; 960]);
            stage.push(1, &vec![0.1; 960]);
            let mut out = vec![0.0; 960];
            stage.finish(480, &mut out);
            db.extend(
                stage
                    .applied(0, 480)
                    .iter()
                    .map(|&g| 20.0 * f64::from(g).log10()),
            );
        }
        let biggest = db
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f64::max);
        // The release slope is 6 dB over 400 ms = 0.0003125 dB/frame at most, the attack
        // 12 dB over 50 ms = 0.005 dB/frame; the lookahead glide shifts the tap by a frame of
        // gain slope at a time.
        assert!(biggest <= 0.005 + 1e-4, "largest step {biggest} dB");
        // The reduction setting took effect where it was ducked: -12 dB gave way to -6 dB before
        // the threshold change disengaged it.
        assert!(
            (db[199 * 480 + 479] + 6.0).abs() < 1e-3,
            "{}",
            db[199 * 480 + 479]
        );
        assert_eq!(*db.last().unwrap(), 0.0);
    }

    #[test]
    fn the_curve_builder_follows_a_ramp_within_its_tolerance() {
        let mut b = CurveBuilder::new();
        // 0 dB for 1000 samples, a 12 dB ramp down over 2400, flat for 5000.
        let gain_db = |i: i64| -> f64 {
            if i < 1000 {
                0.0
            } else if i < 3400 {
                -12.0 * (i - 1000) as f64 / 2400.0
            } else {
                -12.0
            }
        };
        for i in 0..8400 {
            b.add(i, 10f64.powf(gain_db(i) / 20.0) as f32);
        }
        let curve = b.finish(RATE, 0..8400);
        assert!(curve.points.len() <= 6, "{:?}", curve.points);
        for i in (0..8400).step_by(7) {
            let err = (curve.gr_db_at(i) - gain_db(i)).abs();
            assert!(
                err <= DuckCurve::TOLERANCE_DB + 1e-3,
                "sample {i}: {err} dB"
            );
        }
        assert_eq!(curve.points.first().unwrap().sample, 0);
        assert_eq!(curve.points.last().unwrap().sample, 8399);
    }
}
