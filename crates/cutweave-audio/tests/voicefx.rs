// SPDX-License-Identifier: GPL-3.0-or-later
//! The voice effects (WP-2E.07), measured on what they produce: a shifted tone's frequency, the
//! spectral envelope of a shifted vowel-like sound with and without formant preservation, the
//! sidebands of the ring modulator, the repeats of an echoed impulse, the spectrum of the
//! telephone, and that every render is the same samples every time.
//!
//! The analysis is written here (the FFT is the test helper of the mixer's own tests, a plain
//! radix-2 one): the effects are never asked how they think they did. Every expected value
//! comes from the signal put in and the parameter set.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

mod common;

use std::f64::consts::TAU;
use std::time::Instant;

use common::{fft, fundamental_hz, left, rms};
use cutweave_audio::SourceFactory;
use cutweave_audio::voicefx::{
    Miss, Pending, Served, VoiceFx, VoiceFxCache, VoiceFxKey, VoiceFxSources, render, render_range,
};
use cutweave_model::{Time, VoiceEffect};
use std::sync::{Arc, Mutex};

const RATE: u32 = 48_000;

/// Interleaved stereo with `f` of the frame index in both channels.
fn stereo(frames: usize, mut f: impl FnMut(usize) -> f64) -> Vec<f32> {
    (0..frames)
        .flat_map(|n| {
            let v = f(n) as f32;
            [v, v]
        })
        .collect()
}

fn sine(freq: f64, amp: f64, frames: usize) -> Vec<f32> {
    stereo(frames, |n| {
        amp * (TAU * freq * n as f64 / f64::from(RATE)).sin()
    })
}

/// Deterministic white noise in [-amp, amp), a different stream per `seed`.
fn noise(seed: u64, amp: f64, frames: usize) -> Vec<f32> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    stereo(frames, |_| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        amp * ((s >> 11) as f64 / (1u64 << 52) as f64 - 1.0)
    })
}

/// Magnitudes of the Hann-windowed spectrum of the first `2^k ≤ len` samples of `mono`, bins
/// `0..n/2`, and the bin width in Hz.
fn spectrum(mono: &[f32]) -> (Vec<f64>, f64) {
    let n = 1usize << (usize::BITS - 1 - mono.len().leading_zeros());
    let mut re: Vec<f64> = (0..n)
        .map(|i| f64::from(mono[i]) * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()))
        .collect();
    let mut im = vec![0.0; n];
    fft(&mut re, &mut im);
    let mag = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
    (mag, f64::from(RATE) / n as f64)
}

