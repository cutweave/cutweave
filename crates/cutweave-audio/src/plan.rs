// SPDX-License-Identifier: GPL-3.0-or-later
//! Segment list → mixer plan: groups [`AudioSegment`]s into per-track buses and places every
//! clip on the output sample grid.
//!
//! **Sample grid.** A clip covering `[dst_start, dst_start + dst_duration)` plays the device
//! samples `[time_to_samples(dst_start), time_to_samples(dst_end))`, both ends rounded to the
//! nearest sample ([`Rounding::Nearest`]), so abutting clips tile the grid with no gap and no
//! overlap. The clip's first sample plays its source at `src_start` (the model's `source_time`,
//! WP-2D.01); sample `k` of the clip plays source time `src_start ± round(samples_to_time(k) ×
//! speed)` (minus when the clip is reversed).

use std::sync::Arc;

use cutweave_model::{
    Animatable, Duration, ItemId, MediaId, Rounding, SampleRate, Speed, Time, TrackId,
};
use cutweave_render::AudioSegment;

use crate::automation::Envelope;
use crate::bus::BusGraph;
use crate::dsp::CHANNELS;
use crate::error::MixError;

/// One clip on the output sample grid.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClipPlan {
    /// The clip.
    pub item: ItemId,
    /// Its media.
    pub media: MediaId,
    /// Its audio stream.
    pub stream: Option<u32>,
    /// First output sample (inclusive).
    pub start: i64,
    /// End output sample (exclusive).
    pub end: i64,
    /// Source time at `start` (reversed: the latest position, played first).
    pub src_start: Time,
    /// The other end of the played source range: exclusive end forwards, the lowest position
    /// reversed (a read-ahead hint).
    pub src_end: Time,
    /// Playback speed (WP-2D.01).
    pub speed: Speed,
    /// Played backwards (WP-2D.01).
    pub reverse: bool,
    /// Keeps the pitch at another speed (WP-2D.02), where the stretch node can (0.25x to 4x).
    pub preserve_pitch: bool,
    /// The voice effect the clip's source is rendered through (WP-2E.07).
    pub effect: Option<crate::voicefx::VoiceFx>,
    /// Output samples after `end` the clip keeps playing: an echo's tail (WP-2E.07), invisible on
    /// the timeline and cut short where the next clip of the track starts. Zero for most clips.
    pub tail: i64,
    /// Gain, pan and fades of the whole clip (WP-2E.01), on the output grid.
    pub env: Envelope,
}

/// The clips of one track, in start order, and the track bus's gains.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BusPlan {
    /// The track.
    pub track: TrackId,
    /// Linear bus gains (left, right): track gain and pan, mute and solo applied.
    pub gains: [f32; CHANNELS],
    /// Clips sorted by `start`. Shared with the lane renderers.
    pub clips: Arc<[ClipPlan]>,
    /// The track's keyframed gain (dB over sequence time), applied by the lane; part of the
    /// lane's content.
    pub envelope: Option<Animatable<f64>>,
}

impl ClipPlan {
    /// The output sample the clip stops sounding at: its end and its tail.
    pub fn play_end(&self) -> i64 {
        self.end + self.tail
    }
}

impl BusPlan {
    /// First output sample with audio, and the end of the last clip.
    pub fn span(&self) -> Option<(i64, i64)> {
        let start = self.clips.first()?.start;
        let end = self.clips.iter().map(ClipPlan::play_end).max()?;
        Some((start, end))
    }
}

