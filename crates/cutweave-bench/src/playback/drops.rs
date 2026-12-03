// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-bench playback`: 1080p60 playback of three video layers with two blend modes and
//! an animated caption, counting the frames that were not shown.
//!
//! Each run starts a fresh engine (cold decoders and caches, the GPU device opened and waited
//! for before the clock starts), builds the project, plays it from frame 0 for `--secs` seconds
//! (60 by default) and counts dropped frames as [`count`](super::count) defines them. The
//! budget row is `playback_1080p60_dropped_frames <= 0`: the figure reported is the **worst
//! run**, because a stutter that happens once in three runs is still a stutter.
//!
//! The preview size is held at full (`view.set_preview_quality{playing: full}`): left on
//! `auto`, the quality ladder shrinks the picture when frames run late, which is the right
//! behaviour for a person and the wrong one for a benchmark of "1080p60", where it would turn a
//! dropped frame into a smaller frame and report zero.

use std::time::{Duration, Instant};

use cutweave_playback::transport::{PlaybackTiming, TransportMode};
use serde_json::json;

use super::count::{DropCounter, FLICKS_PER_SECOND, Look};
use super::rig::{Clip, ClipKind, Rig, Setup, build_layers, build_nested, prepare_clips};
use super::{Args, Probe, Scene, host_jitter, median};
use crate::BenchError;
use crate::result::Metric;
use crate::stats::percentile;

/// The sources: test patterns in as many hues as the scene has layers, the first with a tone.
fn layer_clips(setup: Setup, scene: Scene, secs: u32) -> Vec<Clip> {
    let (width, height, fps, layers) = match (setup.smoke, scene) {
        (true, Scene::Layers) => (320, 180, 30, 3),
        (true, Scene::Nested3) => (320, 180, 30, 4),
        (false, Scene::Layers) => (1920, 1080, 60, 3),
        (false, Scene::Nested3) => (1920, 1080, 30, 4),
    };
    (0..layers)
        .map(|n| Clip {
            tag: "layer",
            width,
            height,
            fps,
            // A little longer than the window, so the end of the file is never what ends a run.
            secs: secs + 5,
            gop: fps,
            hue: n * 90,
            kind: ClipKind::Pattern { tone: n == 0 },
        })
        .collect()
}

