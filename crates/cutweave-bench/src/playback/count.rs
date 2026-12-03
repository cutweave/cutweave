// SPDX-License-Identifier: GPL-3.0-or-later
//! The arithmetic of the playback benchmarks, kept apart from the engine so it can be tested
//! against scripted input: how a dropped frame is counted, what an A/V offset is and how a
//! drift is read out of a long run.
//!
//! # A dropped frame
//!
//! The transport already counts the frames it skips (`PlaybackStats::dropped`), but a benchmark
//! that only copies that counter would be grading the loop by its own account. So the count here
//! is made from what the sink received. The observer polls the transport's counters faster than
//! a frame lasts and, between two looks, compares two numbers:
//!
//! * how far the newest delivered frame moved on the sequence's frame grid (`last_frame`), and
//! * how many frames were delivered meanwhile (`delivered`).
//!
//! Every grid frame the newest one moved past but that was not delivered is a **dropped frame**:
//! the picture the person should have seen for that frame period was never shown. A frame that is
//! delivered twice (a quality change re-renders the frame on screen) must not hide a drop that
//! happened elsewhere, so the difference is taken per look and never goes below zero; the counts
//! of different looks are added, not netted.
//!
//! Two things this cannot see are counted separately. A **stall** (nothing is delivered at all,
//! so `last_frame` stops) shows only when the next frame arrives, or never if the run ends in it,
//! so at the end the audio clock is read and every frame the clock has passed by more than
//! [`STALL_ALLOWANCE`] without being delivered is added. And a look that finds the counters
//! moved by a stalled observer is no worse than a coarser look: it can only merge drops, not lose
//! them.

use crate::stats::percentile;

/// Flicks per second (arch §4.1).
pub const FLICKS_PER_SECOND: i64 = 705_600_000;
/// Frames the audio clock may be ahead of the newest delivered frame at the end of a run before
/// the difference counts as a stall: one frame is in flight whenever the loop is on time.
pub const STALL_ALLOWANCE: i64 = 2;

/// The transport's counters at one look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// Frames delivered to the sink so far.
    pub delivered: u64,
    /// Index of the newest delivered frame on the sequence's grid.
    pub last_frame: i64,
    /// The transport's own count of skipped frames.
    pub engine_dropped: u64,
}

/// The frames dropped over a run, counted from what was delivered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drops {
    /// Grid frames passed over without being delivered, summed over the looks.
    pub skipped: u64,
    /// Frames the clock had passed at the end that were never delivered (see the module docs).
    pub stalled: u64,
    /// What the transport itself counted over the same run.
    pub engine: u64,
    /// Frames delivered over the run.
    pub delivered: u64,
    /// Seconds into the run of every look that found a drop, for "was it only the start?".
    pub at_secs: Vec<f64>,
    /// Looks that found a frame delivered without the grid moving (redelivered frames).
    pub redelivered: u64,
    /// Looks that found the newest frame *earlier* than the one before: a frame shown after a
    /// later one. Not a drop (the frame was delivered), but a visible judder, and it only
    /// happens while the loop recovers from falling behind, so it is reported beside the drops.
    pub reversed: u64,
    /// Milliseconds between consecutive deliveries, as the observer saw them.
    pub gaps_ms: Vec<f64>,
}

impl Drops {
    /// The count the benchmark reports: what this observer counted, or what the transport
    /// counted when that is more. The two agree on a quiet run; when they differ the larger one
    /// is the honest figure, and [`disagrees`](Self::disagrees) says so.
    #[must_use]
    pub fn total(&self) -> u64 {
        (self.skipped + self.stalled).max(self.engine)
    }

    /// Whether the two counts differ.
    #[must_use]
    pub fn disagrees(&self) -> bool {
        self.skipped + self.stalled != self.engine
    }

    /// Drops that happened in the first `secs` seconds of the run.
    #[must_use]
    pub fn within(&self, secs: f64) -> usize {
        self.at_secs.iter().filter(|t| **t <= secs).count()
    }
}

