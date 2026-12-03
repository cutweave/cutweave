// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-bench pause`: how long a pause takes to reach the picture and the sound (issue #271).
//!
//! A clip with sound plays at 1×, on the preview qualities the app starts with (`auto` while
//! playing, `full` when paused), and is paused again and again at moments spread over a second.
//! Each pause is sent the way the editor sends it: `view.pause` into the connection's transport
//! queue (ADR-0049), not waited for. From that moment the probe watches the transport at about
//! 10 kHz and times:
//!
//! * **engine stop**: until the transport is stopped. From then on the preview ring's clock says
//!   stopped (the clock pump writes it every millisecond) and the app shows the newest frame at
//!   or before the paused position;
//! * **picture final**: until the last frame of the pause is delivered: the engine stop, or the
//!   paused frame rendered again at full quality when playback showed a smaller one, or another
//!   frame when the one on screen was rendered ahead of the position;
//! * **audio silent**: until the output has been handed silence and that silence is audible: the
//!   second output callback after the stop (the first may have begun before it) plus the latency
//!   the output reports. An upper bound;
//! * **reply**: until the command's answer, which also moves the view's playhead;
//! * **overshoot**: how far the paused position is past where the clock was when the pause was
//!   sent: what a late pause costs the person in position.
//!
//! The engine runs in this process (see [`rig`](super::rig)), so what is not here is the
//! editor's part: the key press to the command on the socket, the socket itself, and the page
//! presenting the frame. On the null output (the default) the audio latency is its one period;
//! `--audio device` plays through the system's output device to time its own latency.

use std::time::{Duration, Instant};

use cutweave_engine::Call;
use cutweave_playback::transport::FrameQuality;
use serde_json::json;

use super::rig::{Clip, ClipKind, Rig, build_single, prepare_clips};
use super::{Args, Probe, host_jitter, median};
use crate::BenchError;
use crate::result::Metric;
use crate::stats::percentile;

/// How long one pause is watched for at most.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long after the stop a frame of the pause may still arrive (the full-quality refine).
const SETTLE: Duration = Duration::from_millis(500);

/// What one pause took, in ms from the moment `view.pause` was sent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PauseTimes {
    /// The transport stopped.
    pub stop_ms: f64,
    /// The last frame of the pause was delivered (the stop when none followed it).
    pub picture_ms: f64,
    /// Silence was audible, at the latest.
    pub silent_ms: f64,
    /// The command answered.
    pub reply_ms: f64,
    /// The paused position minus the clock when the pause was sent.
    pub overshoot_ms: f64,
    /// Frames delivered after the stop (0 or 1: the paused frame again at full quality).
    pub after_stop: u64,
    /// The paused frame minus the last frame playback delivered.
    pub frame_step: i64,
    /// The size of the last frame playback delivered.
    pub playing_quality: FrameQuality,
}

