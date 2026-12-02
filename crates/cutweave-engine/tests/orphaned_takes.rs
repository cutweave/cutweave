// SPDX-License-Identifier: GPL-3.0-or-later
//! Voiceover takes a crash left behind (issue #380, ADR-0060): a take is written to
//! `<project>/generated/recordings/<media id>.wav` while it records and registered only when it
//! stops, so an engine that dies in between leaves a file the project never mentions. Opening
//! the project must find it, repair its header and list it in the project status
//! (`orphaned_takes`), where the editor and agents offer it; `media.import` takes it in.
//!
//! The crash is reproduced on disk rather than with a real device: [`WavWriter`] is the
//! recorder's own writer, checkpointed and then dropped without `finish`, which is exactly what
//! a killed engine leaves (its header knows only the last checkpoint's lengths).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    missing_docs
)]

mod engine_support;
mod full_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cutweave_api::Credential;
use cutweave_audio::input::wav::{self, HEADER_BYTES, WavWriter};
use cutweave_engine::autosave::AutosaveConfig;
use cutweave_engine::project_io::ProjectStore;
use cutweave_engine::{
    AudioMode, Call, Connection, Engine, EngineConfig, EngineMode, FullSubsystems, Subsystems,
};
use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia as FakeClip, FakeVideo};
use cutweave_model::{
    FLICKS_PER_SECOND, FrameRate, MediaAsset, MediaId, MediaKind, Project, SampleRate,
};
use cutweave_ops::media::{FakeProbe, MediaProbe};
use engine_support::{TempDir, empty_project, must, oneshot, wait_for};
use full_support::{engine_config, eventually, full_config};
use serde_json::{Value, json};

const SEC: Duration = Duration::from_secs(1);

/// The rate the takes here are written at (mono, so a frame is 4 bytes).
const RATE: u32 = 48_000;

