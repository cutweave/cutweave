// SPDX-License-Identifier: GPL-3.0-or-later
//! The time-stretch node (WP-2D.02): a clip at speed `s` that keeps its pitch. It plays the same
//! source `s` times as fast without moving the pitch, using Signalsmith Stretch
//! (`signalsmith-stretch`, MIT; arch §9).
//!
//! # Where it runs and what it allocates
//!
//! A [`StretchNode`] is part of a clip's source chain ([`crate::voice`]), so it only ever runs on
//! a mixer worker thread (or in the offline mixdown), never in the audio callback; the callback
//! reads finished frames from the lane rings and never sees this type. That is what makes the
//! allocations below safe. The node allocates:
//!
//! * once, in [`StretchNode::new`]: the stretcher itself (its FFT frames and history, on the C++
//!   heap) and this node's block buffers;
//! * a few times early on, while the pending-input and scratch vectors grow to their working size
//!   (a block of input plus whatever one `process` call adds); after that the vectors are reused
//!   and `process` allocates nothing in Rust. The C++ side resizes a temporary buffer inside the
//!   library on its first calls and then keeps that capacity.
//!
//! # Speed changes
//!
//! A node has one fixed speed for its whole life. A speed change during playback is an edit like
//! any other: the new plan has a new clip with the new speed, the mixer opens a fresh voice for it
//! at the edit's sample ([`MixerConfig::edit_latency_ms`](crate::MixerConfig) ahead of the
//! playhead) while the old lane keeps playing from its ring until then, and the new node primes
//! itself on the worker. There is no ramp from one speed to another and no state to carry over.
//! A seek is the same: a new voice, a freshly primed node.
//!
//! # Alignment
//!
//! Signalsmith delays its output: the effect is centred `input_latency` frames behind the input
//! and the output comes `output_latency` frames after that. The node removes both, the way the
//! library's own `exact` does: the first `input_latency` input frames are taken as pre-roll (they
//! produce no output) and the first `output_latency` output frames are dropped. Output frame 0 is then the source at
//! the position the node was started on, and output frame `k` is the source at `k × speed`, to
//! the frame. Nothing accumulates: the frames out per block of input are `floor((k+1)·B/s) −
//! floor(k·B/s)` from the exact fraction, so after 60 s the offset is as it was after 1 s.
//!
//! # Determinism
//!
//! The same input and speed give the same samples, run after run, which export needs to match
//! preview. The library seeds a random generator from the operating system and, when it
//! stretches by more than 2× at a block, randomises the phases of that block with it. A slowdown
//! near or past 0.5× would therefore differ between runs. The node never asks one stretcher to
//! go slower than 0.55×: slower speeds are split into stages of 0.6× and the remainder (two
//! stages down to 0.36×, three down to 0.25×), each of which stays in the range where the
//! library is deterministic. Its cost is the extra stages' CPU and a little more smearing of
//! transients at the slowest speeds.

use cutweave_model::Speed;
use signalsmith_stretch::Stretch;

use crate::dsp::CHANNELS;

/// Input frames a stage takes per step. Fixed, so the output sizes (and with them the samples) do
/// not depend on how the caller slices its input.
const BLOCK: usize = 1024;

/// A single stage never goes slower than this (11/20): above it the library is deterministic with
/// a margin for the rounding of its hop sizes.
const SLOWEST_STAGE: (u64, u64) = (11, 20);
/// The speed of the leading stages of a slow cascade (3/5).
const CASCADE_STAGE: (u64, u64) = (3, 5);
/// Below this (9/25: two cascade stages of 3/5 leave a remainder under 0.6) a third stage is needed.
const TWO_STAGE_FLOOR: (u64, u64) = (9, 25);

/// The speeds that keep their pitch: 0.25× to 4× (`speed` outside it quality degrades, so the
/// audio then plays by resampling and the pitch follows the speed). Normal speed needs no node.
#[must_use]
pub fn preserves_pitch(speed: Speed) -> bool {
    !speed.is_one() && speed.keeps_pitch_in_range()
}

/// `a/b` is at least `c/d`.
fn at_least(a: u64, b: u64, (c, d): (u64, u64)) -> bool {
    a * d >= c * b
}