/// Counts dropped frames from successive looks (see the module docs).
#[derive(Clone, Debug)]
pub struct DropCounter {
    first: Look,
    last: Look,
    last_delivery_ns: Option<u64>,
    started_ns: u64,
    out: Drops,
}

impl DropCounter {
    /// A counter whose run starts at `now_ns` with the transport in state `first`.
    #[must_use]
    pub fn new(first: Look, now_ns: u64) -> DropCounter {
        DropCounter {
            first,
            last: first,
            last_delivery_ns: None,
            started_ns: now_ns,
            out: Drops::default(),
        }
    }

    /// One look at the counters, `now_ns` on any monotonic clock.
    pub fn look(&mut self, now_ns: u64, look: Look) {
        let moved = look.last_frame.saturating_sub(self.last.last_frame);
        let delivered = look.delivered.saturating_sub(self.last.delivered);
        if delivered > 0 {
            if moved < 0 {
                self.out.reversed += 1;
            }
            if let Some(prev) = self.last_delivery_ns {
                #[allow(clippy::cast_precision_loss)]
                self.out
                    .gaps_ms
                    .push(now_ns.saturating_sub(prev) as f64 / 1e6);
            }
            self.last_delivery_ns = Some(now_ns);
            let moved = u64::try_from(moved).unwrap_or(0);
            if moved == 0 {
                self.out.redelivered += delivered;
            }
            // `moved` grid steps happened; `delivered` frames account for that many of them
            // (the first of them lands on the step it moved to, the others on steps before).
            let missing = moved.saturating_sub(delivered);
            if missing > 0 {
                self.out.skipped += missing;
                #[allow(clippy::cast_precision_loss)]
                self.out
                    .at_secs
                    .push(now_ns.saturating_sub(self.started_ns) as f64 / 1e9);
            }
        }
        self.last = look;
    }

    /// Ends the run: `clock_frame` is the grid frame the audio clock is at.
    #[must_use]
    pub fn finish(mut self, clock_frame: i64) -> Drops {
        let lag = clock_frame.saturating_sub(self.last.last_frame);
        if lag > STALL_ALLOWANCE {
            self.out.stalled = u64::try_from(lag - STALL_ALLOWANCE).unwrap_or(0);
        }
        self.out.delivered = self.last.delivered.saturating_sub(self.first.delivered);
        self.out.engine = self
            .last
            .engine_dropped
            .saturating_sub(self.first.engine_dropped);
        self.out
    }
}

/// One frame as it reached the sink, with the audio clock read at that moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presented {
    /// Seconds since the start of the run (any steady clock).
    pub at_secs: f64,
    /// Frame index on the sequence grid.
    pub frame: i64,
    /// The audio clock's timeline position when the frame was seen, in flicks.
    pub clock_flicks: i64,
}

/// The A/V offset of one presented frame in milliseconds: **the audio clock's position when the
/// frame reached the sink, minus the frame's own start**. Positive: the picture came after the
/// sound that belongs to it (late); negative: before it (early). A frame is on screen for one
/// frame period starting when it is delivered, so a perfectly timed loop that floors to the
/// frame grid shows offsets spread over `0 .. one frame period`; that spread is the
/// quantisation of a frame grid, not an error, and the budget is wide enough to hold it.
#[must_use]
#[allow(clippy::cast_precision_loss)] // flicks of a few minutes, far below 2^52
pub fn offset_ms(p: &Presented, fps: i64) -> f64 {
    let start = p.frame.saturating_mul(FLICKS_PER_SECOND) / fps.max(1);
    #[allow(clippy::cast_precision_loss)]
    let flicks = p.clock_flicks.saturating_sub(start) as f64;
    flicks / (FLICKS_PER_SECOND as f64 / 1000.0)
}