fn agent() -> Credential {
    Credential::Agent("cli".into())
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The folder a project's takes are written to.
fn recordings(folder: &Path) -> PathBuf {
    folder.join("generated").join("recordings")
}

/// The file the recorder names take `id`.
fn take_path(folder: &Path, id: u128) -> PathBuf {
    recordings(folder).join(format!("{}.wav", MediaId::from_u128(id)))
}

/// Leaves take `id` in `folder` as an engine killed mid-recording does: `checkpointed` frames
/// whose lengths the header knows, then `after` more it never learnt of.
fn crashed_take(folder: &Path, id: u128, checkpointed: usize, after: usize) -> PathBuf {
    std::fs::create_dir_all(recordings(folder)).unwrap();
    let path = take_path(folder, id);
    let mut take = WavWriter::create(&path, RATE, 1).unwrap();
    take.write(&vec![0.25; checkpointed]).unwrap();
    take.checkpoint().unwrap();
    take.write(&vec![-0.25; after]).unwrap();
    // Killed: no `finish`, no last checkpoint.
    drop(take);
    path
}

/// The `data` length a WAV's header declares.
fn declared(path: &Path) -> u64 {
    let bytes = std::fs::read(path).unwrap();
    u64::from(u32::from_le_bytes([
        bytes[40], bytes[41], bytes[42], bytes[43],
    ]))
}

/// `frames` frames at [`RATE`], in flicks.
fn flicks(frames: i64) -> i64 {
    frames * FLICKS_PER_SECOND / i64::from(RATE)
}

/// The project-relative path the status gives take `id`.
fn rel(id: u128) -> String {
    format!("generated/recordings/{}.wav", MediaId::from_u128(id))
}

/// A media subsystem whose prober reads each of `paths` as 2 s of audio.
struct FakeMedia(Arc<FakeProbe>);

impl FakeMedia {
    fn reading(paths: &[&Path]) -> FakeMedia {
        let mut probe = FakeProbe::new();
        for (i, path) in paths.iter().enumerate() {
            let path = path_str(path);
            let mut probed = FakeProbe::audio(&path, 2);
            // The fake's own hash is the path, which a deep test folder makes longer than a
            // content hash may be (128 characters).
            probed.content_hash = format!("take-{i}");
            probe = probe.with(&path, probed);
        }
        FakeMedia(Arc::new(probe))
    }
}

impl Subsystems for FakeMedia {
    fn media_probe(&self) -> Option<Arc<dyn MediaProbe>> {
        Some(Arc::clone(&self.0) as Arc<dyn MediaProbe>)
    }
}

/// A oneshot engine for `dir` that never autosaves (so unsaved work stays in the journal) and
/// whose prober reads `takes`.
fn oneshot_engine(dir: &Path, takes: &[&Path]) -> Engine {
    let mut config: EngineConfig = oneshot(dir);
    config.autosave = Some(AutosaveConfig {
        enabled: false,
        ..AutosaveConfig::default()
    });
    config.subsystems = Some(Box::new(FakeMedia::reading(takes)));
    Engine::start(config).unwrap()
}

fn open(conn: &Connection, folder: &Path) -> Value {
    must(conn, "project.open", json!({ "path": path_str(folder) }))
}

/// The takes a `project.*` result lists (none: the field is left out).
fn listed(result: &Value) -> Vec<Value> {
    result["project"]["orphaned_takes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn a_take_a_crash_left_behind_is_listed_on_open_and_its_header_repaired() {
    let t = TempDir::new("takes-found");
    let folder = empty_project(t.path(), "Voiceover");
    let take = crashed_take(&folder, 0x380, 4_800, 2_400);
    assert_eq!(
        declared(&take),
        4_800 * 4,
        "the header knows the checkpoint only"
    );
    let size = std::fs::metadata(&take).unwrap().len();
    assert_eq!(size, HEADER_BYTES + 7_200 * 4, "the file holds every frame");

    let engine = oneshot_engine(t.path(), &[]);
    let handle = engine.handle();
    let conn = handle.connect(&agent()).unwrap();
    let mut events = handle.subscribe();
    let opened = open(&conn, &folder);

    // Listed, with what the person and an agent need: where it is, how long and how big.
    let takes = listed(&opened);
    assert_eq!(takes.len(), 1, "{opened}");
    assert_eq!(takes[0]["path"], path_str(&take));
    assert_eq!(takes[0]["path_rel"], rel(0x380));
    assert_eq!(
        takes[0]["duration"],
        flicks(7_200),
        "every frame, not the checkpoint's"
    );
    assert_eq!(takes[0]["size"], size);
    // `project.opened` carries the same status, so a client that did not ask hears of it.
    let announced = wait_for(&mut events, 5 * SEC, |e| e.name() == "project.opened");
    assert_eq!(announced.payload()["orphaned_takes"], json!(takes));

    // The header now describes the audio that is there; the samples are all kept.
    assert_eq!(declared(&take), 7_200 * 4);
    assert_eq!(std::fs::metadata(&take).unwrap().len(), size);
    let again = wav::repair(&take).unwrap();
    assert!(!again.repaired, "nothing is left to repair");
    assert_eq!(again.frames, 7_200);

    // Not imported: the next open lists it again ("Not now"), and nothing deleted it.
    must(&conn, "project.close", json!({ "save": false }));
    assert_eq!(listed(&open(&conn, &folder)).len(), 1);
    drop(conn);
    engine.shutdown();
    assert!(take.exists(), "a take is never deleted");
}

#[test]
fn a_take_the_project_refers_to_is_neither_listed_nor_touched() {
    let t = TempDir::new("takes-used");
    let folder = t.path().join("Used");
    // Registered by `audio.record_stop` (the asset has the take's id; here its path is stale, as
    // after the project moved), and imported again by hand under another id.
    let registered = crashed_take(&folder, 0x381, 4_800, 2_400);
    let imported = crashed_take(&folder, 0x382, 4_800, 2_400);
    let bytes = |p: &Path| std::fs::read(p).unwrap();
    let (registered_bytes, imported_bytes) = (bytes(&registered), bytes(&imported));
    let probe = FakeProbe::audio(&path_str(&registered), 1).probe;
    let mut doc = Project::new("Used");
    let by_id = MediaId::from_u128(0x381);
    let moved = path_str(&t.path().join("Old place").join(format!("{by_id}.wav")));
    doc.media.insert(
        by_id,
        MediaAsset::file(by_id, MediaKind::Audio, moved, probe.clone()),
    );
    let other = MediaId::from_u128(0x999);
    doc.media.insert(
        other,
        MediaAsset::file(other, MediaKind::Audio, path_str(&imported), probe),
    );
    ProjectStore::create(&folder, &doc)
        .unwrap()
        .close()
        .unwrap();

    let engine = oneshot_engine(t.path(), &[]);
    let conn = engine.handle().connect(&agent()).unwrap();
    let opened = open(&conn, &folder);
    assert!(listed(&opened).is_empty(), "{opened}");
    assert!(
        opened["project"].get("orphaned_takes").is_none(),
        "left out when there are none: {opened}"
    );
    // A take in use is not ours to rewrite, even with a stale header.
    assert_eq!(bytes(&registered), registered_bytes);
    assert_eq!(bytes(&imported), imported_bytes);
    drop(conn);
    engine.shutdown();
}

#[test]
fn a_take_whose_repair_fails_is_listed_and_left_as_it_was() {
    let t = TempDir::new("takes-unreadable");
    let folder = empty_project(t.path(), "Broken");
    std::fs::create_dir_all(recordings(&folder)).unwrap();
    // Named like a take, but not a WAV the recorder wrote: `repair` refuses it.
    let broken = take_path(&folder, 0x383);
    let mut junk = b"RIFF\0\0\0\0WAVEjunk".to_vec();
    junk.resize(200, 0x5a);
    std::fs::write(&broken, &junk).unwrap();
    assert!(wav::repair(&broken).is_err());
    // What is not a take with audio in it is not offered: a header and nothing after it, a
    // file named otherwise, a folder.
    let empty = take_path(&folder, 0x384);
    drop(WavWriter::create(&empty, RATE, 1).unwrap());
    let foreign = recordings(&folder).join("my notes.wav");
    std::fs::write(&foreign, &junk).unwrap();
    std::fs::create_dir_all(recordings(&folder).join(format!("{}.wav", MediaId::from_u128(0x385))))
        .unwrap();

    let engine = oneshot_engine(t.path(), &[]);
    let conn = engine.handle().connect(&agent()).unwrap();
    let opened = open(&conn, &folder);
    let takes = listed(&opened);
    assert_eq!(takes.len(), 1, "{opened}");
    assert_eq!(takes[0]["path"], path_str(&broken));
    assert_eq!(takes[0]["path_rel"], rel(0x383));
    assert!(
        takes[0]["duration"].is_null(),
        "how long it is cannot be read: {opened}"
    );
    assert_eq!(takes[0]["size"], 200);
    assert_eq!(
        std::fs::read(&broken).unwrap(),
        junk,
        "the original bytes are kept"
    );
    assert_eq!(std::fs::read(&foreign).unwrap(), junk);
    assert_eq!(
        std::fs::metadata(&empty).unwrap().len(),
        HEADER_BYTES,
        "an empty take is left alone"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn importing_a_take_takes_it_off_the_list() {
    let t = TempDir::new("takes-import");
    let folder = empty_project(t.path(), "Import");
    let take = crashed_take(&folder, 0x386, 4_800, 2_400);
    let engine = oneshot_engine(t.path(), &[take.as_path()]);
    let conn = engine.handle().connect(&agent()).unwrap();
    let opened = open(&conn, &folder);
    let takes = listed(&opened);
    assert_eq!(takes.len(), 1, "{opened}");

    // The existing import, with the path the status gave: one asset, in the bin like any import.
    let imported = must(
        &conn,
        "media.import",
        json!({ "paths": [takes[0]["path"]] }),
    );
    assert_eq!(imported["media"][0]["duplicate"], false, "{imported}");
    assert_eq!(imported["failed"], json!([]));
    assert_eq!(must(&conn, "media.list", json!({}))["total"], 1);
    // The status follows the document at once: asking again lists nothing, an undone import
    // gives the take back to the list and a redone one takes it off again.
    let again = open(&conn, &folder);
    assert!(listed(&again).is_empty(), "imported: {again}");
    must(&conn, "edit.undo", json!({}));
    assert_eq!(listed(&open(&conn, &folder)).len(), 1);
    must(&conn, "edit.redo", json!({}));
    let redone = open(&conn, &folder);
    assert!(listed(&redone).is_empty(), "imported again: {redone}");
    let repaired = std::fs::read(&take).unwrap();

    // Saved and opened again: still nothing to offer, and the take in use is not rewritten.
    must(&conn, "project.save", json!({}));
    must(&conn, "project.close", json!({}));
    let reopened = open(&conn, &folder);
    assert!(listed(&reopened).is_empty(), "{reopened}");
    assert_eq!(std::fs::read(&take).unwrap(), repaired);
    drop(conn);
    engine.shutdown();
}

/// Unsaved work from a crashed session can hold the registration of a take, so the takes are
/// only looked for once the project is editable, against the document the decision gives.
#[test]
fn a_take_waits_for_the_recovery_decision_and_follows_the_document_it_gives() {
    let t = TempDir::new("takes-recovery");
    // Two projects whose last session imported a take and never saved: one is restored, the
    // other discarded.
    let restored = empty_project(t.path(), "Restored");
    let discarded = empty_project(t.path(), "Discarded");
    let take_a = crashed_take(&restored, 0x387, 4_800, 2_400);
    let take_b = crashed_take(&discarded, 0x388, 4_800, 2_400);
    for (folder, take) in [(&restored, &take_a), (&discarded, &take_b)] {
        let engine = oneshot_engine(t.path(), &[take.as_path()]);
        let conn = engine.handle().connect(&agent()).unwrap();
        assert_eq!(listed(&open(&conn, folder)).len(), 1);
        must(&conn, "media.import", json!({ "paths": [path_str(take)] }));
        drop(conn);
        engine.shutdown(); // never saves: the import waits in the journal
    }

    let engine = oneshot_engine(t.path(), &[take_a.as_path(), take_b.as_path()]);
    let conn = engine.handle().connect(&agent()).unwrap();

    // While the decision waits nothing is offered: importing would be refused anyway.
    let opened = open(&conn, &restored);
    assert!(opened["project"]["recovery"].is_object(), "{opened}");
    assert!(listed(&opened).is_empty(), "{opened}");
    // Restored: the journal's import is the take's asset, so it is no orphan.
    let recovered = must(&conn, "project.recover", json!({}));
    assert!(recovered["project"]["recovery"].is_null(), "{recovered}");
    assert_eq!(must(&conn, "media.list", json!({}))["total"], 1);
    assert!(listed(&recovered).is_empty(), "{recovered}");
    must(&conn, "project.close", json!({ "save": false }));

    // Discarded: the import is gone with the journal, the file is not, so it is offered.
    let opened = open(&conn, &discarded);
    assert!(listed(&opened).is_empty(), "{opened}");
    let decided = must(&conn, "project.discard_recovery", json!({}));
    let takes = listed(&decided);
    assert_eq!(takes.len(), 1, "{decided}");
    assert_eq!(takes[0]["path"], path_str(&take_b));
    drop(conn);
    engine.shutdown();
}

/// A read-only project is never written to: its takes are not looked for (nor repaired), since
/// none could be imported into it either.
#[test]
fn a_read_only_project_is_not_scanned() {
    let t = TempDir::new("takes-read-only");
    let folder = empty_project(t.path(), "Newer");
    let document = folder.join("Newer.cutweave");
    let mut doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&document).unwrap()).unwrap();
    doc["meta"]["schema_version"] = json!(9_999);
    std::fs::write(&document, serde_json::to_string(&doc).unwrap()).unwrap();
    let take = crashed_take(&folder, 0x389, 4_800, 2_400);
    let before = std::fs::read(&take).unwrap();

    let engine = oneshot_engine(t.path(), &[]);
    let conn = engine.handle().connect(&agent()).unwrap();
    let opened = open(&conn, &folder);
    assert!(opened["project"]["read_only"].is_string(), "{opened}");
    assert!(listed(&opened).is_empty(), "{opened}");
    assert_eq!(
        std::fs::read(&take).unwrap(),
        before,
        "a read-only project is not written"
    );
    drop(conn);
    engine.shutdown();
}

/// A full engine on the silent input, whose fake media backend has a 2 s clip at `clip`.
fn recording_engine(dir: &Path, clip: &Path) -> Engine {
    let d = cutweave_model::Duration::from_secs(2).unwrap();
    let media = FakeClip {
        video: Some(FakeVideo::lasting(320, 180, FrameRate::FPS_30, d)),
        audio: Some(FakeAudio::tone(SampleRate::HZ_48_000, 2, d)),
    };
    let fake = FakeBackend::new().with_media(clip, media);
    let config = full_config(dir, AudioMode::FromEngine).with_media(Arc::new(fake));
    let mut config = engine_config(
        dir,
        EngineMode::Headless,
        Box::new(FullSubsystems::new(config)),
    );
    config.autosave = Some(AutosaveConfig {
        enabled: false,
        ..AutosaveConfig::default()
    });
    Engine::start(config).unwrap()
}

/// The `.wav` files in a project's recordings folder.
fn wav_files(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(recordings(folder))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect()
}

/// A take can be started while unsaved work awaits a decision (recording commits nothing until
/// it stops). The decision swaps the document, which ends that take and removes its file, so
/// the scan that follows never repairs a file that is still being written, nor offers it.
#[test]
fn a_take_recorded_while_the_decision_waits_ends_with_it() {
    let t = TempDir::new("takes-waiting");
    let clip = t.path().join("tone.mp4");
    std::fs::write(&clip, "fake media tone").unwrap();
    let folder = t.path().join("Waiting");
    {
        // A saved project with a clip, then a change that is only in the journal.
        let engine = recording_engine(t.path(), &clip);
        let conn = engine.handle().connect(&agent()).unwrap();
        let made = must(&conn, "project.new", json!({ "name": "Waiting" }));
        must(
            &conn,
            "project.save_as",
            json!({ "path": path_str(&folder) }),
        );
        let imported = must(&conn, "media.import", json!({ "paths": [path_str(&clip)] }));
        must(
            &conn,
            "timeline.insert",
            json!({
                "sequence": made["sequence"], "track": made["video_track"],
                "media": imported["media_ids"][0], "at": 0, "duration": "2s",
            }),
        );
        must(&conn, "project.save", json!({}));
        must(&conn, "project.rename", json!({ "name": "Unsaved" }));
        drop(conn);
        engine.shutdown();
    }

    let engine = recording_engine(t.path(), &clip);
    let conn = engine.handle().connect(&agent()).unwrap();
    let opened = open(&conn, &folder);
    assert!(opened["project"]["recovery"].is_object(), "{opened}");
    let started = must(&conn, "audio.record_start", json!({}));
    assert_eq!(started["state"], "recording", "{started}");
    let take = eventually("audio in the take", || {
        wav_files(&folder)
            .into_iter()
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > HEADER_BYTES))
    });

    let recovered = must(&conn, "project.recover", json!({}));
    assert!(listed(&recovered).is_empty(), "{recovered}");
    assert!(
        !take.exists(),
        "the decision ended the take and removed its file"
    );
    let stop = conn
        .call(Call::new("audio.record_stop", json!({})))
        .unwrap_err();
    assert_eq!(
        stop.code(),
        "conflict",
        "nothing is recording any more: {stop}"
    );
    drop(conn);
    engine.shutdown();
}