/// Builds the buses of `segments` at the output rate `rate`, in the order tracks first appear
/// (the `evaluate_audio` order: top to bottom), with the gains `graph` gives each track (a
/// track the graph does not know plays at its segments' track gain).
///
/// Empty or sub-sample segments are dropped. A speed outside the model's range is rejected.
/// Speed changes keep the pitch (stretch node) between 0.25x and 4x unless the clip opts out, and
/// otherwise play by resampling; reversed clips read their source backwards.
pub(crate) fn plan_buses(
    segments: &[AudioSegment],
    rate: SampleRate,
    graph: &BusGraph,
) -> Result<Vec<BusPlan>, MixError> {
    let mut buses: Vec<(TrackId, [f32; CHANNELS], Vec<ClipPlan>)> = Vec::new();
    for seg in segments {
        let speed = Speed::new(seg.speed.0, seg.speed.1).map_err(|_| MixError::Unsupported {
            item: seg.item,
            reason: "the speed is outside 0.1x to 100x",
        })?;
        let span = Duration::from_flicks(speed.source(seg.dst_duration.flicks()).max(0))?;
        let src_end = if seg.reverse {
            seg.src_start.saturating_sub(span).max(Time::ZERO)
        } else {
            seg.src_start.checked_add(span)?
        };
        let dst_end = seg.dst_start.checked_add(seg.dst_duration)?;
        let start = rate.time_to_samples(seg.dst_start, Rounding::Nearest);
        let end = rate.time_to_samples(dst_end, Rounding::Nearest);
        let index = if let Some(i) = buses.iter().position(|b| b.0 == seg.track) {
            i
        } else {
            buses.push((
                seg.track,
                graph.gains_or(seg.track, seg.track_gain_db),
                Vec::new(),
            ));
            buses.len() - 1
        };
        let bus = &mut buses[index];
        if end <= start {
            continue;
        }
        bus.2.push(ClipPlan {
            item: seg.item,
            media: seg.media,
            stream: seg.stream,
            start,
            end,
            src_start: seg.src_start,
            src_end,
            speed,
            reverse: seg.reverse,
            preserve_pitch: seg.preserve_pitch,
            tail: 0,
            effect: seg
                .voice_effect
                .as_ref()
                .map(crate::voicefx::VoiceFx::from_model)
                .filter(|fx| *fx != crate::voicefx::VoiceFx::None),
            env: Envelope::of_segment(seg, rate)?,
        });
    }
    Ok(buses
        .into_iter()
        .filter(|b| !b.2.is_empty())
        .map(|(track, gains, mut clips)| {
            clips.sort_by_key(|c| (c.start, c.end));
            give_tails(&mut clips, rate);
            BusPlan {
                track,
                gains,
                clips: clips.into(),
                envelope: graph.gain_envelope(track).cloned(),
            }
        })
        .collect())
}

/// Source time played at output sample `at` of `clip` (`at ≥ clip.start`): the timeline offset
/// times the speed, from `src_start`, backwards when reversed.
/// Gives the clips with an echo tail (`tail: true`) the room they have: the tail the effect makes,
/// at the clip's speed, up to where the next clip of the track starts (the clips are in start
/// order). A reversed clip has none: its echo would come before its sound.
fn give_tails(clips: &mut [ClipPlan], rate: SampleRate) {
    for i in 0..clips.len() {
        let Some(fx) = clips[i].effect else { continue };
        let wanted = fx.tail_frames(rate.hz());
        if wanted == 0 || clips[i].reverse {
            continue;
        }
        let speed = clips[i].speed;
        let wanted = i128::try_from(wanted).unwrap_or(0) * i128::from(speed.den())
            / i128::from(speed.num().max(1));
        let room = clips
            .get(i + 1)
            .map_or(i64::MAX, |next| next.start - clips[i].end);
        clips[i].tail = i64::try_from(wanted).unwrap_or(i64::MAX).min(room).max(0);
        clips[i].env.hold = clips[i].tail;
    }
}

