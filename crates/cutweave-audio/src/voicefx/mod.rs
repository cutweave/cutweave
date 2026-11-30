// SPDX-License-Identifier: GPL-3.0-or-later
//! Voice effects (WP-2E.07): pitch, chipmunk, deep, robot, echo and telephone, as offline DSP.
//!
//! # Where this runs
//!
//! **Not in the audio callback, and not in the mixer's lane workers.** "Offline" in WP-2E.07
//! means a clip with an effect is rendered once, by a background job, over its whole source
//! range, into a WAV in the cache folder; the mixer then plays that file like any other source
//! and the callback never sees an effect. [`render`] is the job's body: it takes the decoded
//! range as one buffer and returns the effect's output as another, so it allocates freely (the
//! output, the stretcher, a delay line, filter state) and is never to be called from
//! [`crate::Mixer::render`]. The only things that touch the real-time path are the plain file
//! sources the mixer already plays; this module adds no node to the graph.
//!
//! # Determinism
//!
//! Preview and export must play the same samples, so a render is a pure function of the input
//! samples, the rate and the effect: no random seed from the operating system (the noise of the
//! telephone is a fixed-seed generator; the pitch shifter is run at playback rate 1 where the
//! stretch library never draws from its OS-seeded generator, see [`pitch`]), no dependence on
//! thread or timing. `tests/voicefx.rs` renders every effect twice, on different threads, and
//! compares the samples bit for bit.
//!
//! # Parameters and cache keys
//!
//! Parameters are whole numbers in the unit that suits them (cents, tenths of a hertz,
//! permille), so two effects are equal exactly when their [`key`](VoiceFx::key)s are, with no
//! floating-point formatting in a cache key.

mod cache;
mod echo;
mod filter;
mod pitch;
mod robot;
mod source;
mod telephone;

pub use cache::{Served, VoiceFxCache, VoiceFxKey};
pub use echo::MAX_TAIL_SECS;
pub use source::{Miss, Pending, VoiceFxSources, effect_requests, render_range};
pub use telephone::{HIGH_HZ as TELEPHONE_HIGH_HZ, LOW_HZ as TELEPHONE_LOW_HZ};

use std::fmt::Write as _;

use crate::dsp::CHANNELS;

/// The widest pitch shift, in cents (12 semitones either way).
pub const MAX_PITCH_CENTS: i32 = 1200;
/// The chipmunk preset: seven semitones up.
pub const CHIPMUNK_CENTS: i32 = 700;
/// The deep preset: six semitones down.
pub const DEEP_CENTS: i32 = -600;
/// The slowest robot carrier, in tenths of a hertz (50 Hz).
pub const MIN_ROBOT_TENTHS_HZ: u16 = 500;
/// The fastest robot carrier, in tenths of a hertz (150 Hz).
pub const MAX_ROBOT_TENTHS_HZ: u16 = 1500;
/// The shortest echo delay, in milliseconds.
pub const MIN_ECHO_MS: u16 = 50;
/// The longest echo delay, in milliseconds.
pub const MAX_ECHO_MS: u16 = 1000;
/// The largest echo feedback, in permille: under 1 so the repeats always die away.
pub const MAX_FEEDBACK_PERMILLE: u16 = 950;
/// The quietest telephone line noise, in dBFS.
pub const MIN_NOISE_DB: i8 = -60;
/// The loudest telephone line noise, in dBFS.
pub const MAX_NOISE_DB: i8 = -20;

