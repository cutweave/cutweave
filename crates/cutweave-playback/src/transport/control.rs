// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Transport`]: the control handle behind the `view.*` transport commands.
//!
//! Control calls (play, pause, seek, rate, step, target) are serialised by one lock that only
//! the control path takes: the calling thread updates the state machine, drives the audio
//! ([`AudioControl`]), starts a new epoch ([`EpochGate::advance`], which cancels in-flight
//! renders) and publishes the new state through a seqlock. The render thread, the ring clock
//! pump and the status pump only read that snapshot and the audio clock, lock-free.
//!
//! **Targets (ADR-0022).** The transport plays the sequence or one media asset (a source,
//! [`Transport::set_source`]). The snapshot always describes the target: its frame grid, its
//! extent and its playhead. The sequence's grid and its playhead wait behind the control lock
//! while a source plays (edits still update the grid), and every source's playhead is kept
//! there for the session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;

use cutweave_audio::{AudioClock, ClockReading};
use cutweave_commands::{CmdError, Rev};
use cutweave_model::{MediaId, Time};

use crate::shm::{ClockSample, ClockState, PixelFormat, PreviewConfig};
use crate::transport::audio::AudioControl;
use crate::transport::cancel::EpochGate;
use crate::transport::host::HostClock;
use crate::transport::source::SequenceTiming;
use crate::transport::state::{
    FrameQuality, PausedQuality, PlaybackState, PlayingQuality, Rate, Shuttle, Snapshot,
    SnapshotCell, TransportMode, shuttle,
};
use crate::transport::target::{PlaybackTarget, SourceInfo, SourceResolver};

/// Counters of the render loop since playback attached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaybackStats {
    /// Frames delivered to the sink.
    pub delivered: u64,
    /// Frames skipped during playback because rendering fell behind.
    pub dropped: u64,
    /// Renders abandoned because a newer request superseded them (never delivered).
    pub cancelled: u64,
    /// Renders that failed.
    pub errors: u64,
    /// Sequence number the sink gave the newest frame.
    pub last_seq: u64,
    /// Index of the newest delivered frame on its target's grid (−1 before the first).
    pub last_frame: i64,
    /// Where a playback frame's time goes (diagnostics, issue #311).
    pub timing: PlaybackTiming,
    /// The current request epoch ([`Transport::epoch`]): every transport change (play, pause,
    /// seek, a loop's restart, a refresh) starts a new one, so two looks that read different
    /// epochs have a transport event between them (diagnostics, issue #329).
    pub epoch: u64,
    /// The audio clock's generation: it moves when the clock takes up an audio seek (the seek
    /// of a play, of a seek while playing, of a loop's restart; diagnostics, issue #329).
    pub clock_generation: u64,
}

/// Where the time of playback frames went, summed since playback attached (host clock, ns).
/// Diagnostics for benchmarks and bug reports: a frame is dropped when the thread starts its
/// render late, or when the render takes longer than a frame lasts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaybackTiming {
    /// Playback frames delivered.
    pub frames: u64,
    /// Their time from the start of the render to the end of the delivery, summed.
    pub render_ns: u64,
    /// The longest of them.
    pub render_max_ns: u64,
    /// Waits for a frame's deadline that ended in a render.
    pub waits: u64,
    /// How long after the deadline those renders started, summed (the OS waking the thread
    /// late; on time is 0).
    pub late_ns: u64,
    /// The latest of them.
    pub late_max_ns: u64,
}

/// Render-loop counters, written by the render thread only (atomics, no locks).
#[derive(Debug)]
pub(crate) struct Stats {
    pub delivered: AtomicU64,
    pub dropped: AtomicU64,
    pub cancelled: AtomicU64,
    pub errors: AtomicU64,
    pub last_seq: AtomicU64,
    /// The newest delivered frame: index, document revision and quality.
    pub last_frame: AtomicI64,
    pub last_rev: AtomicU64,
    pub last_quality: AtomicU8,
    /// Whether the newest delivered frame shows a proxy.
    pub last_proxy: AtomicBool,
    /// The epoch whose full-quality still is delivered (ends `Scrubbing`).
    pub refined_epoch: AtomicU64,
    /// [`PlaybackTiming`]'s counters, in its field order.
    pub timing: [AtomicU64; 6],
}