/// The stages that make `speed` (num/den, in `0.25..=4`) out of steps the library handles
/// deterministically: input frames per output frame, as fractions.
fn stage_speeds(num: u64, den: u64) -> Vec<(u64, u64)> {
    if at_least(num, den, SLOWEST_STAGE) {
        vec![(num, den)]
    } else if at_least(num, den, TWO_STAGE_FLOOR) {
        vec![
            CASCADE_STAGE,
            (num * CASCADE_STAGE.1, den * CASCADE_STAGE.0),
        ]
    } else {
        vec![
            CASCADE_STAGE,
            CASCADE_STAGE,
            (
                num * CASCADE_STAGE.1 * CASCADE_STAGE.1,
                den * CASCADE_STAGE.0 * CASCADE_STAGE.0,
            ),
        ]
    }
}

/// One stretcher at one fixed speed, fed and drained in fixed blocks.
struct Stage {
    stretch: Stretch,
    /// Input frames per output frame, `num / den`.
    num: u64,
    den: u64,
    /// Input not yet taken, interleaved stereo.
    pending: Vec<f32>,
    /// One block of output.
    scratch: Vec<f32>,
    /// Blocks processed so far.
    block: u64,
    /// Whether the pre-roll was given.
    primed: bool,
    /// Frames of pre-roll the stretcher wants before the first block.
    input_latency: usize,
    /// Output frames still to drop (the stretcher's output latency).
    skip: usize,
}

impl Stage {
    fn new(rate: u32, (num, den): (u64, u64)) -> Stage {
        let stretch = Stretch::preset_default(u32::try_from(CHANNELS).unwrap_or(2), rate);
        let input_latency = stretch.input_latency();
        let skip = stretch.output_latency();
        Stage {
            stretch,
            num,
            den,
            pending: Vec::with_capacity((BLOCK + input_latency) * CHANNELS * 2),
            scratch: Vec::new(),
            block: 0,
            primed: false,
            input_latency,
            skip,
        }
    }

    /// Output frames before block `k` of input: `floor(k · BLOCK · den / num)`.
    fn out_before(&self, k: u64) -> u64 {
        let frames = u128::from(k) * BLOCK as u128 * u128::from(self.den) / u128::from(self.num);
        u64::try_from(frames).unwrap_or(u64::MAX)
    }

    /// Takes `input` and appends the frames it completes to `out`.
    fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.pending.extend_from_slice(input);
        let mut at = 0;
        if !self.primed {
            let want = self.input_latency * CHANNELS;
            if self.pending.len() < want {
                return;
            }
            // The terms are a few million at most, far inside what `f64` holds exactly.
            #[allow(clippy::cast_precision_loss)]
            let rate = self.num as f64 / self.den as f64;
            self.stretch.seek(&self.pending[..want], rate);
            at = want;
            self.primed = true;
        }
        while self.pending.len() - at >= BLOCK * CHANNELS {
            let frames =
                usize::try_from(self.out_before(self.block + 1) - self.out_before(self.block))
                    .unwrap_or(0);
            self.scratch.resize(frames * CHANNELS, 0.0);
            self.stretch
                .process(&self.pending[at..at + BLOCK * CHANNELS], &mut self.scratch);
            let drop = self.skip.min(frames);
            self.skip -= drop;
            out.extend_from_slice(&self.scratch[drop * CHANNELS..]);
            self.block += 1;
            at += BLOCK * CHANNELS;
        }
        self.pending.drain(..at);
    }
}

/// Pitch-preserving time-stretch of interleaved stereo at one fixed speed.
///
/// Feed it source frames with [`process`](StretchNode::process); it appends output frames that
/// play the source at `speed` with its pitch intact. Output frame 0 is the first source frame
/// given, and output frame `k` the source `k × speed` frames on. Output arrives in whole blocks,
/// after about a tenth of a second of input (the stretcher's analysis window), so a caller keeps
/// feeding until it has enough. The frames out depend only on the frames in and the speed, not on
/// how the input is cut into calls.
pub struct StretchNode {
    stages: Vec<Stage>,
    /// What the stage before wrote, which the next one reads (a cascade only).
    carry: Vec<f32>,
    next: Vec<f32>,
    speed: Speed,
}