/// Runs the playback probe.
// A probe is one sequence of set-up, runs and reporting; splitting it would only scatter that
// order.
#[allow(clippy::too_many_lines)]
pub fn run(args: &Args) -> Result<Probe, BenchError> {
    let setup = args.setup;
    let scene = args.scene;
    let (secs, fps, size) = match (setup.smoke, scene) {
        (true, _) => (args.secs.min(3), 30, (320, 180)),
        (false, Scene::Layers) => (args.secs, 60, (1920, 1080)),
        (false, Scene::Nested3) => (args.secs, 30, (1920, 1080)),
    };
    let (id, prefix) = match scene {
        Scene::Layers => ("playback_1080p60_dropped_frames", "playback_1080p60"),
        Scene::Nested3 => (
            "playback_nested3_1080p30_dropped_frames",
            "playback_nested3_1080p30",
        ),
    };
    let dir = args.media_dir();
    let mut fake = cutweave_media::FakeBackend::new();
    let clips = layer_clips(setup, scene, secs);
    let Some(files) = prepare_clips(&dir, &clips, setup, &mut fake)? else {
        return Err(BenchError::Other(
            "no ffmpeg: the playback sources cannot be made (`. scripts/ffmpeg/env.sh`)".into(),
        ));
    };
    let mut probe = Probe::default();
    let mut totals = Vec::new();
    let mut delivered = Vec::new();
    let mut early = Vec::new();
    let mut p99s = Vec::new();
    let mut reversed = Vec::new();
    let mut disagreed = 0_u32;
    let mut jitter = Vec::new();
    for run in 0..args.runs {
        let scratch = args.scratch(&format!("playback-{run}"));
        let rig = Rig::start(
            &scratch,
            &[scratch.clone(), dir.clone()],
            size,
            setup,
            setup.smoke.then(|| fake.clone()),
        )?;
        if run == 0 {
            probe.record_machine(&rig);
        }
        let built = match scene {
            Scene::Layers => build_layers(&rig, &files, size, fps, secs + 5)?,
            Scene::Nested3 => build_nested(&rig, &files, size, fps, secs + 5)?,
        };
        rig.wait_for_device()?;
        rig.call(
            "view.set_preview_quality",
            json!({"playing": args.quality, "paused": "full"}),
        )?;
        rig.call("view.seek", json!({"t": 0}))?;
        wait_stopped(&rig)?;
        jitter.push(host_jitter());
        let result = play_window(&rig, fps, secs)?;
        rig.call("view.pause", json!({}))?;
        probe.notes.push(format!(
            "run {}: {} frames delivered in {:.1} s, {} dropped (counted from deliveries: {} skipped + \
             {} stalled; the transport counted {}), {} in the first 2 s, {} shown out of order, \
             frame gap p99 {:.1} ms, max {:.1} ms, {} timeline items",
            run + 1,
            result.drops.delivered,
            result.wall_secs,
            result.drops.total(),
            result.drops.skipped,
            result.drops.stalled,
            result.drops.engine,
            result.drops.within(2.0),
            result.drops.reversed,
            result.p99_gap_ms,
            result.max_gap_ms,
            built.items.len(),
        ));
        probe.notes.push(stage_note(run + 1, &result.timing));
        if result.drops.disagrees() {
            disagreed += 1;
            probe.notes.push(format!(
                "run {}: the two counts disagree; the larger is reported",
                run + 1
            ));
        }
        #[allow(clippy::cast_precision_loss)]
        {
            totals.push(result.drops.total() as f64);
            delivered.push(result.drops.delivered as f64);
            early.push(result.drops.within(2.0) as f64);
        }
        p99s.push(result.p99_gap_ms);
        #[allow(clippy::cast_precision_loss)]
        reversed.push(result.drops.reversed as f64);
        rig.shutdown();
    }
    let n = totals.len();
    let worst = totals.iter().copied().fold(0.0, f64::max);
    // A smaller preview is a diagnostic, not the budget's figure: it gets a name no row has.
    let id = if args.quality == "full" {
        probe.expects.push(id);
        id.to_owned()
    } else {
        format!("{prefix}_{}_dropped_frames", args.quality)
    };
    probe.metrics.push(Metric::new(&id, worst, "frames", n));
    probe.metrics.push(Metric::new(
        &format!("{prefix}_dropped_median_frames"),
        median(&totals),
        "frames",
        n,
    ));
    probe.metrics.push(Metric::new(
        &format!("{prefix}_dropped_first_2s_frames"),
        early.iter().copied().fold(0.0, f64::max),
        "frames",
        n,
    ));
    probe.metrics.push(Metric::new(
        &format!("{prefix}_delivered_frames"),
        median(&delivered),
        "frames",
        n,
    ));
    probe.metrics.push(Metric::new(
        &format!("{prefix}_frame_gap_p99_ms"),
        p99s.iter().copied().fold(0.0, f64::max),
        "ms",
        n,
    ));
    probe.metrics.push(Metric::new(
        &format!("{prefix}_reversed_frames"),
        reversed.iter().copied().fold(0.0, f64::max),
        "frames",
        n,
    ));
    probe.metrics.push(Metric::new(
        "playback_count_disagreements",
        f64::from(disagreed),
        "runs",
        n,
    ));
    probe.push_jitter("playback", &jitter);
    let what = match scene {
        Scene::Layers => {
            "3 video layers (the top two blended Screen and Multiply: stand-ins for two effects              until P4 lands), animated transforms on every layer, an animated caption"
        }
        Scene::Nested3 => {
            "a compound clip of a compound clip of a compound clip (4 layers in 3 nested              canvases), WP-2B.04's criterion (issue #299)"
        }
    };
    probe.notes.push(format!(
        "what plays: {what}; {size:?} at {fps} fps, {} preview, {secs} s per run, {} run(s)",
        args.quality, args.runs
    ));
    Ok(probe)
}