impl Stats {
    fn new() -> Stats {
        Stats {
            delivered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            cancelled: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            last_seq: AtomicU64::new(0),
            last_frame: AtomicI64::new(-1),
            last_rev: AtomicU64::new(0),
            last_quality: AtomicU8::new(FrameQuality::Full.to_u8()),
            last_proxy: AtomicBool::new(false),
            refined_epoch: AtomicU64::new(u64::MAX),
            timing: [const { AtomicU64::new(0) }; 6],
        }
    }

    /// Counts a delivered playback frame that took `elapsed_ns` from render to delivery.
    pub fn count_render(&self, elapsed_ns: u64) {
        let t = &self.timing;
        t[0].fetch_add(1, Ordering::Relaxed);
        t[1].fetch_add(elapsed_ns, Ordering::Relaxed);
        t[2].fetch_max(elapsed_ns, Ordering::Relaxed);
    }

    /// Counts a render that started `late_ns` after the deadline the thread waited for.
    pub fn count_wait(&self, late_ns: u64) {
        let t = &self.timing;
        t[3].fetch_add(1, Ordering::Relaxed);
        t[4].fetch_add(late_ns, Ordering::Relaxed);
        t[5].fetch_max(late_ns, Ordering::Relaxed);
    }

    fn playback_timing(&self) -> PlaybackTiming {
        let t = |i: usize| self.timing[i].load(Ordering::Relaxed);
        PlaybackTiming {
            frames: t(0),
            render_ns: t(1),
            render_max_ns: t(2),
            waits: t(3),
            late_ns: t(4),
            late_max_ns: t(5),
        }
    }
}

/// The transport's control state (behind the control lock).
pub(crate) struct Control {
    audio: Box<dyn AudioControl>,
    /// The published state (the writer's copy of the snapshot).
    snap: Snapshot,
    /// The sequence's frame grid and extent (also the snapshot's while it is the target).
    sequence: SequenceTiming,
    /// The sequence's playhead while a source plays (it does not move meanwhile).
    sequence_anchor: i64,
    /// Where each source shown this session was left (flicks, in its own time).
    sources: HashMap<MediaId, i64>,
}

/// Everything the transport shares with its threads.
pub(crate) struct Shared {
    control: Mutex<Control>,
    pub snapshot: SnapshotCell,
    pub gate: Arc<EpochGate>,
    pub host: Arc<dyn HostClock>,
    pub clock: AudioClock,
    pub stats: Stats,
    /// A pending `set_preview_size` (packed by [`pack_preview`]; 0 = none).
    pub preview_request: AtomicU64,
    /// Whether the preview uses proxies (`view.set_preview_quality`): read by the render
    /// thread for every frame it asks for.
    pub use_proxies: AtomicBool,
    /// The quality while playing (`view.set_preview_quality{playing}`, a
    /// [`PlayingQuality`] as its number): read by the render thread for every frame.
    pub quality_playing: AtomicU8,
    /// Whether a stopped frame stays at the playing quality (`paused: auto`) instead of
    /// refining to full size.
    pub quality_paused_auto: AtomicBool,
    /// Whether forward playback starts again from 0 at the end (`view.set_loop`).
    pub looping: AtomicBool,
    pub render_thread: OnceLock<Thread>,
    pub status_thread: OnceLock<Thread>,
    /// Finds the media `view.set_source` names.
    sources: Option<Arc<dyn SourceResolver>>,
}

const PREVIEW_VALID: u64 = 1 << 63;
const PREVIEW_MASK: u64 = 0x00FF_FFFF;

/// A preview size request in one word: valid bit, width (24 bits), height (24 bits).
fn pack_preview(width: u32, height: u32) -> u64 {
    PREVIEW_VALID | ((u64::from(width) & PREVIEW_MASK) << 32) | (u64::from(height) & PREVIEW_MASK)
}

#[allow(clippy::cast_possible_truncation)] // fields were packed from 24-bit values
fn unpack_preview(v: u64) -> Option<(u32, u32)> {
    (v & PREVIEW_VALID != 0)
        .then_some((((v >> 32) & PREVIEW_MASK) as u32, (v & PREVIEW_MASK) as u32))
}

impl Shared {
    /// The newest unapplied preview size request (render thread).
    pub(crate) fn take_preview_request(&self) -> Option<(u32, u32)> {
        unpack_preview(self.preview_request.swap(0, Ordering::AcqRel))
    }