fn clip(args: &Args) -> Clip {
    let (width, height, fps) = if args.setup.smoke {
        (320, 180, 30)
    } else {
        (1920, 1080, 30)
    };
    Clip {
        tag: "pause",
        width,
        height,
        fps,
        secs: if args.setup.smoke { 6 } else { 40 },
        // Two-second GOPs, like most camera and web files.
        gop: fps * 2,
        hue: 30,
        kind: ClipKind::Pattern { tone: true },
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Plays and waits `settle`, then pauses and times it.
fn one_pause(rig: &Rig, settle: Duration) -> Result<PauseTimes, BenchError> {
    rig.call("view.play", json!({}))?;
    std::thread::sleep(settle);
    let handle = &rig.handle;
    let detached = || BenchError::Other("playback is not attached".into());
    let before = handle.playback_stats().ok_or_else(detached)?;
    let clock = handle.playback_state().ok_or_else(detached)?;
    if !clock.playing {
        return Err(BenchError::Other(
            "playback stopped by itself before the pause".into(),
        ));
    }
    let latency = handle
        .audio_output_stats()
        .map_or(Duration::ZERO, |s| s.latency);
    let t0 = Instant::now();
    let pending = rig
        .conn
        .send_transport(Call::new("view.pause", json!({})))
        .map_err(|e| BenchError::command("view.pause", &e))?;
    std::thread::scope(|scope| {
        let reply = scope.spawn(move || (pending.wait(), Instant::now()));
        let mut delivered = before.delivered;
        let mut last_frame = before.last_frame;
        let mut last_delivery = None;
        let mut stop: Option<(Instant, i64, u64)> = None;
        let mut silent = None;
        let mut after_stop = 0;
        let mut paused_frame = last_frame;
        loop {
            let now = Instant::now();
            let counters = handle.playback_stats().ok_or_else(detached)?;
            if counters.delivered != delivered {
                if stop.is_some() {
                    after_stop += counters.delivered - delivered;
                    paused_frame = counters.last_frame;
                } else {
                    last_frame = counters.last_frame;
                    paused_frame = last_frame;
                }
                delivered = counters.delivered;
                last_delivery = Some(now);
            }
            match stop {
                None => {
                    let state = handle.playback_state().ok_or_else(detached)?;
                    if !state.playing {
                        let callbacks = handle.audio_output_stats().map_or(0, |s| s.callbacks);
                        stop = Some((now, state.t.flicks(), callbacks));
                    }
                }
                Some((_, _, callbacks)) if silent.is_none() => {
                    let now_callbacks = handle
                        .audio_output_stats()
                        .map_or(u64::MAX, |s| s.callbacks);
                    if now_callbacks >= callbacks.saturating_add(2) {
                        silent = Some(now + latency);
                    }
                }
                Some(_) => {}
            }
            if let (Some((stopped, ..)), Some(_)) = (stop, silent)
                && now.duration_since(stopped) >= SETTLE
            {
                break;
            }
            if now.duration_since(t0) > PATIENCE {
                return Err(BenchError::Other(format!(
                    "a pause was not over after {PATIENCE:?} (stopped: {}, silent: {})",
                    stop.is_some(),
                    silent.is_some()
                )));
            }
            std::thread::sleep(Duration::from_micros(100));
        }
        let (result, replied) = reply
            .join()
            .map_err(|_| BenchError::Other("the reply waiter panicked".into()))?;
        result.map_err(|e| BenchError::command("view.pause", &e))?;
        let Some((stopped, anchor, _)) = stop else {
            return Err(BenchError::Other("the pause never stopped playback".into()));
        };
        let picture = match last_delivery {
            Some(at) if after_stop > 0 => at,
            _ => stopped,
        };
        #[allow(clippy::cast_precision_loss)] // flicks of a 40 s clip
        let overshoot_ms = (anchor - clock.t.flicks()) as f64 / (super::rig::SEC as f64 / 1000.0);
        Ok(PauseTimes {
            stop_ms: ms(stopped.duration_since(t0)),
            picture_ms: ms(picture.duration_since(t0)),
            silent_ms: silent.map_or(f64::NAN, |s| ms(s.duration_since(t0))),
            reply_ms: ms(replied.duration_since(t0)),
            overshoot_ms,
            after_stop,
            frame_step: paused_frame - last_frame,
            playing_quality: clock.quality,
        })
    })
}

/// The median and the worst of `v`, for the notes.
fn spread(v: &[f64]) -> String {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    format!(
        "median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        percentile(&s, 0.5),
        percentile(&s, 0.95),
        s.last().copied().unwrap_or(0.0)
    )
}

fn p95(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    percentile(&s, 0.95)
}

/// The lines of run `run`: one per pause, then its figures.
fn notes(probe: &mut Probe, run: usize, times: &[PauseTimes]) {
    for (i, t) in times.iter().enumerate() {
        probe.notes.push(format!(
            "run {} pause {}: stop {:.1} ms, picture final {:.1} ms ({}), silent by {:.1} ms, \
             reply {:.1} ms; playing at {:?}",
            run,
            i + 1,
            t.stop_ms,
            t.picture_ms,
            if t.after_stop == 0 {
                "playback's last frame stays".to_owned()
            } else {
                format!(
                    "paused frame rendered again, {:+} frames from playback's last",
                    t.frame_step
                )
            },
            t.silent_ms,
            t.reply_ms,
            t.playing_quality,
        ));
    }
    let column = |f: fn(&PauseTimes) -> f64| times.iter().map(f).collect::<Vec<_>>();
    probe.notes.push(format!(
        "run {}: {} pauses; engine stop {}; picture final {}; audio silent by {}; reply {}; \
         paused {} past the clock at the send; {} of them re-rendered the paused frame, {} \
         showed another frame than playback's last",
        run,
        times.len(),
        spread(&column(|t| t.stop_ms)),
        spread(&column(|t| t.picture_ms)),
        spread(&column(|t| t.silent_ms)),
        spread(&column(|t| t.reply_ms)),
        spread(&column(|t| t.overshoot_ms)),
        times.iter().filter(|t| t.after_stop > 0).count(),
        times.iter().filter(|t| t.frame_step != 0).count(),
    ));
}

/// Runs the pause probe.
pub fn run(args: &Args) -> Result<Probe, BenchError> {
    let setup = args.setup;
    let clip = clip(args);
    let dir = args.media_dir();
    let mut fake = cutweave_media::FakeBackend::new();
    let Some(files) = prepare_clips(&dir, std::slice::from_ref(&clip), setup, &mut fake)? else {
        return Err(BenchError::Other(
            "no ffmpeg: the clip cannot be made (`. scripts/ffmpeg/env.sh`)".into(),
        ));
    };
    let size = (clip.width, clip.height);
    let pauses = if setup.smoke { 4 } else { args.pauses };
    let mut probe = Probe::default();
    let mut all: Vec<PauseTimes> = Vec::new();
    let mut jitter = Vec::new();
    // Pauses land at moments spread over a second (a fixed sequence, so runs compare).
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    for run in 0..args.runs {
        let scratch = args.scratch(&format!("pause-{run}"));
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
        build_single(&rig, &files[0], size, clip.fps, clip.secs)?;
        rig.wait_for_device()?;
        rig.call(
            "view.set_preview_quality",
            json!({"playing": args.quality, "paused": "full"}),
        )?;
        rig.call("view.seek", json!({"t": 0}))?;
        super::drops::wait_stopped(&rig)?;
        jitter.push(host_jitter());
        let mut times = Vec::new();
        for _ in 0..pauses {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let settle = Duration::from_millis(500 + seed % 1000);
            let at = rig.handle.playback_state().map_or(0, |s| s.t.flicks());
            if at > i64::from(clip.secs.saturating_sub(4)) * super::rig::SEC {
                rig.call("view.seek", json!({"t": 0}))?;
                super::drops::wait_stopped(&rig)?;
            }
            times.push(one_pause(&rig, settle)?);
        }
        rig.shutdown();
        notes(&mut probe, run + 1, &times);
        all.extend(times);
    }
    let n = all.len().max(1);
    let column = |f: fn(&PauseTimes) -> f64| all.iter().map(f).collect::<Vec<_>>();
    for (id, values) in [
        ("pause_engine_stop_p95_ms", column(|t| t.stop_ms)),
        ("pause_picture_final_p95_ms", column(|t| t.picture_ms)),
        ("pause_audio_silent_p95_ms", column(|t| t.silent_ms)),
        ("pause_reply_p95_ms", column(|t| t.reply_ms)),
        ("pause_overshoot_p95_ms", column(|t| t.overshoot_ms)),
    ] {
        probe.metrics.push(Metric::new(id, p95(&values), "ms", n));
    }
    probe.metrics.push(Metric::new(
        "pause_engine_stop_median_ms",
        median(&column(|t| t.stop_ms)),
        "ms",
        n,
    ));
    probe.push_jitter("pause", &jitter);
    probe.notes.push(format!(
        "what plays: one {}x{} {} fps clip with sound, preview quality {} while playing (the \
         app's default is auto) and full when paused, {} output; {} run(s) of {pauses} pauses. \
         Not in these figures: the editor (key press to the command on the socket) and the page \
         presenting the frame",
        clip.width,
        clip.height,
        clip.fps,
        args.quality,
        if setup.device_audio {
            "the system's audio"
        } else {
            "the null audio"
        },
        args.runs,
    ));
    Ok(probe)
}
