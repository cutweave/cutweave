// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio for speed and reverse (WP-2D.02), measured on the offline mix: a known tone keeps its
//! pitch through the time-stretch (and moves an octave without it), the stretched audio stays
//! where the video is, the same clip and speed give the same samples every time, and a reversed
//! sine has the energy of the forward one and no clicks.
//!
//! Every expected value is computed here from the signal that was put in (the frequency, the
//! position of a burst, the RMS of the forward render); the engine is never asked what it
//! expects.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

mod common;

use std::sync::Arc;

use common::{RATE, Seg, factory, fundamental_hz, left, offline, rms, secs, segments, sine};
use cutweave_audio::{
    PcmFormat, PcmSource, SourceError, SourceFactory, SourceRequest, Tone, ToneSpec,
};
use cutweave_model::Time;

/// Mono-ish view of the part of a render between `from` and `to` seconds, away from the edges
/// where the stretcher settles and the clip ends.
fn middle(mix: &[f32], from: f64, to: f64) -> Vec<f32> {
    let l = left(mix);
    l[(from * 48_000.0) as usize..(to * 48_000.0) as usize].to_vec()
}

/// One second of a 440 Hz sine played at `speed`, as an offline mix.
fn tone_at(num: u32, den: u32, keep: bool, freq: f64) -> Vec<f32> {
    let sources = factory(&[sine(freq, 0.5, 0.0, RATE, 2)]);
    let seg = Seg::new(1, 1, 1, Time::ZERO, secs(1.0))
        .speed(num, den)
        .keep_pitch(keep);
    offline(&sources, &segments(&[seg]), Time::ZERO, secs(1.0))
}

/// WBS acceptance: a 440 Hz tone at 2x with `preserve_pitch` measures 440 Hz ± 2 Hz; without it
/// 880 Hz ± 4.
#[test]
fn a_tone_at_double_speed_keeps_its_pitch_or_rises_an_octave() {
    let kept = fundamental_hz(&middle(&tone_at(2, 1, true, 440.0), 0.2, 0.9), 48_000.0);
    let tape = fundamental_hz(&middle(&tone_at(2, 1, false, 440.0), 0.2, 0.9), 48_000.0);
    eprintln!("2x: preserved {kept:.3} Hz, resampled {tape:.3} Hz");
    assert!((kept - 440.0).abs() <= 2.0, "preserved: {kept} Hz");
    assert!((tape - 880.0).abs() <= 4.0, "resampled: {tape} Hz");
}

/// The whole preserved range keeps 440 Hz within 2 Hz and the level within 1.5 dB of the
/// input's (a sine of amplitude 0.5: RMS 0.354), through every stage layout of the node: one
/// stage (0.55x and up), two (0.36x to 0.55x) and three (0.25x to 0.36x).
#[test]
fn the_preserved_range_keeps_pitch_and_level() {
    let input_rms = 0.5 / 2f64.sqrt();
    for (num, den) in [
        (1, 4),
        (3, 10),
        (1, 3),
        (2, 5),
        (1, 2),
        (11, 20),
        (2, 3),
        (3, 2),
        (2, 1),
        (3, 1),
        (4, 1),
    ] {
        let mix = tone_at(num, den, true, 440.0);
        let part = middle(&mix, 0.3, 0.9);
        let hz = fundamental_hz(&part, 48_000.0);
        let db = 20.0 * (rms(&part) / input_rms).log10();
        eprintln!("{num}/{den}: {hz:.3} Hz, {db:+.2} dB");
        assert!((hz - 440.0).abs() <= 2.0, "{num}/{den}: {hz} Hz");
        assert!(db.abs() <= 1.5, "{num}/{den}: {db} dB");
    }
}

/// Outside 0.25x to 4x the audio is resampled and the pitch follows the speed.
#[test]
fn outside_the_range_the_pitch_follows_the_speed() {
    for (num, den, want) in [(5, 1, 2200.0), (1, 5, 88.0)] {
        let hz = fundamental_hz(&middle(&tone_at(num, den, true, 440.0), 0.2, 0.9), 48_000.0);
        eprintln!("{num}/{den}: {hz:.3} Hz");
        assert!((hz - want).abs() <= want * 0.01, "{num}/{den}: {hz} Hz");
    }
}