/// A voice effect and its parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceFx {
    /// No effect: the render is the input.
    None,
    /// A pitch shift of `cents` (±1200) at the original duration.
    Pitch {
        /// The shift in cents (hundredths of a semitone).
        cents: i32,
        /// Keep the spectral envelope (the formants) where it was, so the voice keeps its
        /// character; off, the whole spectrum moves and a rise sounds smaller, a fall larger.
        keep_formants: bool,
    },
    /// [`CHIPMUNK_CENTS`] up, formants moving with the pitch.
    Chipmunk,
    /// [`DEEP_CENTS`] down, formants moving with the pitch.
    Deep,
    /// Ring modulation plus a short comb.
    Robot {
        /// The carrier in tenths of a hertz, 500 to 1500.
        carrier_tenths_hz: u16,
        /// How much of the effect, 0 (none) to 1000 (full), in permille.
        intensity_permille: u16,
    },
    /// A feedback delay.
    Echo {
        /// The delay between repeats, 50 to 1000 ms.
        delay_ms: u16,
        /// How much of each repeat feeds the next, 0 to 950 permille.
        feedback_permille: u16,
        /// The level of the repeats against the dry voice, 0 to 1000 permille.
        mix_permille: u16,
        /// Let the repeats run on past the end of the clip (at most [`MAX_TAIL_SECS`]); off, they
        /// are cut where the clip ends.
        tail: bool,
    },
    /// A band-pass of 300 to 3400 Hz with a mild soft clip.
    Telephone {
        /// Line noise at this level in dBFS (`-60..=-20`), or none.
        noise_db: Option<i8>,
    },
}

/// A parameter outside its range.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{what} must be {range}")]
pub struct VoiceFxError {
    /// The parameter.
    pub what: &'static str,
    /// Its allowed range, in words.
    pub range: &'static str,
}

fn check(ok: bool, what: &'static str, range: &'static str) -> Result<(), VoiceFxError> {
    if ok {
        Ok(())
    } else {
        Err(VoiceFxError { what, range })
    }
}

/// `value` scaled by `scale`, rounded, and held in `lo..=hi` (NaN is `lo`'s neighbour at zero).
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn scaled(value: f64, scale: f64, lo: i64, hi: i64) -> i64 {
    if value.is_nan() {
        return 0i64.clamp(lo, hi);
    }
    ((value * scale).round().clamp(lo as f64, hi as f64)) as i64
}

