// SPDX-License-Identifier: GPL-3.0-or-later
//! The telephone: a mild soft clip, optional line noise and a band-pass of 300 to 3400 Hz.
//!
//! The clip and the noise come first so that the band-pass also removes the harmonics the clip
//! makes and shapes the noise like the rest of the line: what leaves is inside the band. The
//! edges are steep (a 10th-order high-pass at 300 Hz, an 18th-order low-pass at 3400 Hz) because
//! the effect is judged by how little there is outside the band: at least 24 dB down at 200 Hz
//! and at 4 kHz, which a gentler filter cannot do with its corners where the standard puts them.

use super::filter::{Cascade, Shape};

/// The low edge of the band, in Hz.
pub const LOW_HZ: f64 = 300.0;
/// The high edge of the band, in Hz.
pub const HIGH_HZ: f64 = 3400.0;
const HIGH_PASS_ORDER: usize = 10;
const LOW_PASS_ORDER: usize = 18;
/// The soft clip's drive: `tanh(drive · x) / tanh(drive)` keeps ±1 at ±1 and bends the peaks.
const DRIVE: f64 = 1.5;

/// A fixed-seed noise source (xorshift64*), so the noise of a render is always the same.
struct Noise(u64);

impl Noise {
    #[allow(clippy::cast_precision_loss)]
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        bits as f64 / (1u64 << 52) as f64 - 1.0
    }
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn apply(input: &[f32], rate: u32, noise_db: Option<i8>) -> Vec<f32> {
    let noise_gain = noise_db.map(|db| 10f64.powf(f64::from(db) / 20.0));
    let norm = DRIVE.tanh();
    let mut out = vec![0.0f32; input.len()];
    for ch in 0..2usize {
        let mut high = Cascade::butterworth(Shape::HighPass, HIGH_PASS_ORDER, rate, LOW_HZ);
        let mut low = Cascade::butterworth(Shape::LowPass, LOW_PASS_ORDER, rate, HIGH_HZ);
        // Each channel has its own line noise, seeded the same way every time.
        let mut noise = Noise(0x9E37_79B9_7F4A_7C15 ^ (ch as u64 + 1));
        for n in 0..input.len() / 2 {
            let x = f64::from(input[n * 2 + ch]);
            let mut v = (DRIVE * x).tanh() / norm;
            if let Some(g) = noise_gain {
                v += g * noise.next();
            }
            out[n * 2 + ch] = low.tick(high.tick(v)) as f32;
        }
    }
    out
}
