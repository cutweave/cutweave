// SPDX-License-Identifier: GPL-3.0-or-later
//! One clip's source chain (worker side): [`PcmSource`] (backwards for a reversed clip) → stereo
//! down-mix → `rubato` resample to the output rate → output-rate stereo frames on demand.
//!
//! **Speed** (WP-2D.01): a clip at speed `s` reads its source `s` times as fast. With
//! `preserve_pitch` (the default) and `s` from 0.25× to 4×, the chain resamples to the output
//! rate as at normal speed and then time-stretches ([`StretchNode`], WP-2D.02), so the pitch
//! stays. Otherwise (the clip asks for it, or the speed is outside that range) the resampler
//! maps the source rate × `s` to the output rate (a sinc resampler at that exact ratio) and the
//! pitch follows the speed. At normal speed the chain is unchanged: no resampler at the output
//! rate, the fixed FFT one otherwise.

use cutweave_model::{Rounding, SampleRate, Speed};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, Fft, FixedAsync, FixedSync, Resampler, SincInterpolationParameters, WindowFunction,
};

use crate::automation::Automation;
use crate::dsp::{CHANNELS, downmix_into};
use crate::error::SourceError;
use crate::plan::{ClipPlan, source_time_at};
use crate::reverse::Reversed;
use crate::source::{ClipEffect, PcmSource, SourceFactory, SourceRequest};
use crate::stretch::{StretchNode, preserves_pitch};

/// Source frames read (and resampled) per step.
const SOURCE_CHUNK: usize = 1024;

/// A resampler (source rate → output rate, times the clip's speed) with its start-up delay
/// trimmed, so output frame 0 is source frame 0.
struct Resample {
    inner: Box<dyn Resampler<f32>>,
    out: Vec<f32>,
    trim: usize,
}

impl Resample {
    /// The fixed-ratio FFT resampler of normal speed.
    fn new(from: SampleRate, to: SampleRate) -> Result<Resample, SourceError> {
        let fft = Fft::<f32>::new(
            from.hz() as usize,
            to.hz() as usize,
            SOURCE_CHUNK,
            CHANNELS,
            FixedSync::Input,
        )
        .map_err(|e| SourceError::Format(format!("no resampler {from} → {to}: {e}")))?;
        Ok(Resample::of(Box::new(fft)))
    }

    /// A sinc resampler at the exact ratio `to / (from × speed)` (WP-2D.01): the source is read
    /// `speed` times as fast as it plays.
    fn varispeed(from: SampleRate, to: SampleRate, speed: Speed) -> Result<Resample, SourceError> {
        let ratio = (f64::from(to.hz()) * f64::from(speed.den()))
            / (f64::from(from.hz()) * f64::from(speed.num()));
        let params = SincInterpolationParameters::new(128, WindowFunction::BlackmanHarris2);
        let sinc = Async::<f32>::new_sinc(
            ratio,
            1.0,
            &params,
            SOURCE_CHUNK,
            CHANNELS,
            FixedAsync::Input,
        )
        .map_err(|e| SourceError::Format(format!("no resampler {from} → {to} at {speed}x: {e}")))?;
        Ok(Resample::of(Box::new(sinc)))
    }

    fn of(inner: Box<dyn Resampler<f32>>) -> Resample {
        let out = vec![0.0; inner.output_frames_max() * CHANNELS];
        let trim = inner.output_delay();
        Resample { inner, out, trim }
    }

    /// Resamples one `SOURCE_CHUNK` of stereo input and appends the (trimmed) output to `fifo`.
    fn process(&mut self, input: &[f32], fifo: &mut Vec<f32>) -> Result<(), SourceError> {
        let err = |e: &dyn std::fmt::Display| SourceError::Decode(format!("resampler: {e}"));
        let frames_in = self.inner.input_frames_next();
        let input = InterleavedSlice::new(input, CHANNELS, frames_in).map_err(|e| err(&e))?;
        let frames_out = self.out.len() / CHANNELS;
        let mut output =
            InterleavedSlice::new_mut(&mut self.out, CHANNELS, frames_out).map_err(|e| err(&e))?;
        let (_, produced) = self
            .inner
            .process_into_buffer(&input, &mut output, None)
            .map_err(|e| err(&e))?;
        let skip = self.trim.min(produced);
        self.trim -= skip;
        fifo.extend_from_slice(&self.out[skip * CHANNELS..produced * CHANNELS]);
        Ok(())
    }
}

