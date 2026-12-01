// SPDX-License-Identifier: GPL-3.0-or-later
//! Mixing a sequence through the bus graph (WP-2E.02; arch §9): the segments and bus settings
//! playback feeds the mixer ([`mix_of`]) and the analyzer behind `audio.get_levels`
//! ([`EngineLevels`]).
//!
//! **Every audio track goes to the mixer.** `evaluate_audio` leaves out muted tracks and the
//! tracks a solo silences; the mixer's bus graph applies mute and solo itself (ramped, without
//! re-rendering a lane), so [`mix_of`] evaluates a transient copy of the project with the audio
//! tracks' mute and solo flags cleared and returns the flags in the [`BusGraph`]. The copy is
//! never a document change: it lives for one evaluation (like the source preview's transient
//! timeline) and shares everything else with the snapshot.

use std::sync::Arc;

use cutweave_audio::{BusGraph, LevelReport, Levels, LimiterConfig, MasterParams, analyze_levels};
use cutweave_commands::{ActorCtx, CmdError, DocHandle, Submit, TxKind};
use cutweave_model::{Project, SequenceId, Time, TrackKind};
use cutweave_ops::audio::levels::{finite, level_db};
use cutweave_ops::audio::{
    AudioEdits, LevelReading, LevelsAnalyzer, LevelsMeasured, LevelsRequest, LoudnessStorage,
    TrackLevels,
};
use cutweave_render::{AudioSegment, EvalError, evaluate_audio};

use crate::export::ExportSources;

/// The clips of every audio track of `seq` in `[start, end)` (mute and solo not applied) and
/// the bus settings that apply them (see the module docs).
pub fn mix_of(
    project: &Project,
    seq: SequenceId,
    start: Time,
    end: Time,
) -> Result<(Vec<AudioSegment>, BusGraph), EvalError> {
    let sequence = project
        .sequences
        .get(&seq)
        .ok_or(EvalError::UnknownSequence(seq))?;
    let buses = BusGraph::of_sequence(sequence);
    if !buses.buses().iter().any(|b| b.muted || b.solo) {
        return Ok((evaluate_audio(project, seq, start, end)?, buses));
    }
    let mut open = project.clone();
    if let Some(sequence) = open.sequences.get_mut(&seq) {
        for bus in buses.buses() {
            if let Some(track) = sequence.track_mut(&bus.track)
                && track.kind == TrackKind::Audio
            {
                track.muted = false;
                track.solo = false;
            }
        }
    }
    Ok((evaluate_audio(&open, seq, start, end)?, buses))
}

/// `audio.get_levels` over the engine's media decoders.
pub struct EngineLevels {
    sources: Arc<dyn ExportSources>,
}

impl std::fmt::Debug for EngineLevels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineLevels").finish_non_exhaustive()
    }
}

impl EngineLevels {
    /// An analyzer decoding clips with `sources` (the export's audio sources).
    #[must_use]
    pub fn new(sources: Arc<dyn ExportSources>) -> EngineLevels {
        EngineLevels { sources }
    }
}

/// The AES17 offset: a sine's RMS + 3.01 dB is its peak level.
const AES17_DB: f64 = 3.010_299_956_639_812;

fn reading(levels: &Levels) -> LevelReading {
    let max = |v: [f32; 2]| f64::from(v[0].max(v[1]));
    let mean_square = f64::midpoint(
        f64::from(levels.rms[0]).powi(2),
        f64::from(levels.rms[1]).powi(2),
    );
    LevelReading {
        peak_db: level_db(max(levels.peak)),
        true_peak_dbtp: level_db(max(levels.true_peak)),
        rms_db: level_db(mean_square.sqrt()).map(|db| db + AES17_DB),
        integrated_lufs: finite(levels.integrated),
        lufs_momentary_max: levels.max_momentary.and_then(finite),
        lufs_short_term_max: levels.max_short_term.and_then(finite),
        loudness_range_lu: levels.range.and_then(finite),
    }
}

/// The wire answer of a [`LevelReport`].
#[must_use]
pub fn measured(report: &LevelReport) -> LevelsMeasured {
    LevelsMeasured {
        master: reading(&report.master),
        tracks: report
            .tracks
            .iter()
            .map(|t| TrackLevels {
                track: t.track,
                levels: reading(&t.levels),
            })
            .collect(),
        limiter_reduction_db: level_db(f64::from(report.limiter_gain)).map_or(0.0, |db| -db),
        source_errors: u32::try_from(report.source_errors).unwrap_or(u32::MAX),
    }
}

