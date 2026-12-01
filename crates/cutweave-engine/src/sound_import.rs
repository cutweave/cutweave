// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's part of `media.extract_audio` (WP-2E.03): [`EngineSounds`] decodes the sound of
//! a video or audio asset and writes it into the open project's `generated/audio/` folder.
//!
//! - **What is written.** The asset's sound as the Source viewer plays it (the transient
//!   one-clip timeline of [`source_timeline`], ADR-0022), mixed by the offline mixer with the
//!   limiter off and unity gain: stereo, 48 kHz, 32-bit float in a WAV file. Nothing is
//!   normalized or clipped, so the file is the sound as decoded.
//! - **Where it goes.** `<project>/generated/audio/<media id>.wav`, written under a `.part`
//!   name first. The id is new to the document and to the folder (a seeded stream of its own
//!   with `--deterministic-ids`), so replaying the registration that follows writes nothing.
//! - **AAC** needs an encoder this crate does not link: it answers `Unsupported` and says to use
//!   WAV.
//! - **An untitled document** has no project folder: the call is `Invalid` and asks the person
//!   to save the project first.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cutweave_audio::{LimiterConfig, MasterParams, Mixdown, mixdown_with};
use cutweave_commands::{CmdError, DocSnapshot};
use cutweave_model::{
    Duration, EntityKind, IdGen, MediaId, MediaKind, SampleRate, SeededGen, Time, Uuid7Gen,
};
use cutweave_ops::media::{SoundFormat, SoundWriter, WrittenSound, sound_label};

use crate::export::ExportSources;
use crate::full::preview::{SOURCE_SEQUENCE, source_info, source_timeline};
use crate::levels::mix_of;

/// Mixed into the `--deterministic-ids` seed for the ids of extracted sounds: a stream separate
/// from the document's (which only a transaction may advance).
const SOUND_ID_STREAM: u64 = 0x534F_554E_4449_4453; // "SOUNDIDS"

/// The folder of a project the sounds go into, relative to its root.
const SOUNDS_DIR: [&str; 2] = ["generated", "audio"];

/// How many ids are tried before giving up on finding a free one.
const ID_ATTEMPTS: usize = 4096;

/// The sample rate of an extracted sound: the mixer's own.
const RATE: SampleRate = SampleRate::HZ_48_000;

/// Decodes and stores the sounds of one `media.extract_audio` call.
pub(crate) struct EngineSounds {
    /// The document of the moment.
    pub(crate) snapshot: Arc<DocSnapshot>,
    /// The export's audio sources; `None` on an engine without decoders.
    pub(crate) sources: Option<Arc<dyn ExportSources>>,
    /// The open project's folder; `None` for an untitled document.
    pub(crate) project_root: Option<PathBuf>,
    /// `--deterministic-ids`.
    pub(crate) seed: Option<u64>,
}

/// The 58 bytes in front of the samples of a stereo 32-bit float WAV of `frames` sample frames
/// at `rate`: `RIFF`, `fmt ` (format 3, IEEE float), `fact` and the head of `data`.
#[must_use]
pub(crate) fn wav_header(frames: u64, rate: SampleRate) -> Vec<u8> {
    const CHANNELS: u16 = 2;
    const BYTES: u16 = 4;
    let data = u32::try_from(frames * u64::from(CHANNELS * BYTES)).unwrap_or(u32::MAX);
    let mut h = Vec::with_capacity(58);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(50 + data).to_le_bytes());
    h.extend_from_slice(b"WAVE");
    h.extend_from_slice(b"fmt ");
    h.extend_from_slice(&18_u32.to_le_bytes());
    h.extend_from_slice(&3_u16.to_le_bytes());
    h.extend_from_slice(&CHANNELS.to_le_bytes());
    h.extend_from_slice(&rate.hz().to_le_bytes());
    h.extend_from_slice(&(rate.hz() * u32::from(CHANNELS * BYTES)).to_le_bytes());
    h.extend_from_slice(&(CHANNELS * BYTES).to_le_bytes());
    h.extend_from_slice(&(BYTES * 8).to_le_bytes());
    h.extend_from_slice(&0_u16.to_le_bytes());
    h.extend_from_slice(b"fact");
    h.extend_from_slice(&4_u32.to_le_bytes());
    h.extend_from_slice(&u32::try_from(frames).unwrap_or(u32::MAX).to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    h
}

/// Writes the WAV of `mix` (`frames` frames) to `path`; returns the frames written and how many
/// clip sources failed to decode.
fn stream_wav(path: &Path, mut mix: Mixdown, frames: u64) -> std::io::Result<(u64, u64)> {
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    out.write_all(&wav_header(frames, RATE))?;
    let mut count = 0_u64;
    for chunk in mix.by_ref() {
        count += chunk.frames() as u64;
        for sample in &chunk.samples {
            out.write_all(&sample.to_le_bytes())?;
        }
    }
    out.flush()?;
    Ok((count, mix.source_errors()))
}