/// The largest magnitude within 3 bins of `hz`: the level of a tone there.
fn level_at(mono: &[f32], hz: f64) -> f64 {
    let (mag, bin) = spectrum(mono);
    let at = (hz / bin).round() as usize;
    mag[at - 3..=at + 3].iter().copied().fold(0.0, f64::max)
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

/// The part of a render between `from` and `to` seconds, left channel.
fn middle(stereo: &[f32], from: f64, to: f64) -> Vec<f32> {
    left(stereo)[(from * f64::from(RATE)) as usize..(to * f64::from(RATE)) as usize].to_vec()
}

fn pitch(cents: i32, keep_formants: bool) -> VoiceFx {
    VoiceFx::Pitch {
        cents,
        keep_formants,
    }
}

// ----- pitch ---------------------------------------------------------------------------------

/// WBS acceptance: +12 semitones on 440 Hz gives 880 ± 4 Hz, -12 gives 220 ± 2 Hz, and the clip
/// is as long as it was.
#[test]
fn an_octave_up_and_down_moves_a_tone_to_880_and_220_hz() {
    let input = sine(440.0, 0.5, 2 * RATE as usize);
    for (cents, expect, tolerance) in [(1200, 880.0, 4.0), (-1200, 220.0, 2.0)] {
        let out = render(pitch(cents, false), RATE, &input);
        assert_eq!(out.len(), input.len(), "duration is unchanged");
        let hz = fundamental_hz(&middle(&out, 0.4, 1.7), f64::from(RATE));
        eprintln!("{cents:+} cents: 440 Hz -> {hz:.3} Hz");
        assert!((hz - expect).abs() <= tolerance, "{cents}: {hz} Hz");
        let ratio = rms(&left(&out)[24_000..72_000]) / rms(&left(&input)[24_000..72_000]);
        assert!(
            (db(ratio)).abs() < 1.5,
            "level moved by {:.2} dB",
            db(ratio)
        );
    }
}

/// The presets are +7 and -6 semitones.
#[test]
fn chipmunk_is_seven_semitones_up_and_deep_six_down() {
    let input = sine(440.0, 0.5, 2 * RATE as usize);
    for (fx, semitones) in [(VoiceFx::Chipmunk, 7.0), (VoiceFx::Deep, -6.0)] {
        let hz = fundamental_hz(
            &middle(&render(fx, RATE, &input), 0.4, 1.7),
            f64::from(RATE),
        );
        let expect = 440.0 * 2f64.powf(semitones / 12.0);
        eprintln!("{}: {hz:.3} Hz, expected {expect:.3}", fx.id());
        assert!((hz - expect).abs() <= 3.0, "{}: {hz} vs {expect}", fx.id());
    }
}

/// A vowel-like sound: a 200 Hz harmonic series under a smooth envelope with one formant
/// peak at 1200 Hz. Every harmonic sits at a whole multiple of 200 Hz, the envelope is a
/// Gaussian in frequency, so the sound's centre of spectral mass is the formant's.
fn vowel(frames: usize) -> Vec<f32> {
    let (f0, formant, width) = (200.0, 1200.0, 400.0);
    let partials: Vec<(f64, f64)> = (1..=30)
        .map(|h| {
            let f = f0 * f64::from(h);
            (f, (-0.5 * ((f - formant) / width).powi(2)).exp())
        })
        .collect();
    stereo(frames, |n| {
        let t = n as f64 / f64::from(RATE);
        0.05 * partials
            .iter()
            .map(|&(f, a)| a * (TAU * f * t).sin())
            .sum::<f64>()
    })
}

/// The centre of spectral mass in Hz, over 300 Hz to 5 kHz, and the spacing of the harmonics
/// (the median distance between neighbouring spectral peaks above a tenth of the largest).
fn envelope_centre_and_pitch(mono: &[f32]) -> (f64, f64) {
    let (mag, bin) = spectrum(mono);
    let (lo, hi) = ((300.0 / bin) as usize, (5000.0 / bin) as usize);
    let (mut mass, mut moment) = (0.0, 0.0);
    for (k, m) in mag.iter().enumerate().take(hi).skip(lo) {
        mass += m * m;
        moment += m * m * k as f64 * bin;
    }
    let top = mag[lo..hi].iter().copied().fold(0.0, f64::max);
    let peaks: Vec<f64> = (lo..hi)
        .filter(|&k| mag[k] > top * 0.1 && mag[k] >= mag[k - 1] && mag[k] > mag[k + 1])
        .map(|k| k as f64 * bin)
        .collect();
    let mut gaps: Vec<f64> = peaks.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    (moment / mass, gaps[gaps.len() / 2])
}

/// The spectral envelope is what formant preservation is about. Seven semitones up (a factor of
/// 1.498) moves the harmonics from 200 to about 300 Hz apart in both cases; the envelope's centre
/// stays at the formant's 1200 Hz with the option and follows the pitch to about 1800 Hz without.
#[test]
fn formant_preservation_keeps_the_spectral_envelope_where_it_was() {
    let input = vowel(3 * RATE as usize);
    let ratio = 2f64.powf(7.0 / 12.0);
    let (centre_in, spacing_in) = envelope_centre_and_pitch(&middle(&input, 0.5, 2.5));
    let (kept_centre, kept_spacing) =
        envelope_centre_and_pitch(&middle(&render(pitch(700, true), RATE, &input), 0.5, 2.5));
    let (moved_centre, moved_spacing) =
        envelope_centre_and_pitch(&middle(&render(pitch(700, false), RATE, &input), 0.5, 2.5));
    eprintln!(
        "envelope centre / harmonic spacing: input {centre_in:.0} Hz / {spacing_in:.1}, \
         preserved {kept_centre:.0} / {kept_spacing:.1}, moving {moved_centre:.0} / {moved_spacing:.1}"
    );
    assert!((spacing_in - 200.0).abs() < 3.0);
    for (name, spacing) in [("preserved", kept_spacing), ("moving", moved_spacing)] {
        assert!(
            (spacing / spacing_in - ratio).abs() < 0.03,
            "{name}: harmonics {spacing} Hz apart"
        );
    }
    assert!(
        (kept_centre / centre_in - 1.0).abs() < 0.08,
        "preserved envelope moved from {centre_in} to {kept_centre}"
    );
    assert!(
        (moved_centre / centre_in / ratio - 1.0).abs() < 0.12,
        "unpreserved envelope went from {centre_in} to {moved_centre}, not by {ratio}"
    );
}

// ----- robot ---------------------------------------------------------------------------------

/// A 1 kHz tone through a full-intensity ring modulator at 100 Hz has partials at 900 and
/// 1100 Hz and almost nothing at 1 kHz: the carrier is suppressed.
#[test]
fn the_robot_replaces_a_partial_with_its_sidebands() {
    let input = sine(1000.0, 0.5, 2 * RATE as usize);
    let fx = VoiceFx::Robot {
        carrier_tenths_hz: 1000,
        intensity_permille: 1000,
    };
    let out = left(&render(fx, RATE, &input));
    let at = |hz| level_at(&out[RATE as usize / 2..], hz);
    let (low, high, centre) = (at(900.0), at(1100.0), at(1000.0));
    eprintln!(
        "robot: 900 Hz {:.1} dB, 1100 Hz {:.1} dB below the 1 kHz input ({:.1} dB)",
        db(low / level_at(&left(&input)[RATE as usize / 2..], 1000.0)),
        db(high / level_at(&left(&input)[RATE as usize / 2..], 1000.0)),
        db(centre / level_at(&left(&input)[RATE as usize / 2..], 1000.0)),
    );
    assert!(
        db(low / centre) > 30.0,
        "900 Hz is {:.1} dB over the carrier",
        db(low / centre)
    );
    assert!(db(high / centre) > 30.0);
    assert!(out.iter().all(|s| s.abs() <= 1.0));
}

/// Intensity is the amount: 0 hands the signal back untouched, and halfway keeps part of the
/// original partial.
#[test]
fn intensity_scales_the_effect_from_nothing_to_all() {
    let input = sine(1000.0, 0.5, RATE as usize);
    let robot = |i| VoiceFx::Robot {
        carrier_tenths_hz: 1000,
        intensity_permille: i,
    };
    assert_eq!(render(robot(0), RATE, &input), input);
    let carrier = |i| level_at(&left(&render(robot(i), RATE, &input))[1000..], 1000.0);
    assert!(carrier(500) > carrier(1000) * 10.0 && carrier(500) < carrier(0));
}

// ----- echo ----------------------------------------------------------------------------------

/// WBS acceptance: the repeats of an impulse stand at the configured delay (to the frame) and
/// each is the configured feedback times the one before (within 0.5 dB).
#[test]
fn an_echoed_impulse_repeats_at_the_delay_and_the_feedback_ratio() {
    let (delay_ms, feedback, mix) = (100u16, 0.6f64, 0.8f64);
    let delay = (RATE as usize * usize::from(delay_ms)) / 1000;
    let at = 1000;
    let mut input = vec![0.0f32; 2 * RATE as usize * 2];
    input[at * 2] = 1.0;
    input[at * 2 + 1] = 1.0;
    let fx = VoiceFx::Echo {
        delay_ms,
        feedback_permille: 600,
        mix_permille: 800,
        tail: false,
    };
    let out = render(fx, RATE, &input);
    assert_eq!(
        out.len(),
        input.len(),
        "the clip is not longer without the tail"
    );
    let ch = left(&out);
    assert_eq!(ch[at], 1.0, "the dry signal is untouched");
    let mut previous = 1.0;
    let mut worst_db = 0.0f64;
    for k in 1..=6usize {
        // The repeat is the one sample of the neighbourhood that stands out; look +-1 frame.
        let near = at + k * delay;
        let found = (near - 1..=near + 1)
            .max_by(|&a, &b| ch[a].abs().total_cmp(&ch[b].abs()))
            .unwrap();
        assert!(
            found.abs_diff(near) <= 1,
            "repeat {k} at {found}, expected {near}"
        );
        let height = f64::from(ch[found]);
        let expect = mix * feedback.powi(k as i32 - 1);
        eprintln!("repeat {k}: frame {found} (expected {near}), {height:.5} vs {expect:.5}");
        assert!(
            db(height / expect).abs() < 0.5,
            "repeat {k}: {height} vs {expect}"
        );
        worst_db = worst_db.max(db(height / expect).abs());
        if k > 1 {
            assert!(
                (db(height / previous) - db(feedback)).abs() < 0.5,
                "ratio at repeat {k}"
            );
        }
        previous = height;
        // Between repeats there is nothing.
        assert!(
            ch[near + 3..near + delay - 3].iter().all(|&s| s == 0.0),
            "gap after {k}"
        );
    }
    eprintln!("echo: the repeats' levels are within {worst_db:.6} dB of the configured ratio");
}

/// The tail: the clip keeps its duration unless asked, then it runs on until the repeats are
/// 80 dB down, and never more than 8 s.
#[test]
fn the_tail_is_off_by_default_and_never_longer_than_eight_seconds() {
    let input = sine(300.0, 0.4, RATE as usize);
    let echo = |delay_ms, feedback_permille, tail| VoiceFx::Echo {
        delay_ms,
        feedback_permille,
        mix_permille: 500,
        tail,
    };
    assert_eq!(
        render(echo(200, 500, false), RATE, &input).len(),
        input.len()
    );
    let long = render(echo(200, 500, true), RATE, &input);
    // 0.5^k < 1e-4 from the 14th repeat on: the first plus 13 more, 14 delays of 200 ms.
    assert_eq!((long.len() - input.len()) / 2, 14 * 9600);
    assert!(long[input.len() + 9600 * 2..].iter().any(|&s| s != 0.0));
    assert!(long.last().is_some_and(|s| s.abs() < 1e-3));
    // The cap.
    let capped = render(echo(1000, 950, true), RATE, &input);
    assert_eq!((capped.len() - input.len()) / 2, 8 * RATE as usize);
}

// ----- telephone -----------------------------------------------------------------------------

/// WBS acceptance: energy below 200 Hz and above 4 kHz is at least 24 dB under the passband.
/// Measured two ways: with tones at the edges the spec names, and as the energy of white noise
/// in those bands against the energy it keeps in the band.
#[test]
fn the_telephone_cuts_below_200_hz_and_above_4_khz_by_24_db() {
    let fx = VoiceFx::Telephone { noise_db: None };
    let gain_at = |hz: f64| {
        let input = sine(hz, 0.2, RATE as usize);
        let out = left(&render(fx, RATE, &input));
        db(level_at(&out[RATE as usize / 4..], hz)
            / level_at(&left(&input)[RATE as usize / 4..], hz))
    };
    let pass = [500.0, 1000.0, 2000.0, 3000.0]
        .iter()
        .map(|&hz| gain_at(hz))
        .collect::<Vec<_>>();
    let reference = pass.iter().copied().fold(f64::MIN, f64::max);
    eprintln!("telephone passband gains (500, 1k, 2k, 3k Hz): {pass:.2?} dB");
    for hz in [100.0, 150.0, 200.0, 4000.0, 5000.0, 8000.0, 16000.0] {
        let g = gain_at(hz);
        eprintln!(
            "telephone {hz} Hz: {g:.1} dB, {:.1} dB under the passband",
            reference - g
        );
        assert!(
            reference - g >= 24.0,
            "{hz} Hz is only {:.1} dB down",
            reference - g
        );
    }
    // The band edges are where they should be: 3 dB (± 1.5) under the passband.
    for hz in [300.0, 3400.0] {
        let g = gain_at(hz);
        assert!(
            (reference - g - 3.0).abs() < 1.5,
            "{hz} Hz: {:.1} dB down",
            reference - g
        );
    }

    // Noise: band energy out against in, the passband's ratio taken as the reference.
    let input = noise(7, 0.3, 4 * RATE as usize);
    let out = render(fx, RATE, &input);
    let band_energy = |signal: &[f32], from: f64, to: f64| {
        let (mag, bin) = spectrum(&left(signal)[RATE as usize / 2..]);
        mag.iter()
            .enumerate()
            .filter(|(k, _)| (from..to).contains(&(*k as f64 * bin)))
            .map(|(_, m)| m * m)
            .sum::<f64>()
    };
    let kept = |from, to| band_energy(&out, from, to) / band_energy(&input, from, to);
    let pass_ratio = kept(400.0, 3000.0);
    for (name, from, to) in [
        ("below 200 Hz", 20.0, 200.0),
        ("above 4 kHz", 4000.0, 20_000.0),
    ] {
        let down = db((pass_ratio / kept(from, to)).sqrt());
        eprintln!("telephone noise {name}: {down:.1} dB under the passband");
        assert!(down >= 24.0, "{name}: {down} dB");
    }
}

/// Without noise, silence in is silence out; with it, a fixed amount of band-limited noise that
/// sits at the level asked for.
#[test]
fn the_line_noise_is_optional_fixed_and_at_its_level() {
    let silence = vec![0.0f32; RATE as usize * 2];
    assert!(
        render(VoiceFx::Telephone { noise_db: None }, RATE, &silence)
            .iter()
            .all(|&s| s == 0.0)
    );
    let noisy = VoiceFx::Telephone {
        noise_db: Some(-30),
    };
    let out = render(noisy, RATE, &silence);
    assert_eq!(
        out,
        render(noisy, RATE, &silence),
        "the same noise every time"
    );
    // White noise of amplitude 10^(-30/20) has RMS amplitude/sqrt(3); the band keeps the share
    // of its spectrum between 300 and 3400 Hz of the 24 kHz it spans.
    let expect = 10f64.powf(-30.0 / 20.0) / 3f64.sqrt() * ((3400.0 - 300.0) / 24_000.0f64).sqrt();
    let got = rms(&left(&out)[RATE as usize / 4..]);
    eprintln!("line noise RMS {got:.5}, expected {expect:.5}");
    assert!(db(got / expect).abs() < 1.5, "{got} vs {expect}");
}

// ----- the rest ------------------------------------------------------------------------------

/// A voice-like mix: a vowel with some noise on it.
fn voice(frames: usize) -> Vec<f32> {
    vowel(frames)
        .iter()
        .zip(noise(3, 0.02, frames))
        .map(|(a, b)| a + b)
        .collect()
}

fn every_effect() -> Vec<VoiceFx> {
    vec![
        pitch(1200, false),
        pitch(-700, true),
        VoiceFx::Chipmunk,
        VoiceFx::Deep,
        VoiceFx::Robot {
            carrier_tenths_hz: 750,
            intensity_permille: 800,
        },
        VoiceFx::Echo {
            delay_ms: 250,
            feedback_permille: 500,
            mix_permille: 600,
            tail: true,
        },
        VoiceFx::Telephone {
            noise_db: Some(-40),
        },
    ]
}

/// Preview and export play one render, so a render must be reproducible: the same input and
/// effect give the same samples, bit for bit, on this thread, on others, and concurrently (the
/// stretch library seeds a generator from the operating system, which the pitch shift must
/// never draw from). Also: no effect changes a clip's length except the echo's tail.
#[test]
fn every_effect_renders_the_same_samples_every_time() {
    let input = voice(3 * RATE as usize);
    for fx in every_effect() {
        let first = render(fx, RATE, &input);
        assert_eq!(
            first.len(),
            input.len() + 2 * fx.tail_frames(RATE),
            "{}: duration",
            fx.id()
        );
        assert_eq!(
            first,
            render(fx, RATE, &input),
            "{}: second render",
            fx.id()
        );
        let handles: Vec<_> = (0..3)
            .map(|_| {
                let input = input.clone();
                std::thread::spawn(move || render(fx, RATE, &input))
            })
            .collect();
        for h in handles {
            assert_eq!(first, h.join().unwrap(), "{}: on another thread", fx.id());
        }
        assert!(first.iter().all(|s| s.is_finite()), "{}", fx.id());
    }
    assert_eq!(render(VoiceFx::None, RATE, &input), input);
}

/// WBS: a 60 s clip renders in under 10 s. Measured for every effect on a minute of stereo.
#[test]
fn a_minute_of_audio_renders_in_under_ten_seconds() {
    let input = voice(60 * RATE as usize);
    for fx in every_effect() {
        let started = Instant::now();
        let out = render(fx, RATE, &input);
        let took = started.elapsed().as_secs_f64();
        eprintln!("{}: 60 s in {took:.2} s", fx.id());
        assert!(out.len() >= input.len());
        assert!(took < 10.0, "{}: {took} s", fx.id());
    }
}

// ----- the cache -----------------------------------------------------------------------------

/// A scratch folder of this test run, removed when dropped.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("cutweave-voicefx-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The samples of a 32-bit float stereo WAV written by the cache: the 44-byte header skipped
/// after checking its rate and format.
fn read_wav(path: &std::path::Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 3, "IEEE float");
    assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2, "stereo");
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), RATE);
    let data = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    bytes[44..44 + data]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn key(media: &str, start: i64, fx: VoiceFx) -> VoiceFxKey {
    VoiceFxKey {
        media_hash: media.to_owned(),
        stream: None,
        start,
        end: start + 5 * 705_600_000,
        effect: fx,
    }
}

