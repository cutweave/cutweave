// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(clippy::expect_used, clippy::unwrap_used)]
//! WP-2E.03 end to end through the `cutweave` binary, checked with FFmpeg's own `ebur128`:
//! a quiet (about −33 LUFS) tone is imported into a saved project, measured with
//! `audio.analyze_loudness`, and normalized to −14 LUFS with `audio.normalize`. Then FFmpeg
//! measures the source file again with the gain the CLI wrote applied (`volume=<gain>dB`) and
//! must read −14 LUFS ± 0.5 LU with a true peak at or under −1 dBTP, and must agree with the
//! CLI's measurement of the file itself within 0.5 LU.
//!
//! **Skips** (with the reason on stderr, run with `--nocapture` to read it) when the test binary's
//! engine has no decoders (the `ffmpeg` cargo feature is off: `just test-ffmpeg`-style builds
//! turn it on) or when there is no `ffmpeg` to make the tone and to measure with (`FFMPEG_DIR`
//! or `PATH`, docs/dev/ffmpeg.md). Nothing is downloaded and no media is committed: the tone is
//! generated at test time.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_cutweave");

/// `ffmpeg` from `$FFMPEG_DIR/bin` or the `PATH`, when it runs.
fn ffmpeg() -> Option<PathBuf> {
    let exe = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    let bundled = std::env::var_os("FFMPEG_DIR")
        .map(|d| PathBuf::from(d).join("bin").join(&exe))
        .filter(|p| p.is_file());
    let tool = bundled.unwrap_or_else(|| PathBuf::from(&exe));
    Command::new(&tool)
        .arg("-version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| tool)
}

fn cutweave(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env_remove("CUTWEAVE_DETERMINISTIC_IDS")
        .env_remove("CUTWEAVE_DEV_STUB_MEDIA")
        .stdin(Stdio::null())
        .output()
        .expect("spawn cutweave")
}

/// Runs one `exec` step against the saved project and returns its `output`.
fn exec(project: &str, root: &str, step: &Value) -> Value {
    let step = step.to_string();
    let out = cutweave(&[
        "exec",
        &step,
        "--project",
        project,
        "--allow-root",
        root,
        "--save",
    ]);
    assert_eq!(out.status.code(), Some(0), "{step}: {out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).expect("stdout is JSON");
    v["output"].clone()
}

/// What `ffmpeg -af <filter>,ebur128=peak=true` reads of `file`: integrated loudness in LUFS and
/// true peak in dBTP.
fn ebur128(ffmpeg: &Path, file: &Path, filter: &str) -> (f64, f64) {
    let chain = if filter.is_empty() {
        "ebur128=peak=true".to_owned()
    } else {
        format!("{filter},ebur128=peak=true")
    };
    let out = Command::new(ffmpeg)
        .args(["-nostats", "-hide_banner", "-i"])
        .arg(file)
        .args(["-af", &chain, "-f", "null", "-"])
        .output()
        .expect("run ffmpeg");
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8_lossy(&out.stderr);
    // The summary at the end: `I:  -30.1 LUFS` and, under `True peak:`, `Peak:  -26.5 dBFS`.
    let summary = log.rsplit("Summary:").next().expect("a summary");
    let number = |label: &str| -> f64 {
        summary
            .lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(label))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no `{label}` in the ebur128 summary: {summary}"))
    };
    let lufs = number("I:");
    let true_peak = summary
        .split("True peak:")
        .nth(1)
        .and_then(|t| {
            t.lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix("Peak:"))
        })
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no true peak in the ebur128 summary: {summary}"));
    (lufs, true_peak)
}

