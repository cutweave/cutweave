// SPDX-License-Identifier: GPL-3.0-or-later
//! `media.extract_audio` (WP-2E.03): the sound of a video or audio asset written as its own
//! file in the project's `generated/` folder and registered in the bin, the "extract audio to a
//! file" of CapCut. (`audio.extract` is the other one: a clip of the sound on the timeline,
//! no file.)
//!
//! It is built like `media.import_frame` ([`super::frame`]): the command holds no decoder and
//! writes no file. The engine's [`SoundWriter`] decodes the asset, mixes it as the Source viewer
//! plays it, writes `<media id>.wav` and picks the new media id; the command then reads the file
//! back through the prober (so the asset is exactly what importing that file would give) and
//! registers it under that id with its bin name in one transaction, through the same
//! [`MediaSink::register_frame`](super::MediaSink::register_frame) the frames use (a
//! registration that names the id and path, plus a rename): one undo step removes the asset and
//! the file stays. When the same sound is already in the project (the content hash decides),
//! that asset is returned as a `duplicate` and the file just written is removed again.

use cutweave_commands::{CmdError, EngineCommand, command, wire};
use cutweave_jobs::JobId;
use cutweave_model::{Duration, FolderId, MediaId, MediaKind};

use super::{ImportCtx, MediaRegister, asset_name, policy, slideshow::announce};
use crate::util::check_name;

/// The file format of an extracted sound.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SoundFormat {
    /// Uncompressed WAV (32-bit float, 48 kHz, stereo): exactly what the mixer hears.
    Wav,
    /// AAC in an `.m4a` file; needs an encoder the engine does not have in every build.
    Aac,
}

impl SoundFormat {
    /// The extension of the file.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            SoundFormat::Wav => "wav",
            SoundFormat::Aac => "m4a",
        }
    }
}

/// A sound the engine wrote to disk for `media.extract_audio`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenSound {
    /// The id chosen for the new asset (the file is named after it).
    pub media_id: MediaId,
    /// Absolute path of the file.
    pub path: String,
    /// Length of the sound.
    pub duration: Duration,
    /// The bin name the asset gets when the caller gives none (the source's name and "audio").
    pub label: String,
}

/// Decodes and stores the sounds of `media.extract_audio`: the engine implements it over its
/// decoders and the open project's folder.
pub trait SoundWriter: Send + Sync {
    /// Mixes the whole sound of `media` and writes it as `format` into the project's
    /// `generated/audio/` folder, named after a media id the document does not use yet.
    ///
    /// # Errors
    /// `Invalid` when the document has no project folder yet (it was never saved) or the asset
    /// has no sound; `NotFound` for an unknown asset; `Unsupported` for a format the engine
    /// cannot write, or without decoders.
    fn write(&self, media: MediaId, format: SoundFormat) -> Result<WrittenSound, CmdError>;

    /// Removes the file of `sound` again: no asset uses it (the registration failed, or the same
    /// sound was already in the project).
    fn discard(&self, sound: &WrittenSound);
}

/// Result of `media.extract_audio`.
#[wire]
pub struct MediaExtractAudioOutput {
    /// The sound's asset; the existing one when the same sound was already in the project.
    pub media_id: MediaId,
    /// Absolute path of the file the asset points at.
    pub path: String,
    /// The name the bin shows for it.
    pub name: String,
    /// Length of the sound.
    pub duration: Duration,
    /// `true` when the same sound was already in the project and nothing was added.
    pub duplicate: bool,
    /// Background analysis jobs queued for the new asset (wait with `job.wait`).
    pub job_ids: Vec<JobId>,
}

/// Writes the sound of a video or audio asset as a file and adds it to the bin: `{media,
/// format: "wav"}`. The file goes into the project's `generated/audio/` folder, named after the
/// new asset; `format` is `wav` (default, 32-bit float stereo at 48 kHz, as the mixer hears the
/// asset) or `aac` (when the engine has an encoder). `name` is the name the bin shows (default:
/// the source's name and "audio") and `folder` the bin folder. One undo step removes the asset;
/// the file stays. Fails with `Invalid` while the project has never been saved (it has no folder
/// yet: save it first) or when the asset has no sound, and with `Unsupported` on an engine
/// without decoders.
#[command(
    name = "media.extract_audio",
    summary = "Write the sound of a video or audio asset as a WAV or AAC file and add it to the bin",
    engine,
    undoable = false,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct MediaExtractAudio {
    /// The video or audio asset.
    pub media: MediaId,
    /// `wav` (default) or `aac`.
    pub format: Option<SoundFormat>,
    /// The name the bin shows (default: the source's name and "audio").
    pub name: Option<String>,
    /// Bin folder (default: top level).
    pub folder: Option<FolderId>,
}

impl MediaExtractAudio {
    /// Reads the written file back and registers it; the caller discards the file when this
    /// fails.
    fn register(
        &self,
        ctx: &mut ImportCtx,
        sound: &WrittenSound,
        name: &str,
    ) -> Result<(MediaRegister, super::FrameRegistered), CmdError> {
        let probed = policy::probe_all(
            &ctx.prober,
            std::slice::from_ref(&sound.path),
            &ctx.policy,
            &mut || {},
        )
        .pop()
        .ok_or_else(|| CmdError::internal("the prober returned no result"))?
        .map_err(|e| CmdError::internal(format!("the saved sound cannot be read back: {e}")))?;
        let register = MediaRegister {
            media_id: Some(sound.media_id),
            path: sound.path.clone(),
            probe: probed.probe,
            content_hash: probed.content_hash,
            folder: self.folder,
            image_sequence: None,
        };
        if register.kind()? != MediaKind::Audio {
            return Err(CmdError::internal(
                "the saved sound was not read back as audio",
            ));
        }
        let registered = ctx.sink.register_frame(register.clone(), name.to_owned())?;
        Ok((register, registered))
    }
}

impl EngineCommand for MediaExtractAudio {
    type Context = ImportCtx;
    type Output = MediaExtractAudioOutput;

    fn run(&self, ctx: &mut ImportCtx) -> Result<MediaExtractAudioOutput, CmdError> {
        let given = self
            .name
            .as_deref()
            .map(|name| check_name("/name", name))
            .transpose()?;
        let Some(sounds) = ctx.sounds.clone() else {
            return Err(CmdError::unsupported(
                "`media.extract_audio` needs the engine's decoders; this engine has none",
            ));
        };
        let sound = sounds.write(self.media, self.format.unwrap_or(SoundFormat::Wav))?;
        let name = given.unwrap_or_else(|| sound.label.clone());
        let (register, done) = match self.register(ctx, &sound, &name) {
            Ok(done) => done,
            Err(e) => {
                sounds.discard(&sound);
                return Err(e);
            }
        };
        if !done.registered.created {
            // The same sound is in the project already: the bin keeps one, and its file.
            sounds.discard(&sound);
        }
        let mut job_ids = Vec::new();
        let imported = announce(ctx, register, done.registered, &mut job_ids);
        Ok(MediaExtractAudioOutput {
            media_id: imported.media_id,
            path: done.path,
            name: done.name,
            duration: sound.duration,
            duplicate: imported.duplicate,
            job_ids,
        })
    }
}

/// The bin name an extracted sound gets when the caller gives none: the source's name and
/// "audio".
#[must_use]
pub fn sound_label(asset: &cutweave_model::MediaAsset) -> String {
    let source: String = asset_name(asset).trim().chars().take(200).collect();
    if source.is_empty() {
        "Audio".to_owned()
    } else {
        format!("{source} audio")
    }
}