/// WBS: identical parameters hit the cache (under 100 ms, without decoding again), changing one
/// clip's parameters renders only that clip, and the file a hit returns is the render, to the
/// last bit: preview and export, which both read it, cannot differ (the null test is exact, far
/// under -90 dBFS).
#[test]
fn the_cache_serves_a_repeat_and_renews_only_the_clip_that_changed() {
    let scratch = Scratch::new("cache");
    let cache = VoiceFxCache::new(&scratch.0);
    let input = voice(5 * RATE as usize);
    let (a, b) = (
        key("media-a", 0, pitch(300, true)),
        key("media-b", 0, VoiceFx::Deep),
    );

    let (wav_a, first) = cache.get_or_render(&a, RATE, || input.clone()).unwrap();
    let (wav_b, _) = cache.get_or_render(&b, RATE, || input.clone()).unwrap();
    assert_eq!(first, Served::Rendered);
    assert_ne!(wav_a, wav_b);

    let started = Instant::now();
    let (again, served) = cache
        .get_or_render(&a, RATE, || {
            panic!("a hit must not decode the source again")
        })
        .unwrap();
    let took = started.elapsed();
    eprintln!("cache hit in {took:?}");
    assert_eq!((again.as_path(), served), (wav_a.as_path(), Served::Hit));
    assert!(took.as_millis() < 100);

    // Null test: the cached file against the effect rendered inline, and a second read of it.
    let inline = render(a.effect, RATE, &input);
    let cached = read_wav(&wav_a);
    assert_eq!(cached.len(), inline.len());
    let worst = cached
        .iter()
        .zip(&inline)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max);
    assert_eq!(worst, 0.0, "the null test leaves {worst}");
    assert_eq!(read_wav(&again), cached);

    // Clip A gets other parameters: a new file. Clip B's is still there, as it was.
    let a2 = key("media-a", 0, pitch(400, true));
    assert!(cache.lookup(&a2).is_none());
    let (wav_a2, served) = cache.get_or_render(&a2, RATE, || input.clone()).unwrap();
    assert_eq!(served, Served::Rendered);
    assert_ne!(wav_a2, wav_a);
    assert_eq!(cache.lookup(&b).as_deref(), Some(wav_b.as_path()));
    // So is every other thing that makes a different render: another range, another media and
    // another audio stream.
    let longer = |fx| key("media-a", 0, fx);
    for other in [
        key("media-a", 1, pitch(300, true)),
        key("media-c", 0, pitch(300, true)),
        VoiceFxKey {
            stream: Some(1),
            ..a.clone()
        },
        longer(pitch(300, false)),
    ] {
        assert!(cache.lookup(&other).is_none(), "{other:?}");
    }
}

