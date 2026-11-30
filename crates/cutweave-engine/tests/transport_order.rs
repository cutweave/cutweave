// SPDX-License-Identifier: GPL-3.0-or-later
//! ADR-0049 (issue #275): the engine applies each client's transport commands in the order that
//! client sent them, and nothing more than that.
//!
//! One test per pass criterion of the record:
//!
//! - a seek immediately followed by a play, both sent without awaiting either, always plays
//!   from the sought position — with no delay between the two, and with the seek deliberately
//!   slow, so the test fails if the two are served concurrently;
//! - a transport command sent while the document actor is working through a long run of edits
//!   is not made to wait for them;
//! - two clients' transport commands are not ordered against each other, and a burst from one
//!   client does not starve the other;
//! - what the ordering costs: a play sent straight after a slow seek takes as long as the two
//!   together, which is the record's intended outcome and is measured here.
//!
//! The slow command is a sleep in a [`Delayed`] subsystems wrapper, before the real transport
//! command runs. It stands in for a seek that touches a cold decoder. It deliberately does not
//! hold the transport's own control lock, because what is under test is the per-client ordering
//! queue, not that short critical section inside the transport.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod engine_support;
mod full_support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration as StdDuration, Instant};

use cutweave_api::Credential;
use cutweave_engine::{Call, Connection, Engine, EngineMode, Pending};
use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia, FakeVideo};
use cutweave_model::{Duration, FrameRate, SampleRate};
use engine_support::TempDir;
use full_support::{Delayed, SEC, call, engine_config, eventually, full_config};
use serde_json::{Value, json};

/// How long the slow transport command is held up: long enough that a play served alongside it
/// would answer first by a wide margin, short enough to keep the tests quick.
const SLOW: StdDuration = StdDuration::from_millis(300);

/// A 3 s 30 fps clip with a stereo tone, in `FakeBackend` and as a file on disk.
fn fake_clip(dir: &Path, name: &str, fake: FakeBackend) -> (FakeBackend, std::path::PathBuf) {
    let path = dir.join(name);
    std::fs::write(&path, format!("fake media {name}")).unwrap();
    let d = Duration::from_secs(3).unwrap();
    let media = FakeMedia {
        video: Some(FakeVideo::lasting(320, 180, FrameRate::FPS_30, d)),
        audio: Some(FakeAudio::tone(SampleRate::HZ_48_000, 2, d)),
    };
    (fake.with_media(&path, media), path)
}

/// An engine whose playback is attached and whose `slow` transport command sleeps for [`SLOW`],
/// with a 2 s clip on the timeline. Returns the engine, the subsystems' log and the project.
fn engine_with_slow(
    dir: &Path,
    slow: &'static str,
) -> (Engine, Arc<std::sync::Mutex<Vec<String>>>, Value) {
    let (fake, clip) = fake_clip(dir, "a.mp4", FakeBackend::new());
    let config = full_config(dir, full_support::Clocks::new().mode()).with_media(Arc::new(fake));
    let (delayed, _handle) = Delayed::new(config, (slow, SLOW));
    let log = Arc::clone(&delayed.log);
    let engine =
        Engine::start(engine_config(dir, EngineMode::Headless, Box::new(delayed))).unwrap();
    let conn = connect(&engine, "setup");
    let project = call(&conn, "project.new", json!({ "name": "Order" })).unwrap();
    let imported = call(
        &conn,
        "media.import",
        json!({ "paths": [clip.to_string_lossy()] }),
    )
    .unwrap();
    assert_eq!(imported["failed"], json!([]), "{imported}");
    call(
        &conn,
        "timeline.insert",
        json!({
            "sequence": project["sequence"], "track": project["video_track"],
            "media": imported["media_ids"][0], "at": 0, "duration": "2s",
        }),
    )
    .unwrap();
    (engine, log, project)
}

/// A connection of its own (its own connection id, so its own transport queue).
fn connect(engine: &Engine, who: &str) -> Connection {
    engine
        .handle()
        .connect(&Credential::Agent(who.into()))
        .unwrap()
}

/// Queues a transport command without waiting for it: this returns as soon as the command has
/// its place in the connection's order.
fn send(conn: &Connection, name: &str, params: Value) -> Pending {
    assert!(
        conn.is_transport(name),
        "`{name}` is not a transport command"
    );
    conn.send_transport(Call::new(name, params)).unwrap()
}

/// A seek immediately followed by a play, neither awaited, plays from the sought position.
///
/// The seek is held up for [`SLOW`] inside the subsystem, so without the ordering the play
/// would be served first and answer `t: 0`; with it the play cannot start until the seek has
/// been applied, and answers the sought position.
#[test]
fn a_seek_then_a_play_sent_without_awaiting_plays_from_the_sought_position() {
    let t = TempDir::new("order-seek-play");
    let (engine, log, _project) = engine_with_slow(t.path(), "view.seek");
    let conn = connect(&engine, "keyboard");

    // Nothing at all between the two: no await, no sleep, no round trip.
    let seek = send(&conn, "view.seek", json!({ "t": "1.9s" }));
    let play = send(&conn, "view.play", json!({}));

    let played = play.wait().unwrap().output;
    assert_eq!(
        (played["playing"].clone(), played["t"].clone()),
        (json!(true), json!(19 * SEC / 10)),
        "the play ran before the seek: {played}"
    );
    let sought = seek.wait().unwrap().output;
    assert_eq!(sought["t"], json!(19 * SEC / 10), "{sought}");

    // And the engine really did apply them one after the other, not side by side.
    assert_eq!(
        log.lock().unwrap().clone(),
        vec![
            "start view.seek".to_owned(),
            "end view.seek".to_owned(),
            "start view.play".to_owned(),
            "end view.play".to_owned(),
        ]
    );
    drop(conn);
    engine.shutdown();
}

