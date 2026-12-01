// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.03 through the full engine (media from `FakeBackend`, the null audio output):
//!
//! - `audio.analyze_loudness` measures a clip to a loudness computed here from the BS.1770 filter
//!   coefficients, not from the engine's own meter; a repeat is answered from the cache at once
//!   with identical numbers.
//! - `audio.normalize` takes a quiet (about −30 LUFS) tone to −14 LUFS ± 0.5 LU, measured on the
//!   mixed timeline afterwards (a different route than the analysis: the mixer with the clip's
//!   new gain), with the true peak under −1 dBTP; one undo puts everything back.
//! - A target the true-peak ceiling forbids is held back and reported `limited`.
//! - `master_gain` moves the whole mix to the target through the sequence's master gain.
//! - After such a normalize `audio.get_levels` reads the target (it mixes as an export does)
//!   while `audio.analyze_loudness` still reads the mix before the master gain (issue #348).
//! - Loudness analysis is a job of the `analysis` kind, labelled `loudness`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod engine_support;
mod full_support;

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cutweave_api::Credential;
use cutweave_engine::{AudioMode, Connection, Engine, EngineMode};
use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia, FakeVideo};
use cutweave_model::{Duration, FrameRate, SampleRate};
use engine_support::TempDir;
use full_support::{Spy, call, engine_config, full_config};
use serde_json::{Value, json};

/// Amplitude of the fixture: a stereo tone (440 Hz left, 880 Hz right) near −30 LUFS.
const AMPLITUDE: f32 = 0.03;

fn tone_clip(dir: &Path, amplitude: f32) -> (FakeBackend, PathBuf) {
    let path = dir.join("tone.mp4");
    std::fs::write(&path, "fake media tone").unwrap();
    let d = Duration::from_secs(3).unwrap();
    let mut audio = FakeAudio::tone(SampleRate::HZ_48_000, 2, d);
    audio.amplitude = amplitude;
    let media = FakeMedia {
        video: Some(FakeVideo::lasting(320, 180, FrameRate::FPS_30, d)),
        audio: Some(audio),
    };
    (FakeBackend::new().with_media(&path, media), path)
}

/// The gain of the BS.1770 K-weighting filter at `hz` (the standard's 48 kHz coefficients: the
/// high-shelf pre-filter, then the RLB high-pass), as a linear amplitude.
fn k_weight(hz: f64) -> f64 {
    let w = 2.0 * PI * hz / 48_000.0;
    let magnitude = |b: [f64; 3], a: [f64; 3]| {
        let at = |c: [f64; 3]| {
            let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
            let im = -(c[1] * w.sin() + c[2] * (2.0 * w).sin());
            re.hypot(im)
        };
        at(b) / at(a)
    };
    magnitude(
        [
            1.535_124_859_586_97,
            -2.691_696_189_406_38,
            1.198_392_810_852_85,
        ],
        [1.0, -1.690_659_293_182_41, 0.732_480_774_215_85],
    ) * magnitude(
        [1.0, -2.0, 1.0],
        [1.0, -1.990_047_454_833_98, 0.990_072_250_366_21],
    )
}

/// The integrated loudness of the fixture from the standard's formula: `-0.691 + 10 log10(sum of
/// G_c^2 * ms_c)`, with `ms_c = A^2 / 2` for a sine.
fn expected_lufs(amplitude: f64) -> f64 {
    let ms = amplitude * amplitude / 2.0;
    let sum = ms * k_weight(440.0).powi(2) + ms * k_weight(880.0).powi(2);
    -0.691 + 10.0 * sum.log10()
}

fn agent(engine: &Engine) -> Connection {
    engine
        .handle()
        .connect(&Credential::Agent("cli".into()))
        .unwrap()
}

