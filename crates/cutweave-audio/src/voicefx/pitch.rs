// SPDX-License-Identifier: GPL-3.0-or-later
//! Pitch shifting with Signalsmith Stretch at playback rate 1: the pitch moves, the duration does
//! not.
//!
//! # Determinism
//!
//! The library seeds a random generator from the operating system and uses it only to randomise
//! the phases of a block it stretches by more than 2× (see `stretch.rs`, WP-2D.02). A pitch
//! shift never stretches: the input and output hops are equal, so the time factor of every block
//! is 1, far under that limit, and the generator is never drawn from. The render is therefore a
//! function of the input and the shift alone; `tests/voicefx.rs` renders it twice, on two
//! threads, and compares the samples. Nothing here may change the playback rate of the stretcher
//! without staging it the way `StretchNode` does.
//!
//! # Alignment
//!
//! As in `StretchNode`: the first `input_latency` frames are given as pre-roll (they produce no
//! output) and the first `output_latency` output frames are dropped, so output frame `k` is the
//! effect of input frame `k`. The input is padded with silence to flush the stretcher, and the
//! output is cut to the input's length.

use signalsmith_stretch::Stretch;

/// Frames per call, the same in and out since nothing is stretched.
const BLOCK: usize = 1024;

#[allow(clippy::cast_precision_loss)]
pub(super) fn apply(input: &[f32], rate: u32, cents: i32, keep_formants: bool) -> Vec<f32> {
    let frames = input.len() / 2;
    if cents == 0 || frames == 0 {
        return input.to_vec();
    }
    let mut stretch = Stretch::preset_default(2, rate);
    stretch.set_transpose_factor_semitones(cents as f32 / 100.0, None);
    if keep_formants {
        // A formant factor of 1 with pitch compensation holds the spectral envelope where it
        // was while the harmonics move: the voice rises or falls without growing or shrinking.
        // The library estimates the envelope by smoothing across the harmonics, so it follows a
        // voice well when the harmonics are far enough apart to see it (a fundamental of about
        // 200 Hz and up) and only partly for a deep male voice (see `tests/voicefx.rs`). The
        // crate's `set_formant_base` is not used: it calls the formant-shift setter instead.
        stretch.set_formant_factor(1.0, true);
    }
    let lead = stretch.input_latency();
    let skip = stretch.output_latency();
    let body_frames = (frames + skip).div_ceil(BLOCK) * BLOCK;
    let mut padded = vec![0.0f32; (lead + body_frames) * 2];
    padded[..input.len()].copy_from_slice(input);
    stretch.seek(&padded[..lead * 2], 1.0);
    let mut out = vec![0.0f32; body_frames * 2];
    for (i, o) in padded[lead * 2..]
        .chunks(BLOCK * 2)
        .zip(out.chunks_mut(BLOCK * 2))
    {
        stretch.process(i, o);
    }
    out.drain(..skip * 2);
    out.truncate(input.len());
    out
}