impl VoiceFx {
    /// The effect of a document's [`VoiceEffect`]: the person's units turned into the whole
    /// numbers the render and its cache key use, held inside their ranges (a document written by
    /// hand or by another version may hold values the commands would have refused). The echo's
    /// tail is not a document setting yet, so it is off.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn from_model(effect: &cutweave_model::VoiceEffect) -> VoiceFx {
        use cutweave_model::VoiceEffect as M;
        match *effect {
            M::Pitch {
                semitones,
                preserve_formants,
            } => VoiceFx::Pitch {
                cents: scaled(
                    semitones,
                    100.0,
                    -i64::from(MAX_PITCH_CENTS),
                    i64::from(MAX_PITCH_CENTS),
                ) as i32,
                keep_formants: preserve_formants,
            },
            M::Chipmunk => VoiceFx::Chipmunk,
            M::Deep => VoiceFx::Deep,
            M::Robot {
                carrier_hz,
                intensity,
            } => VoiceFx::Robot {
                carrier_tenths_hz: scaled(
                    carrier_hz,
                    10.0,
                    i64::from(MIN_ROBOT_TENTHS_HZ),
                    i64::from(MAX_ROBOT_TENTHS_HZ),
                ) as u16,
                intensity_permille: scaled(intensity, 1000.0, 0, 1000) as u16,
            },
            M::Echo {
                delay_ms,
                feedback,
                mix,
            } => VoiceFx::Echo {
                delay_ms: delay_ms.clamp(u32::from(MIN_ECHO_MS), u32::from(MAX_ECHO_MS)) as u16,
                feedback_permille: scaled(feedback, 1000.0, 0, i64::from(MAX_FEEDBACK_PERMILLE))
                    as u16,
                mix_permille: scaled(mix, 1000.0, 0, 1000) as u16,
                tail: false,
            },
            M::Telephone { noise_db } => VoiceFx::Telephone {
                noise_db: noise_db.map(|db| {
                    scaled(db, 1.0, i64::from(MIN_NOISE_DB), i64::from(MAX_NOISE_DB)) as i8
                }),
            },
        }
    }

    /// The effect's name in commands, jobs and cache keys.
    #[must_use]
    pub const fn id(&self) -> &'static str {
        match self {
            VoiceFx::None => "none",
            VoiceFx::Pitch { .. } => "pitch",
            VoiceFx::Chipmunk => "chipmunk",
            VoiceFx::Deep => "deep",
            VoiceFx::Robot { .. } => "robot",
            VoiceFx::Echo { .. } => "echo",
            VoiceFx::Telephone { .. } => "telephone",
        }
    }

    /// Whether every parameter is inside its range.
    ///
    /// # Errors
    /// The first parameter that is not.
    pub fn validate(&self) -> Result<(), VoiceFxError> {
        match *self {
            VoiceFx::None | VoiceFx::Chipmunk | VoiceFx::Deep => Ok(()),
            VoiceFx::Pitch { cents, .. } => check(
                cents.abs() <= MAX_PITCH_CENTS,
                "pitch",
                "between -12 and +12 semitones",
            ),
            VoiceFx::Robot {
                carrier_tenths_hz,
                intensity_permille,
            } => {
                check(
                    (MIN_ROBOT_TENTHS_HZ..=MAX_ROBOT_TENTHS_HZ).contains(&carrier_tenths_hz),
                    "carrier",
                    "between 50 and 150 Hz",
                )?;
                check(intensity_permille <= 1000, "intensity", "between 0 and 1")
            }
            VoiceFx::Echo {
                delay_ms,
                feedback_permille,
                mix_permille,
                ..
            } => {
                check(
                    (MIN_ECHO_MS..=MAX_ECHO_MS).contains(&delay_ms),
                    "delay",
                    "between 50 and 1000 ms",
                )?;
                check(
                    feedback_permille <= MAX_FEEDBACK_PERMILLE,
                    "feedback",
                    "between 0 and 0.95",
                )?;
                check(mix_permille <= 1000, "mix", "between 0 and 1")
            }
            VoiceFx::Telephone { noise_db } => check(
                noise_db.is_none_or(|db| (MIN_NOISE_DB..=MAX_NOISE_DB).contains(&db)),
                "noise",
                "between -60 and -20 dBFS",
            ),
        }
    }

    /// The effect as a string that is equal for equal effects and different for different ones:
    /// the part of a cache key that says what was done to the audio.
    #[must_use]
    pub fn key(&self) -> String {
        let mut key = String::from(self.id());
        // Writing to a `String` cannot fail.
        let _ = match *self {
            VoiceFx::None | VoiceFx::Chipmunk | VoiceFx::Deep => Ok(()),
            VoiceFx::Pitch {
                cents,
                keep_formants,
            } => write!(key, "/cents={cents}/formants={}", u8::from(keep_formants)),
            VoiceFx::Robot {
                carrier_tenths_hz,
                intensity_permille,
            } => write!(
                key,
                "/carrier={carrier_tenths_hz}/intensity={intensity_permille}"
            ),
            VoiceFx::Echo {
                delay_ms,
                feedback_permille,
                mix_permille,
                tail,
            } => write!(
                key,
                "/delay={delay_ms}/feedback={feedback_permille}/mix={mix_permille}/tail={}",
                u8::from(tail)
            ),
            VoiceFx::Telephone { noise_db } => match noise_db {
                Some(db) => write!(key, "/noise={db}"),
                None => write!(key, "/noise=off"),
            },
        };
        key
    }

    /// Frames the render is longer than its input: the echo's tail when it is on, else none.
    #[must_use]
    pub fn tail_frames(&self, rate: u32) -> usize {
        match *self {
            VoiceFx::Echo {
                delay_ms,
                feedback_permille,
                mix_permille,
                tail: true,
            } => echo::tail_frames(rate, delay_ms, feedback_permille, mix_permille),
            _ => 0,
        }
    }
}