struct Window {
    drops: super::count::Drops,
    wall_secs: f64,
    p99_gap_ms: f64,
    max_gap_ms: f64,
    /// Where the playback frames' time went, by the transport's own counters (issue #311).
    timing: PlaybackTiming,
}

/// Run `run`'s line saying where the frames' time went: a frame is dropped when the render
/// thread starts it late (the OS woke it late) or when it takes longer than a frame lasts.
#[allow(clippy::cast_precision_loss)] // nanosecond sums of one run, far below 2^52
fn stage_note(run: usize, t: &PlaybackTiming) -> String {
    let ms = |ns: u64| ns as f64 / 1e6;
    let mean = |sum: u64, n: u64| if n == 0 { 0.0 } else { ms(sum) / n as f64 };
    format!(
        "run {run}: playback frames took {:.2} ms on average from the start of their render to \
         their delivery (max {:.1} ms, {} frames); the render thread started {:.2} ms after the \
         frame's deadline on average (max {:.1} ms, {} waits)",
        mean(t.render_ns, t.frames),
        ms(t.render_max_ns),
        t.frames,
        mean(t.late_ns, t.waits),
        ms(t.late_max_ns),
        t.waits,
    )
}

/// Plays from the start for `secs` and counts.
fn play_window(rig: &Rig, fps: u32, secs: u32) -> Result<Window, BenchError> {
    let look = || {
        rig.handle.playback_stats().map(|s| Look {
            delivered: s.delivered,
            last_frame: s.last_frame,
            engine_dropped: s.dropped,
        })
    };
    let state = || {
        rig.handle
            .playback_state()
            .ok_or_else(|| BenchError::Other("playback is not attached".into()))
    };
    let first = look().ok_or_else(|| BenchError::Other("playback is not attached".into()))?;
    let t0 = Instant::now();
    let ns = || u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
    let mut counter = DropCounter::new(first, ns());
    rig.call("view.play", json!({}))?;
    let end = Duration::from_secs(u64::from(secs));
    while t0.elapsed() < end {
        if let Some(l) = look() {
            counter.look(ns(), l);
        }
        std::thread::sleep(Duration::from_micros(400));
    }
    // One last look, then where the audio clock is, to catch a stall at the end.
    if let Some(l) = look() {
        counter.look(ns(), l);
    }
    let wall_secs = t0.elapsed().as_secs_f64();
    let clock = state()?;
    if clock.state != TransportMode::Playing {
        return Err(BenchError::Other(format!(
            "playback stopped by itself before the window ended ({:?})",
            clock.state
        )));
    }
    let clock_frame = clock.t.flicks().saturating_mul(i64::from(fps)) / FLICKS_PER_SECOND;
    let drops = counter.finish(clock_frame);
    let timing = rig
        .handle
        .playback_stats()
        .map_or_else(PlaybackTiming::default, |s| s.timing);
    let mut gaps = drops.gaps_ms.clone();
    gaps.sort_by(f64::total_cmp);
    Ok(Window {
        wall_secs,
        p99_gap_ms: percentile(&gaps, 0.99),
        max_gap_ms: gaps.last().copied().unwrap_or(0.0),
        drops,
        timing,
    })
}

/// Waits until the transport shows the full-quality frame of the last seek.
pub fn wait_stopped(rig: &Rig) -> Result<(), BenchError> {
    wait_stopped_for(rig, Duration::from_secs(30))
}

/// [`wait_stopped`] with its own patience.
pub fn wait_stopped_for(rig: &Rig, patience: Duration) -> Result<(), BenchError> {
    let deadline = Instant::now() + patience;
    loop {
        if rig
            .handle
            .playback_state()
            .is_some_and(|s| s.state == TransportMode::Stopped)
        {
            // The render thread is idle once the state says so; a short pause lets it park.
            std::thread::sleep(Duration::from_millis(30));
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(BenchError::Other(
                "the transport never settled after a seek".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