/// One clip's source chain, positioned on the output grid. Renders output-rate stereo frames in
/// order, independent of how the requests are sized.
pub(crate) struct ClipVoice {
    source: Box<dyn PcmSource>,
    channels: usize,
    raw: Vec<f32>,
    stereo: Vec<f32>,
    resample: Option<Resample>,
    /// Keeps the pitch of a clip at another speed (after the resampler: it works at the output
    /// rate).
    stretch: Option<StretchNode>,
    /// Output-rate frames between the resampler and the stretcher.
    pre: Vec<f32>,
    /// Output-rate stereo frames ready to hand out, from `fifo_at`.
    fifo: Vec<f32>,
    fifo_at: usize,
    ended: bool,
    /// Gain, pan and fades, and the output sample of the next frame.
    auto: Automation,
    pos: i64,
    /// The output sample from which the voice must be silent: where the clip ends, when it has
    /// a tail its source cannot play (the original, not the render of the effect).
    mute_from: Option<i64>,
}

impl ClipVoice {
    /// Opens `clip`'s source so the first rendered frame is output sample `at`
    /// (`clip.start ≤ at < clip.end`) at the output rate `rate`.
    pub fn open(
        sources: &dyn SourceFactory,
        clip: &ClipPlan,
        rate: SampleRate,
        at: i64,
    ) -> Result<ClipVoice, SourceError> {
        // The source range as a read-ahead hint: a reversed clip reads down to `src_end`.
        let (start, end) = if clip.reverse {
            (clip.src_end, clip.src_start)
        } else {
            (clip.src_start, clip.src_end)
        };
        let mut source = sources.open(&SourceRequest {
            media: clip.media,
            stream: clip.stream,
            start,
            end,
            effect: clip.effect.map(|fx| ClipEffect {
                item: clip.item,
                fx,
            }),
        })?;
        if clip.reverse {
            source = Box::new(Reversed::new(source));
        }
        // A tail is the echo in the render of the effect; the original has nothing to say there.
        let mute_from = (clip.tail > 0 && !source.has_tail()).then_some(clip.end);
        let format = source.format();
        let channels = usize::from(format.channels);
        if channels == 0 {
            return Err(SourceError::Format("a source without channels".into()));
        }
        let src_time = source_time_at(clip, rate, at)
            .map_err(|e| SourceError::Format(format!("source position: {e}")))?;
        // Reversed, the first position is just inside the end of the range: the sample holding it.
        let rounding = if clip.reverse {
            Rounding::Floor
        } else {
            Rounding::Nearest
        };
        let frame = format.rate.time_to_samples(src_time, rounding);
        source.seek(u64::try_from(frame).unwrap_or(0))?;
        let stretching = clip.preserve_pitch && preserves_pitch(clip.speed);
        let resample = if stretching {
            // The stretcher does the speed; the resampler only changes the rate.
            (format.rate != rate)
                .then(|| Resample::new(format.rate, rate))
                .transpose()?
        } else if !clip.speed.is_one() {
            Some(Resample::varispeed(format.rate, rate, clip.speed)?)
        } else if format.rate == rate {
            None
        } else {
            Some(Resample::new(format.rate, rate)?)
        };
        let stretch = stretching.then(|| StretchNode::new(rate.hz(), clip.speed));
        Ok(ClipVoice {
            source,
            channels,
            raw: vec![0.0; SOURCE_CHUNK * channels],
            stereo: vec![0.0; SOURCE_CHUNK * CHANNELS],
            resample,
            stretch,
            pre: Vec::with_capacity(SOURCE_CHUNK * 4 * CHANNELS),
            fifo: Vec::with_capacity(SOURCE_CHUNK * 4 * CHANNELS),
            fifo_at: 0,
            ended: false,
            auto: Automation::new(clip.env.clone(), rate, channels == 1),
            pos: at,
            mute_from,
        })
    }