/// Renders `effect` over `input` (interleaved stereo at `rate` Hz) and returns the result, which
/// is `input.len() / 2 + effect.tail_frames(rate)` frames long: every effect keeps the clip's
/// duration, and only an echo with its tail on extends it.
///
/// Parameters outside their range are clamped into it; [`VoiceFx::validate`] is how a command
/// refuses them before they get here. A trailing partial frame in `input` is ignored.
///
/// This allocates and takes as long as the audio is (a few seconds for a minute with a pitch
/// shift); it belongs on a job thread, never on the real-time one.
#[must_use]
pub fn render(effect: VoiceFx, rate: u32, input: &[f32]) -> Vec<f32> {
    let input = &input[..input.len() / CHANNELS * CHANNELS];
    match effect {
        VoiceFx::None => input.to_vec(),
        VoiceFx::Pitch {
            cents,
            keep_formants,
        } => pitch::apply(
            input,
            rate,
            cents.clamp(-MAX_PITCH_CENTS, MAX_PITCH_CENTS),
            keep_formants,
        ),
        VoiceFx::Chipmunk => pitch::apply(input, rate, CHIPMUNK_CENTS, false),
        VoiceFx::Deep => pitch::apply(input, rate, DEEP_CENTS, false),
        VoiceFx::Robot {
            carrier_tenths_hz,
            intensity_permille,
        } => robot::apply(
            input,
            rate,
            carrier_tenths_hz.clamp(MIN_ROBOT_TENTHS_HZ, MAX_ROBOT_TENTHS_HZ),
            intensity_permille.min(1000),
        ),
        VoiceFx::Echo {
            delay_ms,
            feedback_permille,
            mix_permille,
            tail,
        } => {
            let (delay_ms, feedback_permille, mix_permille) = (
                delay_ms.clamp(MIN_ECHO_MS, MAX_ECHO_MS),
                feedback_permille.min(MAX_FEEDBACK_PERMILLE),
                mix_permille.min(1000),
            );
            let tail_frames = if tail {
                echo::tail_frames(rate, delay_ms, feedback_permille, mix_permille)
            } else {
                0
            };
            echo::apply(
                input,
                rate,
                delay_ms,
                feedback_permille,
                mix_permille,
                tail_frames,
            )
        }
        VoiceFx::Telephone { noise_db } => telephone::apply(
            input,
            rate,
            noise_db.map(|db| db.clamp(MIN_NOISE_DB, MAX_NOISE_DB)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_effects_share_a_key_and_any_change_makes_another() {
        let echo = |delay_ms, feedback_permille, mix_permille, tail| VoiceFx::Echo {
            delay_ms,
            feedback_permille,
            mix_permille,
            tail,
        };
        let base = echo(300, 400, 500, false);
        assert_eq!(base.key(), echo(300, 400, 500, false).key());
        for other in [
            echo(301, 400, 500, false),
            echo(300, 401, 500, false),
            echo(300, 400, 501, false),
            echo(300, 400, 500, true),
        ] {
            assert_ne!(base.key(), other.key(), "{other:?}");
        }
        assert_ne!(VoiceFx::Chipmunk.key(), VoiceFx::Deep.key());
        // A preset is its own effect, not a pitch with numbers that happen to match: the id is
        // what the clip shows and the command stores.
        assert_ne!(
            VoiceFx::Chipmunk.key(),
            VoiceFx::Pitch {
                cents: CHIPMUNK_CENTS,
                keep_formants: false
            }
            .key()
        );
    }

    #[test]
    fn ranges_are_the_wbs_ones() {
        let pitch = |cents| VoiceFx::Pitch {
            cents,
            keep_formants: true,
        };
        assert!(pitch(1200).validate().is_ok() && pitch(-1200).validate().is_ok());
        assert!(pitch(1201).validate().is_err() && pitch(-1201).validate().is_err());
        let robot = |c, i| VoiceFx::Robot {
            carrier_tenths_hz: c,
            intensity_permille: i,
        };
        assert!(robot(500, 0).validate().is_ok() && robot(1500, 1000).validate().is_ok());
        assert!(robot(499, 0).validate().is_err() && robot(1501, 0).validate().is_err());
        assert!(robot(500, 1001).validate().is_err());
        let echo = |d, f, m| VoiceFx::Echo {
            delay_ms: d,
            feedback_permille: f,
            mix_permille: m,
            tail: false,
        };
        assert!(echo(50, 0, 0).validate().is_ok() && echo(1000, 950, 1000).validate().is_ok());
        assert!(echo(49, 0, 0).validate().is_err() && echo(1001, 0, 0).validate().is_err());
        assert!(echo(100, 951, 0).validate().is_err());
        assert!(
            VoiceFx::Telephone {
                noise_db: Some(-61)
            }
            .validate()
            .is_err()
        );
        assert!(
            VoiceFx::Telephone {
                noise_db: Some(-20)
            }
            .validate()
            .is_ok()
        );
    }
}
