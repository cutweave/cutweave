// SPDX-License-Identifier: GPL-3.0-or-later
//! The self-tests of the playback benchmarks: the real transport and render loop run in virtual
//! time (a [`VirtualClock`] for the host, a [`ManualClock`] for the audio), with a frame source
//! whose cost is chosen and a display whose latency is chosen, so what a measurement should
//! report is known beforehand and the measurement can be held to it.
//!
//! * **Drops.** A source that takes far longer than a frame for a stretch of frames makes the
//!   loop skip. [`count::DropCounter`] must agree with the transport's own counter and with the
//!   ground truth worked out from the log of every frame the sink received.
//! * **Sync.** A display that shows each frame exactly `latency` after it was delivered, by
//!   holding it in a queue while the clocks run, must move the measured offset by exactly that
//!   much (the WBS asks for 60 ms within 5 ms).
//!
//! Virtual time makes both exact and instant, and independent of what else the machine is
//! doing; what they cannot say is anything about this machine, which the probes on the real
//! engine are for.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use cutweave_audio::ManualClock;
use cutweave_model::{Duration, FrameRate, SampleRate, Time};
use cutweave_playback::shm::{FrameLayout, PixelFormat, PreviewConfig};
use cutweave_playback::transport::{
    CancelToken, FrameInfo, FrameSink, FrameSource, ManualAudio, PlaybackConfig, PlaybackParts,
    RenderLoop, RenderRequest, Rendered, SequenceTiming, SinkError, SourceError, StatusPump,
    SyntheticSource, Tick, Transport, VirtualClock, scaled_preview,
};
use cutweave_render::Scale;

use super::count::{DropCounter, Drops, Look, Presented};
use crate::BenchError;

const MS_NS: u64 = 1_000_000;
const FLICKS_PER_MS: i64 = 705_600;

/// Cost in nanoseconds of rendering a frame, by frame index.
pub type Cost = Box<dyn Fn(i64) -> u64 + Send>;

struct CostSource {
    inner: SyntheticSource,
    host: VirtualClock,
    manual: Arc<ManualClock>,
    cost: Cost,
}

impl FrameSource for CostSource {
    fn timing(&self) -> SequenceTiming {
        self.inner.timing()
    }

    fn render(
        &mut self,
        request: &RenderRequest,
        cancel: &CancelToken,
        out: &mut [u8],
    ) -> Result<Rendered, SourceError> {
        // Rendering takes time: both clocks run while the loop is inside the source, which is
        // what makes it fall behind and skip.
        let ns = (self.cost)(request.frame);
        self.host.advance(ns);
        if self.manual.clock().is_running() {
            let flicks = i64::try_from(u128::from(ns) * 705_600_000 / 1_000_000_000).unwrap_or(0);
            if let Ok(d) = Duration::from_flicks(flicks) {
                self.manual.advance(d);
            }
        }
        self.inner.render(request, cancel, out)
    }
}

/// A frame as the sink received it.
#[derive(Clone, Copy, Debug)]
struct Received {
    frame: i64,
    host_ns: u64,
}

struct LogSink {
    preview: PreviewConfig,
    host: VirtualClock,
    log: Arc<Mutex<Vec<Received>>>,
    seq: u64,
}

impl FrameSink for LogSink {
    fn preview(&self) -> PreviewConfig {
        self.preview
    }

    fn layout(&self, scale: Scale) -> Result<FrameLayout, SinkError> {
        let c = scaled_preview(self.preview, scale);
        Ok(FrameLayout::packed(c.width, c.height, c.format)?)
    }

    fn deliver(&mut self, info: &FrameInfo, _: &FrameLayout, _: &[u8]) -> Result<u64, SinkError> {
        self.seq += 1;
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Received {
                frame: info.frame,
                host_ns: cutweave_playback::transport::HostClock::now_ns(&self.host),
            });
        Ok(self.seq)
    }

    fn configure(&mut self, preview: PreviewConfig) -> Result<(), SinkError> {
        self.preview = preview.fitted();
        Ok(())
    }
}

/// What a simulated run found.
#[derive(Debug)]
pub struct SimRun {
    /// The drops as the observer counted them.
    pub drops: Drops,
    /// Grid steps no frame arrived on time for, worked out from the sink's log: the ground
    /// truth.
    pub truth_dropped: u64,
    /// Every frame as the display showed it.
    pub presented: Vec<Presented>,
}