impl LevelsAnalyzer for EngineLevels {
    fn analyze(&self, doc: &Project, request: &LevelsRequest) -> Result<LevelsMeasured, CmdError> {
        let sequence = doc
            .sequences
            .get(&request.sequence)
            .ok_or_else(|| CmdError::invalid("/sequence", "the sequence is gone"))?;
        let rate = sequence.format.sample_rate;
        let (segments, mut buses) = mix_of(doc, request.sequence, request.start, request.end)
            .map_err(|e| CmdError::internal(format!("cannot evaluate the audio: {e}")))?;
        // The sequence's master gain and ceiling; the request says whether the limiter is on.
        buses.set_master(MasterParams {
            limiter: Some(request.limiter),
            ..buses.master()
        });
        let report = analyze_levels(
            &self.sources.audio(doc),
            &segments,
            &buses,
            request.start..request.end,
            rate,
            LimiterConfig::default(),
        )
        .map_err(|e| CmdError::internal(format!("cannot mix the audio: {e}")))?;
        Ok(measured(&report))
    }

    fn duck_curve(
        &self,
        doc: &Project,
        request: &cutweave_ops::audio::DuckCurveRequest,
    ) -> Result<Vec<cutweave_ops::audio::DuckBreakpoint>, CmdError> {
        self.curve(doc, request)
    }
}

impl EngineLevels {
    fn curve(
        &self,
        doc: &Project,
        request: &cutweave_ops::audio::DuckCurveRequest,
    ) -> Result<Vec<cutweave_ops::audio::DuckBreakpoint>, CmdError> {
        let sequence = doc
            .sequences
            .get(&request.sequence)
            .ok_or_else(|| CmdError::invalid("/track", "the sequence is gone"))?;
        let rate = sequence.format.sample_rate;
        let (segments, buses) = mix_of(doc, request.sequence, request.start, request.end)
            .map_err(|e| CmdError::internal(format!("cannot evaluate the audio: {e}")))?;
        let curve = cutweave_audio::duck_curve(
            &self.sources.audio(doc),
            &segments,
            &buses,
            request.track,
            request.start..request.end,
            rate,
        )
        .map_err(|e| CmdError::internal(format!("cannot mix the audio: {e}")))?;
        curve
            .points
            .iter()
            .map(|p| {
                rate.samples_to_time(p.sample)
                    .map(|t| cutweave_ops::audio::DuckBreakpoint {
                        t,
                        gr_db: p.gr_db.min(0.0),
                    })
                    .map_err(|e| CmdError::internal(format!("bad curve time: {e}")))
            })
            .collect()
    }
}

/// Loudness readings in the app's cache folder (ADR-0047): the cache crate keeps bytes, this
/// encodes the reading as JSON. A reading that does not decode is a miss.
pub(crate) struct DiskReadings {
    store: Arc<cutweave_cache::LoudnessStore>,
}

impl DiskReadings {
    pub(crate) fn new(store: Arc<cutweave_cache::LoudnessStore>) -> DiskReadings {
        DiskReadings { store }
    }
}

impl LoudnessStorage for DiskReadings {
    fn get(&self, key: &str) -> Option<LevelReading> {
        serde_json::from_slice(&self.store.get(key)?).ok()
    }

    fn put(&self, key: &str, reading: &LevelReading) {
        if let Ok(bytes) = serde_json::to_vec(reading) {
            self.store.put(key, &bytes);
        }
    }
}

/// The writes of `audio.normalize`: its commands in one batch transaction on a connection of
/// its own (like the import's), so the whole normalize is one undo step and never collides with
/// a transaction the caller has open.
pub(crate) struct EngineAudioEdits {
    handle: DocHandle,
    ctx: ActorCtx,
}

impl EngineAudioEdits {
    /// Edits submitted to `handle` as `ctx` (a connection nobody else uses).
    pub(crate) fn new(handle: DocHandle, ctx: ActorCtx) -> EngineAudioEdits {
        EngineAudioEdits { handle, ctx }
    }
}