/// Starts the engine, imports the fixture and inserts 2 s of it with its sound linked. Returns
/// the engine, a connection, the project output, the picture clip and its linked sound.
fn start(t: &TempDir, amplitude: f32) -> (Engine, Connection, Value, Value, Value) {
    let (fake, clip) = tone_clip(t.path(), amplitude);
    let config = full_config(t.path(), AudioMode::FromEngine).with_media(Arc::new(fake));
    let (spy, _handle, _early) = Spy::new(config);
    let engine =
        Engine::start(engine_config(t.path(), EngineMode::Headless, Box::new(spy))).unwrap();
    let conn = agent(&engine);
    let project = call(&conn, "project.new", json!({ "name": "Loudness" })).unwrap();
    let imported = call(
        &conn,
        "media.import",
        json!({ "paths": [clip.to_string_lossy()] }),
    )
    .unwrap();
    assert_eq!(imported["failed"], json!([]), "{imported}");
    let inserted = call(
        &conn,
        "timeline.insert",
        json!({
            "sequence": project["sequence"], "track": project["video_track"],
            "media": imported["media_ids"][0], "at": 0, "duration": "2s",
        }),
    )
    .unwrap();
    let video = inserted["clips"][0].clone();
    let sound = inserted["clips"][1].clone();
    (engine, conn, project, video, sound)
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

/// The master of the mixed timeline as an export would hear it, without the limiter.
fn mixed(conn: &Connection) -> Value {
    call(conn, "audio.get_levels", json!({ "limiter": false })).unwrap()["master"].clone()
}

#[test]
fn analysis_measures_the_known_loudness_and_is_cached() {
    let t = TempDir::new("loudness-analyze");
    let (engine, conn, _, video, sound) = start(&t, AMPLITUDE);
    let want = expected_lufs(f64::from(AMPLITUDE));
    assert!(
        (want + 30.0).abs() < 1.0,
        "the fixture is near -30 LUFS: {want}"
    );

    // Asked by the picture clip, measured by its linked sound.
    let first = call(&conn, "audio.analyze_loudness", json!({ "item": video })).unwrap();
    let clip = &first["items"][0];
    assert_eq!(clip["item"], sound, "{first}");
    assert_eq!(clip["cached"], json!(false));
    let lufs = num(&clip["integrated_lufs"]);
    assert!(
        (lufs - want).abs() < 0.1,
        "measured {lufs} LUFS, the standard's formula gives {want}"
    );
    // A sine's true peak is its amplitude (the louder channel).
    let peak = num(&clip["true_peak_dbtp"]);
    let want_peak = 20.0 * f64::from(AMPLITUDE).log10();
    assert!(
        (peak - want_peak).abs() < 0.2,
        "peak {peak}, want {want_peak}"
    );

    // The repeat is answered from the cache, identical and fast.
    let started = Instant::now();
    let again = call(&conn, "audio.analyze_loudness", json!({ "item": sound })).unwrap();
    let took = started.elapsed();
    assert_eq!(again["items"][0]["cached"], json!(true), "{again}");
    assert_eq!(
        again["items"][0]["integrated_lufs"],
        clip["integrated_lufs"]
    );
    assert_eq!(again["items"][0]["true_peak_dbtp"], clip["true_peak_dbtp"]);
    assert!(took.as_millis() < 50, "a cached analysis took {took:?}");

    // The mix over the whole range reads the same tone before the master bus.
    let mix = call(&conn, "audio.analyze_loudness", json!({})).unwrap();
    assert!(
        (num(&mix["mix"]["integrated_lufs"]) - want).abs() < 0.1,
        "{mix}"
    );

    // It ran as a job of the analysis kind, labelled `loudness`.
    let jobs = call(&conn, "job.list", json!({})).unwrap();
    assert!(
        jobs["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["kind"] == "analysis" && j["label"] == "loudness"),
        "{jobs}"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn a_quiet_clip_is_normalized_to_the_target_and_undo_restores_it() {
    let t = TempDir::new("loudness-normalize");
    let (engine, conn, _, video, sound) = start(&t, AMPLITUDE);
    let before = mixed(&conn);
    let before_lufs = num(&before["integrated_lufs"]);
    assert!((before_lufs - expected_lufs(f64::from(AMPLITUDE))).abs() < 0.1);

    let out = call(
        &conn,
        "audio.normalize",
        json!({ "item": video, "target": -14 }),
    )
    .unwrap();
    let clip = &out["items"][0];
    assert_eq!(clip["item"], sound, "{out}");
    assert_eq!(clip["limited"], json!(false), "{out}");
    assert_eq!(out["limited"], json!(false));
    let gain = num(&clip["gain_db"]);
    assert!(
        (gain - (-14.0 - before_lufs)).abs() < 0.01,
        "gain {gain} dB from {before_lufs} LUFS"
    );

    // Measured again on the mixed timeline, which now applies the clip's gain: -14 LUFS.
    let after = mixed(&conn);
    let after_lufs = num(&after["integrated_lufs"]);
    assert!(
        (after_lufs + 14.0).abs() <= 0.5,
        "after normalizing the mix reads {after_lufs} LUFS, want -14 +- 0.5"
    );
    assert!(num(&after["true_peak_dbtp"]) <= -1.0, "{after}");

    // Normalizing again changes nothing: the measurement is of the clip at unity.
    let twice = call(
        &conn,
        "audio.normalize",
        json!({ "item": sound, "preset": "social" }),
    )
    .unwrap();
    assert!(
        (num(&twice["items"][0]["gain_db"]) - gain).abs() < 1e-9,
        "{twice}"
    );

    // The repeat wrote nothing new, so one undo undoes the whole normalize.
    call(&conn, "edit.undo", json!({})).unwrap();
    let undone = mixed(&conn);
    assert!(
        (num(&undone["integrated_lufs"]) - before_lufs).abs() < 0.01,
        "{undone}"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn the_true_peak_ceiling_holds_a_loud_target_back() {
    let t = TempDir::new("loudness-limited");
    // A tone near -11 LUFS: its true peak is about half a dB above its loudness, so -1 LUFS asks
    // for a gain that would put the peak at about -0.5 dBTP, and the -1 dBTP ceiling holds the
    // gain back first.
    let (engine, conn, _, _, sound) = start(&t, 0.3);
    let out = call(
        &conn,
        "audio.normalize",
        json!({ "item": sound, "target": -1, "ceiling": -1 }),
    )
    .unwrap();
    assert_eq!(out["limited"], json!(true), "{out}");
    assert_eq!(out["items"][0]["limited"], json!(true));
    let after = mixed(&conn);
    let peak = num(&after["true_peak_dbtp"]);
    assert!(peak <= -1.0, "true peak {peak} passes the -1 dBTP ceiling");
    assert!(
        peak > -1.1,
        "the gain goes right up to the ceiling, not short of it: {peak}"
    );
    assert!(
        num(&after["integrated_lufs"]) < -1.0 - 0.2,
        "the loudness stops short of the target: {after}"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn master_gain_moves_the_whole_mix_to_the_target() {
    let t = TempDir::new("loudness-master");
    let (engine, conn, _, _, _) = start(&t, AMPLITUDE);
    let out = call(
        &conn,
        "audio.normalize",
        json!({ "mode": "master_gain", "preset": "broadcast" }),
    )
    .unwrap();
    assert_eq!(out["mode"], json!("master_gain"));
    assert_eq!(out["target_lufs"], json!(-23.0));
    let master = &out["master"];
    assert_eq!(master["limited"], json!(false), "{out}");
    // The sequence's master gain now holds it, and an export-style measurement agrees.
    let levels = call(&conn, "audio.get_levels", json!({})).unwrap();
    let lufs = num(&levels["master"]["integrated_lufs"]);
    assert!(
        (lufs + 23.0).abs() <= 0.5,
        "the mix reads {lufs} LUFS, want -23 +- 0.5"
    );
    let set = call(
        &conn,
        "audio.set_master",
        json!({ "gain": num(&master["gain_db"]) }),
    )
    .unwrap();
    assert_eq!(set["changed"], json!(false), "already written: {set}");
    drop(conn);
    engine.shutdown();
}

/// Issue #348: after a `master_gain` normalize the two loudness queries read different numbers,
/// on purpose. `audio.get_levels` mixes as an export would, with the master gain, so it reports
/// the target: it is the query that verifies a normalize. `audio.analyze_loudness` measures the
/// mix before the master gain, so it still reads what the tracks hold, and the two differ by
/// exactly the master gain that was written. An agent that checks the normalize with
/// `analyze_loudness` would conclude it did nothing and normalize again.
#[test]
fn after_a_master_normalize_get_levels_reports_the_target_and_analysis_reads_before_it() {
    let t = TempDir::new("loudness-master-queries");
    let (engine, conn, _, _, _) = start(&t, AMPLITUDE);
    let before = num(
        &call(&conn, "audio.analyze_loudness", json!({})).unwrap()["mix"]["integrated_lufs"],
    );

    let out = call(
        &conn,
        "audio.normalize",
        json!({ "mode": "master_gain", "target": -14 }),
    )
    .unwrap();
    assert_eq!(out["master"]["limited"], json!(false), "{out}");
    let gain = num(&out["master"]["gain_db"]);

    // The export-side reading: the target.
    let levels = call(&conn, "audio.get_levels", json!({})).unwrap();
    let as_exported = num(&levels["master"]["integrated_lufs"]);
    assert!(
        (as_exported + 14.0).abs() <= 0.5,
        "audio.get_levels reads {as_exported} LUFS after the normalize, want -14 +- 0.5"
    );

    // The analysis side: unchanged, because the master gain is not in it.
    let again =
        num(&call(&conn, "audio.analyze_loudness", json!({})).unwrap()["mix"]["integrated_lufs"]);
    assert!(
        (again - before).abs() < 0.01,
        "audio.analyze_loudness moved from {before} to {again} LUFS: it must read before the \
         master gain"
    );
    assert!(
        (as_exported - (again + gain)).abs() <= 0.5,
        "the two readings must differ by the master gain of {gain} dB: {again} and {as_exported}"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn a_core_engine_cannot_measure_loudness() {
    let t = TempDir::new("loudness-core");
    let mut config = cutweave_engine::EngineConfig::new(EngineMode::Oneshot);
    config.allowed_roots = vec![t.path().to_path_buf()];
    let engine = Engine::start(config).unwrap();
    let conn = agent(&engine);
    call(&conn, "project.new", json!({ "name": "Core" })).unwrap();
    // An empty sequence has nothing to measure.
    let e = call(&conn, "audio.analyze_loudness", json!({})).unwrap_err();
    assert_eq!(e.code(), "invalid", "{e}");
    drop(conn);
    engine.shutdown();
}
