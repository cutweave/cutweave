// SPDX-License-Identifier: GPL-3.0-or-later
//! Playing a clip through its cached voice-effect render: [`VoiceFxSources`], a [`SourceFactory`]
//! that stands in front of the one that decodes the media.
//!
//! The mixer opens a clip's source by [`SourceRequest`]; when the request carries an effect, the
//! decorator looks for the render of that clip's source range in the [`VoiceFxCache`]:
//!
//! * **Found:** the clip plays the cached WAV, positioned so that frame `n` of the source is
//!   still frame `n` (the render holds only the clip's range; before it the source is silent and
//!   after it, ended). Speed, reverse and the stretch of WP-2D.02 then work on it as on any
//!   other source.
//! * **Missing, [`Miss::Original`]** (playback): the clip plays the original, unchanged, and
//!   [`Pending`] is reported so a job can make the render; the clip shows a "processing" badge
//!   meanwhile. When the job is done the mixer is fed the same plan again and the clip's voice
//!   is reopened on the render.
//! * **Missing, [`Miss::Render`]** (export, mixdown): the effect is rendered here and then, so
//!   that export and preview play the one file and cannot differ.
//!
//! Everything here runs on a mixer worker thread, a job thread or an export thread, never in the
//! audio callback.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cutweave_model::{ItemId, MediaId, Rounding, SampleRate, Time};

use super::{VoiceFxCache, VoiceFxKey};
use crate::dsp::{CHANNELS, downmix_into};
use crate::error::SourceError;
use crate::source::{ClipEffect, PcmFormat, PcmSource, SourceFactory, SourceRequest};

/// What a source does when its clip's render is not in the cache yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// Play the original and report the render as [`Pending`] (playback).
    Original,
    /// Render it now (export and mixdown).
    Render,
}

/// A render some clip is waiting for.
#[derive(Clone, Debug)]
pub struct Pending {
    /// The clip.
    pub item: ItemId,
    /// What to render and where it is cached.
    pub key: VoiceFxKey,
    /// The request that opens the original (its `effect` is cleared).
    pub request: SourceRequest,
}

type HashOf = Arc<dyn Fn(MediaId) -> Option<String> + Send + Sync>;
type OnPending = Arc<dyn Fn(Pending) + Send + Sync>;

/// A [`SourceFactory`] that plays clips through their voice effects (see the module docs).
#[derive(Clone)]
pub struct VoiceFxSources {
    inner: Arc<dyn SourceFactory>,
    cache: VoiceFxCache,
    hash_of: HashOf,
    miss: Miss,
    on_pending: OnPending,
}

impl std::fmt::Debug for VoiceFxSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceFxSources")
            .field("cache", &self.cache)
            .field("miss", &self.miss)
            .finish_non_exhaustive()
    }
}

impl VoiceFxSources {
    /// Sources that play `inner` through the renders in `cache`. `hash_of` gives a media's
    /// content hash (a media without one cannot be cached and plays unchanged); `on_pending` is
    /// told of every clip opened on the original while its render is missing (only with
    /// [`Miss::Original`]).
    #[must_use]
    pub fn new(
        inner: Arc<dyn SourceFactory>,
        cache: VoiceFxCache,
        hash_of: impl Fn(MediaId) -> Option<String> + Send + Sync + 'static,
        miss: Miss,
        on_pending: impl Fn(Pending) + Send + Sync + 'static,
    ) -> VoiceFxSources {
        VoiceFxSources {
            inner,
            cache,
            hash_of: Arc::new(hash_of),
            miss,
            on_pending: Arc::new(on_pending),
        }
    }
}

impl VoiceFxSources {
    /// What `request` needs rendered, if it has an effect and the render is not in the cache.
    #[must_use]
    pub fn pending(&self, request: &SourceRequest) -> Option<Pending> {
        let (pending, _) = self.target(request)?;
        self.cache.lookup(&pending.key).is_none().then_some(pending)
    }

    /// The render `request` plays through: its key, as a [`Pending`], and the range's start.
    fn target(&self, request: &SourceRequest) -> Option<(Pending, Time)> {
        let effect = request.effect?;
        let media_hash = (self.hash_of)(request.media)?;
        // A reversed clip asks for its range backwards.
        let (lo, hi) = if request.start <= request.end {
            (request.start, request.end)
        } else {
            (request.end, request.start)
        };
        let key = VoiceFxKey {
            media_hash,
            stream: request.stream,
            start: lo.flicks(),
            end: hi.flicks(),
            effect: effect.fx,
        };
        let request = SourceRequest {
            effect: None,
            ..*request
        };
        Some((
            Pending {
                item: effect.item,
                key,
                request,
            },
            lo,
        ))
    }
}

impl SourceFactory for VoiceFxSources {
    fn open(&self, request: &SourceRequest) -> Result<Box<dyn PcmSource>, SourceError> {
        let plain = SourceRequest {
            effect: None,
            ..*request
        };
        let Some((pending, lo)) = self.target(request) else {
            return self.inner.open(&plain);
        };
        let path = match self.cache.lookup(&pending.key) {
            Some(path) => path,
            None => match self.miss {
                Miss::Original => {
                    (self.on_pending)(pending);
                    return self.inner.open(&plain);
                }
                Miss::Render => render_range(&*self.inner, &self.cache, &pending)?,
            },
        };
        Ok(Box::new(WavSource::open(&path, lo)?))
    }
}

