// SPDX-License-Identifier: GPL-3.0-or-later
//! The robot voice: a ring modulator and a short comb.
//!
//! Multiplying the voice by a sine at `fc` replaces every partial `f` with the pair `f - fc` and
//! `f + fc` and removes `f` itself, which is the metallic, inharmonic sound. The comb adds the
//! voice again a few milliseconds late, which puts regularly spaced notches in the spectrum and
//! gives the hollow tube. `intensity` fades both in: 0 returns the input exactly, 1 is the full
//! ring modulation.

use std::f64::consts::TAU;

/// The comb's delay, in milliseconds.
const COMB_MS: u64 = 4;
/// How much of the delayed ring-modulated voice the comb adds at full intensity.
const COMB_GAIN: f64 = 0.6;

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub(super) fn apply(
    input: &[f32],
    rate: u32,
    carrier_tenths_hz: u16,
    intensity_permille: u16,
) -> Vec<f32> {
    let intensity = f64::from(intensity_permille) / 1000.0;
    let carrier = f64::from(carrier_tenths_hz) / 10.0;
    let comb = COMB_GAIN * intensity;
    let delay = usize::try_from(u64::from(rate) * COMB_MS / 1000).unwrap_or(0);
    let frames = input.len() / 2;
    // The carrier is a function of the frame index, not an accumulated phase, so it does not
    // drift over a long clip.
    let ringed: Vec<f64> = input
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let n = (i / 2) as f64;
            let c = (TAU * carrier * n / f64::from(rate)).sin();
            f64::from(x) * (1.0 - intensity + intensity * c)
        })
        .collect();
    let mut out = vec![0.0f32; input.len()];
    for n in 0..frames {
        for ch in 0..2 {
            let late = if n >= delay {
                ringed[(n - delay) * 2 + ch]
            } else {
                0.0
            };
            out[n * 2 + ch] = ((ringed[n * 2 + ch] + comb * late) / (1.0 + comb)) as f32;
        }
    }
    out
}