/// A key file that does not say the same thing (a hash collision, a damaged entry) is a miss,
/// and an entry the cache did not finish writing is not served.
#[test]
fn a_damaged_or_foreign_entry_is_a_miss() {
    let scratch = Scratch::new("damaged");
    let cache = VoiceFxCache::new(&scratch.0);
    let k = key("media-a", 0, VoiceFx::Chipmunk);
    let input = sine(300.0, 0.3, RATE as usize);
    cache.get_or_render(&k, RATE, || input.clone()).unwrap();
    let key_file = std::fs::read_dir(&scratch.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "key"))
        .unwrap();
    std::fs::write(&key_file, "something else").unwrap();
    assert!(cache.lookup(&k).is_none());
    // And it renders again, over the damage.
    let (_, served) = cache.get_or_render(&k, RATE, || input.clone()).unwrap();
    assert_eq!(served, Served::Rendered);
    assert!(cache.lookup(&k).is_some());
}

// ----- playing the render --------------------------------------------------------------------

/// The one-second clip of a 440 Hz tone with an octave-up effect, as the mixer's input.
fn octave_up_clip() -> (Arc<dyn SourceFactory>, Vec<cutweave_render::AudioSegment>) {
    let inner = common::factory(&[common::sine(440.0, 0.5, 0.0, common::RATE, 2)]);
    let mut segs = common::segments(&[common::Seg::new(1, 1, 1, Time::ZERO, common::secs(1.0))]);
    segs[0].voice_effect = Some(VoiceEffect::Pitch {
        semitones: 12.0,
        preserve_formants: false,
    });
    (inner, segs)
}