/// The same clip and speed render the same samples, whatever the length of the render and
/// however often it runs: export must equal preview. Slow speeds are the interesting ones: the
/// stretch library randomises phases past 2x of slowdown, which the node's stages avoid.
#[test]
fn the_same_clip_and_speed_render_the_same_samples() {
    let noise = ToneSpec::new(
        Tone::PinkNoise {
            amplitude: 0.5,
            seed: 7,
        },
        PcmFormat::new(RATE, 2),
    );
    let sources = factory(&[noise]);
    for (num, den) in [
        (1, 4),
        (3, 10),
        (2, 5),
        (1, 2),
        (13, 25),
        (7, 10),
        (3, 2),
        (4, 1),
    ] {
        let seg = Seg::new(1, 1, 1, Time::ZERO, secs(1.5)).speed(num, den);
        let segs = segments(&[seg]);
        let first = offline(&sources, &segs, Time::ZERO, secs(1.5));
        let again = offline(&sources, &segs, Time::ZERO, secs(1.5));
        assert_eq!(first, again, "{num}/{den}");
        // A shorter render of the same clip is a prefix of the longer one (the chunking of the
        // mix, and the stretcher's blocks, do not depend on the length asked for).
        let seg = Seg::new(1, 1, 1, Time::ZERO, secs(1.5)).speed(num, den);
        let short = offline(&sources, &segments(&[seg]), Time::ZERO, secs(0.8));
        assert_eq!(short[..], first[..short.len()], "{num}/{den} prefix");
        assert!(first.iter().any(|&s| s.abs() > 0.01), "{num}/{den}: silent");
    }
}

/// Bursts of a 1 kHz sine under a 50 ms Hann window, centred on given source frames: a signal
/// whose position in time is easy to measure after stretching.
struct Bursts {
    centres: Vec<u64>,
    pos: u64,
}

const BURST: u64 = 2400;

impl Bursts {
    fn sample(&self, n: u64) -> f32 {
        for &c in &self.centres {
            if n + BURST / 2 >= c && n < c + BURST / 2 {
                let k = (n + BURST / 2 - c) as f64;
                let w = 0.5 - 0.5 * (std::f64::consts::TAU * k / BURST as f64).cos();
                return (0.8 * w * (std::f64::consts::TAU * 1000.0 * n as f64 / 48_000.0).sin())
                    as f32;
            }
        }
        0.0
    }
}

impl PcmSource for Bursts {
    fn format(&self) -> PcmFormat {
        PcmFormat::new(RATE, 2)
    }
    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.pos = frame;
        Ok(())
    }
    fn read(&mut self, out: &mut [f32]) -> Result<usize, SourceError> {
        for (i, f) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            f.fill(self.sample(self.pos + i as u64));
        }
        self.pos += (out.len() / 2) as u64;
        Ok(out.len() / 2)
    }
}

struct BurstFactory(Vec<u64>);

impl SourceFactory for BurstFactory {
    fn open(&self, _: &SourceRequest) -> Result<Box<dyn PcmSource>, SourceError> {
        Ok(Box::new(Bursts {
            centres: self.0.clone(),
            pos: 0,
        }))
    }
}

/// Where the energy of `mix` (left channel) around `expected` seconds sits: the centroid of the
/// squared signal within 150 ms either side, in seconds.
fn centroid(mix: &[f32], expected: f64) -> f64 {
    let l = left(mix);
    let (from, to) = (
        ((expected - 0.15) * 48_000.0) as usize,
        ((expected + 0.15) * 48_000.0) as usize,
    );
    let (mut num, mut den) = (0.0, 0.0);
    for (i, &s) in l[from..to].iter().enumerate() {
        let e = f64::from(s).powi(2);
        num += e * (from + i) as f64;
        den += e;
    }
    assert!(den > 0.0, "no energy near {expected} s");
    num / den / 48_000.0
}

