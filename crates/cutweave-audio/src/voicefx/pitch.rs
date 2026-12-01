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
        // The library finds the envelope by smoothing across the harmonics, so it follows a
        // voice whose harmonics are far enough apart to see it (a fundamental from about
        // 200 Hz up) and only partly a deep one: on a synthetic vowel with its formant at
        // 1200 Hz shifted up seven semitones, the envelope centre ends at 1245 Hz with the
        // option (1201 Hz before) and 1798 Hz without at 200 Hz, but 1653 Hz against 1798 Hz at
        // 110 Hz (`tests/voicefx.rs` holds the 200 Hz case; the lower figures were measured the same
        // way by hand and are in the WBS "as built" note).
        //
        // Do not "improve" this with the crate's `Stretch::signalsmith_stretch_set_formant_base`:
        // its wrapper (`wrapper.cpp`, `signalsmith_stretch_set_formant_base`) calls
        // `setFormantSemitones(frequency)` instead of `setFormantBase`, so passing a pitch of
        // 150 sets a formant shift of 150 semitones, and the render had no spectral peaks left to
        // measure (seen with signalsmith-stretch 0.1.3; an upstream bug, to go with #309).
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
