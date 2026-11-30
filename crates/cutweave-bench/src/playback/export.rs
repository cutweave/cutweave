// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-bench export`: how fast a simple 1080p timeline exports to H.264, as a multiple of
//! its own length.
//!
//! **What is timed.** From just before `export.start` is sent to the job reporting that it
//! succeeded (`job.wait`), for a timeline of one 1080p30 clip with its sound exported through
//! the 1080p preset with `hw: "auto"`, the policy the export dialog uses: the first hardware
//! H.264 encoder that opens, else x264. The speed is `timeline seconds / wall seconds`, the
//! **median of the runs**. The file is written under the run's scratch folder and its size is
//! reported; nothing else is read back.
//!
//! **Which budget it is.** The §19 row is for a *hardware* encode. The job's closing message
//! names the encoder that actually ran, and the figure is reported under
//! `export_1080p_h264_realtime_x` only when that was a hardware encoder; a machine without one
//! (or an export that fell back to x264) reports `export_1080p_h264_sw_realtime_x`, which no
//! budget names, so a software number is never judged against the hardware row and the hardware
//! row is reported as not measured.

use std::time::{Duration, Instant};

use serde_json::json;

use super::rig::{Clip, ClipKind, Rig, build_single, prepare_clips};
use super::{Args, Probe, host_jitter, median};
use crate::BenchError;
use crate::result::Metric;

/// Names of H.264 encoders that run on dedicated hardware, as FFmpeg and the engine call them.
const HARDWARE: [&str; 6] = ["nvenc", "qsv", "amf", "videotoolbox", "mf", "vaapi"];

/// The encoder named in a job's closing message ("exported 900 frames (30.00 s) with
/// h264_nvenc ..."), if any.
#[must_use]
pub fn encoder_of(message: &str) -> Option<&str> {
    let rest = message.split_once(" with ")?.1;
    rest.split([' ', ',', '(']).next().filter(|e| !e.is_empty())
}

/// Whether an encoder name is a hardware one.
#[must_use]
pub fn is_hardware(encoder: &str) -> bool {
    HARDWARE.iter().any(|h| encoder.contains(h))
}

/// Runs the export probe.
// A probe is one sequence of set-up, runs and reporting; splitting it would only scatter that
// order.
#[allow(clippy::too_many_lines)]
pub fn run(args: &Args) -> Result<Probe, BenchError> {
    let setup = args.setup;
    let (secs, size) = if setup.smoke {
        (3, (320, 180))
    } else {
        (args.secs, (1920, 1080))
    };
    let clip = Clip {
        tag: "export",
        width: size.0,
        height: size.1,
        fps: 30,
        secs: secs + 2,
        gop: 60,
        hue: 0,
        kind: ClipKind::Pattern { tone: true },
    };
    let dir = args.media_dir();
    let mut fake = cutweave_media::FakeBackend::new();
    let Some(files) = prepare_clips(&dir, std::slice::from_ref(&clip), setup, &mut fake)? else {
        return Err(BenchError::Other(
            "no ffmpeg: the export source cannot be made (`. scripts/ffmpeg/env.sh`)".into(),
        ));
    };
    let mut probe = Probe::default();
    probe.expects.push("export_1080p_h264_realtime_x");
    let mut speeds = Vec::new();
    let mut hardware = Vec::new();
    let mut jitter = Vec::new();
    for run in 0..args.runs {
        let scratch = args.scratch(&format!("export-{run}"));
        let rig = Rig::start(
            &scratch,
            &[scratch.clone(), dir.clone()],
            size,
            setup,
            setup.smoke.then(|| fake.clone()),
        )?;
        if run == 0 {
            probe.notes.push(format!("machine: {}", rig.machine_note()));
        }
        build_single(&rig, &files[0], size, 30, secs)?;
        rig.wait_for_device()?;
        jitter.push(host_jitter());
        let out = scratch.join("export.mp4");
        let t0 = Instant::now();
        let started = match rig.call(
            "export.start",
            json!({"path": out.to_string_lossy(),
                   "preset": {"custom": {"width": size.0, "height": size.1}},
                   "hw": "auto"}),
        ) {
            Ok(started) => started,
            // The fake backend of a smoke run cannot encode: the probe has been exercised up to
            // here, and there is no figure to report.
            Err(e) if setup.smoke && e.to_string().contains("no `h264` encoder") => {
                probe.notes.push(
                    "smoke: the fake media backend has no encoder, nothing was exported".into(),
                );
                rig.shutdown();
                return Ok(probe);
            }
            Err(e) => return Err(e),
        };
        let info = loop {
            let info = rig.call(
                "job.wait",
                json!({"job_id": started["job_id"], "timeout_ms": 1000}),
            )?;
            let state = info["state"].as_str().unwrap_or("");
            if matches!(state, "succeeded" | "failed" | "cancelled") {
                break info;
            }
            if t0.elapsed() > Duration::from_mins(30) {
                return Err(BenchError::Other(
                    "the export did not finish in 30 minutes".into(),
                ));
            }
        };
        let wall = t0.elapsed().as_secs_f64();
        if info["state"] != "succeeded" {
            return Err(BenchError::Other(format!(
                "the export did not succeed: {info}"
            )));
        }
        let message = info["progress"]["message"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let encoder = encoder_of(&message).unwrap_or("unknown").to_owned();
        let bytes = std::fs::metadata(&out).map_or(0, |m| m.len());
        let speed = f64::from(secs) / wall;
        probe.notes.push(format!(
            "run {}: {secs} s of timeline in {wall:.2} s = {speed:.2}x realtime with {encoder} \
             ({} KB written): {message}",
            run + 1,
            bytes / 1024
        ));
        speeds.push(speed);
        hardware.push(is_hardware(&encoder));
        let _ = std::fs::remove_file(&out);
        rig.shutdown();
    }
    let n = speeds.len();
    let all_hw = hardware.iter().all(|h| *h);
    let id = if all_hw {
        "export_1080p_h264_realtime_x"
    } else {
        "export_1080p_h264_sw_realtime_x"
    };
    probe.metrics.push(Metric::new(id, median(&speeds), "x", n));
    probe.metrics.push(Metric::new(
        "export_1080p_h264_slowest_run_x",
        speeds.iter().copied().fold(f64::INFINITY, f64::min),
        "x",
        n,
    ));
    if !all_hw {
        probe.notes.push(
            "no hardware encoder ran in every run (none on this machine, or `auto` fell back to \
             x264): the figure is reported as export_1080p_h264_sw_realtime_x and the §19 \
             hardware row is not measured"
                .into(),
        );
    }
    probe.push_jitter("export", &jitter);
    Ok(probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encoder_is_read_from_the_closing_message() {
        assert_eq!(
            encoder_of("exported 900 frames (30.00 s) with h264_nvenc"),
            Some("h264_nvenc")
        );
        assert_eq!(
            encoder_of(
                "exported 90 frames (3.00 s) with libx264 (h264_nvenc failed during the export)"
            ),
            Some("libx264")
        );
        assert_eq!(encoder_of("exported 90 frames (3.00 s)"), None);
        assert!(
            is_hardware("h264_nvenc")
                && is_hardware("h264_qsv")
                && is_hardware("h264_videotoolbox")
        );
        assert!(!is_hardware("libx264"));
    }
}