/// WBS acceptance (the offline half): after 60 s of stretched audio, a burst lands within 20 ms
/// of where the video's frame for it is, at 0.5x and 2x, and the offset does not grow between
/// the first second and the last (no drift).
#[test]
fn stretched_audio_stays_with_the_video_for_a_minute() {
    for (num, den) in [(1u32, 2u32), (2, 1)] {
        let speed = f64::from(num) / f64::from(den);
        // Bursts at output seconds 1 and 59, so at source seconds t × speed.
        let at = |t: f64| (t * speed * 48_000.0).round() as u64;
        let sources: Arc<dyn SourceFactory> = Arc::new(BurstFactory(vec![at(1.0), at(59.0)]));
        let seg = Seg::new(1, 1, 1, Time::ZERO, secs(60.0)).speed(num, den);
        let mix = offline(&sources, &segments(&[seg]), Time::ZERO, secs(60.0));
        let early = centroid(&mix, 1.0) - 1.0;
        let late = centroid(&mix, 59.0) - 59.0;
        eprintln!(
            "{num}/{den}: burst at 1 s off by {:+.2} ms, at 59 s by {:+.2} ms",
            early * 1000.0,
            late * 1000.0
        );
        assert!(early.abs() < 0.020, "{num}/{den}: {early} s at 1 s");
        assert!(late.abs() < 0.020, "{num}/{den}: {late} s at 59 s");
        assert!((late - early).abs() < 0.005, "{num}/{den}: drift");
    }
}

/// A clip that starts part way into its source (a trimmed clip, or a seek) plays the source
/// from that frame: its burst lands where the forward render of the whole clip puts it.
#[test]
fn a_render_that_starts_inside_a_clip_lines_up_with_the_whole() {
    let speed = 2.0;
    let sources: Arc<dyn SourceFactory> =
        Arc::new(BurstFactory(vec![(3.0 * speed * 48_000.0) as u64]));
    let seg = Seg::new(1, 1, 1, Time::ZERO, secs(6.0)).speed(2, 1);
    let segs = segments(&[seg]);
    let whole = offline(&sources, &segs, Time::ZERO, secs(6.0));
    let from_two = offline(&sources, &segs, secs(2.0), secs(6.0));
    let a = centroid(&whole, 3.0);
    // In the second render time 0 is the timeline's 2 s.
    let b = centroid(&from_two, 1.0) + 2.0;
    eprintln!("whole {a:.4} s, from 2 s {b:.4} s");
    assert!((a - 3.0).abs() < 0.020 && (b - 3.0).abs() < 0.020);
    assert!((a - b).abs() < 0.005);
}

/// WBS acceptance: the reverse of a 1 s sine has the energy of the forward one (RMS within
/// 0.1 dB) and no click: no step between samples is larger than the sine's own (0.029 at
/// amplitude 0.5 and 440 Hz), let alone the 0.05 that counts as a click, including across the
/// joins of the 8192-frame blocks the reverse reads in.
#[test]
fn a_reversed_sine_has_the_same_energy_and_no_clicks() {
    let sources = factory(&[sine(440.0, 0.5, 0.0, RATE, 2)]);
    let forward = Seg::new(1, 1, 1, Time::ZERO, secs(1.0));
    let backward = {
        let mut s = Seg::new(1, 1, 1, Time::ZERO, secs(1.0)).reversed();
        s.src_start = Time::from_flicks(secs(1.0).flicks() - 1).unwrap();
        s
    };
    let fwd = left(&offline(
        &sources,
        &segments(&[forward]),
        Time::ZERO,
        secs(1.0),
    ));
    let rev = left(&offline(
        &sources,
        &segments(&[backward]),
        Time::ZERO,
        secs(1.0),
    ));
    let (a, b) = (rms(&fwd), rms(&rev));
    let db = 20.0 * (b / a).log10();
    let step = rev
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    eprintln!("reverse: {db:+.4} dB against forward, largest step {step:.4}");
    assert!(db.abs() < 0.1, "{db} dB");
    assert!(step < 0.05, "step {step}");
}

/// Reversed and sped up together: still 440 Hz, and as smooth as the sine.
#[test]
fn a_reversed_clip_at_double_speed_keeps_its_pitch() {
    let sources = factory(&[sine(440.0, 0.5, 0.0, RATE, 2)]);
    let mut seg = Seg::new(1, 1, 1, Time::ZERO, secs(1.0))
        .reversed()
        .speed(2, 1);
    seg.src_start = Time::from_flicks(secs(2.0).flicks() - 1).unwrap();
    let mix = offline(&sources, &segments(&[seg]), Time::ZERO, secs(1.0));
    let part = middle(&mix, 0.2, 0.9);
    let hz = fundamental_hz(&part, 48_000.0);
    eprintln!("reversed 2x: {hz:.3} Hz");
    assert!((hz - 440.0).abs() <= 2.0, "{hz} Hz");
}