    fn wake(&self) {
        if let Some(t) = self.render_thread.get() {
            t.unpark();
        }
        if let Some(t) = self.status_thread.get() {
            t.unpark();
        }
    }

    pub(crate) fn state_of(
        &self,
        snap: &Snapshot,
        audio: &ClockReading,
        now_ns: u64,
    ) -> PlaybackState {
        let t = snap.position(audio, now_ns);
        let state = if snap.rate_milli != 0 {
            TransportMode::Playing
        } else if snap.scrub && self.stats.refined_epoch.load(Ordering::Acquire) != snap.epoch {
            TransportMode::Scrubbing
        } else {
            TransportMode::Stopped
        };
        PlaybackState {
            state,
            playing: snap.rate_milli != 0,
            rate: f64::from(snap.rate_milli) / 1000.0,
            t: Time::from_flicks(t).unwrap_or(Time::ZERO),
            rev: Rev(self.stats.last_rev.load(Ordering::Relaxed)),
            quality: FrameQuality::from_u8(self.stats.last_quality.load(Ordering::Relaxed)),
            dropped: u32::try_from(self.stats.dropped.load(Ordering::Relaxed)).unwrap_or(u32::MAX),
            use_proxies: self.use_proxies.load(Ordering::Relaxed),
            proxy: self.stats.last_proxy.load(Ordering::Relaxed),
            playing_quality: PlayingQuality::from_u8(self.quality_playing.load(Ordering::Relaxed)),
            paused_quality: if self.quality_paused_auto.load(Ordering::Relaxed) {
                PausedQuality::Auto
            } else {
                PausedQuality::Full
            },
            looping: self.looping.load(Ordering::Relaxed),
            source: snap.source(),
        }
    }
}

/// The transport: play, pause, seek, JKL rates and frame steps, plus lock-free reads of the
/// live state. Cheap to clone (all clones control the same playback); every method may be
/// called from any thread. See the [module docs](crate::transport) for the threading model.
#[derive(Clone)]
pub struct Transport {
    pub(crate) shared: Arc<Shared>,
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transport")
            .field("state", &self.state())
            .field("epoch", &self.epoch())
            .finish_non_exhaustive()
    }
}

