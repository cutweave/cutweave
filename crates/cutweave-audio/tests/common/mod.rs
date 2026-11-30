// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared fixtures of the mixer integration tests: segment builders, tone media, the offline
//! reference and a real-time driver.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::sync::Arc;
use std::time::Duration as StdDuration;

use cutweave_audio::{Mixer, PcmFormat, SourceFactory, Tone, ToneFactory, ToneSpec, mixdown};
use cutweave_model::{
    Animatable, Duration, FLICKS_PER_SECOND, Fade, ItemId, MediaId, Rounding, SampleRate, Time,
    TrackId,
};
use cutweave_render::AudioSegment;

/// The output rate of every test.
pub const RATE: SampleRate = SampleRate::HZ_48_000;

/// `s` seconds, rounded to the nearest flick.
pub fn secs(s: f64) -> Time {
    Time::from_flicks((s * FLICKS_PER_SECOND as f64).round() as i64).unwrap()
}

/// Output sample of `t` (the mixer's grid).
pub fn sample_of(t: Time) -> i64 {
    RATE.time_to_samples(t, Rounding::Nearest)
}

/// A sine tone media.
pub fn sine(freq_hz: f64, amplitude: f32, phase: f64, rate: SampleRate, channels: u16) -> ToneSpec {
    ToneSpec::new(
        Tone::Sine {
            freq_hz,
            amplitude,
            phase,
        },
        PcmFormat::new(rate, channels),
    )
}

/// One clip as a mixer segment.
#[derive(Clone, Debug)]
pub struct Seg {
    pub track: u128,
    pub item: u128,
    pub media: u128,
    pub start: Time,
    pub duration: Duration,
    pub src_start: Time,
    pub clip_db: f64,
    pub track_db: f64,
    pub gain: Option<Animatable<f64>>,
    pub pan: Animatable<f64>,
    pub fade_in: Fade,
    pub fade_out: Fade,
    pub speed: (u32, u32),
    pub reverse: bool,
    pub preserve_pitch: bool,
}

impl Seg {
    pub fn new(track: u128, item: u128, media: u128, start: Time, end: Time) -> Seg {
        Seg {
            track,
            item,
            media,
            start,
            duration: end.duration_since(start).unwrap(),
            src_start: Time::ZERO,
            clip_db: 0.0,
            track_db: 0.0,
            gain: None,
            pan: Animatable::Static(0.0),
            fade_in: Fade::default(),
            fade_out: Fade::default(),
            speed: (1, 1),
            reverse: false,
            preserve_pitch: true,
        }
    }

    /// Plays at `num / den` times normal speed.
    pub fn speed(mut self, num: u32, den: u32) -> Seg {
        self.speed = (num, den);
        self
    }

    /// Plays backwards from `src_start` (the latest source position).
    pub fn reversed(mut self) -> Seg {
        self.reverse = true;
        self
    }

    /// Keeps (or gives up) the pitch at another speed.
    pub fn keep_pitch(mut self, keep: bool) -> Seg {
        self.preserve_pitch = keep;
        self
    }

    pub fn src(mut self, t: Time) -> Seg {
        self.src_start = t;
        self
    }

    pub fn gains(mut self, clip_db: f64, track_db: f64) -> Seg {
        self.clip_db = clip_db;
        self.track_db = track_db;
        self
    }

    pub fn end(&self) -> Time {
        self.start.checked_add(self.duration).unwrap()
    }

    pub fn segment(&self) -> AudioSegment {
        AudioSegment {
            item: ItemId::from_u128(self.item),
            track: TrackId::from_u128(self.track),
            media: MediaId::from_u128(self.media),
            stream: Some(0),
            dst_start: self.start,
            dst_duration: self.duration,
            src_start: self.src_start,
            clip_gain_db: self.clip_db,
            clip_start: self.start,
            clip_duration: self.duration,
            gain: self
                .gain
                .clone()
                .unwrap_or(Animatable::Static(self.clip_db)),
            pan: self.pan.clone(),
            fade_in: self.fade_in,
            fade_out: self.fade_out,
            track_gain_db: self.track_db,
            reverse: self.reverse,
            speed: self.speed,
            preserve_pitch: self.preserve_pitch,
            voice_effect: None,
            sample_rate: RATE,
            enclosing: Vec::new(),
        }
    }
}

pub fn segments(segs: &[Seg]) -> Vec<AudioSegment> {
    segs.iter().map(Seg::segment).collect()
}

/// Tone media `1..` from `specs`.
pub fn factory(specs: &[ToneSpec]) -> Arc<dyn SourceFactory> {
    let mut f = ToneFactory::new();
    for (i, spec) in specs.iter().enumerate() {
        f.insert(MediaId::from_u128(i as u128 + 1), *spec);
    }
    Arc::new(f)
}

/// The offline mix of `[start, end)` as one interleaved buffer.
pub fn offline(
    sources: &Arc<dyn SourceFactory>,
    segs: &[AudioSegment],
    start: Time,
    end: Time,
) -> Vec<f32> {
    let mut out = Vec::new();
    for chunk in mixdown(sources, segs, start..end, RATE).unwrap() {
        out.extend_from_slice(&chunk.samples);
    }
    out
}

