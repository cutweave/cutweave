// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.07 through the full engine (media from `FakeBackend`, the null audio output): a voice
//! effect set on a clip is rendered by a job of the `analysis` kind labelled `voicefx` into the
//! cache folder, the clips waiting for it are announced (`audio.voice_effects`) until it is
//! there, the file holds the shifted tone (frequency measured here, by an FFT written in this
//! file), an unchanged effect is never rendered twice and a changed one renders again beside the
//! first.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]

mod engine_support;
mod full_support;

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cutweave_api::Credential;
use cutweave_engine::{AudioMode, Connection, Engine, EngineMode};
use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia, FakeVideo};
use cutweave_model::{Duration, FrameRate, SampleRate};
use engine_support::TempDir;
use full_support::{Spy, call, drain, engine_config, eventually, full_config};
use serde_json::{Value, json};

/// A stereo tone, 440 Hz left and 880 Hz right.
fn tone_clip(dir: &Path) -> (FakeBackend, PathBuf) {
    let path = dir.join("tone.mp4");
    std::fs::write(&path, "fake media tone").unwrap();
    let d = Duration::from_secs(3).unwrap();
    let mut audio = FakeAudio::tone(SampleRate::HZ_48_000, 2, d);
    audio.amplitude = 0.4;
    let media = FakeMedia {
        video: Some(FakeVideo::lasting(320, 180, FrameRate::FPS_30, d)),
        audio: Some(audio),
    };
    (FakeBackend::new().with_media(&path, media), path)
}

/// The strongest frequency of `mono` at 48 kHz: a Hann-windowed radix-2 FFT of the first
/// `2^k` samples, its peak refined by a parabola through the log magnitudes.
fn peak_hz(mono: &[f32]) -> f64 {
    let n = 1usize << (usize::BITS - 1 - mono.len().leading_zeros());
    let mut re: Vec<f64> = (0..n)
        .map(|i| f64::from(mono[i]) * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()))
        .collect();
    let mut im = vec![0.0; n];
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -TAU / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (angle * k as f64).sin_cos();
                let (lo, hi) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[hi] * c - im[hi] * s, re[hi] * s + im[hi] * c);
                (re[hi], im[hi]) = (re[lo] - tr, im[lo] - ti);
                (re[lo], im[lo]) = (re[lo] + tr, im[lo] + ti);
            }
        }
        len <<= 1;
    }
    let mag: Vec<f64> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
    let peak = (1..n / 2 - 1)
        .max_by(|&a, &b| mag[a].total_cmp(&mag[b]))
        .unwrap();
    let (a, b, c) = (mag[peak - 1].ln(), mag[peak].ln(), mag[peak + 1].ln());
    (peak as f64 + 0.5 * (a - c) / (a - 2.0 * b + c)) * 48_000.0 / n as f64
}

/// The `.wav` files of the voice-effect cache under `root`.
fn renders(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "wav")
                && p.parent().is_some_and(|d| d.ends_with("voicefx"))
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out.sort();
    out
}

/// The left channel of a stereo float WAV the cache wrote, from `from` to `to` seconds.
fn left_of(path: &Path, from: f64, to: f64) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let samples: Vec<f32> = bytes[44..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|f| f[0])
        .skip((from * 48_000.0) as usize)
        .take(((to - from) * 48_000.0) as usize)
        .collect()
}

fn voicefx_jobs(conn: &Connection) -> Vec<Value> {
    call(conn, "job.list", json!({})).unwrap()["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| j["kind"] == "analysis" && j["label"] == "voicefx")
        .cloned()
        .collect()
}

fn finished(conn: &Connection, n: usize) {
    eventually("the voicefx jobs to finish", || {
        let jobs = voicefx_jobs(conn);
        (jobs.len() == n && jobs.iter().all(|j| j["state"] == "succeeded")).then_some(())
    });
}

#[test]
fn an_effect_is_rendered_by_a_job_announced_while_pending_and_cached() {
    let t = TempDir::new("voicefx");
    let (fake, clip) = tone_clip(t.path());
    let config = full_config(t.path(), AudioMode::FromEngine).with_media(Arc::new(fake));
    let (spy, _handle, early) = Spy::new(config);
    let engine =
        Engine::start(engine_config(t.path(), EngineMode::Headless, Box::new(spy))).unwrap();
    let conn: Connection = engine
        .handle()
        .connect(&Credential::Agent("cli".into()))
        .unwrap();
    let project = call(&conn, "project.new", json!({ "name": "Voice" })).unwrap();
    let imported = call(
        &conn,
        "media.import",
        json!({ "paths": [clip.to_string_lossy()] }),
    )
    .unwrap();
    let inserted = call(
        &conn,
        "timeline.insert",
        json!({
            "sequence": project["sequence"], "track": project["video_track"],
            "media": imported["media_ids"][0], "at": 0, "duration": "2s",
        }),
    )
    .unwrap();
    let sound = inserted["clips"][1].clone();
    assert!(
        voicefx_jobs(&conn).is_empty(),
        "nothing renders without an effect"
    );

    let set = |semitones: i32| {
        call(
            &conn,
            "audio.set_voice_effect",
            json!({"item": sound, "effect": "pitch",
                   "params": {"semitones": semitones, "preserve_formants": false}}),
        )
        .unwrap();
    };
    // An octave up.
    set(12);
    finished(&conn, 1);
    let files = renders(t.path());
    assert_eq!(files.len(), 1, "{files:?}");
    let hz = peak_hz(&left_of(&files[0], 0.3, 1.7));
    eprintln!("the cached render of a 440 Hz tone, +12 st: {hz:.2} Hz");
    assert!((hz - 880.0).abs() <= 4.0, "{hz} Hz");
    // As long as the clip's source range: two seconds of stereo frames.
    let bytes = std::fs::metadata(&files[0]).unwrap().len();
    assert_eq!((bytes - 44) / 8, 2 * 48_000);

    // Announced while waiting, and cleared once it is there.
    let events: Vec<Value> = {
        let mut rx = early.lock().unwrap();
        drain(rx.as_mut().unwrap())
            .iter()
            .filter(|e| e.name() == "audio.voice_effects")
            .map(cutweave_engine::EngineEvent::payload)
            .collect()
    };
    assert_eq!(
        events.first().map(|e| e["pending"].clone()),
        Some(json!([sound])),
        "{events:?}"
    );
    assert_eq!(
        events.last().map(|e| e["pending"].clone()),
        Some(json!([])),
        "{events:?}"
    );

    // Taking the effect off and putting the same back renders nothing again.
    call(
        &conn,
        "audio.set_voice_effect",
        json!({"item": sound, "effect": "none"}),
    )
    .unwrap();
    set(12);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        voicefx_jobs(&conn).len(),
        1,
        "an unchanged effect hits the cache"
    );

    // Other parameters make another render and leave the first in place.
    set(7);
    finished(&conn, 2);
    assert_eq!(renders(t.path()).len(), 2);
    drop(conn);
    engine.shutdown();
}