fn mix(sources: &Arc<dyn SourceFactory>, segs: &[cutweave_render::AudioSegment]) -> Vec<f32> {
    common::offline(sources, segs, Time::ZERO, common::secs(1.0))
}

/// While the render is missing the clip plays the original and reports what it waits for; once
/// the job has rendered it, the same clip plays the effect. Export, which renders on a miss
/// itself, plays the very same samples as that playback (the null test is exact).
#[test]
fn a_clip_plays_the_original_until_its_render_exists_and_then_the_render() {
    let scratch = Scratch::new("play");
    let (inner, segs) = octave_up_clip();
    let waiting: Arc<Mutex<Vec<Pending>>> = Arc::default();
    let sink = Arc::clone(&waiting);
    let playback: Arc<dyn SourceFactory> = Arc::new(VoiceFxSources::new(
        Arc::clone(&inner),
        VoiceFxCache::new(scratch.0.join("preview")),
        |_| Some("tone".to_owned()),
        Miss::Original,
        move |p| sink.lock().unwrap().push(p),
    ));

    let before = mix(&playback, &segs);
    let hz = |m: &[f32]| fundamental_hz(&middle(m, 0.2, 0.9), f64::from(RATE));
    assert!(
        (hz(&before) - 440.0).abs() < 2.0,
        "the original plays: {} Hz",
        hz(&before)
    );
    let pending = waiting
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("the clip reports its render");
    assert_eq!(pending.item, cutweave_model::ItemId::from_u128(1));

    // The job.
    let cache = VoiceFxCache::new(scratch.0.join("preview"));
    render_range(&*inner, &cache, &pending).unwrap();
    let after = mix(&playback, &segs);
    eprintln!(
        "clip with an octave-up effect: {:.2} Hz before, {:.2} Hz after",
        hz(&before),
        hz(&after)
    );
    assert!((hz(&after) - 880.0).abs() <= 4.0);
    assert_eq!(after.len(), before.len());

    let export: Arc<dyn SourceFactory> = Arc::new(VoiceFxSources::new(
        inner,
        VoiceFxCache::new(scratch.0.join("export")),
        |_| Some("tone".to_owned()),
        Miss::Render,
        |_| panic!("an export renders, it does not wait"),
    ));
    let exported = mix(&export, &segs);
    let worst = after
        .iter()
        .zip(&exported)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert_eq!(worst, 0.0, "preview and export differ by {worst}");
}