/// What a set of presented frames says about A/V sync.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncStats {
    /// Frames the figures are from.
    pub frames: usize,
    /// Median signed offset, ms.
    pub median_ms: f64,
    /// 95th percentile of the absolute offset, ms: the figure the budget row is judged on.
    pub p95_abs_ms: f64,
    /// Largest absolute offset, ms.
    pub max_abs_ms: f64,
    /// Median signed offset of the frames that carry a flash (the first frame of every second),
    /// ms; `NaN` with none.
    pub flash_median_ms: f64,
    /// How many of the frames carry a flash.
    pub flashes: usize,
}

/// The statistics of `presented`, leaving out the first `skip_secs` of the run (the audio
/// priming after a play or a loop restart, where the clock holds still by design).
#[must_use]
pub fn sync_stats(presented: &[Presented], fps: i64, skip_secs: f64) -> SyncStats {
    let kept: Vec<&Presented> = presented
        .iter()
        .filter(|p| p.at_secs >= skip_secs)
        .collect();
    let signed: Vec<f64> = kept.iter().map(|p| offset_ms(p, fps)).collect();
    let mut abs: Vec<f64> = signed.iter().map(|v| v.abs()).collect();
    abs.sort_by(f64::total_cmp);
    let mut sorted = signed.clone();
    sorted.sort_by(f64::total_cmp);
    let mut flash: Vec<f64> = kept
        .iter()
        .zip(&signed)
        .filter(|(p, _)| p.frame.rem_euclid(fps.max(1)) == 0)
        .map(|(_, v)| *v)
        .collect();
    flash.sort_by(f64::total_cmp);
    SyncStats {
        frames: kept.len(),
        median_ms: percentile(&sorted, 0.5),
        p95_abs_ms: percentile(&abs, 0.95),
        max_abs_ms: abs.last().copied().unwrap_or(0.0),
        flash_median_ms: if flash.is_empty() {
            f64::NAN
        } else {
            percentile(&flash, 0.5)
        },
        flashes: flash.len(),
    }
}

/// One frame the sync observer saw reach the sink, with what the transport and the instrument
/// were doing at that look: what puts an offset against the transport's events (issue #329).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The frame and the clock.
    pub presented: Presented,
    /// The transport's request epoch at the look: a change since the reading before is a
    /// transport event (a play, a loop's restart, a seek).
    pub epoch: u64,
    /// The audio clock's generation at the look: a change is an audio seek the clock took up.
    pub clock_generation: u64,
    /// How long the look took, from reading the counters to reading the clock (ms). The clock is
    /// read last, so every moment of this is added to the offset: the instrument's own error in
    /// this reading.
    pub look_ms: f64,
    /// From the start of the render to the delivery of the playback frames the transport
    /// delivered since the reading before (mean, ms; `NaN` when it counted none).
    pub render_ms: f64,
    /// How late the render thread started those frames after their deadline (mean, ms; `NaN`
    /// when no wait ended in a render).
    pub late_ms: f64,
    /// Frames the transport counted as dropped since the reading before.
    pub dropped: u64,
    /// The epoch changed since the reading before: a transport event happened between the two
    /// looks, so this one's frame may have been delivered before it and its clock read after it
    /// (a loop's restart in the observer's gap reads the last frame of a pass against the clock
    /// of the next, a minute off). Such a reading says nothing about sync; the probe leaves it
    /// out of its figures.
    pub straddles_event: bool,
}

/// How long after a transport event (a play, a loop's restart, a seek) a reading still counts as
/// at that event: the audio re-primes and the new position's first frames are decoded there.
pub const SETTLE_SECS: f64 = 2.0;

/// Why a reading's offset is what it is, as far as the readings around it tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The look itself took at least half the offset: the instrument's error, not the engine's.
    Instrument,
    /// Within [`SETTLE_SECS`] of a play, a loop's restart or a seek.
    TransportEvent,
    /// The audio clock moved at least half the offset further (or less far) than the host clock
    /// since the reading before: the master clock jumped or held, and the picture followed it.
    ClockStep,
    /// The frame took at least half the offset from the start of its render to its delivery,
    /// counting how late the render started.
    LateFrame,
    /// None of these: steady playback with nothing around it to blame.
    Steady,
}