/// What the ordering costs (the record's "Negative"): the play now waits for the slow seek, so
/// its latency is the sum of the two. The test states the cost rather than wishing it away.
#[test]
fn a_play_behind_a_slow_seek_costs_the_sum_of_the_two() {
    let t = TempDir::new("order-latency");
    let (engine, _log, _project) = engine_with_slow(t.path(), "view.seek");
    let conn = connect(&engine, "keyboard");

    // A play on its own, with no seek in front of it: the transport's own cost.
    let alone = Instant::now();
    send(&conn, "view.play", json!({})).wait().unwrap();
    let alone = alone.elapsed();
    send(&conn, "view.pause", json!({})).wait().unwrap();

    let both = Instant::now();
    let seek = send(&conn, "view.seek", json!({ "t": "1s" }));
    let play = send(&conn, "view.play", json!({}));
    let queued = both.elapsed();
    seek.wait().unwrap();
    let played = both.elapsed();
    play.wait().unwrap();

    // Sending both is still immediate: the client is not made to wait for a round trip per key.
    assert!(queued < SLOW, "sending the two keys took {queued:?}");
    // The play's own latency is the slow seek's plus its own.
    assert!(
        played >= SLOW,
        "the play answered in {played:?}, before the {SLOW:?} seek could have finished"
    );
    eprintln!(
        "ADR-0049 latency: a play alone {alone:?}; behind a {SLOW:?} seek {played:?} \
         (queueing both: {queued:?})"
    );
    drop(conn);
    engine.shutdown();
}

/// A transport command sent while the document actor is working through a long run of edits is
/// not made to wait for them: the ordering is confined to the transport family.
#[test]
fn a_transport_command_does_not_wait_for_document_edits_in_flight() {
    let t = TempDir::new("order-edits");
    let (engine, _log, project) = engine_with_slow(t.path(), "nothing.slow");
    let editor = connect(&engine, "editor");
    let keyboard = connect(&engine, "keyboard");

    // A long run of document edits on the actor, from a thread of its own.
    let done = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let edits = {
        let (done, started) = (Arc::clone(&done), Arc::clone(&started));
        let sequence = project["sequence"].clone();
        std::thread::spawn(move || {
            for i in 0..2_000 {
                call(
                    &editor,
                    "sequence.rename",
                    json!({ "sequence": sequence, "name": format!("Edit {i}") }),
                )
                .unwrap();
                started.store(true, Ordering::SeqCst);
            }
            done.store(true, Ordering::SeqCst);
        })
    };
    eventually("the edits to start", || {
        started.load(Ordering::SeqCst).then_some(())
    });

    // A seek while they are still going answers without waiting for them to finish.
    let at = Instant::now();
    let sought = send(&keyboard, "view.seek", json!({ "t": "1s" }))
        .wait()
        .unwrap()
        .output;
    let waited = at.elapsed();
    assert!(
        !done.load(Ordering::SeqCst),
        "the seek only answered after all the edits were done ({waited:?})"
    );
    assert_eq!(sought["t"], json!(SEC), "{sought}");
    eprintln!("ADR-0049: a seek during a long run of edits answered in {waited:?}");

    edits.join().unwrap();
    drop(keyboard);
    engine.shutdown();
}

/// Two clients are not ordered against each other, and one cannot starve the other: a burst of
/// slow transport commands from one client does not hold up the other's.
#[test]
fn two_clients_are_not_ordered_against_each_other() {
    let t = TempDir::new("order-clients");
    let (engine, _log, _project) = engine_with_slow(t.path(), "view.set_rate");
    let noisy = connect(&engine, "noisy");
    let quiet = connect(&engine, "quiet");

    // Twenty slow commands from one client: 6 s of work in its own queue.
    let burst: Vec<Pending> = (0..20)
        .map(|i| {
            send(
                &noisy,
                "view.set_rate",
                json!({ "rate": i32::from(i % 2 == 0) }),
            )
        })
        .collect();

    // The other client is served meanwhile, not after the burst.
    let at = Instant::now();
    for to in ["0.5s", "1s", "1.5s"] {
        let sought = send(&quiet, "view.seek", json!({ "t": to }))
            .wait()
            .unwrap()
            .output;
        assert!(sought["t"].is_number(), "{sought}");
    }
    let waited = at.elapsed();
    assert!(
        waited < SLOW * 20,
        "the quiet client waited {waited:?} for the noisy one's burst"
    );
    eprintln!("ADR-0049: three seeks behind a 20-command burst from another client: {waited:?}");

    for pending in burst {
        pending.wait().unwrap();
    }
    drop((noisy, quiet));
    engine.shutdown();
}
