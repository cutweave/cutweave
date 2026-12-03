// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-bench scrub`: how long after a seek the picture of the new place is on screen.
//!
//! **What is timed.** From just before `view.seek` is sent to the first frame of *that* seek
//! reaching the sink (the render loop's quarter-size scrub frame, or a cache hit): the delay a
//! person sees while dragging the playhead. The transport guarantees a frame of an older seek is
//! never delivered after a newer one, so the first delivery whose frame index is the target is
//! the answer to this seek. The time to the full-quality refine is reported next to it
//! (`*_refine_p95_ms`, informational): it is not what the budget names.
//!
//! **What is not timed.** The path from the sink to a window: in the app the frame crosses the
//! shared-memory ring and is painted by Electron, which the Electron-attached variant of this
//! benchmark would add. Every figure here is therefore a floor for what a person experiences.
//!
//! **How it is run.** 200 seeks to distinct random frames (seeded; a different seed per run),
//! one at a time and each after the previous one has settled, so a seek meets a cold decoder
//! position rather than a neighbour of the last one. The p95 of a run is taken over its seeks;
//! with several runs (a fresh engine each) the figure reported is the **median of the runs'
//! p95s**, and the worst run's is reported as `*_worst_run_p95_ms`.
//!
//! Three sources: a 1080p30 file where every frame is a keyframe (`scrub_proxy_p95_ms`: "proxy
//! or intra codec"; the engine's own proxies are not generated here, an intra file is what a
//! proxy is for this purpose); a 4K30 file with 30-frame (1 s) GOPs and no proxy
//! (`scrub_4k_longgop_p95_ms`); and a 4K30 file with 250-frame (8.3 s) GOPs, reported as
//! `scrub_4k_gop250_p95_ms` and not judged. Arch §19 bounds the 4K row to keyframe intervals up
//! to about 1.4 s with hardware decode; longer GOPs scrub through proxies (ADR-0003), so the
//! 8.3 s file is the ungated diagnostic of what a seek costs without one (issue #311).

use std::time::{Duration, Instant};

use cutweave_playback::transport::FrameQuality;
use serde_json::json;

use super::drops::{wait_stopped, wait_stopped_for};
use super::rig::{Clip, ClipKind, Rig, Setup, build_single, prepare_clips};
use super::{Args, Probe, host_jitter, median};
use crate::BenchError;
use crate::fixture::Rng;
use crate::result::Metric;
use crate::stats::{percentile, summarize};

/// One seek.
#[derive(Clone, Copy, Debug)]
struct Seek {
    /// Milliseconds to the first frame of the seek.
    first_ms: f64,
    /// Milliseconds to the full-quality frame.
    refine_ms: f64,
    /// Whether the first frame was already full quality (a cache hit).
    first_was_full: bool,
    /// No frame of the seek arrived within [`GIVE_UP`]; the figures are the time given up at.
    timed_out: bool,
}

/// How long a seek is waited for. A seek that takes longer is counted as a sample of this length
/// and as a time-out, so a machine that is too busy shows as a bad figure and not as no figure.
const GIVE_UP: Duration = Duration::from_secs(10);

struct Case {
    id: String,
    what: &'static str,
    clip: Clip,
    /// The sequence's canvas.
    canvas: (u32, u32),
}

/// GOP of the 4K file the budget row is measured on: 1 s at 30 fps, inside §19's bound.
pub const BUDGET_4K_GOP: u32 = 30;
/// GOP of the 4K file reported beside it and not judged: 8.3 s at 30 fps.
pub const LONG_4K_GOP: u32 = 250;

/// A 4K30 test pattern of `gop`-frame GOPs (`tag` names the file).
fn clip_4k(tag: &'static str, big: (u32, u32), secs: u32, gop: u32) -> Clip {
    Clip {
        tag,
        width: big.0,
        height: big.1,
        fps: 30,
        secs,
        gop,
        hue: 60,
        kind: ClipKind::Pattern { tone: false },
    }
}

/// The cases; `gop` (diagnostic, `--gop`) replaces the budget row's 30-frame GOP, and the case
/// is then reported under an id of its own (`scrub_4k_gop{N}_p95_ms`), never the budget's.
fn cases(setup: Setup, gop: Option<u32>) -> Vec<Case> {
    let secs = if setup.smoke { 6 } else { 30 };
    let (intra, big) = if setup.smoke {
        ((320, 180), (320, 180))
    } else {
        ((1920, 1080), (3840, 2160))
    };
    vec![
        Case {
            id: "scrub_proxy_p95_ms".to_owned(),
            what: "intra-coded source (every frame a keyframe), no proxy needed",
            clip: Clip {
                tag: "scrub-intra",
                width: intra.0,
                height: intra.1,
                fps: 30,
                secs,
                gop: 1,
                hue: 0,
                kind: ClipKind::Pattern { tone: false },
            },
            canvas: intra,
        },
        Case {
            id: match gop {
                Some(g) if g != BUDGET_4K_GOP => format!("scrub_4k_gop{g}_p95_ms"),
                _ => "scrub_4k_longgop_p95_ms".to_owned(),
            },
            what: "4K long-GOP source, no proxy",
            clip: clip_4k("scrub-4k", big, secs, gop.unwrap_or(BUDGET_4K_GOP)),
            canvas: (1920, 1080),
        },
        Case {
            id: format!("scrub_4k_gop{LONG_4K_GOP}_p95_ms"),
            what: "4K source with 8.3 s GOPs, no proxy: outside the 4K row (§19), not judged",
            clip: clip_4k("scrub-4k-long", big, secs, LONG_4K_GOP),
            canvas: (1920, 1080),
        },
    ]
}

