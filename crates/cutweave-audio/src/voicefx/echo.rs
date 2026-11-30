// SPDX-License-Identifier: GPL-3.0-or-later
//! The echo: a feedback delay line whose repeats are added to the untouched signal.
//!
//! The wet path is `w[n] = x[n - D] + feedback · w[n - D]` and the output `x[n] + mix · w[n]`, so
//! the dry signal is never attenuated and repeat `k` of an impulse of height 1 stands exactly
//! `k · D` frames later at `mix · feedback^(k-1)`. The delay is a whole number of frames, which
//! is what makes "at the configured delay, to the frame" a property of the code and not of an
//! interpolation.

/// Repeats below this fraction of the input end the tail (−80 dB).
const TAIL_FLOOR: f64 = 1e-4;

/// The most the tail extends a clip, in seconds (WP-2E.07).
pub const MAX_TAIL_SECS: u32 = 8;

/// The delay in whole frames, at least one.
pub(super) fn delay_frames(rate: u32, delay_ms: u16) -> usize {
    let frames = (u64::from(rate) * u64::from(delay_ms) + 500) / 1000;
    usize::try_from(frames).unwrap_or(usize::MAX).max(1)
}

/// Frames the tail runs on past the end of the input: the first repeat and then as many more as
/// it takes to fall under −80 dB, at most [`MAX_TAIL_SECS`]. None without an audible wet signal.
pub(super) fn tail_frames(
    rate: u32,
    delay_ms: u16,
    feedback_permille: u16,
    mix_permille: u16,
) -> usize {
    if mix_permille == 0 {
        return 0;
    }
    let delay = delay_frames(rate, delay_ms);
    let fb = f64::from(feedback_permille) / 1000.0;
    // Repeat `k + 1` is `fb^k` of the first, so the last one at or above the floor is the one with
    // `k = floor(ln floor / ln fb)`; the tail holds it and everything before.
    let more = if fb <= 0.0 {
        0.0
    } else {
        (TAIL_FLOOR.ln() / fb.ln()).floor().max(0.0)
    };
    let cap = u64::from(rate) * u64::from(MAX_TAIL_SECS);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let frames = ((1.0 + more) * delay as f64).min(cap as f64) as usize;
    frames
}

/// Applies the echo to interleaved stereo `input`, producing `input.len() / 2 + tail` frames.
pub(super) fn apply(
    input: &[f32],
    rate: u32,
    delay_ms: u16,
    feedback_permille: u16,
    mix_permille: u16,
    tail: usize,
) -> Vec<f32> {
    let delay = delay_frames(rate, delay_ms);
    let feedback = f64::from(feedback_permille) / 1000.0;
    let mix = f64::from(mix_permille) / 1000.0;
    let frames = input.len() / 2;
    let total = frames + tail;
    let mut out = vec![0.0f32; total * 2];
    out[..input.len()].copy_from_slice(input);
    if mix == 0.0 {
        return out;
    }
    // The wet line of one channel at every output frame, built in order so the feedback term
    // `wet[n - D]` is always known by the time it is read.
    let mut wet = vec![0.0f64; total];
    for ch in 0..2 {
        wet.fill(0.0);
        for n in delay..total {
            let heard = if n - delay < frames {
                f64::from(input[(n - delay) * 2 + ch])
            } else {
                0.0
            };
            wet[n] = heard + feedback * wet[n - delay];
            let at = n * 2 + ch;
            #[allow(clippy::cast_possible_truncation)]
            {
                out[at] = (f64::from(out[at]) + mix * wet[n]) as f32;
            }
        }
    }
    out
}
