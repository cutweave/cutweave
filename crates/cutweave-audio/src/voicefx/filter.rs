// SPDX-License-Identifier: GPL-3.0-or-later
//! Butterworth filters as cascades of biquads, in `f64`, for the offline voice effects.
//!
//! The coefficients are the bilinear transform of the analogue prototype (the RBJ cookbook form),
//! so a cascade of order `n` has the textbook magnitude `1 / sqrt(1 + (f / fc)^(2n))` for a
//! low-pass and the mirror image for a high-pass. The tests of the telephone effect measure that
//! the cascade really attenuates as claimed rather than trusting the formula.

use std::f64::consts::PI;

/// What a cascade lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    LowPass,
    HighPass,
}

/// One second-order section in transposed direct form II.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(shape: Shape, rate: f64, cutoff: f64, q: f64) -> Biquad {
        let w0 = 2.0 * PI * cutoff / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = match shape {
            Shape::LowPass => {
                let half = (1.0 - cos) / 2.0;
                (half, 2.0 * half, half)
            }
            Shape::HighPass => {
                let half = f64::midpoint(1.0, cos);
                (half, -2.0 * half, half)
            }
        };
        Biquad {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// A Butterworth filter of even `order` (two poles per section) for one channel.
#[derive(Clone, Debug)]
pub(super) struct Cascade {
    sections: Vec<Biquad>,
}

impl Cascade {
    /// A filter of `shape` with its -3 dB point at `cutoff` Hz. `order` is rounded down to an
    /// even number, at least 2.
    pub(super) fn butterworth(shape: Shape, order: usize, rate: u32, cutoff: f64) -> Cascade {
        let pairs = (order / 2).max(1);
        let sections = (0..pairs)
            .map(|k| {
                // The poles of the prototype sit at angles (2k + 1)π / 2n from the imaginary
                // axis, which makes each section's Q the reciprocal of twice their sine.
                #[allow(clippy::cast_precision_loss)]
                let angle = PI * (2 * k + 1) as f64 / (4 * pairs) as f64;
                Biquad::new(shape, f64::from(rate), cutoff, 1.0 / (2.0 * angle.sin()))
            })
            .collect();
        Cascade { sections }
    }

    pub(super) fn tick(&mut self, x: f64) -> f64 {
        self.sections.iter_mut().fold(x, |v, s| s.tick(v))
    }
}