impl Cause {
    /// The word the probe's output uses.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Cause::Instrument => "the instrument (a slow look)",
            Cause::TransportEvent => "a transport event (play, loop restart or seek)",
            Cause::ClockStep => "a step of the audio clock",
            Cause::LateFrame => "a late frame (render to delivery)",
            Cause::Steady => "steady playback",
        }
    }
}

/// Where a reading sits against the readings around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Index into the readings.
    pub index: usize,
    /// Its signed offset, ms.
    pub offset_ms: f64,
    /// Seconds since the last transport event before it: the last change of the epoch or of the
    /// clock's generation, or the first reading.
    pub since_event_secs: f64,
    /// How much further the audio clock moved than the host clock since the reading before, ms:
    /// about 0 while the clock runs at its rate, positive when it jumped ahead, negative when it
    /// held still (0 for the first reading).
    pub clock_step_ms: f64,
    /// What the readings around it say the offset comes from.
    pub cause: Cause,
}

/// For every reading, when the last transport event at or before it happened (seconds): the
/// first reading, or the latest one whose epoch or clock generation differs from the one before.
#[must_use]
pub fn event_times(readings: &[Reading]) -> Vec<f64> {
    let mut out = Vec::with_capacity(readings.len());
    let mut at = readings.first().map_or(0.0, |r| r.presented.at_secs);
    for (i, r) in readings.iter().enumerate() {
        if let Some(prev) = i.checked_sub(1).map(|j| &readings[j])
            && (r.epoch != prev.epoch || r.clock_generation != prev.clock_generation)
        {
            at = r.presented.at_secs;
        }
        out.push(at);
    }
    out
}

/// Places reading `index` of `readings` (see [`Placed`]).
#[must_use]
pub fn place(readings: &[Reading], index: usize, fps: i64) -> Option<Placed> {
    let events = event_times(readings.get(..=index)?);
    place_at(readings, index, fps, *events.last()?)
}

/// [`place`] with the time of the last transport event before the reading already known.
fn place_at(readings: &[Reading], index: usize, fps: i64, event_at: f64) -> Option<Placed> {
    let r = readings.get(index)?;
    let offset = offset_ms(&r.presented, fps);
    let clock_step_ms = index
        .checked_sub(1)
        .and_then(|i| readings.get(i))
        .map_or(0.0, |prev| {
            #[allow(clippy::cast_precision_loss)] // flicks of a soak, far below 2^52
            let clock = (r.presented.clock_flicks - prev.presented.clock_flicks) as f64
                / (FLICKS_PER_SECOND as f64 / 1000.0);
            clock - (r.presented.at_secs - prev.presented.at_secs) * 1000.0
        });
    let since_event_secs = r.presented.at_secs - event_at;
    let half = offset.abs() / 2.0;
    let frame_ms = nan_zero(r.render_ms) + nan_zero(r.late_ms);
    let cause = if r.straddles_event {
        Cause::TransportEvent
    } else if r.look_ms >= half {
        Cause::Instrument
    } else if since_event_secs < SETTLE_SECS {
        Cause::TransportEvent
    } else if clock_step_ms.abs() >= half {
        Cause::ClockStep
    } else if frame_ms >= half {
        Cause::LateFrame
    } else {
        Cause::Steady
    };
    Some(Placed {
        index,
        offset_ms: offset,
        since_event_secs,
        clock_step_ms,
        cause,
    })
}