/// Plays `secs` seconds at `fps` through the real render loop and returns what happened.
/// `cost` is how long each frame takes to render; `display_latency_ms` how long the display
/// holds a frame after the sink received it before showing it.
///
/// # Errors
/// If the transport cannot be built.
#[allow(clippy::cast_precision_loss)] // virtual nanoseconds of a few minutes
pub fn play(
    fps: u32,
    secs: i64,
    cost: Cost,
    display_latency_ms: u64,
) -> Result<SimRun, BenchError> {
    let other = |what: &str, e: &dyn std::fmt::Display| BenchError::Other(format!("{what}: {e}"));
    let rate = FrameRate::new(fps, 1).map_err(|e| other("rate", &e))?;
    let end = Time::from_secs(secs).map_err(|e| other("length", &e))?;
    let timing = SequenceTiming::new(rate, end);
    let host = VirtualClock::new(1_000 * MS_NS);
    let manual = Arc::new(ManualClock::new(SampleRate::HZ_48_000));
    let log = Arc::new(Mutex::new(Vec::new()));
    let source = CostSource {
        inner: SyntheticSource::new(timing),
        host: host.clone(),
        manual: Arc::clone(&manual),
        cost,
    };
    let sink = LogSink {
        preview: PreviewConfig {
            width: 64,
            height: 36,
            format: PixelFormat::Rgba8,
        },
        host: host.clone(),
        log: Arc::clone(&log),
        seq: 0,
    };
    let parts = PlaybackParts::new(
        Box::new(source),
        Box::new(ManualAudio::new(Arc::clone(&manual))),
        Box::new(sink),
        PlaybackConfig {
            host: Arc::new(host.clone()),
            ..PlaybackConfig::default()
        },
    )
    .map_err(|e| other("playback", &e))?;
    let PlaybackParts {
        transport,
        mut render,
        mut status,
    } = parts;
    let sim = Stepper { host, manual };
    transport.play();
    let first = look(&transport);
    let started = sim.host.now();
    let mut counter = DropCounter::new(first, started);
    sim.settle(&mut render, &mut status, &transport, &mut counter);
    let mut shown = Vec::new();
    let mut queue: VecDeque<Received> = VecDeque::new();
    let mut seen = 0;
    let steps = u64::try_from(secs).unwrap_or(0) * 1000 + 200;
    for _ in 0..steps {
        sim.settle(&mut render, &mut status, &transport, &mut counter);
        {
            let log = log.lock().unwrap_or_else(PoisonError::into_inner);
            queue.extend(log[seen..].iter().copied());
            seen = log.len();
        }
        while queue
            .front()
            .is_some_and(|r| r.host_ns + display_latency_ms * MS_NS <= sim.host.now())
        {
            if let Some(r) = queue.pop_front() {
                shown.push(Presented {
                    at_secs: (sim.host.now() - started) as f64 / 1e9,
                    frame: r.frame,
                    clock_flicks: transport.state().t.flicks(),
                });
            }
        }
        sim.step();
        if !transport.state().playing {
            break;
        }
    }
    sim.settle(&mut render, &mut status, &transport, &mut counter);
    let clock_frame = timing.frame_at(transport.state().t);
    let drops = counter.finish(clock_frame);
    let received: Vec<i64> = log
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|r| r.frame)
        .collect();
    // Ground truth from the sink's log alone: walking the frames in the order they arrived, a
    // frame is shown on time when it is later than every frame before it. Every step of the
    // grid that no such frame landed on is a frame that was passed over, and a frame that
    // arrives after a later one does not undo that.
    let mut newest = first.last_frame;
    let mut forward = 0_i64;
    for f in received.iter().copied() {
        if f > newest {
            forward += 1;
            newest = f;
        }
    }
    let truth_dropped = u64::try_from((newest - first.last_frame) - forward).unwrap_or(0);
    Ok(SimRun {
        drops,
        truth_dropped,
        presented: shown,
    })
}

fn look(t: &Transport) -> Look {
    let s = t.stats();
    Look {
        delivered: s.delivered,
        last_frame: s.last_frame,
        engine_dropped: s.dropped,
    }
}

struct Stepper {
    host: VirtualClock,
    manual: Arc<ManualClock>,
}

impl Stepper {
    /// Ticks the render loop until it has nothing to do at this instant, looking at the
    /// counters after every tick: an observer far faster than a frame, which is what the
    /// real probe approximates by polling every fraction of a millisecond.
    fn settle(
        &self,
        render: &mut RenderLoop,
        status: &mut StatusPump,
        transport: &Transport,
        counter: &mut DropCounter,
    ) {
        for _ in 0..100_000 {
            let tick = render.tick();
            counter.look(self.host.now(), look(transport));
            if let Tick::Idle { .. } = tick {
                break;
            }
        }
        let _ = status.poll();
    }