/// The clips of `segments` that play through a voice effect, as the source requests the mixer
/// will open for them (with the effect set): what an engine looks at to render the effects
/// before anyone presses play. `rate` is the mix's rate.
#[must_use]
pub fn effect_requests(
    segments: &[cutweave_render::AudioSegment],
    rate: SampleRate,
) -> Vec<SourceRequest> {
    let graph = crate::BusGraph::from_segments(segments);
    let Ok(buses) = crate::plan::plan_buses(segments, rate, &graph) else {
        return Vec::new();
    };
    buses
        .iter()
        .flat_map(|bus| bus.clips.iter())
        .filter_map(|clip| {
            clip.effect.map(|fx| SourceRequest {
                media: clip.media,
                stream: clip.stream,
                start: clip.src_start,
                end: clip.src_end,
                effect: Some(ClipEffect {
                    item: clip.item,
                    fx,
                }),
            })
        })
        .collect()
}

/// Renders `pending`'s range of the original through its effect into `cache` (decoding it,
/// down-mixed to stereo at the media's rate) unless it is already there, and returns the file.
/// This is a job's body: it decodes and runs the effect on the calling thread, which takes
/// about a second per minute of audio for the slowest effect.
///
/// # Errors
/// The source cannot be opened or read, or the file cannot be written.
pub fn render_range(
    sources: &dyn SourceFactory,
    cache: &VoiceFxCache,
    pending: &Pending,
) -> Result<PathBuf, SourceError> {
    if let Some(path) = cache.lookup(&pending.key) {
        return Ok(path);
    }
    let time = |flicks| {
        Time::from_flicks(flicks).map_err(|e| SourceError::Format(format!("source range: {e}")))
    };
    let (lo, hi) = (time(pending.key.start)?, time(pending.key.end)?);
    let mut source = sources.open(&pending.request)?;
    let PcmFormat { rate, channels } = source.format();
    let channels = usize::from(channels).max(1);
    let from = u64::try_from(rate.time_to_samples(lo, Rounding::Nearest)).unwrap_or(0);
    let to = u64::try_from(rate.time_to_samples(hi, Rounding::Nearest)).unwrap_or(0);
    source.seek(from)?;
    let mut stereo = Vec::new();
    let mut raw = vec![0.0f32; 4096 * channels];
    let mut left = to.saturating_sub(from);
    while left > 0 {
        let want = usize::try_from(left).unwrap_or(usize::MAX).min(4096);
        let got = source.read(&mut raw[..want * channels])?;
        if got == 0 {
            break;
        }
        let at = stereo.len();
        stereo.resize(at + got * CHANNELS, 0.0);
        downmix_into(&raw[..got * channels], channels, &mut stereo[at..]);
        left -= got as u64;
    }
    // A source that ends early leaves the render shorter than the range, which the player
    // treats as the end of the media.
    let (path, _) = cache
        .get_or_render(&pending.key, rate.hz(), || stereo)
        .map_err(|e| SourceError::Decode(format!("voice effect cache: {e}")))?;
    Ok(path)
}

/// A cached render as a source: a stereo float WAV held in memory, placed at `offset` frames of
/// the media so frame `n` of the source is the same frame of the original.
struct WavSource {
    rate: SampleRate,
    samples: Vec<f32>,
    /// The media frame the render's first frame is.
    offset: u64,
    /// The next media frame to read.
    pos: u64,
}

impl WavSource {
    fn open(path: &Path, start: Time) -> Result<WavSource, SourceError> {
        let bad = |what: &str| SourceError::Format(format!("{}: {what}", path.display()));
        let bytes = std::fs::read(path).map_err(|e| bad(&e.to_string()))?;
        if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[36..40] != b"data" {
            return Err(bad("not a voice effect render"));
        }
        let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let long = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        if word(20) != 3 || usize::from(word(22)) != CHANNELS {
            return Err(bad("not stereo 32-bit float"));
        }
        let rate = SampleRate::new(long(24)).map_err(|e| bad(&e.to_string()))?;
        let len = usize::try_from(long(40)).unwrap_or(0).min(bytes.len() - 44);
        let samples = bytes[44..44 + len]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let offset = u64::try_from(rate.time_to_samples(start, Rounding::Nearest)).unwrap_or(0);
        Ok(WavSource {
            rate,
            samples,
            offset,
            pos: 0,
        })
    }
}

impl PcmSource for WavSource {
    fn format(&self) -> PcmFormat {
        PcmFormat::new(self.rate, 2)
    }

    fn has_tail(&self) -> bool {
        true
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.pos = frame;
        Ok(())
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, SourceError> {
        let want = out.len() / CHANNELS;
        if self.pos < self.offset {
            // Before the render's range the sound is silent, as far as the render goes.
            let gap = usize::try_from(self.offset - self.pos)
                .unwrap_or(usize::MAX)
                .min(want);
            out[..gap * CHANNELS].fill(0.0);
            self.pos += gap as u64;
            return Ok(gap);
        }
        let at = usize::try_from(self.pos - self.offset).unwrap_or(usize::MAX);
        let have = (self.samples.len() / CHANNELS).saturating_sub(at);
        let n = want.min(have);
        out[..n * CHANNELS].copy_from_slice(&self.samples[at * CHANNELS..(at + n) * CHANNELS]);
        self.pos += n as u64;
        Ok(n)
    }
}