// ----- the echo tail in the mix ----------------------------------------------------------------

fn echo_effect(tail: bool) -> VoiceEffect {
    VoiceEffect::Echo {
        delay_ms: 100,
        feedback: 0.5,
        mix: 1.0,
        tail,
    }
}

/// A 0.25 s clip of a single impulse (0.3) with an echo, and optionally a neighbour that starts
/// at 0.45 s on the same track; the first second of the offline mix, left channel.
fn echo_mix(tail: bool, neighbour: bool) -> Vec<f32> {
    use common::{Seg, secs};
    use cutweave_audio::{PcmFormat, Tone, ToneSpec};
    let format = PcmFormat::new(common::RATE, 2);
    let inner = common::factory(&[
        ToneSpec::new(
            Tone::Impulse {
                amplitude: 0.3,
                period: 0,
            },
            format,
        ),
        ToneSpec::new(Tone::Silence, format),
    ]);
    let mut segs = vec![Seg::new(1, 1, 1, Time::ZERO, secs(0.25))];
    if neighbour {
        segs.push(Seg::new(1, 2, 2, secs(0.45), secs(0.6)));
    }
    let mut segs = common::segments(&segs);
    segs[0].voice_effect = Some(echo_effect(tail));
    let scratch = Scratch::new(&format!("tail-{tail}-{neighbour}"));
    let sources: Arc<dyn SourceFactory> = Arc::new(VoiceFxSources::new(
        inner,
        VoiceFxCache::new(&scratch.0),
        |media| Some(format!("media-{media}")),
        Miss::Render,
        |_| panic!("renders inline"),
    ));
    left(&common::offline(&sources, &segs, Time::ZERO, secs(1.0)))
}