/// Renders the real-time mixer in `buffer`-frame callbacks until it has produced at least
/// `frames` frames from its current position, waiting before each callback until the lanes hold
/// the data (never underruns, never paced). Returns everything produced (whole buffers).
pub fn render_ready(mixer: &mut Mixer, frames: usize, buffer: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    let mut buf = vec![0.0f32; buffer * 2];
    // Enough look-ahead for the prime check too (100 ms by default).
    let need = buffer.max(sample_of(secs(0.1)) as usize);
    while out.len() < frames * 2 {
        let mut spins = 0;
        while !mixer.ready(need) {
            spins += 1;
            assert!(spins < 20_000, "lanes never filled");
            std::thread::sleep(StdDuration::from_micros(200));
        }
        let info = mixer.render(&mut buf);
        if info.position.is_some() {
            out.extend_from_slice(&buf);
        }
    }
    out
}

/// Largest absolute difference of two equally long buffers, and where.
pub fn max_diff(a: &[f32], b: &[f32]) -> (f32, usize) {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .enumerate()
        .map(|(i, (x, y))| ((x - y).abs(), i))
        .fold((0.0, 0), |m, d| if d.0 > m.0 { d } else { m })
}

/// 8 sources on 8 tracks: native, resampled (44.1 and 96 kHz) and down-mixed (mono, stereo,
/// 5.1), with gaps and clip changes so lanes open new voices while playing.
pub fn eight_sources(seconds: f64) -> (Arc<dyn SourceFactory>, Vec<Seg>) {
    let specs = [
        sine(110.0, 0.05, 0.0, RATE, 1),
        sine(220.0, 0.05, 0.1, SampleRate::HZ_44_100, 2),
        sine(330.0, 0.05, 0.2, SampleRate::HZ_96_000, 6),
        sine(440.0, 0.05, 0.3, SampleRate::HZ_44_100, 1),
        sine(550.0, 0.05, 0.4, RATE, 2),
        sine(660.0, 0.05, 0.5, SampleRate::HZ_44_100, 2),
        sine(770.0, 0.05, 0.6, RATE, 1),
        ToneSpec::new(
            Tone::Impulse {
                amplitude: 0.1,
                period: 4800,
            },
            PcmFormat::new(RATE, 1),
        ),
    ];
    let mut segs = Vec::new();
    for track in 1..=8u128 {
        // Each track: 2 s clips with a 0.25 s gap, alternating source offsets.
        let mut t = 0.0;
        let mut item = track * 1000;
        while t < seconds {
            let end = (t + 2.0).min(seconds + 1.0);
            segs.push(
                Seg::new(track, item, track, secs(t), secs(end))
                    .src(secs((item % 3) as f64 * 0.37))
                    .gains(-1.0, -2.0),
            );
            item += 1;
            t = end + 0.25;
        }
    }
    (factory(&specs), segs)
}

/// The left channel of an interleaved stereo buffer.
pub fn left(stereo: &[f32]) -> Vec<f32> {
    stereo.iter().step_by(2).copied().collect()
}

/// In-place radix-2 FFT of `re` + i·`im` (lengths a power of two).
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let size = re.len();
    assert!(size.is_power_of_two() && im.len() == size);
    let mut swap_with = 0;
    for at in 1..size {
        let mut bit = size >> 1;
        while swap_with & bit != 0 {
            swap_with ^= bit;
            bit >>= 1;
        }
        swap_with |= bit;
        if at < swap_with {
            re.swap(at, swap_with);
            im.swap(at, swap_with);
        }
    }
    let mut len = 2;
    while len <= size {
        let angle = -std::f64::consts::TAU / len as f64;
        for start in (0..size).step_by(len) {
            for k in 0..len / 2 {
                let (sin, cos) = (angle * k as f64).sin_cos();
                let (lo, hi) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[hi] * cos - im[hi] * sin, re[hi] * sin + im[hi] * cos);
                (re[hi], im[hi]) = (re[lo] - tr, im[lo] - ti);
                (re[lo], im[lo]) = (re[lo] + tr, im[lo] + ti);
            }
        }
        len <<= 1;
    }
}

/// The strongest frequency of `mono` (at `rate` Hz): a Hann-windowed FFT of the first
/// `2^k ≤ len` samples, its largest bin refined by a parabola through the log magnitudes of the
/// bin and its neighbours (a bin is 1.46 Hz wide at 2^15 points and 48 kHz; the refinement
/// brings a pure tone to within a few hundredths of a hertz). Computed here, not by the engine,
/// so the tests do not trust it.
pub fn fundamental_hz(mono: &[f32], rate: f64) -> f64 {
    let n = 1usize << (usize::BITS - 1 - mono.len().leading_zeros());
    let mut re: Vec<f64> = (0..n)
        .map(|i| {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
            f64::from(mono[i]) * w
        })
        .collect();
    let mut im = vec![0.0; n];
    fft(&mut re, &mut im);
    let mag: Vec<f64> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
    let peak = (1..n / 2 - 1)
        .max_by(|&a, &b| mag[a].total_cmp(&mag[b]))
        .unwrap();
    let (a, b, c) = (mag[peak - 1].ln(), mag[peak].ln(), mag[peak + 1].ln());
    let shift = 0.5 * (a - c) / (a - 2.0 * b + c);
    (peak as f64 + shift) * rate / n as f64
}

/// Root mean square of `x`.
pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}