impl EngineSounds {
    /// A media id that neither the document nor `dir` uses, and its file.
    fn fresh(&self, dir: &Path) -> Result<(MediaId, PathBuf), CmdError> {
        let mut seeded = self.seed.map(|seed| SeededGen::new(seed ^ SOUND_ID_STREAM));
        let mut random = Uuid7Gen;
        for _ in 0..ID_ATTEMPTS {
            let raw = match &mut seeded {
                Some(ids) => ids.next_u128(),
                None => random.next_u128(),
            };
            let id = MediaId::from_u128(raw);
            let path = dir.join(format!("{id}.wav"));
            if !self.snapshot.doc.media.contains_key(&id) && !path.exists() {
                return Ok((id, path));
            }
        }
        Err(CmdError::internal(
            "no free name was found for the sound in the project's generated/audio folder",
        ))
    }
}

impl SoundWriter for EngineSounds {
    fn write(&self, media: MediaId, format: SoundFormat) -> Result<WrittenSound, CmdError> {
        let Some(root) = &self.project_root else {
            return Err(CmdError::invalid(
                "",
                "the project has never been saved, so it has no folder to keep the sound in; \
                 save the project first (project.save_as), then extract the audio",
            ));
        };
        if format == SoundFormat::Aac {
            return Err(CmdError::unsupported(
                "this engine cannot write AAC (no encoder is linked); use format \"wav\"",
            ));
        }
        let doc = &self.snapshot.doc;
        let asset = doc
            .media
            .get(&media)
            .ok_or_else(|| CmdError::not_found(EntityKind::Media, media))?;
        let has_sound = asset.kind == MediaKind::Audio
            || (asset.kind == MediaKind::Video && cutweave_ops::media::has_audio_stream(asset));
        if !has_sound {
            return Err(CmdError::invalid(
                "/media",
                format!("media {media} has no sound to extract"),
            ));
        }
        let Some(sources) = &self.sources else {
            return Err(CmdError::unsupported(
                "`media.extract_audio` needs the engine's decoders; this engine has none",
            ));
        };
        let info = source_info(doc, media)?;
        let timeline = source_timeline(doc, media)
            .ok_or_else(|| CmdError::internal("the source has no timeline to take sound from"))?;
        let end = Time::from(info.duration);
        let (segments, mut buses) = mix_of(&timeline, SOURCE_SEQUENCE, Time::ZERO, end)
            .map_err(|e| CmdError::internal(format!("cannot evaluate the audio: {e}")))?;
        buses.set_master(MasterParams {
            limiter: Some(false),
            ..buses.master()
        });
        let mix = mixdown_with(
            &sources.audio(&timeline),
            &segments,
            &buses,
            Time::ZERO..end,
            RATE,
            LimiterConfig::default(),
        )
        .map_err(|e| CmdError::internal(format!("cannot mix the audio: {e}")))?;
        let frames = u64::try_from(mix.samples().end - mix.samples().start).unwrap_or(0);

        let dir = SOUNDS_DIR
            .iter()
            .fold(root.clone(), |dir, part| dir.join(part));
        // No folder in the message (#347); it is the project's own sounds folder.
        let io = |what: &str, e: &std::io::Error| {
            CmdError::internal(format!("{what} the sounds folder of the project: {e}"))
        };
        std::fs::create_dir_all(&dir).map_err(|e| io("cannot create", &e))?;
        let (media_id, path) = self.fresh(&dir)?;
        // Written under another name first, so a sound is never seen half written.
        let partial = path.with_extension("wav.part");
        let written =
            stream_wav(&partial, mix, frames).map_err(|e| io("cannot write the sound into", &e));
        let written = written.and_then(|(count, errors)| {
            if errors > 0 {
                Err(CmdError::invalid(
                    "/media",
                    format!(
                        "the sound of media {media} could not be decoded (is the file missing?)"
                    ),
                ))
            } else {
                Ok(count)
            }
        });
        let count = match written {
            Ok(count) => count,
            Err(e) => {
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
        };
        if let Err(e) = std::fs::rename(&partial, &path) {
            let _ = std::fs::remove_file(&partial);
            return Err(io("cannot write the sound into", &e));
        }
        let duration = RATE
            .samples_to_time(i64::try_from(count).unwrap_or(0))
            .ok()
            .and_then(|t| Duration::try_from(t).ok())
            .unwrap_or(info.duration);
        Ok(WrittenSound {
            media_id,
            path: path.to_string_lossy().into_owned(),
            duration,
            label: sound_label(asset),
        })
    }

    fn discard(&self, sound: &WrittenSound) {
        if let Err(e) = std::fs::remove_file(&sound.path) {
            tracing::warn!(path = %sound.path, error = %e, "cannot remove an unused extracted sound");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use cutweave_commands::Rev;
    use cutweave_model::Project;

    fn sounds(root: Option<PathBuf>) -> EngineSounds {
        EngineSounds {
            snapshot: Arc::new(DocSnapshot {
                rev: Rev::ZERO,
                committed_rev: Rev::ZERO,
                doc: Project::new("Sounds"),
            }),
            sources: None,
            project_root: root,
            seed: None,
        }
    }

    #[test]
    fn the_wav_header_describes_stereo_float_samples() {
        let h = wav_header(48_000, SampleRate::HZ_48_000);
        assert_eq!(h.len(), 58);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(&h[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([h[20], h[21]]), 3, "IEEE float");
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 2, "stereo");
        assert_eq!(u32::from_le_bytes(h[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes([h[34], h[35]]), 32, "bits");
        let data = u32::from_le_bytes(h[54..58].try_into().unwrap());
        assert_eq!(data, 48_000 * 8, "8 bytes per frame");
        let riff = u32::from_le_bytes(h[4..8].try_into().unwrap());
        assert_eq!(
            riff,
            50 + data,
            "the whole file less the 8 bytes of RIFF and its size"
        );
    }

    /// The sound of a fake 1 s, 0.5-amplitude stereo tone comes out as a WAV with those samples
    /// (decoded through the engine's own audio sources and mixer, the way an export hears it).
    #[test]
    fn the_sound_of_an_asset_is_written_as_a_float_wav() {
        use crate::export::DecoderSources;
        use cutweave_media::testing::{FakeAudio, FakeBackend, FakeMedia};
        use cutweave_model::{Extra, MediaAsset, ProbeInfo, StreamInfo, StreamKind};

        let dir = std::env::temp_dir().join(format!("cutweave-sound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tone.wav");
        std::fs::write(&file, "fake").unwrap();
        let d = Duration::from_secs(1).unwrap();
        let backend = FakeBackend::new().with_media(
            &file,
            FakeMedia {
                video: None,
                audio: Some(FakeAudio::tone(SampleRate::HZ_48_000, 2, d)),
            },
        );
        let mut probe = ProbeInfo::default();
        probe.streams.push(StreamInfo {
            index: 0,
            kind: StreamKind::Audio,
            codec: None,
            profile: None,
            width: None,
            height: None,
            pixel_format: None,
            sample_rate: Some(SampleRate::HZ_48_000),
            channels: Some(2),
            language: None,
            extra: Extra::new(),
        });
        probe.duration = Some(d);
        let media = MediaId::from_u128(5);
        let mut doc = Project::new("Sounds");
        doc.media.insert(
            media,
            MediaAsset::file(
                media,
                MediaKind::Audio,
                file.to_string_lossy().into_owned(),
                probe,
            ),
        );
        let mut writer = sounds(Some(dir.clone()));
        writer.snapshot = Arc::new(DocSnapshot {
            rev: Rev::ZERO,
            committed_rev: Rev::ZERO,
            doc,
        });
        writer.sources = Some(Arc::new(DecoderSources::new(Arc::new(backend))));
        let written = writer.write(media, SoundFormat::Wav).unwrap();
        assert_eq!(Path::new(&written.path).extension().unwrap(), "wav");
        assert!(written.path.contains("generated"), "{}", written.path);
        assert_eq!(written.label, "tone.wav audio");
        let bytes = std::fs::read(&written.path).unwrap();
        assert_eq!(bytes.len(), 58 + 48_000 * 8, "one second of stereo floats");
        assert_eq!(&bytes[..58], &wav_header(48_000, SampleRate::HZ_48_000)[..]);
        let samples: Vec<f32> = bytes[58..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let peak = samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}, the tone is 0.5");
        assert_eq!(written.duration, Duration::from_secs(1).unwrap());
        writer.discard(&written);
        assert!(!Path::new(&written.path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_untitled_document_is_asked_to_be_saved_first() {
        let e = sounds(None)
            .write(MediaId::from_u128(1), SoundFormat::Wav)
            .unwrap_err();
        let CmdError::Invalid { msg, .. } = e else {
            panic!("expected Invalid, got {e:?}");
        };
        assert!(msg.contains("save the project first"), "{msg}");
    }

    #[test]
    fn aac_is_not_available_and_says_so() {
        let dir = std::env::temp_dir();
        let e = sounds(Some(dir))
            .write(MediaId::from_u128(1), SoundFormat::Aac)
            .unwrap_err();
        assert_eq!(e.code(), "unsupported");
        assert!(e.message().contains("wav"), "{}", e.message());
    }

    #[test]
    fn an_unknown_asset_is_not_found() {
        let e = sounds(Some(std::env::temp_dir()))
            .write(MediaId::from_u128(1), SoundFormat::Wav)
            .unwrap_err();
        assert_eq!(e.code(), "not_found");
    }
}