/// The sample of repeat `k` (every 100 ms) in a mix.
fn repeat(mix: &[f32], k: usize) -> f32 {
    mix[k * 4800]
}

/// Without the tail the echo is cut where the clip ends (0.25 s): the repeats at 0.1 and 0.2 s
/// are there, the one at 0.3 s is not. With it they play on past the end, and a clip that
/// starts at 0.45 s stops them there: the repeats at 0.3 and 0.4 s sound, the one at 0.5 s does
/// not. Heights are the impulse (0.3) times the feedback to the power of repeat - 1.
#[test]
fn an_echo_tail_plays_past_the_clip_and_stops_where_the_next_clip_starts() {
    let near = |got: f32, want: f32| (got - want).abs() < 1e-4;
    let clipped = echo_mix(false, true);
    assert!(near(repeat(&clipped, 1), 0.3) && near(repeat(&clipped, 2), 0.15));
    assert!(
        clipped[12_000..].iter().all(|&x| x == 0.0),
        "no tail without `tail`"
    );

    let bounded = echo_mix(true, true);
    for (k, want) in [(1, 0.3), (2, 0.15), (3, 0.075), (4, 0.0375)] {
        assert!(
            near(repeat(&bounded, k), want),
            "repeat {k}: {}",
            repeat(&bounded, k)
        );
    }
    assert_eq!(
        repeat(&bounded, 5),
        0.0,
        "the neighbour starts at 0.45 s and ends the tail"
    );
    // The tail is silent between the repeats and ends at the neighbour.
    assert!(bounded[21_600..].iter().all(|&x| x == 0.0));

    let free = echo_mix(true, false);
    assert!(near(repeat(&free, 5), 0.01875) && near(repeat(&free, 8), 0.002_343_75));
}