fn nan_zero(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// The `n` worst readings among those `keep` accepts, by absolute offset, at least `apart_secs`
/// from each other (so one bad moment is listed once, not with every frame around it), worst
/// first.
#[must_use]
pub fn worst_readings(
    readings: &[Reading],
    fps: i64,
    keep: impl Fn(&Reading) -> bool,
    n: usize,
    apart_secs: f64,
) -> Vec<Placed> {
    let mut order: Vec<usize> = (0..readings.len())
        .filter(|&i| keep(&readings[i]))
        .collect();
    order.sort_by(|&a, &b| {
        offset_ms(&readings[b].presented, fps)
            .abs()
            .total_cmp(&offset_ms(&readings[a].presented, fps).abs())
    });
    let events = event_times(readings);
    let mut out: Vec<Placed> = Vec::new();
    for i in order {
        if out.len() >= n {
            break;
        }
        let at = readings[i].presented.at_secs;
        if out
            .iter()
            .any(|p| (readings[p.index].presented.at_secs - at).abs() < apart_secs)
        {
            continue;
        }
        if let Some(p) = place_at(readings, i, fps, events[i]) {
            out.push(p);
        }
    }
    out
}

/// How many of the readings `keep` accepts are off by more than `over_ms`, by [`Cause`] (in the
/// order the variants are declared): whether large offsets sit at transport events or in steady
/// playback.
#[must_use]
pub fn causes_over(
    readings: &[Reading],
    fps: i64,
    keep: impl Fn(&Reading) -> bool,
    over_ms: f64,
) -> [usize; 5] {
    let events = event_times(readings);
    let mut out = [0; 5];
    for (i, r) in readings.iter().enumerate() {
        if !keep(r) || offset_ms(&r.presented, fps).abs() <= over_ms {
            continue;
        }
        if let Some(p) = place_at(readings, i, fps, events[i]) {
            out[p.cause as usize] += 1;
        }
    }
    out
}

/// The readings as CSV, one row each, with the run they belong to and whether the statistics
/// kept them: the whole soak, to be read beside the result when its worst moment needs a closer
/// look.
pub fn trace_csv(
    out: &mut String,
    run: usize,
    readings: &[Reading],
    fps: i64,
    keep: impl Fn(&Reading) -> bool,
) {
    use std::fmt::Write as _;
    if out.is_empty() {
        out.push_str(
            "run,at_ms,frame,clock_ms,offset_ms,epoch,clock_generation,look_ms,render_ms,late_ms,\
             dropped,straddles_event,kept\n",
        );
    }
    for r in readings {
        let p = &r.presented;
        #[allow(clippy::cast_precision_loss)] // flicks of a soak, far below 2^52
        let clock_ms = p.clock_flicks as f64 / (FLICKS_PER_SECOND as f64 / 1000.0);
        let _ = writeln!(
            out,
            "{run},{:.3},{},{clock_ms:.3},{:.3},{},{},{:.3},{:.3},{:.3},{},{},{}",
            p.at_secs * 1000.0,
            p.frame,
            offset_ms(p, fps),
            r.epoch,
            r.clock_generation,
            r.look_ms,
            r.render_ms,
            r.late_ms,
            r.dropped,
            u8::from(r.straddles_event),
            u8::from(keep(r)),
        );
    }
}

/// Drift over a long run, in frames: the median signed offset of the last `window_secs` seconds
/// minus that of the first `window_secs` seconds after `skip_secs`, over the frame period.
/// `None` when either window has no frames.
#[must_use]
pub fn drift_frames(
    presented: &[Presented],
    fps: i64,
    skip_secs: f64,
    window_secs: f64,
) -> Option<f64> {
    let end = presented.last()?.at_secs;
    let median = |lo: f64, hi: f64| {
        let mut v: Vec<f64> = presented
            .iter()
            .filter(|p| p.at_secs >= lo && p.at_secs < hi)
            .map(|p| offset_ms(p, fps))
            .collect();
        v.sort_by(f64::total_cmp);
        (!v.is_empty()).then(|| percentile(&v, 0.5))
    };
    let first = median(skip_secs, skip_secs + window_secs)?;
    let last = median(end - window_secs, end + 1.0)?;
    #[allow(clippy::cast_precision_loss)]
    let frame_ms = 1000.0 / fps.max(1) as f64;
    Some((last - first) / frame_ms)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss
    )]

    use super::*;

    const MS: u64 = 1_000_000;

    fn look(delivered: u64, last_frame: i64, engine: u64) -> Look {
        Look {
            delivered,
            last_frame,
            engine_dropped: engine,
        }
    }

    #[test]
    fn a_clean_run_drops_nothing() {
        let mut c = DropCounter::new(look(1, 0, 0), 0);
        for n in 1..=60 {
            c.look(n * 16 * MS, look(1 + n, i64::try_from(n).unwrap(), 0));
        }
        let d = c.finish(60);
        assert_eq!((d.skipped, d.stalled, d.engine, d.delivered), (0, 0, 0, 60));
        assert_eq!(d.total(), 0);
        assert!(!d.disagrees());
        assert_eq!(d.gaps_ms.len(), 59);
    }

    #[test]
    fn a_jump_of_the_grid_without_deliveries_is_a_drop_per_frame_passed() {
        // Frame 10 is delivered, then frame 13: 11 and 12 were never shown.
        let mut c = DropCounter::new(look(10, 9, 0), 0);
        c.look(16 * MS, look(11, 10, 0));
        c.look(66 * MS, look(12, 13, 2));
        let d = c.finish(13);
        assert_eq!(d.skipped, 2);
        assert_eq!(d.engine, 2);
        assert_eq!(d.total(), 2);
        assert_eq!(d.at_secs.len(), 1);
        assert!((d.at_secs[0] - 0.066).abs() < 1e-9);
    }

    #[test]
    fn a_redelivered_frame_does_not_hide_a_drop_elsewhere() {
        // One look sees the same frame delivered again (a quality change), a later one a gap.
        let mut c = DropCounter::new(look(5, 4, 0), 0);
        c.look(10 * MS, look(6, 4, 0));
        c.look(30 * MS, look(7, 6, 1));
        let d = c.finish(6);
        assert_eq!(d.redelivered, 1);
        assert_eq!(d.skipped, 1, "the redelivery is not netted against the gap");
    }

    #[test]
    fn a_frame_shown_after_a_later_one_is_a_reversal_and_not_a_drop() {
        let mut c = DropCounter::new(look(0, 10, 0), 0);
        c.look(MS, look(1, 12, 1));
        c.look(2 * MS, look(2, 11, 1));
        c.look(3 * MS, look(3, 12, 1));
        let d = c.finish(12);
        assert_eq!((d.skipped, d.reversed), (1, 1));
    }

    #[test]
    fn two_frames_between_two_looks_count_as_delivered_not_dropped() {
        // A slow observer finds three grid steps and three deliveries: nothing was skipped.
        let mut c = DropCounter::new(look(0, 0, 0), 0);
        c.look(60 * MS, look(3, 3, 0));
        assert_eq!(c.finish(3).skipped, 0);
    }

    #[test]
    fn a_stall_at_the_end_is_counted_from_the_clock() {
        let mut c = DropCounter::new(look(0, 0, 0), 0);
        c.look(16 * MS, look(1, 1, 0));
        // The clock reached frame 31 and nothing was delivered since frame 1.
        let d = c.finish(31);
        assert_eq!(d.skipped, 0);
        assert_eq!(
            d.stalled, 28,
            "30 frames behind, 2 allowed for the one in flight"
        );
        assert_eq!(d.total(), 28);
        assert!(d.disagrees(), "the transport had not noticed");
    }

    #[test]
    fn the_larger_count_is_reported_when_they_disagree() {
        let mut c = DropCounter::new(look(0, 0, 0), 0);
        c.look(16 * MS, look(1, 1, 5));
        let d = c.finish(1);
        assert_eq!((d.skipped, d.engine, d.total()), (0, 5, 5));
        assert!(d.disagrees());
    }

    fn at(secs: f64, frame: i64, clock_ms: f64) -> Presented {
        #[allow(clippy::cast_possible_truncation)]
        let clock_flicks = (clock_ms * FLICKS_PER_SECOND as f64 / 1000.0) as i64;
        Presented {
            at_secs: secs,
            frame,
            clock_flicks,
        }
    }

    #[test]
    fn an_offset_is_the_clock_minus_the_frame_start() {
        // Frame 6 at 60 fps starts at 100 ms; the clock read 112 ms when it arrived: 12 ms late.
        assert!((offset_ms(&at(0.0, 6, 112.0), 60) - 12.0).abs() < 1e-6);
        // Delivered ahead of its time: early.
        assert!((offset_ms(&at(0.0, 6, 95.0), 60) + 5.0).abs() < 1e-6);
    }

    #[test]
    fn sync_stats_skip_the_start_and_find_the_flashes() {
        let mut v = vec![at(0.1, 0, 900.0)]; // priming: ignored
        for n in 60..180 {
            let start_ms = n as f64 * 1000.0 / 60.0;
            v.push(at(1.0 + (n - 60) as f64 / 60.0, n, start_ms + 8.0));
        }
        let s = sync_stats(&v, 60, 0.5);
        assert_eq!(s.frames, 120);
        assert!((s.median_ms - 8.0).abs() < 1e-6);
        assert!((s.p95_abs_ms - 8.0).abs() < 1e-6);
        assert_eq!(s.flashes, 2, "frames 60 and 120");
        assert!((s.flash_median_ms - 8.0).abs() < 1e-6);
    }

    /// A reading at `secs` of `frame` with the clock at `clock_ms`, in transport epoch and clock
    /// generation `era`, from a quick look of a frame that took 5 ms.
    fn reading(secs: f64, frame: i64, clock_ms: f64, era: u64) -> Reading {
        Reading {
            presented: at(secs, frame, clock_ms),
            epoch: era,
            clock_generation: era,
            look_ms: 0.02,
            render_ms: 5.0,
            late_ms: 0.1,
            dropped: 0,
            straddles_event: false,
        }
    }

    /// Ten seconds at 60 fps, 5 ms late throughout, with a loop restart at 4 s and one bad
    /// moment of each kind after it.
    fn scripted_soak() -> Vec<Reading> {
        let start_ms = |n: i64| n as f64 * 1000.0 / 60.0;
        let mut v: Vec<Reading> = (0..600)
            .map(|n| {
                let secs = n as f64 / 60.0;
                reading(secs, n, start_ms(n) + 5.0, if secs >= 4.0 { 2 } else { 1 })
            })
            .collect();
        // 4.5 s, half a second after the restart: the clock 150 ms ahead of the frame.
        v[270].presented = at(4.5, 270, start_ms(270) + 155.0);
        // 7 s: a frame delivered 7 frames late, which took 110 ms to render.
        v[420].presented.frame = 413;
        v[420].render_ms = 110.0;
        // 8 s: the clock jumped 100 ms ahead of the host clock.
        v[480].presented = at(8.0, 480, start_ms(480) + 105.0);
        // 2.5 s: the observer stalled 80 ms between the counters and the clock.
        v[150].presented = at(2.5, 150, start_ms(150) + 85.0);
        v[150].look_ms = 80.0;
        // 9.5 s: 5 frames behind with nothing to show why.
        v[570].presented.frame = 565;
        // 9.9 s: a seek in the observer's gap; the frame from before it, the clock after it.
        v[594].presented = at(9.9, 594, 300.0);
        v[594].epoch = 3;
        v[594].straddles_event = true;
        v
    }

    #[test]
    fn a_large_offset_is_placed_against_the_transport_events_around_it() {
        let v = scripted_soak();
        let events = event_times(&v);
        assert!((events[100] - v[0].presented.at_secs).abs() < 1e-9);
        assert!((events[300] - 4.0).abs() < 1e-9, "the restart at 4 s");
        let p = place(&v, 270, 60).unwrap();
        assert_eq!(p.cause, Cause::TransportEvent);
        assert!((p.since_event_secs - 0.5).abs() < 1e-9);
        assert!((p.offset_ms - 155.0).abs() < 1e-6);
        assert_eq!(place(&v, 420, 60).unwrap().cause, Cause::LateFrame);
        let jump = place(&v, 480, 60).unwrap();
        assert_eq!(jump.cause, Cause::ClockStep);
        assert!((jump.clock_step_ms - 100.0).abs() < 1e-6, "{jump:?}");
        assert_eq!(place(&v, 150, 60).unwrap().cause, Cause::Instrument);
        let steady = place(&v, 570, 60).unwrap();
        assert_eq!(steady.cause, Cause::Steady);
        assert!((steady.since_event_secs - 5.5).abs() < 1e-9);
        assert!(steady.clock_step_ms.abs() < 1e-6);
        let seek = place(&v, 594, 60).unwrap();
        assert_eq!(seek.cause, Cause::TransportEvent);
        assert!(seek.since_event_secs.abs() < 1e-9);
        assert!(place(&v, 600, 60).is_none());
    }

    #[test]
    fn the_worst_moments_are_listed_once_each_worst_first() {
        let v = scripted_soak();
        let keep = |r: &Reading| r.presented.frame > 60 && !r.straddles_event;
        let worst = worst_readings(&v, 60, keep, 10, 1.0);
        let at: Vec<f64> = worst.iter().map(|p| v[p.index].presented.at_secs).collect();
        assert!(
            at.iter()
                .zip([4.5, 7.0, 8.0, 9.5, 2.5])
                .all(|(a, b)| (a - b).abs() < 1e-9)
                && at.len() > 5,
            "{at:?}"
        );
        assert!(
            worst[5..].iter().all(|p| p.offset_ms.abs() < 6.0),
            "the rest are the steady 5 ms: {worst:?}"
        );
        assert_eq!(causes_over(&v, 60, keep, 40.0), [1, 1, 1, 1, 1]);
        assert_eq!(
            causes_over(&v, 60, |r| r.presented.frame > 60, 40.0),
            [1, 2, 1, 1, 1],
            "the reading across the seek is counted at it when it is not left out"
        );
        // What the statistics leave out is never listed.
        assert!(
            worst_readings(&v, 60, |r| r.presented.at_secs < 4.0, 3, 1.0)
                .iter()
                .all(|p| v[p.index].presented.at_secs < 4.0)
        );
    }

    #[test]
    fn the_trace_has_a_row_per_reading_under_one_header() {
        let v = scripted_soak();
        let mut csv = String::new();
        trace_csv(&mut csv, 1, &v[..3], 60, |_| true);
        trace_csv(&mut csv, 2, &v[3..5], 60, |_| false);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines[0].starts_with("run,at_ms,frame,clock_ms,offset_ms"));
        assert!(
            lines[1].starts_with("1,0.000,0,5.000,5.000,1,1,"),
            "{}",
            lines[1]
        );
        assert!(
            lines[5].starts_with("2,") && lines[5].ends_with(",0"),
            "{}",
            lines[5]
        );
    }

    #[test]
    fn drift_is_the_change_of_the_median_offset_in_frames() {
        // The offset grows by 1 ms per 100 s: over 1,000 s that is 10 ms, 0.6 of a 60 fps frame.
        let mut v = Vec::new();
        for s in 0..1000 {
            let n = s * 60;
            let start_ms = n as f64 * 1000.0 / 60.0;
            v.push(at(
                f64::from(s as u32),
                n,
                start_ms + 5.0 + f64::from(s as u32) / 100.0,
            ));
        }
        let d = drift_frames(&v, 60, 0.0, 60.0).unwrap();
        assert!((d - 0.5).abs() < 0.1, "{d}");
        assert!(drift_frames(&[], 60, 0.0, 60.0).is_none());
    }
}