/// Distinct random frames of `1..frames`.
fn pick_frames(seed: u64, frames: i64, count: usize) -> Vec<i64> {
    let mut rng = Rng::new(seed);
    let mut out: Vec<i64> = Vec::new();
    let want = count.min(usize::try_from(frames - 1).unwrap_or(0));
    while out.len() < want {
        let f = 1 + rng.below(frames - 1);
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

fn one_seek(rig: &Rig, frame: i64) -> Result<Seek, BenchError> {
    wait_stopped(rig)?;
    let before = rig
        .handle
        .playback_stats()
        .ok_or_else(|| BenchError::Other("playback is not attached".into()))?;
    let t0 = Instant::now();
    rig.call("view.seek", json!({"t": format!("f:{frame}")}))?;
    let deadline = t0 + GIVE_UP;
    let timed_out = |first_was_full| {
        let ms = GIVE_UP.as_secs_f64() * 1000.0;
        Seek {
            first_ms: ms,
            refine_ms: ms,
            first_was_full,
            timed_out: true,
        }
    };
    let first_ms;
    let first_was_full;
    loop {
        if let Some(s) = rig.handle.playback_stats()
            && s.delivered > before.delivered
            && s.last_frame == frame
        {
            first_ms = t0.elapsed().as_secs_f64() * 1000.0;
            first_was_full = rig
                .handle
                .playback_state()
                .is_some_and(|st| st.quality == FrameQuality::Full);
            break;
        }
        if Instant::now() > deadline {
            eprintln!(
                "no frame arrived within 10 s of the seek to frame {frame}: counters {:?} (before the seek {before:?}), state {:?}",
                rig.handle.playback_stats(),
                rig.handle.playback_state().map(|s| (s.state, s.t)),
            );
            return Ok(timed_out(false));
        }
        std::thread::sleep(Duration::from_micros(150));
    }
    // The refine comes 100 ms after the last seek by design (arch §10 step 5).
    loop {
        if rig
            .handle
            .playback_state()
            .is_some_and(|s| s.state == cutweave_playback::transport::TransportMode::Stopped)
        {
            break;
        }
        if Instant::now() > deadline {
            eprintln!("the frame {frame} never refined within 10 s of the seek");
            return Ok(Seek {
                first_ms,
                ..timed_out(first_was_full)
            });
        }
        std::thread::sleep(Duration::from_micros(300));
    }
    Ok(Seek {
        first_ms,
        refine_ms: t0.elapsed().as_secs_f64() * 1000.0,
        first_was_full,
        timed_out: false,
    })
}

/// Runs the scrub probe.
// A probe is one sequence of set-up, runs and reporting; splitting it would only scatter that
// order.
#[allow(clippy::too_many_lines)]
pub fn run(args: &Args) -> Result<Probe, BenchError> {
    let setup = args.setup;
    let dir = args.media_dir();
    let seeks = if setup.smoke {
        args.seeks.min(8)
    } else {
        args.seeks
    };
    let mut probe = Probe::default();
    let mut jitter = Vec::new();
    for id in ["scrub_proxy_p95_ms", "scrub_4k_longgop_p95_ms"] {
        let replaced = id.contains("4k") && args.gop.is_some_and(|g| g != BUDGET_4K_GOP);
        if !replaced && args.case.as_ref().is_none_or(|f| id.contains(f.as_str())) {
            probe.expects.push(id);
        }
    }
    for case in cases(setup, args.gop)
        .into_iter()
        .filter(|c| args.case.as_ref().is_none_or(|f| c.id.contains(f.as_str())))
    {
        let mut fake = cutweave_media::FakeBackend::new();
        let Some(files) = prepare_clips(&dir, std::slice::from_ref(&case.clip), setup, &mut fake)?
        else {
            return Err(BenchError::Other(
                "no ffmpeg: the scrub sources cannot be made (`. scripts/ffmpeg/env.sh`)".into(),
            ));
        };
        let frames = i64::from(case.clip.secs) * i64::from(case.clip.fps);
        let mut p95s = Vec::new();
        let mut refine_p95s = Vec::new();
        let mut all_first = Vec::new();
        let mut cache_hits = 0_usize;
        let mut timeouts = 0_usize;
        let mut wedged_runs = 0_usize;
        for run in 0..args.runs {
            let scratch = args.scratch(&format!("scrub-{}-{run}", case.clip.tag));
            let rig = Rig::start(
                &scratch,
                &[scratch.clone(), dir.clone()],
                case.canvas,
                setup,
                setup.smoke.then(|| fake.clone()),
            )?;
            if run == 0 && probe.notes.is_empty() {
                probe.record_machine(&rig);
            }
            build_single(&rig, &files[0], case.canvas, case.clip.fps, case.clip.secs)?;
            rig.wait_for_device()?;
            rig.call("view.set_preview_quality", json!({"use_proxies": false}))?;
            rig.call("view.seek", json!({"t": 0}))?;
            wait_stopped(&rig)?;
            jitter.push(host_jitter());
            let mut samples = Vec::new();
            let mut wedged = false;
            for frame in pick_frames(0x5C20_B000 + run as u64, frames, seeks) {
                let seek = one_seek(&rig, frame)?;
                let hung = seek.timed_out;
                samples.push(seek);
                // A seek that gets no frame may only have been slow, or the engine's render
                // thread may be stuck for good (a blocking readback waits on the GPU without a
                // limit). Tell them apart by whether the transport ever settles again.
                if hung && wait_stopped_for(&rig, Duration::from_secs(15)).is_err() {
                    wedged = true;
                    break;
                }
            }
            if wedged {
                wedged_runs += 1;
                probe.notes.push(format!(
                    "{} run {}: THE ENGINE WEDGED after {} seeks: a seek got no frame in 10 s and                      the transport never settled again (no delivery, no error, no CPU); the run                      ends there and its samples so far are kept. Engine log (CUTWEAVE_BENCH_LOG=1): {}",
                    case.id,
                    run + 1,
                    samples.len(),
                    scratch.join("logs").display()
                ));
                // Stopping a wedged engine would wait for the stuck thread: leave it.
                std::mem::forget(rig);
            } else {
                rig.shutdown();
            }
            let first: Vec<f64> = samples.iter().map(|s| s.first_ms).collect();
            let refine: Vec<f64> = samples.iter().map(|s| s.refine_ms).collect();
            cache_hits += samples.iter().filter(|s| s.first_was_full).count();
            timeouts += samples.iter().filter(|s| s.timed_out).count();
            let (f, r) = (summarize(&first), summarize(&refine));
            probe.notes.push(format!(
                "{} run {}: {} seeks, first pixels p50 {:.1} / p95 {:.1} / p99 {:.1} / max {:.1} ms; \
                 full quality p95 {:.1} ms",
                case.id,
                run + 1,
                f.samples,
                f.p50,
                f.p95,
                f.p99,
                f.max,
                r.p95
            ));
            p95s.push(f.p95);
            refine_p95s.push(r.p95);
            all_first.extend(first);
        }
        let n = all_first.len();
        probe
            .metrics
            .push(Metric::new(&case.id, median(&p95s), "ms", n));
        let base = case.id.trim_end_matches("_p95_ms");
        let mut sorted = all_first.clone();
        sorted.sort_by(f64::total_cmp);
        probe.metrics.push(Metric::new(
            &format!("{base}_p50_ms"),
            percentile(&sorted, 0.5),
            "ms",
            n,
        ));
        probe.metrics.push(Metric::new(
            &format!("{base}_worst_run_p95_ms"),
            p95s.iter().copied().fold(0.0, f64::max),
            "ms",
            args.runs,
        ));
        #[allow(clippy::cast_precision_loss)]
        probe.metrics.push(Metric::new(
            &format!("{base}_wedged_runs"),
            wedged_runs as f64,
            "runs",
            args.runs,
        ));
        #[allow(clippy::cast_precision_loss)]
        probe.metrics.push(Metric::new(
            &format!("{base}_timeouts"),
            timeouts as f64,
            "seeks",
            n,
        ));
        probe.metrics.push(Metric::new(
            &format!("{base}_refine_p95_ms"),
            median(&refine_p95s),
            "ms",
            n,
        ));
        probe.notes.push(format!(
            "{}: {} ({}x{} {} fps, {}-frame GOPs), {} run(s) of {} seeks to distinct random \
             frames, {} first frames were already full quality (a cache hit)",
            case.id,
            case.what,
            case.clip.width,
            case.clip.height,
            case.clip.fps,
            case.clip.gop,
            args.runs,
            seeks,
            cache_hits
        ));
    }
    probe.push_jitter("scrub", &jitter);
    Ok(probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_frames_are_distinct_seeded_and_in_range() {
        let a = pick_frames(7, 900, 200);
        assert_eq!(a.len(), 200);
        let mut s = a.clone();
        s.sort_unstable();
        s.dedup();
        assert_eq!(s.len(), 200);
        assert!(a.iter().all(|f| (1..900).contains(f)));
        assert_eq!(a, pick_frames(7, 900, 200));
        assert_ne!(a, pick_frames(8, 900, 200));
        // Fewer frames than seeks: every frame once.
        assert_eq!(pick_frames(1, 6, 50).len(), 5);
    }
}