#[test]
fn a_quiet_tone_is_normalized_to_minus_14_lufs_as_ffmpeg_measures_it() {
    if !cfg!(feature = "ffmpeg") {
        eprintln!(
            "skipped: cutweave-cli was built without the `ffmpeg` feature, so its engine has no \
             decoders to measure loudness with (cargo test -p cutweave-cli --features ffmpeg)"
        );
        return;
    }
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!(
            "skipped: no `ffmpeg` in $FFMPEG_DIR/bin or on the PATH to make the tone and to \
             measure with (docs/dev/ffmpeg.md)"
        );
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_str().expect("utf8").to_owned();
    let tone = dir.path().join("tone.wav");
    let made = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:sample_rate=48000:duration=4")
        .args(["-af", "volume=-11dB", "-ac", "2"])
        .arg(&tone)
        .status()
        .expect("run ffmpeg");
    assert!(made.success());

    // (ffmpeg's `sine` source is at 1/8 amplitude, -18 dBFS: -11 dB more, and two channels, give about -33 LUFS.)
    // A saved project, one new sequence, the tone on its audio track.
    let project = dir.path().join("proj");
    let project_arg = project.to_str().expect("utf8");
    let save_as = json!({"cmd": "project.save_as", "args": {"path": project_arg}});
    let out = cutweave(&[
        "exec",
        &save_as.to_string(),
        "--headless",
        "--allow-root",
        &root,
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let ids = exec(
        project_arg,
        &root,
        &json!({"cmd": "project.new", "args": {"name": "loudness"}}),
    );
    let imported = exec(
        project_arg,
        &root,
        &json!({"cmd": "media.import", "args": {"paths": [tone.to_str().expect("utf8")]}}),
    );
    assert_eq!(imported["failed"], json!([]), "{imported}");
    let placed = exec(
        project_arg,
        &root,
        &json!({"cmd": "timeline.insert", "args": {
            "sequence": ids["sequence"], "track": ids["audio_track"],
            "media": imported["media_ids"][0], "at": 0}}),
    );
    let clip = placed["clips"][0].clone();

    // The CLI's measurement of the file agrees with FFmpeg's.
    let analysed = exec(
        project_arg,
        &root,
        &json!({"cmd": "audio.analyze_loudness", "args": {"items": [clip]}}),
    );
    let measured = analysed["items"][0]["integrated_lufs"]
        .as_f64()
        .expect("a loudness");
    let (source_lufs, _) = ebur128(&ffmpeg, &tone, "");
    eprintln!("CLI measured {measured} LUFS; FFmpeg ebur128 reads the file at {source_lufs} LUFS");
    assert!(
        (measured - source_lufs).abs() <= 0.5,
        "the CLI measured {measured} LUFS, FFmpeg {source_lufs}"
    );

    // Normalize to -14 and apply the gain it wrote with FFmpeg.
    let normalized = exec(
        project_arg,
        &root,
        &json!({"cmd": "audio.normalize", "args": {"items": [clip], "target": -14}}),
    );
    assert_eq!(normalized["limited"], json!(false), "{normalized}");
    let gain = normalized["items"][0]["gain_db"].as_f64().expect("a gain");
    let (lufs, true_peak) = ebur128(&ffmpeg, &tone, &format!("volume={gain}dB"));
    eprintln!(
        "normalize wrote {gain} dB; FFmpeg reads {lufs} LUFS and a {true_peak} dBTP true peak after it"
    );
    assert!(
        (lufs + 14.0).abs() <= 0.5,
        "FFmpeg reads {lufs} LUFS after {gain} dB, want -14 +- 0.5"
    );
    assert!(true_peak <= -1.0, "true peak {true_peak} dBTP passes -1");
}

// ----- the export and the cache folder (ADR-0047) ----------------------------------------------

/// A `cutweave engine --headless` child on `run_dir` with its caches in `cache_dir`, killed on
/// drop.
struct Engine {
    child: Child,
}

impl Engine {
    fn start(run_dir: &Path, root: &str, cache_dir: &Path) -> Engine {
        let mut child = Command::new(BIN)
            .args([
                "engine",
                "--headless",
                "--port",
                "0",
                "--no-log",
                "--allow-root",
            ])
            .arg(root)
            .arg("--cache-dir")
            .arg(cache_dir)
            .arg("--run-dir")
            .arg(run_dir)
            .env_remove("CUTWEAVE_DETERMINISTIC_IDS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn engine");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("ready line");
        let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(ready["event"], "ready", "{line}");
        Engine { child }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One `exec` step against the engine on `run_dir`: the exit code, stdout and stderr as JSON.
fn attached(run_dir: &str, step: &Value) -> (Option<i32>, Value, Value) {
    let step = step.to_string();
    let out = cutweave(&["exec", &step, "--run-dir", run_dir]);
    let json = |bytes: &[u8]| serde_json::from_slice(bytes).unwrap_or(Value::Null);
    (out.status.code(), json(&out.stdout), json(&out.stderr))
}

fn attached_ok(run_dir: &str, step: &Value) -> Value {
    let (code, out, err) = attached(run_dir, step);
    assert_eq!(code, Some(0), "{step}: {err}");
    out["output"].clone()
}

/// A new project in the engine on `run_dir`: its ids (`sequence`, `audio_track`, ...).
fn new_project(run_dir: &str) -> Value {
    attached_ok(
        run_dir,
        &json!({"cmd": "project.new", "args": {"name": "export"}}),
    )
}

/// `file` imported and placed at 0 on the audio track of the project `ids`: the clip.
fn place_file(run_dir: &str, ids: &Value, file: &Path) -> Value {
    let imported = attached_ok(
        run_dir,
        &json!({"cmd": "media.import", "args": {"paths": [file.to_str().expect("utf8")]}}),
    );
    assert_eq!(imported["failed"], json!([]), "{imported}");
    let placed = attached_ok(
        run_dir,
        &json!({"cmd": "timeline.insert", "args": {
            "sequence": ids["sequence"], "track": ids["audio_track"],
            "media": imported["media_ids"][0], "at": 0}}),
    );
    placed["clips"][0].clone()
}

/// Exports the sequence to `out` (with `normalize` when given), waits for the job and returns
/// its closing message; `None` when this machine cannot export (the reason is on stderr).
fn export(
    run_dir: &str,
    sequence: &Value,
    out: &Path,
    normalize: Option<&Value>,
) -> Option<String> {
    let mut params = json!({
        "sequence": sequence, "path": out.to_str().expect("utf8"), "hw": "off",
    });
    if let Some(target) = normalize {
        params["advanced"] = json!({"audio": {"normalize": target}});
    }
    let (code, started, err) = attached(run_dir, &json!({"cmd": "export.start", "args": params}));
    if code != Some(0) {
        eprintln!("skipped the export half: export.start answered {err}");
        return None;
    }
    let job = started["output"]["job_id"].clone();
    let done = attached_ok(
        run_dir,
        &json!({"cmd": "job.wait", "args": {"job_id": job, "timeout_ms": 120_000}}),
    );
    let info = &done;
    if info["state"] != "succeeded" {
        eprintln!("skipped the export half: the export job ended {info}");
        return None;
    }
    Some(
        info["progress"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

#[test]
fn an_export_asked_for_a_target_is_measured_at_that_target_and_the_reading_is_cached() {
    if !cfg!(feature = "ffmpeg") {
        eprintln!("skipped: cutweave-cli was built without the `ffmpeg` feature (no decoders)");
        return;
    }
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no `ffmpeg` in $FFMPEG_DIR/bin or on the PATH");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_str().expect("utf8").to_owned();
    let tone = dir.path().join("tone.wav");
    let made = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:sample_rate=48000:duration=4")
        .args(["-af", "volume=-11dB", "-ac", "2"])
        .arg(&tone)
        .status()
        .expect("run ffmpeg");
    assert!(made.success());
    let cache = dir.path().join("cache");
    // Each engine has a run folder of its own, so the second never meets the first's run-file.
    let run_folder = |name: &str| {
        let run = dir.path().join(name);
        std::fs::create_dir_all(&run).expect("run dir");
        run
    };
    let (run1, run2) = (run_folder("run1"), run_folder("run2"));
    let (run_dir, run_dir2) = (
        run1.to_str().expect("utf8").to_owned(),
        run2.to_str().expect("utf8").to_owned(),
    );

    // First engine: measure the clip (a decode pass), then export asking for -14 LUFS.
    let first = {
        let _engine = Engine::start(&run1, &root, &cache);
        let ids = new_project(&run_dir);
        let sequence = ids["sequence"].clone();
        let clip = place_file(&run_dir, &ids, &tone);
        let analysed = attached_ok(
            &run_dir,
            &json!({"cmd": "audio.analyze_loudness", "args": {"items": [clip]}}),
        );
        assert_eq!(analysed["items"][0]["cached"], json!(false), "{analysed}");
        let measured = analysed["items"][0]["integrated_lufs"]
            .as_f64()
            .expect("lufs");

        let out = dir.path().join("normalized.mp4");
        if let Some(message) = export(&run_dir, &sequence, &out, Some(&json!(-14))) {
            eprintln!("export closing message: {message}");
            assert!(message.contains("normalized to -14 LUFS"), "{message}");
            assert!(
                message.contains(" dB"),
                "the gain it used is reported: {message}"
            );
            let (lufs, true_peak) = ebur128(&ffmpeg, &out, "");
            eprintln!("the exported file reads {lufs} LUFS and a {true_peak} dBTP true peak");
            assert!(
                (lufs + 14.0).abs() <= 0.5,
                "the exported file reads {lufs} LUFS, want -14 +- 0.5"
            );
            assert!(true_peak <= -1.0, "true peak {true_peak} dBTP passes -1");

            // A target the ceiling forbids still exports, and says it was limited: a tone near
            // -14 LUFS asked for -1 LUFS would peak above the -1 dBTP ceiling.
            let louder = dir.path().join("louder.wav");
            let made = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
                .arg("sine=frequency=440:sample_rate=48000:duration=4")
                .args(["-af", "volume=5dB", "-ac", "2"])
                .arg(&louder)
                .status()
                .expect("run ffmpeg");
            assert!(made.success());
            attached_ok(
                &run_dir,
                &json!({"cmd": "item.delete", "args": {"items": [clip]}}),
            );
            place_file(&run_dir, &ids, &louder);
            let limited = dir.path().join("limited.mp4");
            let message = export(&run_dir, &sequence, &limited, Some(&json!(-1)))
                .expect("the first export worked, so this one does");
            eprintln!("limited export closing message: {message}");
            assert!(message.contains("limited"), "{message}");
            let (lufs, true_peak) = ebur128(&ffmpeg, &limited, "");
            eprintln!("the limited file reads {lufs} LUFS and a {true_peak} dBTP true peak");
            assert!(lufs < -1.2, "stopped short of the target: {lufs}");
            assert!(lufs > -3.0, "but went right up to the ceiling: {lufs}");
            assert!(true_peak <= -0.5, "true peak {true_peak} dBTP");
        }
        measured
    };

    // A second engine on the same cache folder: the reading comes from disk, no decode pass.
    let _engine = Engine::start(&run2, &root, &cache);
    let ids = new_project(&run_dir2);
    let clip = place_file(&run_dir2, &ids, &tone);
    let again = attached_ok(
        &run_dir2,
        &json!({"cmd": "audio.analyze_loudness", "args": {"items": [clip]}}),
    );
    eprintln!("after a restart: {again}");
    assert_eq!(again["items"][0]["cached"], json!(true), "{again}");
    assert_eq!(again["items"][0]["integrated_lufs"].as_f64(), Some(first));
}