impl Transport {
    /// A stopped transport at 0 over `audio` for a sequence with `timing`; `host` times
    /// everything that is not the audio clock; `sources` finds the media `view.set_source`
    /// names.
    pub(crate) fn new(
        audio: Box<dyn AudioControl>,
        timing: SequenceTiming,
        host: Arc<dyn HostClock>,
        sources: Option<Arc<dyn SourceResolver>>,
    ) -> Transport {
        let snap = Snapshot::new(timing);
        let clock = audio.clock();
        Transport {
            shared: Arc::new(Shared {
                control: Mutex::new(Control {
                    audio,
                    snap,
                    sequence: timing,
                    sequence_anchor: 0,
                    sources: HashMap::new(),
                }),
                snapshot: SnapshotCell::new(&snap),
                gate: Arc::new(EpochGate::new()),
                host,
                clock,
                stats: Stats::new(),
                preview_request: AtomicU64::new(0),
                use_proxies: AtomicBool::new(true),
                quality_playing: AtomicU8::new(PlayingQuality::Auto.to_u8()),
                quality_paused_auto: AtomicBool::new(false),
                looping: AtomicBool::new(false),
                render_thread: OnceLock::new(),
                status_thread: OnceLock::new(),
                sources,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Control> {
        self.shared
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> u64 {
        self.shared.host.now_ns()
    }

    /// Publishes `next` as a new request: cancels in-flight work first (so nothing of the old
    /// epoch can be committed once the new state is visible), then wakes the threads.
    fn publish(&self, c: &mut Control, mut next: Snapshot) -> PlaybackState {
        next.epoch = self.shared.gate.advance();
        c.snap = next;
        self.shared.snapshot.store(&next);
        self.shared.wake();
        self.shared
            .state_of(&next, &self.shared.clock.read(), self.now())
    }

    /// The state without a change.
    fn unchanged(&self, c: &Control) -> PlaybackState {
        self.shared
            .state_of(&c.snap, &self.shared.clock.read(), self.now())
    }
}

// Control. Each method returns the state after the change (the `view.*` command result);
// callers that only want the change may ignore it.
#[allow(clippy::must_use_candidate)]
impl Transport {
    /// Plays forward at normal speed with audio (`view.play`; L from stopped). At the end of
    /// the content, starts again from 0. Idempotent.
    pub fn play(&self) -> PlaybackState {
        self.set_rate(Rate::FORWARD)
    }

    /// Rewinds to the start of what plays and plays forward at normal speed
    /// (`view.play_from_start`). The rewind and the rate change happen under one lock and publish
    /// a single state, so nothing — no `playback.state` event, no reader of the snapshot — can
    /// ever see the playhead at the start while playback is still stopped. With no content it
    /// rewinds and stays stopped, the way `view.play` refuses an empty sequence. Idempotent.
    pub fn play_from_start(&self) -> PlaybackState {
        let mut c = self.lock();
        let cur = c.snap;
        let now = self.now();
        let mut next = cur;
        next.scrub = false;
        next.anchor = 0;
        next.anchor_ns = now;
        if cur.end.max(0) == 0 {
            next.rate_milli = 0;
            if cur.rate_milli == 0 && !cur.scrub && cur.anchor == 0 {
                return self.unchanged(&c);
            }
            if cur.rate().is_some_and(Rate::follows_audio) {
                c.audio.pause();
            }
            return self.publish(&mut c, next);
        }
        next.rate_milli = Rate::FORWARD.milli();
        next.audio_gen = self.shared.clock.generation();
        c.audio.seek(Time::ZERO);
        c.audio.play();
        self.publish(&mut c, next)
    }

    /// Plays at `rate` (`view.set_rate`): 1× forward follows the audio clock; the other levels
    /// are video-only (audio muted) and step through the frame grid on the host clock.
    /// Idempotent.
    pub fn set_rate(&self, rate: Rate) -> PlaybackState {
        let mut c = self.lock();
        self.set_rate_in(&mut c, rate)
    }

    fn set_rate_in(&self, c: &mut Control, rate: Rate) -> PlaybackState {
        let cur = c.snap;
        if cur.rate_milli == rate.milli() {
            return self.unchanged(c);
        }
        let now = self.now();
        let mut pos = cur.position(&self.shared.clock.read(), now);
        let end = cur.end.max(0);
        if rate.is_reverse() {
            if pos <= 0 {
                // Nothing before the start: stop there.
                return self.pause_in(c);
            }
        } else if pos >= end {
            if end == 0 {
                return self.pause_in(c);
            }
            pos = 0;
        }
        let mut next = cur;
        next.rate_milli = rate.milli();
        next.scrub = false;
        next.anchor = pos;
        next.anchor_ns = now;
        if rate.follows_audio() {
            next.audio_gen = self.shared.clock.generation();
            c.audio.seek(Time::from_flicks(pos).unwrap_or(Time::ZERO));
            c.audio.play();
        } else if cur.rate().is_some_and(Rate::follows_audio) {
            c.audio.pause();
        }
        self.publish(c, next)
    }

    /// Pauses on the current position (`view.pause`; K); the frame refines to full quality.
    /// Idempotent.
    pub fn pause(&self) -> PlaybackState {
        let mut c = self.lock();
        self.pause_in(&mut c)
    }

    fn pause_in(&self, c: &mut Control) -> PlaybackState {
        let cur = c.snap;
        if cur.rate_milli == 0 {
            return self.unchanged(c);
        }
        let now = self.now();
        let pos = cur.position(&self.shared.clock.read(), now);
        if cur.rate().is_some_and(Rate::follows_audio) {
            c.audio.pause();
        }
        let mut next = cur;
        next.rate_milli = 0;
        next.scrub = false;
        next.anchor = pos;
        next.anchor_ns = now;
        self.publish(c, next)
    }

    /// Applies a JKL key: J/L start or speed up reverse/forward playback, K pauses.
    pub fn shuttle(&self, key: Shuttle) -> PlaybackState {
        let mut c = self.lock();
        match shuttle(c.snap.rate(), key) {
            Some(rate) => self.set_rate_in(&mut c, rate),
            None => self.pause_in(&mut c),
        }
    }

    /// Moves the playhead to `t` (`view.seek`; clamped to the content). While stopped this is
    /// a scrub: a quarter-resolution frame first, the full-quality frame after 100 ms without
    /// a newer seek. While playing, playback continues from `t` (at 1× after the audio
    /// re-primes). Every seek cancels in-flight renders (latest wins), except a seek to the
    /// frame already being shown or rendered, which only moves the playhead.
    pub fn seek(&self, t: Time) -> PlaybackState {
        let mut c = self.lock();
        let cur = c.snap;
        let now = self.now();
        let timing = cur.timing();
        let t = timing.clamp_time(t);
        let mut next = cur;
        next.anchor = t.flicks();
        next.anchor_ns = now;
        match cur.rate() {
            None => {
                let at = |f: i64| timing.frame_at(Time::from_flicks(f).unwrap_or(Time::ZERO));
                if timing.clamp_frame(at(t.flicks())) == timing.clamp_frame(at(cur.anchor)) {
                    // Same frame: keep the render in flight, restart the refine delay.
                    c.snap = next;
                    self.shared.snapshot.store(&next);
                    self.shared.wake();
                    return self.unchanged(&c);
                }
                next.scrub = true;
            }
            Some(rate) if rate.follows_audio() => {
                next.audio_gen = self.shared.clock.generation();
                c.audio.seek(t);
            }
            Some(_) => {}
        }
        self.publish(&mut c, next)
    }

    /// Pauses and moves `frames` frames along the target's grid (`view.step`; negative steps
    /// back), clamped to the content. The frame renders at full quality.
    pub fn step(&self, frames: i64) -> PlaybackState {
        let mut c = self.lock();
        let cur = c.snap;
        let now = self.now();
        let pos = cur.position(&self.shared.clock.read(), now);
        let timing = cur.timing();
        let at = |f: i64| timing.frame_at(Time::from_flicks(f).unwrap_or(Time::ZERO));
        let frame = timing.clamp_frame(at(pos).saturating_add(frames));
        let mut next = cur;
        next.rate_milli = 0;
        next.scrub = false;
        next.anchor = timing.frame_start(frame).flicks();
        next.anchor_ns = now;
        if next.anchor == cur.anchor && cur.rate_milli == 0 && !cur.scrub {
            return self.unchanged(&c);
        }
        if cur.rate().is_some_and(Rate::follows_audio) {
            c.audio.pause();
        }
        self.publish(&mut c, next)
    }

    /// Re-renders the current frame and everything after it (the document changed). Playback
    /// continues; a stopped frame refines straight to full quality.
    pub fn refresh(&self) -> PlaybackState {
        let mut c = self.lock();
        self.refresh_in(&mut c)
    }

    fn refresh_in(&self, c: &mut Control) -> PlaybackState {
        let mut next = c.snap;
        next.content = next.content.wrapping_add(1);
        next.scrub = false;
        self.publish(c, next)
    }

    /// Turns the preview's use of proxies on or off (`view.set_preview_quality`, WP-2F.02).
    /// A change re-renders the current frame and applies to every frame after it; playback
    /// continues without a seek, so nothing is skipped.
    pub fn set_use_proxies(&self, on: bool) -> PlaybackState {
        let mut c = self.lock();
        if self.shared.use_proxies.swap(on, Ordering::Relaxed) == on {
            return self.unchanged(&c);
        }
        self.refresh_in(&mut c)
    }

    /// Whether the preview uses proxies.
    #[must_use]
    pub fn use_proxies(&self) -> bool {
        self.shared.use_proxies.load(Ordering::Relaxed)
    }

    /// Chooses the preview's quality while playing and when stopped
    /// (`view.set_preview_quality{playing, paused}`, WP-2H.10); `None` keeps a choice. A change
    /// re-renders the current frame and applies to every frame after it; playback continues
    /// without a seek.
    pub fn set_preview_quality(
        &self,
        playing: Option<PlayingQuality>,
        paused: Option<PausedQuality>,
    ) -> PlaybackState {
        let mut c = self.lock();
        let mut changed = false;
        if let Some(playing) = playing {
            let v = playing.to_u8();
            changed |= self.shared.quality_playing.swap(v, Ordering::Relaxed) != v;
        }
        if let Some(paused) = paused {
            let auto = paused == PausedQuality::Auto;
            changed |= self
                .shared
                .quality_paused_auto
                .swap(auto, Ordering::Relaxed)
                != auto;
        }
        if changed {
            self.refresh_in(&mut c)
        } else {
            self.unchanged(&c)
        }
    }

    /// The preview's quality while playing and when stopped.
    #[must_use]
    pub fn preview_quality(&self) -> (PlayingQuality, PausedQuality) {
        let playing = PlayingQuality::from_u8(self.shared.quality_playing.load(Ordering::Relaxed));
        let paused = if self.shared.quality_paused_auto.load(Ordering::Relaxed) {
            PausedQuality::Auto
        } else {
            PausedQuality::Full
        };
        (playing, paused)
    }

    /// Turns loop playback on or off (`view.set_loop`, WP-2H.10): on, forward playback that
    /// reaches the end of the content starts again from 0 and plays on (at 1× the sound
    /// with it); reverse playback still stops at the start. Nothing is rendered again.
    pub fn set_looping(&self, on: bool) -> PlaybackState {
        let c = self.lock();
        self.shared.looping.store(on, Ordering::Relaxed);
        // The status pump looks again: playback already at the end wraps now.
        self.shared.wake();
        self.unchanged(&c)
    }

    /// Whether playback loops.
    #[must_use]
    pub fn looping(&self) -> bool {
        self.shared.looping.load(Ordering::Relaxed)
    }

    /// Changes the sequence's frame grid or extent (the document changed). While the sequence
    /// plays it refreshes and the playhead is clamped to the new content; while a source plays
    /// the new timing waits for the sequence's return (the source is not interrupted).
    pub fn set_timing(&self, timing: SequenceTiming) -> PlaybackState {
        let mut c = self.lock();
        c.sequence = timing;
        if c.snap.target != PlaybackTarget::Sequence {
            return self.unchanged(&c);
        }
        self.retime(&mut c, timing)
    }

    /// The document changed (the engine's document watcher): `timing` is the sequence's grid
    /// and extent now. While the sequence plays, this is [`set_timing`](Self::set_timing) when
    /// the timing changed and [`refresh`](Self::refresh) otherwise; while a source plays, the
    /// timing is kept for the sequence's return and the source is not interrupted. Atomic with
    /// respect to target changes.
    pub fn sequence_edited(&self, timing: SequenceTiming) -> PlaybackState {
        let mut c = self.lock();
        c.sequence = timing;
        if c.snap.target != PlaybackTarget::Sequence {
            return self.unchanged(&c);
        }
        if timing == c.snap.timing() {
            self.refresh_in(&mut c)
        } else {
            self.retime(&mut c, timing)
        }
    }

    /// Gives the target a new frame grid or extent and refreshes; the playhead is clamped to
    /// the new content and playback continues.
    fn retime(&self, c: &mut Control, timing: SequenceTiming) -> PlaybackState {
        let cur = c.snap;
        let now = self.now();
        let pos = cur.position(&self.shared.clock.read(), now);
        let mut next = cur;
        next.set_timing(timing);
        next.content = next.content.wrapping_add(1);
        next.scrub = false;
        let clamped = pos.clamp(0, next.end.max(0));
        match cur.rate() {
            None => next.anchor = clamped,
            Some(r) if r.follows_audio() => {}
            Some(_) => {
                next.anchor = clamped;
                next.anchor_ns = now;
            }
        }
        self.publish(c, next)
    }

    /// Plays `source` instead of what plays now, or the sequence again with `None`
    /// (`view.set_source`, ADR-0022). The transport stops on the new target's own playhead:
    /// where that source was left this session (0 the first time), or the sequence's, which did
    /// not move while sources played. Audio pauses and plays the new target's sound from the
    /// next `play` ([`AudioControl::set_target`]). Once this returns, every frame delivered is
    /// the new target's (latest wins). The same source again changes nothing.
    pub fn set_source(&self, source: Option<SourceInfo>) -> PlaybackState {
        let mut c = self.lock();
        self.retarget(&mut c, source)
    }

    /// [`set_source`](Self::set_source) of the media asset `media`, found by the
    /// [`SourceResolver`] playback was configured with, or of the sequence with `None`.
    ///
    /// # Errors
    /// The resolver's (`NotFound`, `Invalid`), or `Unsupported` without a resolver.
    pub fn set_source_media(&self, media: Option<MediaId>) -> Result<PlaybackState, CmdError> {
        let source = match media {
            None => None,
            Some(id) => {
                let resolver = self.shared.sources.as_ref().ok_or_else(|| {
                    CmdError::unsupported("this playback cannot play media on its own")
                })?;
                Some(resolver.resolve(id)?)
            }
        };
        Ok(self.set_source(source))
    }

    /// The asset of the source `media` changed in the document (the engine's document
    /// watcher). `None` (it is gone, or can no longer play) ends the source: the sequence
    /// plays again, as with `set_source(None)`. A new length or grid applies like
    /// [`set_timing`](Self::set_timing) does to the sequence (playback continues, clamped);
    /// the same ones re-render the current frame (a relinked file). Nothing happens unless
    /// `media` is the target.
    pub fn source_changed(&self, media: MediaId, source: Option<SourceInfo>) -> PlaybackState {
        let mut c = self.lock();
        if c.snap.target != PlaybackTarget::Media(media) {
            return self.unchanged(&c);
        }
        match source {
            None => self.retarget(&mut c, None),
            Some(info) if info.timing() == c.snap.timing() => self.refresh_in(&mut c),
            Some(info) => self.retime(&mut c, info.timing()),
        }
    }

    fn retarget(&self, c: &mut Control, source: Option<SourceInfo>) -> PlaybackState {
        let cur = c.snap;
        let (target, timing) = match source {
            Some(info) => (info.target(), info.timing()),
            None => (PlaybackTarget::Sequence, c.sequence),
        };
        if cur.target == target && cur.timing() == timing {
            return self.unchanged(c);
        }
        let now = self.now();
        // Remember where the old target was left.
        let pos = cur.position(&self.shared.clock.read(), now);
        match cur.target {
            PlaybackTarget::Sequence => c.sequence_anchor = pos,
            PlaybackTarget::Media(id) => {
                c.sources.insert(id, pos);
            }
        }
        if cur.rate().is_some_and(Rate::follows_audio) {
            c.audio.pause();
        }
        if cur.target != target {
            c.audio.set_target(target);
        }
        let anchor = match target {
            PlaybackTarget::Sequence => c.sequence_anchor,
            PlaybackTarget::Media(id) => c.sources.get(&id).copied().unwrap_or(0),
        };
        let mut next = cur;
        next.target = target;
        next.set_timing(timing);
        // Frames of the old target never count as on screen for the new one.
        next.content = next.content.wrapping_add(1);
        next.rate_milli = 0;
        next.scrub = false;
        next.anchor = anchor.clamp(0, next.end.max(0));
        next.anchor_ns = now;
        self.publish(c, next)
    }

    /// Requests a new preview size in pixels (`view.set_preview_size`; the sink keeps its
    /// pixel format and fits the size to it). The render thread applies it before its next
    /// frame and re-renders the current one.
    pub fn set_preview_size(&self, width: u32, height: u32) {
        let fitted = PreviewConfig {
            width,
            height,
            format: PixelFormat::Rgba8,
        }
        .fitted();
        self.shared
            .preview_request
            .store(pack_preview(fitted.width, fitted.height), Ordering::Release);
        self.shared.wake();
    }

    /// Stops a playback that reached the end (forward) or the start (reverse), unless a newer
    /// request than `epoch` exists; with loop playback on, forward playback starts again from
    /// 0 instead. Returns whether it stopped or wrapped. Called by the status pump.
    pub(crate) fn stop_at_boundary(&self, epoch: u64) -> bool {
        let mut c = self.lock();
        let cur = c.snap;
        if cur.epoch != epoch || cur.rate_milli == 0 {
            return false;
        }
        let now = self.now();
        let pos = cur.position(&self.shared.clock.read(), now);
        if !cur.at_boundary(pos) {
            return false;
        }
        if cur.rate_milli > 0 && cur.end > 0 && self.shared.looping.load(Ordering::Relaxed) {
            // Loop: like a seek to the start while playing (1× re-primes the audio there).
            let mut next = cur;
            next.anchor = 0;
            next.anchor_ns = now;
            if cur.rate().is_some_and(Rate::follows_audio) {
                next.audio_gen = self.shared.clock.generation();
                c.audio.seek(Time::ZERO);
            }
            self.publish(&mut c, next);
            return true;
        }
        self.pause_in(&mut c);
        true
    }
}

// Lock-free reads.
impl Transport {
    /// The live state (`playback.state`).
    #[must_use]
    pub fn state(&self) -> PlaybackState {
        let now = self.now();
        let snap = self.shared.snapshot.load();
        self.shared.state_of(&snap, &self.shared.clock.read(), now)
    }

    /// The live playhead.
    #[must_use]
    pub fn position(&self) -> Time {
        let snap = self.shared.snapshot.load();
        let p = snap.position(&self.shared.clock.read(), self.now());
        Time::from_flicks(p).unwrap_or(Time::ZERO)
    }

    /// The rate, or `None` when stopped.
    #[must_use]
    pub fn rate(&self) -> Option<Rate> {
        self.shared.snapshot.load().rate()
    }

    /// The frame grid and extent of what plays: the sequence's, or the source's.
    #[must_use]
    pub fn timing(&self) -> SequenceTiming {
        self.shared.snapshot.load().timing()
    }

    /// What plays: the sequence or a source.
    #[must_use]
    pub fn target(&self) -> PlaybackTarget {
        self.shared.snapshot.load().target
    }

    /// The source playing (`playback.state.source`); `None` while the sequence plays.
    #[must_use]
    pub fn source(&self) -> Option<SourceInfo> {
        self.shared.snapshot.load().source()
    }

    /// The sequence's frame grid and extent, whatever plays (takes the control lock).
    #[must_use]
    pub fn sequence_timing(&self) -> SequenceTiming {
        self.lock().sequence
    }

    /// The sequence's playhead: the live one while it plays, else where it was left when a
    /// source took over (clamped to its current extent). Takes the control lock.
    #[must_use]
    pub fn sequence_playhead(&self) -> Time {
        let c = self.lock();
        let at = if c.snap.target == PlaybackTarget::Sequence {
            c.snap.position(&self.shared.clock.read(), self.now())
        } else {
            c.sequence_anchor.clamp(0, c.sequence.end.flicks().max(0))
        };
        Time::from_flicks(at).unwrap_or(Time::ZERO)
    }

    /// The current request epoch (every control change starts a new one).
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.shared.gate.current()
    }

    /// The epoch gate (frames of older epochs are never delivered).
    #[must_use]
    pub fn gate(&self) -> &Arc<EpochGate> {
        &self.shared.gate
    }

    /// The master clock 1× playback follows.
    #[must_use]
    pub fn clock(&self) -> &AudioClock {
        &self.shared.clock
    }

    /// The render loop's counters.
    #[must_use]
    pub fn stats(&self) -> PlaybackStats {
        let s = &self.shared.stats;
        PlaybackStats {
            // Acquire: the newest frame's fields below were stored before it was counted.
            delivered: s.delivered.load(Ordering::Acquire),
            dropped: s.dropped.load(Ordering::Relaxed),
            cancelled: s.cancelled.load(Ordering::Relaxed),
            errors: s.errors.load(Ordering::Relaxed),
            last_seq: s.last_seq.load(Ordering::Relaxed),
            last_frame: s.last_frame.load(Ordering::Relaxed),
            timing: s.playback_timing(),
            epoch: self.shared.gate.current(),
            clock_generation: self.shared.clock.generation(),
        }
    }

    /// The ring's clock words now (the [`ClockPump`](crate::shm::ClockPump) source): the
    /// position on the host clock, `Playing` only while the position advances (not while the
    /// audio primes after a seek, nor at the end), `Scrubbing` while a seek is refined.
    /// `host_ns` is on this transport's host clock, which must be
    /// [`SystemClock`](crate::transport::SystemClock) for ring readers.
    #[must_use]
    pub fn clock_sample(&self) -> ClockSample {
        let now = self.now();
        let snap = self.shared.snapshot.load();
        let audio = self.shared.clock.read();
        let pos = snap.position(&audio, now);
        let mode = self.shared.state_of(&snap, &audio, now).state;
        let advancing = match snap.rate() {
            None => false,
            Some(r) if r.follows_audio() => audio.is_running() && !snap.audio_pending(&audio),
            Some(_) => true,
        } && !snap.at_boundary(pos);
        let state = match mode {
            TransportMode::Playing if advancing => ClockState::Playing,
            TransportMode::Scrubbing => ClockState::Scrubbing,
            _ => ClockState::Stopped,
        };
        ClockSample {
            position: Time::from_flicks(pos).unwrap_or(Time::ZERO),
            host_ns: now,
            rate_milli: if state == ClockState::Playing {
                snap.rate_milli
            } else {
                Rate::FORWARD.milli()
            },
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_requests_round_trip() {
        for (w, h) in [(1920, 1080), (8192, 1), (1, 8192)] {
            assert_eq!(unpack_preview(pack_preview(w, h)), Some((w, h)));
        }
        assert_eq!(unpack_preview(0), None);
    }
}