/// The null test of the acceptance criteria: the mix an export makes (it renders the effect
/// itself) against the mix the preview plays (the render a job made earlier), for every effect.
/// Expressed as the level of their difference in dBFS; identical mixes have none.
#[test]
fn an_export_nulls_against_the_preview_mix_for_every_effect() {
    let effects = [
        VoiceEffect::Pitch {
            semitones: 5.0,
            preserve_formants: true,
        },
        VoiceEffect::Chipmunk,
        VoiceEffect::Deep,
        VoiceEffect::Robot {
            carrier_hz: 80.0,
            intensity: 0.7,
        },
        echo_effect(true),
        VoiceEffect::Telephone {
            noise_db: Some(-40.0),
        },
    ];
    for effect in effects {
        let scratch = Scratch::new(&format!("null-{}", VoiceFx::from_model(&effect).id()));
        let inner = common::factory(&[common::sine(300.0, 0.5, 0.0, common::RATE, 2)]);
        let mut segs =
            common::segments(&[common::Seg::new(1, 1, 1, Time::ZERO, common::secs(1.0))]);
        segs[0].voice_effect = Some(effect.clone());
        let hash = |_| Some("tone".to_owned());
        let waiting: Arc<Mutex<Vec<Pending>>> = Arc::default();
        let sink = Arc::clone(&waiting);
        let preview: Arc<dyn SourceFactory> = Arc::new(VoiceFxSources::new(
            Arc::clone(&inner),
            VoiceFxCache::new(scratch.0.join("preview")),
            hash,
            Miss::Original,
            move |p| sink.lock().unwrap().push(p),
        ));
        let _ = mix(&preview, &segs);
        let cache = VoiceFxCache::new(scratch.0.join("preview"));
        for p in waiting.lock().unwrap().iter() {
            render_range(&*inner, &cache, p).unwrap();
        }
        let played = common::offline(&preview, &segs, Time::ZERO, common::secs(1.0));
        let export: Arc<dyn SourceFactory> = Arc::new(VoiceFxSources::new(
            inner,
            VoiceFxCache::new(scratch.0.join("export")),
            hash,
            Miss::Render,
            |_| panic!("renders inline"),
        ));
        let exported = common::offline(&export, &segs, Time::ZERO, common::secs(1.0));
        assert_eq!(played.len(), exported.len());
        let peak = played
            .iter()
            .zip(&exported)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        let dbfs = if peak == 0.0 {
            f64::NEG_INFINITY
        } else {
            db(f64::from(peak))
        };
        eprintln!(
            "null test, {}: {dbfs} dBFS",
            VoiceFx::from_model(&effect).id()
        );
        assert!(
            dbfs < -90.0,
            "{} nulls only to {dbfs} dBFS",
            VoiceFx::from_model(&effect).id()
        );
        // And the effect is really in it: the mix is not the plain original's.
        let plain = common::offline(
            &common::factory(&[common::sine(300.0, 0.5, 0.0, common::RATE, 2)]),
            &common::segments(&[common::Seg::new(1, 1, 1, Time::ZERO, common::secs(1.0))]),
            Time::ZERO,
            common::secs(1.0),
        );
        let moved = plain
            .iter()
            .zip(&played)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(
            moved > 0.05,
            "{}: the effect is not in the mix",
            VoiceFx::from_model(&effect).id()
        );
    }
}
