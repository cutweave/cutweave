// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.03: `media.extract_audio` through the `MediaProbe`, `MediaSink` and `SoundWriter`
//! boundaries: the written file is read back, registered under the id the writer chose with its
//! bin name in one transaction (one undo step), and the same sound twice adds nothing.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::{Arc, Mutex};

use common::{H, assert_code, assert_invalid, id};
use cutweave_commands::{Access, CmdError};
use cutweave_model::{Duration, MediaId, MediaKind};
use cutweave_ops::media::{
    FakeProbe, SoundFormat, SoundWriter, WrittenSound, asset_name, sound_label,
};
use serde_json::{Value, json};

const NAME: &str = "media.extract_audio";

/// Writes nothing: it names the file the engine would have written and records what was
/// discarded.
struct FakeSounds {
    next: u128,
    discarded: Mutex<Vec<String>>,
    asset: Mutex<Option<cutweave_model::MediaAsset>>,
}

impl FakeSounds {
    fn new(h: &H, media: MediaId) -> Arc<FakeSounds> {
        Arc::new(FakeSounds {
            next: 0x00A0_0000,
            discarded: Mutex::new(Vec::new()),
            asset: Mutex::new(h.doc().media.get(&media).cloned()),
        })
    }
}

impl SoundWriter for FakeSounds {
    fn write(&self, media: MediaId, format: SoundFormat) -> Result<WrittenSound, CmdError> {
        if format == SoundFormat::Aac {
            return Err(CmdError::unsupported("no AAC encoder"));
        }
        let asset = self
            .asset
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| CmdError::not_found(cutweave_model::EntityKind::Media, media))?;
        let new = MediaId::from_u128(self.next);
        Ok(WrittenSound {
            media_id: new,
            path: format!("/project/generated/audio/{new}.wav"),
            duration: Duration::from_secs(3).unwrap(),
            label: sound_label(&asset),
        })
    }

    fn discard(&self, sound: &WrittenSound) {
        self.discarded.lock().unwrap().push(sound.path.clone());
    }
}

/// The prober that knows the files the fake writer names.
fn prober() -> FakeProbe {
    let path = format!(
        "/project/generated/audio/{}.wav",
        MediaId::from_u128(0x00A0_0000)
    );
    FakeProbe::new().with(&path, FakeProbe::audio(&path, 3))
}

fn extract(h: &H, sounds: &Arc<FakeSounds>, params: Value) -> Result<Value, CmdError> {
    let mut ctx = h
        .import_ctx(prober())
        .with_sounds(Arc::clone(sounds) as Arc<dyn SoundWriter>);
    h.registry
        .invoke_engine_json(NAME, params, &mut ctx, Access::STANDARD)
}

#[test]
fn the_sound_becomes_an_audio_asset_named_after_its_source() {
    let (mut h, _) = H::project();
    let video = h.add_video("/p/Holiday.mp4", 10, true);
    let sounds = FakeSounds::new(&h, video);
    let before = h.commits();
    let out = extract(&h, &sounds, json!({"media": video})).unwrap();
    assert_eq!(h.commits(), before + 1, "one transaction, so one undo step");
    let media_id: MediaId = id(&out["media_id"]);
    assert_eq!(media_id, MediaId::from_u128(0x00A0_0000));
    let doc = h.doc();
    let asset = &doc.media[&media_id];
    assert_eq!(asset.kind, MediaKind::Audio);
    assert_eq!(asset.path_abs.as_deref(), out["path"].as_str());
    assert_eq!(out["name"], "Holiday.mp4 audio");
    assert_eq!(asset_name(asset), "Holiday.mp4 audio");
    assert_eq!(out["duplicate"], false);
    assert!(sounds.discarded.lock().unwrap().is_empty());
}

#[test]
fn a_name_and_a_folder_are_taken_and_the_same_sound_twice_adds_nothing() {
    let (mut h, _) = H::project();
    let video = h.add_video("/p/Holiday.mp4", 10, true);
    let folder = h.ok("media.create_folder", json!({"name": "Sounds"}))["folder_id"].clone();
    let sounds = FakeSounds::new(&h, video);
    let out = extract(
        &h,
        &sounds,
        json!({"media": video, "name": " Ambience ", "folder": folder}),
    )
    .unwrap();
    assert_eq!(out["name"], "Ambience");
    assert_eq!(
        json!(h.doc().media[&id::<MediaId>(&out["media_id"])].folder),
        folder
    );
    // The fake writer names the same file again: nothing new is registered, and the second file
    // is discarded (the first stays).
    let again = extract(&h, &sounds, json!({"media": video})).unwrap();
    assert_eq!(again["duplicate"], true, "{again}");
    assert_eq!(h.doc().media.len(), 2);
    assert_eq!(sounds.discarded.lock().unwrap().len(), 1);
}

#[test]
fn failures_come_back_as_the_writer_gave_them() {
    let (mut h, _) = H::project();
    let video = h.add_video("/p/Holiday.mp4", 10, true);
    let sounds = FakeSounds::new(&h, video);
    assert_code(
        extract(&h, &sounds, json!({"media": video, "format": "aac"})),
        "unsupported",
    );
    assert_invalid(
        extract(&h, &sounds, json!({"media": video, "name": ""})),
        "/name",
    );
    // An engine without decoders has no writer.
    let mut ctx = h.import_ctx(prober());
    let result =
        h.registry
            .invoke_engine_json(NAME, json!({"media": video}), &mut ctx, Access::STANDARD);
    assert_code(result, "unsupported");
    assert_eq!(h.doc().media.len(), 1);
}
