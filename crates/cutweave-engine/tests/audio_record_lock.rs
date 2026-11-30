// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.04, issue #296: the transport is locked while a voiceover is recorded.
//!
//! A take is anchored to the audio clock once and then written against what the person hears,
//! so a pause, a seek, a shuttle or a rate change in the middle would leave the clip describing
//! a timeline that never ran that way. The engine refuses those commands with
//! `conflict{reason: "recording"}` and a message that says what to do, and every way a take can
//! end puts the transport back: a stop, a cancel, and a project that closes under it. A lock
//! that outlived a failed take would strand the person with a dead transport, so each release
//! is checked here as well as in the recorder's own tests.
//!
//! The input is the engine's silent one (`AudioConfig::Null`), so no microphone is involved.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod engine_support;
mod full_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cutweave_api::Credential;
use cutweave_commands::{CmdError, ConflictReason};
use cutweave_engine::{AudioMode, Connection, Engine, EngineMode, FullSubsystems};
use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia, FakeVideo};
use cutweave_model::{Duration, FrameRate, SampleRate};
use engine_support::TempDir;
use full_support::{call, engine_config, full_config};
use serde_json::{Value, json};

/// Every transport command a take locks out, with params that would otherwise succeed.
fn locked_out() -> Vec<(&'static str, Value)> {
    vec![
        ("view.pause", json!({})),
        ("view.seek", json!({ "t": "1s" })),
        ("view.set_rate", json!({ "rate": 2.0 })),
        ("view.step", json!({ "frames": 1 })),
        ("view.play_from_start", json!({})),
        ("view.set_source", json!({})),
    ]
}

/// A 2 s clip (picture and a stereo tone) as a file on disk and in `FakeBackend`.
fn clip(dir: &Path) -> (FakeBackend, PathBuf) {
    let path = dir.join("tone.mp4");
    std::fs::write(&path, "fake media tone").unwrap();
    let d = Duration::from_secs(2).unwrap();
    let media = FakeMedia {
        video: Some(FakeVideo::lasting(320, 180, FrameRate::FPS_30, d)),
        audio: Some(FakeAudio::tone(SampleRate::HZ_48_000, 2, d)),
    };
    (FakeBackend::new().with_media(&path, media), path)
}

fn agent(engine: &Engine) -> Connection {
    engine
        .handle()
        .connect(&Credential::Agent("cli".into()))
        .unwrap()
}

/// A project saved on disk (a take needs a project folder to write into) with 2 s on its
/// timeline, so a seek and a step have somewhere to go.
fn project(conn: &Connection, dir: &Path, media: &Path, name: &str) -> Value {
    let project = call(conn, "project.new", json!({ "name": name })).unwrap();
    let folder = dir.join(name);
    call(
        conn,
        "project.save_as",
        json!({ "path": folder.to_string_lossy() }),
    )
    .unwrap();
    let imported = call(
        conn,
        "media.import",
        json!({ "paths": [media.to_string_lossy()] }),
    )
    .unwrap();
    assert_eq!(imported["failed"], json!([]), "{imported}");
    call(
        conn,
        "timeline.insert",
        json!({
            "sequence": project["sequence"], "track": project["video_track"],
            "media": imported["media_ids"][0], "at": 0, "duration": "2s",
        }),
    )
    .unwrap();
    project
}

/// Asserts the refusal says why in a way an agent and the editor can both act on.
fn refusal(err: &CmdError, name: &str) {
    assert_eq!(err.code(), "conflict", "{name}: {err}");
    let CmdError::Conflict { reason, detail, .. } = err else {
        panic!("{name}: not a conflict: {err}");
    };
    assert_eq!(*reason, ConflictReason::Recording, "{name}: {err}");
    assert!(detail.contains(name), "{name} is not named: {detail}");
    assert!(
        detail.contains("audio.record_stop"),
        "{name} does not say how to get the transport back: {detail}"
    );
}

/// Starts a take, and returns once the engine says one is running.
fn start(conn: &Connection) {
    let out = call(conn, "audio.record_start", json!({})).unwrap();
    assert_eq!(out["state"], json!("recording"), "{out}");
}

#[test]
fn a_take_locks_the_transport_and_every_stop_releases_it() {
    let t = TempDir::new("record-lock");
    let (fake, media) = clip(t.path());
    let config = full_config(t.path(), AudioMode::FromEngine).with_media(Arc::new(fake));
    let engine = Engine::start(engine_config(
        t.path(),
        EngineMode::Headless,
        Box::new(FullSubsystems::new(config)),
    ))
    .unwrap();
    let conn = agent(&engine);
    project(&conn, t.path(), &media, "Voiceover");

    // Free before, and a start that is refused leaves it free: the transport answers.
    call(&conn, "view.seek", json!({ "t": "0.5s" })).unwrap();
    let refused = call(&conn, "audio.record_start", json!({ "channels": 7 })).unwrap_err();
    assert_eq!(refused.code(), "invalid", "{refused}");
    let free = call(&conn, "view.seek", json!({ "t": "0.5s" })).unwrap();
    assert_eq!(free["t"], json!(full_support::SEC / 2), "{free}");

    // A take, started from where the seek left the playhead.
    start(&conn);
    for (name, params) in locked_out() {
        let err = call(&conn, name, params).unwrap_err();
        refusal(&err, name);
    }
    // Playing is not locked out: a take wants the transport running, and asking again while it
    // runs changes nothing.
    call(&conn, "view.play", json!({})).unwrap();
    // Nor is the recording itself disturbed: it is still the take that is running, and it is
    // the stop that ends it. Placing what it captured needs a media probe that can read the
    // WAV, which the fake backend (registered paths only) cannot, so a take long enough to be
    // placed answers with an error here. The lock is released either way, which is what this
    // test is about; WP-2E.04's own tests cover the placement.
    drop(call(&conn, "audio.record_stop", json!({})));

    // Stopped: everything answers again.
    for (name, params) in locked_out() {
        call(&conn, name, params).unwrap_or_else(|e| panic!("{name} is still refused: {e}"));
    }

    // A cancel releases it too.
    start(&conn);
    assert!(call(&conn, "view.pause", json!({})).is_err());
    call(&conn, "audio.record_stop", json!({ "cancel": true })).unwrap();
    call(&conn, "view.pause", json!({})).unwrap();

    // And so does a project that closes under the take.
    start(&conn);
    assert!(call(&conn, "view.pause", json!({})).is_err());
    call(&conn, "project.close", json!({ "save": false })).unwrap();
    project(&conn, t.path(), &media, "Voiceover again");
    call(&conn, "view.pause", json!({})).unwrap();
    call(&conn, "view.seek", json!({ "t": "1s" })).unwrap();
}