impl AudioEdits for EngineAudioEdits {
    fn batch(
        &self,
        label: &str,
        steps: Vec<(String, serde_json::Value)>,
    ) -> Result<Vec<serde_json::Value>, CmdError> {
        let tx = self
            .handle
            .begin_tx(&self.ctx, TxKind::Batch, label)
            .wait()?
            .id;
        let run = || -> Result<Vec<serde_json::Value>, CmdError> {
            let mut out = Vec::with_capacity(steps.len());
            for (name, params) in &steps {
                let submit = Submit::new(self.ctx.clone(), name, params.clone()).in_tx(tx);
                out.push(self.handle.submit(submit).wait()?.output);
            }
            self.handle.commit_tx(&self.ctx, tx).wait()?;
            Ok(out)
        };
        let done = run();
        if done.is_err() {
            let _ = self.handle.cancel_tx(&self.ctx, tx).wait();
        }
        done
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use cutweave_model::{
        Clip, Duration, Extra, FrameRate, Item, ItemId, MediaAsset, MediaId, MediaKind, ProbeInfo,
        SampleRate, Sequence, SequenceFormat, StreamInfo, StreamKind, Track, TrackId,
    };

    use super::*;

    #[test]
    fn muted_and_unsoloed_tracks_still_reach_the_mixer() {
        let seq = SequenceId::from_u128(1);
        let format = SequenceFormat::new(640, 360, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut sequence = Sequence::new(seq, "S", format);
        let mut project = Project::new("Mix");
        for n in 0..3u128 {
            let id = TrackId::from_u128(10 + n);
            sequence.insert_track(
                usize::try_from(n).unwrap(),
                Track::new(id, TrackKind::Audio, "A"),
            );
            let clip = Clip::new(
                ItemId::from_u128(20 + n),
                MediaId::from_u128(5),
                Time::ZERO,
                Duration::from_secs(1).unwrap(),
            );
            sequence
                .track_mut(&id)
                .unwrap()
                .items
                .insert(Item::from(clip));
        }
        sequence.track_mut(&TrackId::from_u128(10)).unwrap().muted = true;
        sequence.track_mut(&TrackId::from_u128(11)).unwrap().solo = true;
        project.sequences.insert(seq, sequence);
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
        probe.duration = Some(Duration::from_secs(1).unwrap());
        let media = MediaId::from_u128(5);
        project.media.insert(
            media,
            MediaAsset::file(media, MediaKind::Audio, "/m/a.wav".to_owned(), probe),
        );
        let end = Time::from_secs(1).unwrap();
        let heard = evaluate_audio(&project, seq, Time::ZERO, end).unwrap();
        let (all, buses) = mix_of(&project, seq, Time::ZERO, end).unwrap();
        assert_eq!(heard.len(), 1, "only the solo is audible");
        assert_eq!(all.len(), 3, "the mixer gets every track");
        assert!(!buses.is_audible(TrackId::from_u128(10)));
        assert!(buses.is_audible(TrackId::from_u128(11)));
        assert!(!buses.is_audible(TrackId::from_u128(12)));
        // The document itself is untouched.
        assert!(project.sequences[&seq].tracks[&TrackId::from_u128(10)].muted);
    }

    /// An analyzer that counts how often it is asked to decode and mix, and hears −20 LUFS.
    struct Counting(std::sync::atomic::AtomicU32);

    impl LevelsAnalyzer for Counting {
        fn analyze(&self, _: &Project, _: &LevelsRequest) -> Result<LevelsMeasured, CmdError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(LevelsMeasured {
                master: LevelReading {
                    integrated_lufs: Some(-20.0),
                    true_peak_dbtp: Some(-12.0),
                    ..LevelReading::default()
                },
                tracks: Vec::new(),
                limiter_reduction_db: 0.0,
                source_errors: 0,
            })
        }
    }

    /// One audio clip of an asset whose content hash is `hash`.
    fn project_with(hash: &str) -> (Project, ItemId) {
        let seq = SequenceId::from_u128(1);
        let format = SequenceFormat::new(640, 360, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut sequence = Sequence::new(seq, "S", format);
        let track = TrackId::from_u128(10);
        sequence.insert_track(0, Track::new(track, TrackKind::Audio, "A"));
        let item = ItemId::from_u128(20);
        sequence
            .track_mut(&track)
            .unwrap()
            .items
            .insert(Item::from(Clip::new(
                item,
                MediaId::from_u128(5),
                Time::ZERO,
                Duration::from_secs(2).unwrap(),
            )));
        let mut project = Project::new("Loudness");
        project.sequences.insert(seq, sequence);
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
        probe.duration = Some(Duration::from_secs(2).unwrap());
        let media = MediaId::from_u128(5);
        let mut asset = MediaAsset::file(media, MediaKind::Audio, "/m/a.wav".to_owned(), probe);
        asset.content_hash = Some(hash.to_owned());
        project.media.insert(media, asset);
        (project, item)
    }

    /// ADR-0047: a reading is kept in the cache folder by content hash. A second measurement of an
    /// unchanged asset (also from a new cache object, as after a restart) answers without
    /// decoding; a changed asset has another hash and is measured again; a missing, unwritable or
    /// damaged cache folder only means measuring again.
    #[test]
    fn a_reading_survives_a_restart_and_a_changed_file_is_measured_again() {
        use cutweave_cache::LoudnessStore;
        use cutweave_commands::EngineCommand;
        use cutweave_ops::audio::{AnalyzeLoudness, LoudnessCache, LoudnessCtx};
        use std::sync::atomic::Ordering;

        let folder = std::env::temp_dir().join(format!("cutweave-readings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let analyzer = Arc::new(Counting(std::sync::atomic::AtomicU32::new(0)));
        let jobs = cutweave_jobs::JobManager::new(cutweave_jobs::JobConfig::default()).unwrap();
        let ask = |doc: Project, item: ItemId, store: &Arc<LoudnessStore>| {
            // A new cache object each time: the memory of the last run is gone.
            let mut ctx = LoudnessCtx {
                snapshot: Arc::new(cutweave_commands::DocSnapshot {
                    rev: cutweave_commands::Rev::ZERO,
                    committed_rev: cutweave_commands::Rev::ZERO,
                    doc,
                }),
                analyzer: Some(Arc::clone(&analyzer) as Arc<dyn LevelsAnalyzer>),
                jobs: jobs.clone(),
                cache: Arc::new(LoudnessCache::with_storage(Arc::new(DiskReadings::new(
                    Arc::clone(store),
                )))),
                edits: None,
            };
            let command: AnalyzeLoudness =
                serde_json::from_value(serde_json::json!({"item": item})).unwrap();
            let out = command.run(&mut ctx).unwrap();
            (out.items[0].integrated_lufs, out.items[0].cached)
        };
        let store = Arc::new(LoudnessStore::new(&folder));
        let (doc, item) = project_with("hash-one");

        assert_eq!(ask(doc.clone(), item, &store), (Some(-20.0), false));
        assert_eq!(analyzer.0.load(Ordering::SeqCst), 1);
        // The unchanged asset, after a restart: from the cache folder, no decode pass.
        assert_eq!(ask(doc.clone(), item, &store), (Some(-20.0), true));
        assert_eq!(
            analyzer.0.load(Ordering::SeqCst),
            1,
            "no second decode pass"
        );
        // The file changed (another content hash): measured again, not trusted.
        let (changed, item) = project_with("hash-two");
        assert_eq!(ask(changed, item, &store), (Some(-20.0), false));
        assert_eq!(analyzer.0.load(Ordering::SeqCst), 2);

        // Damaged entries are a miss and are measured again (and written back whole).
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        }
        assert_eq!(ask(doc.clone(), item, &store), (Some(-20.0), false));
        assert_eq!(analyzer.0.load(Ordering::SeqCst), 3);
        assert_eq!(ask(doc.clone(), item, &store), (Some(-20.0), true));

        // A cache folder that is missing or cannot be written never fails the command.
        let blocked = std::env::temp_dir().join(format!("cutweave-blocked-{}", std::process::id()));
        std::fs::write(&blocked, "a file where the folder should be").unwrap();
        let store = Arc::new(LoudnessStore::new(&blocked));
        assert_eq!(ask(doc.clone(), item, &store), (Some(-20.0), false));
        let store = Arc::new(LoudnessStore::new(folder.join("gone").join("deeper")));
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(ask(doc, item, &store), (Some(-20.0), false));
        let _ = std::fs::remove_file(&blocked);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