    fn step(&self) {
        self.host.advance(MS_NS);
        if self.manual.clock().is_running()
            && let Ok(d) = Duration::from_flicks(FLICKS_PER_MS)
        {
            self.manual.advance(d);
        }
    }
}

trait Now {
    fn now(&self) -> u64;
}

impl Now for VirtualClock {
    fn now(&self) -> u64 {
        cutweave_playback::transport::HostClock::now_ns(self)
    }
}

/// The result of the sync self-test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncSelfTest {
    /// Median offset with the display showing frames as soon as they are delivered, ms.
    pub baseline_ms: f64,
    /// Median offset with the display holding each frame for [`SyncSelfTest::injected_ms`].
    pub injected_median_ms: f64,
    /// The latency the display was given, ms.
    pub injected_ms: f64,
    /// What the detector reports as the injected offset: the difference of the two medians.
    pub detected_ms: f64,
}

impl SyncSelfTest {
    /// How far the detector is from the truth, ms.
    #[must_use]
    pub fn error_ms(&self) -> f64 {
        (self.detected_ms - self.injected_ms).abs()
    }
}

/// Injects a display latency of `latency_ms` into a clean 60 fps run and reads it back with the
/// same statistics the real probe uses.
///
/// # Errors
/// If the transport cannot be built.
pub fn sync_self_test(latency_ms: u64) -> Result<SyncSelfTest, BenchError> {
    let fast: Cost = Box::new(|_| 2 * MS_NS);
    let base = play(60, 12, Box::new(|_| 2 * MS_NS), 0)?;
    let held = play(60, 12, fast, latency_ms)?;
    let b = super::count::sync_stats(&base.presented, 60, 1.0);
    let h = super::count::sync_stats(&held.presented, 60, 1.0);
    #[allow(clippy::cast_precision_loss)]
    let injected_ms = latency_ms as f64;
    Ok(SyncSelfTest {
        baseline_ms: b.median_ms,
        injected_median_ms: h.median_ms,
        injected_ms,
        detected_ms: h.median_ms - b.median_ms,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_run_on_time_drops_nothing_by_any_count() {
        let run = play(60, 8, Box::new(|_| 2 * MS_NS), 0).unwrap();
        assert_eq!(run.drops.total(), 0, "{:?}", run.drops);
        assert_eq!(run.truth_dropped, 0);
        assert_eq!(run.drops.engine, 0);
        assert!(run.drops.delivered >= 8 * 60 - 2, "{:?}", run.drops);
    }

    #[test]
    fn a_slow_stretch_is_counted_the_same_three_ways() {
        // Frames 120..180 take 40 ms to render, more than two frame periods at 60 fps.
        let slow: Cost = Box::new(|f| {
            if (120..180).contains(&f) {
                40 * MS_NS
            } else {
                2 * MS_NS
            }
        });
        let run = play(60, 8, slow, 0).unwrap();
        assert!(
            run.truth_dropped > 20,
            "the stretch should drop many frames: {run:?}"
        );
        assert_eq!(
            run.drops.skipped, run.truth_dropped,
            "observer vs ground truth: {run:?}"
        );
        assert_eq!(
            run.drops.engine, run.truth_dropped,
            "transport vs ground truth: {run:?}"
        );
        assert_eq!(run.drops.total(), run.truth_dropped);
        assert!(!run.drops.disagrees());
        // The drops are in the stretch, 2 s into the run, not at the start.
        assert_eq!(run.drops.within(1.5), 0);
    }

    #[test]
    fn a_display_latency_is_read_back_to_within_the_accuracy() {
        for latency in [20, 60, 100] {
            let t = sync_self_test(latency).unwrap();
            assert!(
                t.error_ms() <= 5.0,
                "{latency} ms was detected as {:.2} ms ({t:?})",
                t.detected_ms
            );
        }
    }

    #[test]
    fn the_sync_baseline_is_inside_one_frame_period() {
        let t = sync_self_test(0).unwrap();
        assert!(
            t.baseline_ms >= 0.0 && t.baseline_ms < 1000.0 / 60.0,
            "{t:?}"
        );
        assert!(t.error_ms() < 1.0, "{t:?}");
    }
}