    fn buffered(&self) -> usize {
        (self.fifo.len() - self.fifo_at) / CHANNELS
    }

    /// Reads one chunk of source frames (zeros past the end of the stream) into `stereo`.
    fn read_chunk(&mut self) -> Result<(), SourceError> {
        let mut got = 0;
        while got < SOURCE_CHUNK && !self.ended {
            let n = self.source.read(&mut self.raw[got * self.channels..])?;
            if n == 0 {
                self.ended = true;
            }
            got += n.min(SOURCE_CHUNK - got);
        }
        self.raw[got * self.channels..].fill(0.0);
        downmix_into(&self.raw, self.channels, &mut self.stereo);
        Ok(())
    }

    /// Makes at least `frames` output frames available.
    fn fill(&mut self, frames: usize) -> Result<(), SourceError> {
        if self.fifo_at > 0 && self.fifo_at * 2 >= self.fifo.len() {
            self.fifo.drain(..self.fifo_at);
            self.fifo_at = 0;
        }
        while self.buffered() < frames {
            self.read_chunk()?;
            // Source rate → output rate, into `pre` when a stretcher follows.
            let rated = if self.stretch.is_some() {
                self.pre.clear();
                &mut self.pre
            } else {
                &mut self.fifo
            };
            match self.resample.as_mut() {
                Some(r) => r.process(&self.stereo, rated)?,
                None => rated.extend_from_slice(&self.stereo),
            }
            if let Some(node) = self.stretch.as_mut() {
                node.process(&self.pre, &mut self.fifo);
            }
        }
        Ok(())
    }

    /// Renders the next `out.len() / 2` frames and adds them, through the clip's gain, pan and
    /// fades, to `out`.
    pub fn render_add(&mut self, out: &mut [f32]) -> Result<(), SourceError> {
        let frames = out.len() / CHANNELS;
        self.fill(frames)?;
        if let Some(from) = self.mute_from {
            let first = usize::try_from(from - self.pos).map_or(0, |n| n.min(frames));
            // A mute point already behind the voice (negative) leaves `first` at 0: all silent.
            let at = self.fifo_at;
            self.fifo[at + first * CHANNELS..at + frames * CHANNELS].fill(0.0);
        }
        let src = &self.fifo[self.fifo_at..self.fifo_at + frames * CHANNELS];
        self.auto.mix(self.pos, src, out);
        self.fifo_at += frames * CHANNELS;
        self.pos += i64::try_from(frames).unwrap_or(0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::float_cmp,
        clippy::unwrap_used,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss
    )]

    use cutweave_model::{Duration, ItemId, MediaId, Time};

    use super::*;
    use crate::automation::Envelope;
    use crate::source::PcmFormat;
    use crate::tone::{Tone, ToneFactory, ToneSpec};

    fn clip(start: i64, end: i64, src_start: Time) -> ClipPlan {
        ClipPlan {
            item: ItemId::from_u128(1),
            media: MediaId::from_u128(1),
            stream: None,
            start,
            end,
            src_start,
            src_end: src_start
                .checked_add(Duration::from_secs(100).unwrap())
                .unwrap(),
            speed: cutweave_model::Speed::ONE,
            reverse: false,
            preserve_pitch: true,
            effect: None,
            tail: 0,
            env: Envelope::flat(1.0, start, end - start),
        }
    }

    #[test]
    fn same_rate_voices_play_the_source_from_the_exact_frame() {
        let spec = ToneSpec::new(
            Tone::Sine {
                freq_hz: 440.0,
                amplitude: 0.5,
                phase: 0.0,
            },
            PcmFormat::new(SampleRate::HZ_48_000, 2),
        );
        let factory = ToneFactory::new().with(MediaId::from_u128(1), spec);
        let src_start = SampleRate::HZ_48_000.samples_to_time(1000).unwrap();
        let mut c = clip(500, 100_000, src_start);
        c.env = Envelope::flat(2.0, 500, 99_500);
        // Opened 37 samples into the clip: source frame 1037.
        let mut v = ClipVoice::open(&factory, &c, SampleRate::HZ_48_000, 537).unwrap();
        let mut out = vec![0.0; 2 * 3000];
        for piece in out.chunks_mut(2 * 300) {
            v.render_add(piece).unwrap();
        }
        for (i, f) in out.as_chunks::<2>().0.iter().enumerate() {
            let want = 2.0 * spec.sample(1037 + i as u64);
            assert_eq!(f, &[want, want], "frame {i}");
        }
    }