pub(crate) fn source_time_at(
    clip: &ClipPlan,
    rate: SampleRate,
    at: i64,
) -> Result<Time, cutweave_model::TimeError> {
    let offset = rate.samples_to_time(at - clip.start)?;
    let moved = Duration::from_flicks(clip.speed.source(offset.flicks()))?;
    if clip.reverse {
        Ok(clip.src_start.saturating_sub(moved).max(Time::ZERO))
    } else {
        clip.src_start.checked_add(moved)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp, clippy::unwrap_used)]

    use super::*;
    use crate::dsp::db_to_gain;

    fn plan(segs: &[AudioSegment], rate: SampleRate) -> Result<Vec<BusPlan>, MixError> {
        plan_buses(segs, rate, &BusGraph::from_segments(segs))
    }

    fn seg(track: u128, item: u128, start: i64, dur: i64) -> AudioSegment {
        AudioSegment {
            item: ItemId::from_u128(item),
            track: TrackId::from_u128(track),
            media: MediaId::from_u128(1),
            stream: Some(0),
            dst_start: Time::from_flicks(start).unwrap(),
            dst_duration: Duration::from_flicks(dur).unwrap(),
            src_start: Time::from_flicks(0).unwrap(),
            clip_gain_db: 0.0,
            clip_start: Time::from_flicks(start).unwrap(),
            clip_duration: Duration::from_flicks(dur).unwrap(),
            gain: cutweave_model::Animatable::Static(0.0),
            pan: cutweave_model::Animatable::Static(0.0),
            fade_in: cutweave_model::Fade::default(),
            fade_out: cutweave_model::Fade::default(),
            track_gain_db: -6.0,
            reverse: false,
            preserve_pitch: true,
            voice_effect: None,
            speed: (1, 1),
            sample_rate: SampleRate::HZ_48_000,
            enclosing: Vec::new(),
        }
    }

    /// Flicks per sample at 48 kHz.
    const S: i64 = 14_700;

    #[test]
    fn clips_round_to_the_nearest_sample_and_tile() {
        let rate = SampleRate::HZ_48_000;
        // 29.97 fps frame boundaries are not sample-aligned: 1601.6 samples per frame.
        let frame = 23_543_520; // flicks per frame at 30000/1001
        let segs = [seg(1, 1, 0, frame), seg(1, 2, frame, frame)];
        let buses = plan(&segs, rate).unwrap();
        assert_eq!(buses.len(), 1);
        let c = &buses[0].clips;
        assert_eq!((c[0].start, c[0].end), (0, 1602));
        assert_eq!((c[1].start, c[1].end), (1602, 3203));
        assert!((buses[0].gains[0] - db_to_gain(-6.0)).abs() < f32::EPSILON);
        assert_eq!(buses[0].gains[0], buses[0].gains[1]);
    }

    #[test]
    fn buses_follow_track_order_and_clips_sort_by_start() {
        let rate = SampleRate::HZ_48_000;
        let segs = [
            seg(2, 1, 10 * S, 5 * S),
            seg(1, 2, 0, 5 * S),
            seg(2, 3, 0, 5 * S),
            seg(3, 4, 0, S / 4), // shorter than half a sample: dropped
        ];
        let buses = plan(&segs, rate).unwrap();
        assert_eq!(buses.len(), 2);
        assert_eq!(buses[0].track, TrackId::from_u128(2));
        assert_eq!(buses[0].clips[0].item, ItemId::from_u128(3));
        assert_eq!(buses[0].span(), Some((0, 15)));
        assert_eq!(buses[1].track, TrackId::from_u128(1));
    }

    #[test]
    fn speed_and_reverse_map_the_source_and_bad_speeds_are_rejected() {
        let rate = SampleRate::HZ_48_000;
        let mut s = seg(1, 1, 100 * S, 1000 * S);
        s.src_start = Time::from_flicks(3000 * S).unwrap();
        s.speed = (2, 1);
        let buses = plan(&[s.clone()], rate).unwrap();
        let clip = &buses[0].clips[0];
        assert_eq!(clip.src_end, Time::from_flicks(5000 * S).unwrap());
        assert_eq!(
            source_time_at(clip, rate, 150).unwrap(),
            Time::from_flicks(3100 * S).unwrap()
        );
        s.reverse = true;
        let buses = plan(&[s.clone()], rate).unwrap();
        let clip = &buses[0].clips[0];
        assert_eq!(clip.src_end, Time::from_flicks(1000 * S).unwrap());
        assert_eq!(
            source_time_at(clip, rate, 150).unwrap(),
            Time::from_flicks(2900 * S).unwrap()
        );
        s.speed = (3, 3);
        assert!(plan(&[s.clone()], rate).is_ok());
        s.speed = (1, 20);
        assert!(matches!(
            plan(&[s.clone()], rate),
            Err(MixError::Unsupported { .. })
        ));
        s.speed = (2, 0);
        assert!(plan(&[s], rate).is_err());
    }

    #[test]
    fn source_time_follows_the_output_grid() {
        let rate = SampleRate::HZ_48_000;
        let mut s = seg(1, 1, 100 * S, 1000 * S);
        s.src_start = Time::from_flicks(7 * S).unwrap();
        let buses = plan(&[s], rate).unwrap();
        let clip = &buses[0].clips[0];
        assert_eq!(
            source_time_at(clip, rate, 100).unwrap(),
            Time::from_flicks(7 * S).unwrap()
        );
        assert_eq!(
            source_time_at(clip, rate, 150).unwrap(),
            Time::from_flicks(57 * S).unwrap()
        );
    }
}