impl StretchNode {
    /// A node for stereo audio at `rate` Hz, playing at `speed` (`preserves_pitch(speed)`; any
    /// other speed is clamped into 0.25× to 4×).
    #[must_use]
    pub fn new(rate: u32, speed: Speed) -> StretchNode {
        let (mut num, mut den) = (u64::from(speed.num()), u64::from(speed.den()));
        if !at_least(num, den, (1, 4)) {
            (num, den) = (1, 4);
        } else if num > 4 * den {
            (num, den) = (4, 1);
        }
        StretchNode {
            stages: stage_speeds(num, den)
                .into_iter()
                .map(|s| Stage::new(rate, s))
                .collect(),
            carry: Vec::new(),
            next: Vec::new(),
            speed,
        }
    }

    /// The speed the node plays at.
    #[must_use]
    pub fn speed(&self) -> Speed {
        self.speed
    }

    /// Takes `input` (whole stereo frames) and appends the output frames it completes to `out`.
    /// The first output arrives once the stretcher has seen its pre-roll and a block.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        debug_assert_eq!(input.len() % CHANNELS, 0);
        let Some((last, leading)) = self.stages.split_last_mut() else {
            return;
        };
        if leading.is_empty() {
            last.push(input, out);
            return;
        }
        // A cascade: each stage's output is the next one's input, passed through two buffers
        // that swap roles after every stage.
        self.carry.clear();
        self.carry.extend_from_slice(input);
        for stage in leading {
            self.next.clear();
            stage.push(&self.carry, &mut self.next);
            std::mem::swap(&mut self.carry, &mut self.next);
        }
        last.push(&self.carry, out);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::cast_precision_loss)]

    use super::*;

    #[test]
    fn stages_multiply_to_the_speed_and_never_ask_for_much_slowdown() {
        for den in 1..=40u32 {
            for num in 1..=4 * den {
                let Ok(speed) = Speed::new(num, den) else {
                    continue;
                };
                if !speed.keeps_pitch_in_range() {
                    continue;
                }
                let stages = stage_speeds(u64::from(speed.num()), u64::from(speed.den()));
                let (n, d) = stages
                    .iter()
                    .fold((1u64, 1u64), |(a, b), &(n, d)| (a * n, b * d));
                // Exactly the speed: n/d == num/den.
                assert_eq!(
                    u128::from(n) * u128::from(speed.den()),
                    u128::from(d) * u128::from(speed.num()),
                    "{speed}"
                );
                assert!(stages.len() <= 3, "{speed}");
                for &(n, d) in &stages {
                    assert!(at_least(n, d, SLOWEST_STAGE), "{speed}: stage {n}/{d}");
                }
            }
        }
    }

    /// The output is a function of the input, not of how it is cut into calls, and its length
    /// follows the speed exactly: the frames held back as latency do not grow with the input.
    #[test]
    fn output_does_not_depend_on_the_size_of_the_calls() {
        let signal = |seconds: usize| -> Vec<f32> {
            (0..2 * 48_000 * seconds)
                .map(|i| ((i / 2) as f32 * 0.05).sin() * 0.4)
                .collect()
        };
        let (short, long) = (signal(3), signal(6));
        for (num, den) in [(2, 1), (1, 3), (5, 4)] {
            let speed = Speed::new(num, den).unwrap();
            let run = |input: &[f32], call: usize| {
                let mut node = StretchNode::new(48_000, speed);
                let mut out = Vec::new();
                for piece in input.chunks(2 * call) {
                    node.process(piece, &mut out);
                }
                out
            };
            let whole = run(&short, 1000);
            assert_eq!(whole, run(&short, 1024), "{speed}");
            assert_eq!(whole, run(&short, 333), "{speed}");
            // Three more seconds in give three seconds divided by the speed more out, to within
            // a block of each stage.
            let more = (run(&long, 1000).len() - whole.len()) / 2;
            let expect = 3.0 * 48_000.0 * f64::from(den) / f64::from(num);
            let slack = 3.0 * BLOCK as f64 * f64::from(den) / f64::from(num);
            assert!(
                (expect - more as f64).abs() <= slack,
                "{speed}: {more} vs {expect}"
            );
        }
    }
}