    /// A stretched voice (speed 3/2, pitch kept) hands out the same frames however the requests
    /// are sized, as every other voice does: the offline mixdown and the workers cut the same
    /// clip into different blocks and must agree. It also differs from the resampled voice of
    /// the same clip, so the test is not passing on a stretcher that was never used.
    #[test]
    fn a_stretching_voice_is_independent_of_the_request_size() {
        let noise = ToneSpec::new(
            Tone::PinkNoise {
                amplitude: 0.5,
                seed: 3,
            },
            PcmFormat::new(SampleRate::HZ_44_100, 2),
        );
        let factory = ToneFactory::new().with(MediaId::from_u128(1), noise);
        let render = |preserve: bool, block: usize| {
            let mut c = clip(0, 60_000, Time::ZERO);
            c.speed = cutweave_model::Speed::new(3, 2).unwrap();
            c.preserve_pitch = preserve;
            c.env = Envelope::flat(1.0, 0, 60_000);
            let mut v = ClipVoice::open(&factory, &c, SampleRate::HZ_48_000, 0).unwrap();
            let mut out = vec![0.0; 2 * 20_000];
            for piece in out.chunks_mut(2 * block) {
                v.render_add(piece).unwrap();
            }
            out
        };
        let whole = render(true, 20_000);
        for block in [1, 77, 1024, 4096] {
            assert_eq!(whole, render(true, block), "block {block}");
        }
        assert_ne!(whole, render(false, 20_000));
        assert!(whole.iter().any(|&s| s.abs() > 0.01));
    }

    /// WBS: a seek re-primes the stretcher in under 50 ms. A seek opens a new voice (the old lane
    /// is dropped), so the cost is `open` plus the first block of output. The best of several
    /// tries is held to the bound, since the others share the machine with other work.
    #[test]
    fn a_stretching_voice_is_primed_within_50_ms_of_a_seek() {
        let factory = ToneFactory::new().with(
            MediaId::from_u128(1),
            ToneSpec::new(
                Tone::PinkNoise {
                    amplitude: 0.5,
                    seed: 1,
                },
                PcmFormat::new(SampleRate::HZ_48_000, 2),
            ),
        );
        for (num, den) in [(1, 4), (1, 2), (3, 2), (4, 1)] {
            let best = (0..7)
                .map(|_| {
                    let mut c = clip(0, 480_000, Time::ZERO);
                    c.speed = cutweave_model::Speed::new(num, den).unwrap();
                    let t = std::time::Instant::now();
                    let mut v =
                        ClipVoice::open(&factory, &c, SampleRate::HZ_48_000, 96_000).unwrap();
                    // 100 ms of output: what the mixer needs before it starts advancing.
                    v.render_add(&mut vec![0.0; 2 * 4800]).unwrap();
                    t.elapsed()
                })
                .min()
                .unwrap();
            eprintln!("{num}/{den}: open and first 100 ms in {best:?}");
            assert!(
                best < std::time::Duration::from_millis(50),
                "{num}/{den}: {best:?}"
            );
        }
    }

    #[test]
    fn short_sources_end_in_silence() {
        let spec = ToneSpec::new(
            Tone::Impulse {
                amplitude: 1.0,
                period: 1,
            },
            PcmFormat::new(SampleRate::HZ_48_000, 2),
        )
        .with_frames(10);
        let factory = ToneFactory::new().with(MediaId::from_u128(1), spec);
        let mut v = ClipVoice::open(
            &factory,
            &clip(0, 100, Time::ZERO),
            SampleRate::HZ_48_000,
            0,
        )
        .unwrap();
        let mut out = vec![0.0; 2 * 2000];
        v.render_add(&mut out).unwrap();
        assert!(out[..20].iter().all(|&s| s == 1.0));
        assert!(out[20..].iter().all(|&s| s == 0.0));
    }
}
