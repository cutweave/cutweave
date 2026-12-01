// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.analyze_loudness` (WP-2E.03; arch §9): the integrated loudness and true peak of clips
//! or of the mix, the measurement `audio.normalize` and the editor's "Normalize audio…" start
//! from.
//!
//! **Nothing here decodes.** The measuring is the engine's [`LevelsAnalyzer`] (the one behind
//! `audio.get_levels`, which mixes with the export's decoders and measures with ebur128). This
//! module builds the question: a clip is measured **alone and flat**, in a transient copy of the
//! document in which every other item is gone, the clip's volume keys and fades are cleared and
//! its track and the master bus are at unity. What comes back is therefore the loudness of the
//! source as it plays at its speed, direction and pan, so a gain computed from it is absolute and
//! normalizing twice gives the same answer. The mix is measured as the tracks and their faders
//! have it, before the master gain and the limiter.
//!
//! **A job, not a new kind.** Measuring runs as a job of [`JobKind::Analysis`] labelled
//! `loudness` (the `analysis.loudness` of the work package): it decodes media, so it belongs to
//! the decode budget like the waveform stage, shows in `job.list` with progress and can be
//! cancelled. The command waits for it, so the caller still gets its answer from one call.
//!
//! **Cached by content hash.** A clip's reading is kept under a key made of the media's content
//! hash and everything that changes what it sounds like (source range, speed, direction, pan,
//! sample rate), so a repeat is answered from memory without a job and an edit that does not
//! change the sound (moving the clip, trimming the track) still hits. The cache is the engine's
//! and is not saved with the project. With a [`LoudnessStorage`] (the engine gives it one in
//! the app's cache folder, ADR-0047) a reading also survives a restart: the key holds the content
//! hash, so a changed file is measured again rather than trusted, and a storage that is missing,
//! unwritable or holds a damaged entry only means the reading is measured again, never an error.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration as WallDuration;

use cutweave_commands::{
    Annotations, CmdError, CommandSpec, Described, DocSnapshot, EngineCommand, EntryKind,
    McpExposure, Registrable, Registry, RegistryError, Scope, wire,
};
use cutweave_jobs::{JobError, JobKind, JobManager, JobSpec};
use cutweave_model::{
    Animatable, Clip, EntityKind, Fade, ItemId, MediaId, Project, SequenceId, Time, TimeInput,
    TrackId, TrackKind,
};
use serde_json::Value;

use super::levels::{GetLevels, LevelReading, LevelsAnalyzer, LevelsRequest};

/// The loudness target when none is given: the social-media and streaming-music level, and the
/// default of the Audio settings' "Normalize" preference (WP-2E.08).
pub const DEFAULT_TARGET_LUFS: f64 = -14.0;
/// The true-peak ceiling normalizing keeps, in dBTP, when none is given.
pub const DEFAULT_CEILING_DBTP: f64 = -1.0;
/// The quietest and loudest target accepted, in LUFS.
pub const TARGET_RANGE_LUFS: (f64, f64) = (-60.0, 0.0);
/// The most readings the cache keeps; it is emptied when it is full (a project rarely has more
/// distinct clips than this).
const CACHE_CAPACITY: usize = 8192;

/// Named loudness targets (the presets of the Normalize dialog).
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoudnessPreset {
    /// Social media: −14 LUFS.
    Social,
    /// Podcasts and spoken word: −16 LUFS.
    Podcast,
    /// Broadcast (EBU R 128): −23 LUFS.
    Broadcast,
    /// Music streaming: −14 LUFS.
    StreamingMusic,
}

impl LoudnessPreset {
    /// Every preset, in the order a menu shows them.
    pub const ALL: [LoudnessPreset; 4] = [
        LoudnessPreset::Social,
        LoudnessPreset::Podcast,
        LoudnessPreset::Broadcast,
        LoudnessPreset::StreamingMusic,
    ];

    /// The integrated loudness the preset aims for, in LUFS.
    #[must_use]
    pub const fn lufs(self) -> f64 {
        match self {
            LoudnessPreset::Social | LoudnessPreset::StreamingMusic => -14.0,
            LoudnessPreset::Podcast => -16.0,
            LoudnessPreset::Broadcast => -23.0,
        }
    }
}

/// Resolves a `target` and a `preset` request to LUFS: the number, the preset's, or the default
/// (never both).
///
/// # Errors
/// `Invalid` when both are given, or the number is not between −60 and 0.
pub fn resolve_target(
    target: Option<f64>,
    preset: Option<LoudnessPreset>,
) -> Result<f64, CmdError> {
    let lufs = match (target, preset) {
        (Some(_), Some(_)) => {
            return Err(CmdError::invalid(
                "/preset",
                "give a target in LUFS or a preset, not both",
            ));
        }
        (Some(t), None) => t,
        (None, Some(p)) => p.lufs(),
        (None, None) => DEFAULT_TARGET_LUFS,
    };
    if !(TARGET_RANGE_LUFS.0..=TARGET_RANGE_LUFS.1).contains(&lufs) {
        return Err(CmdError::invalid(
            "/target",
            format!(
                "the target must be between {} and {} LUFS",
                TARGET_RANGE_LUFS.0, TARGET_RANGE_LUFS.1
            ),
        ));
    }
    Ok(lufs)
}

// ----- the context -----------------------------------------------------------------------------

/// Writes the document on behalf of an engine command: the commands, in order, as **one** undo
/// step. The engine runs them on a connection of its own (like the import does), so a normalize
/// never collides with a transaction the caller has open.
pub trait AudioEdits: Send + Sync {
    /// Runs `steps` (command name and params) in one batch transaction labelled `label`: all
    /// of them or none. Returns each command's output.
    fn batch(&self, label: &str, steps: Vec<(String, Value)>) -> Result<Vec<Value>, CmdError>;
}

/// What measures: the engine's analyzer, its job manager and the cache of readings.
pub struct LoudnessCtx {
    /// The document to measure.
    pub snapshot: Arc<DocSnapshot>,
    /// The analyzer; `None` in an engine without media decoding (`Unsupported`).
    pub analyzer: Option<Arc<dyn LevelsAnalyzer>>,
    /// Where the measuring job runs.
    pub jobs: JobManager,
    /// The readings kept by content hash.
    pub cache: Arc<LoudnessCache>,
    /// Writes the document (normalize only); `None`: `Unsupported`.
    pub edits: Option<Arc<dyn AudioEdits>>,
}

/// Where readings are kept between runs of the app (ADR-0047): the engine's cache folder. Both
/// calls are best effort: a `get` that finds nothing usable answers `None`, and a `put` that
/// cannot write does nothing.
pub trait LoudnessStorage: Send + Sync {
    /// The reading stored under `key`, if an intact one is.
    fn get(&self, key: &str) -> Option<LevelReading>;

    /// Stores `reading` under `key`.
    fn put(&self, key: &str, reading: &LevelReading);
}

/// A loudness target for an export: LUFS, or the name of a preset.
#[wire]
#[serde(untagged)]
pub enum LoudnessTarget {
    /// A loudness in LUFS (`-60..=0`).
    Lufs(f64),
    /// `social`, `podcast`, `broadcast` or `streaming_music`.
    Preset(LoudnessPreset),
}

impl LoudnessTarget {
    /// The target in LUFS.
    ///
    /// # Errors
    /// `Invalid` at `pointer` when a number is outside `-60..=0`.
    pub fn lufs(&self, pointer: &str) -> Result<f64, CmdError> {
        match self {
            LoudnessTarget::Preset(p) => Ok(p.lufs()),
            LoudnessTarget::Lufs(l) if (TARGET_RANGE_LUFS.0..=TARGET_RANGE_LUFS.1).contains(l) => {
                Ok(*l)
            }
            LoudnessTarget::Lufs(_) => Err(CmdError::invalid(
                pointer,
                format!(
                    "the target must be between {} and {} LUFS",
                    TARGET_RANGE_LUFS.0, TARGET_RANGE_LUFS.1
                ),
            )),
        }
    }
}

/// Loudness readings of clips, by a key that holds the media's content hash (see the module
/// docs).
#[derive(Default)]
pub struct LoudnessCache {
    entries: Mutex<HashMap<String, LevelReading>>,
    storage: Option<Arc<dyn LoudnessStorage>>,
}

impl std::fmt::Debug for LoudnessCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoudnessCache").finish_non_exhaustive()
    }
}

impl LoudnessCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> LoudnessCache {
        LoudnessCache::default()
    }

    /// An empty cache that also keeps its readings in `storage` and looks there on a miss.
    #[must_use]
    pub fn with_storage(storage: Arc<dyn LoudnessStorage>) -> LoudnessCache {
        LoudnessCache {
            entries: Mutex::new(HashMap::new()),
            storage: Some(storage),
        }
    }

    fn get(&self, key: &str) -> Option<LevelReading> {
        let held = {
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries.get(key).copied()
        };
        if held.is_some() {
            return held;
        }
        let stored = self.storage.as_ref()?.get(key)?;
        self.remember(key.to_owned(), stored);
        Some(stored)
    }

    fn remember(&self, key: String, reading: LevelReading) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= CACHE_CAPACITY {
            entries.clear();
        }
        entries.insert(key, reading);
    }

    fn put(&self, key: String, reading: LevelReading) {
        if let Some(storage) = &self.storage {
            storage.put(&key, &reading);
        }
        self.remember(key, reading);
    }

    /// How many readings are kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether nothing is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ----- what is measured ------------------------------------------------------------------------

/// One thing to measure.
#[derive(Clone, Debug)]
pub(crate) enum Subject {
    /// A clip alone and flat.
    Clip { sequence: SequenceId, item: ItemId },
    /// The mix of a range, before the master gain and limiter.
    Mix(LevelsRequest),
}

/// Where the measuring job leaves its readings (by position in the request) or its error.
type Slot = Arc<Mutex<Option<Result<Vec<(usize, LevelReading)>, CmdError>>>>;

/// A reading and whether it came from the cache.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    pub(crate) levels: LevelReading,
    pub(crate) cached: bool,
}

/// The audio clip `id` names, or its linked sound when it is a picture clip: what is measured
/// and normalized. Returns the clip's sequence, track and the clip.
pub(crate) fn audible_clip<'a>(
    doc: &'a Project,
    pointer: &str,
    id: ItemId,
) -> Result<(SequenceId, TrackId, &'a Clip), CmdError> {
    let found = doc
        .find_item(&id)
        .ok_or_else(|| CmdError::not_found(EntityKind::Item, id))?;
    let clip = found
        .item
        .as_clip()
        .ok_or_else(|| CmdError::unsupported("only clips have audio"))?;
    if found.track.kind == TrackKind::Audio {
        return Ok((found.sequence.id, found.track.id, clip));
    }
    // A picture clip has no sound of its own: its linked partner on an audio track does.
    if let Some(group) = clip.linked_group {
        for track in found.sequence.tracks_in_order() {
            if track.kind != TrackKind::Audio {
                continue;
            }
            for (_, other) in track.items.iter_by_id() {
                if let Some(c) = other.as_clip()
                    && c.linked_group == Some(group)
                    && c.media == clip.media
                {
                    return Ok((found.sequence.id, track.id, c));
                }
            }
        }
    }
    Err(CmdError::invalid(
        pointer,
        format!(
            "item `{id}` is on a {} track and has no linked sound on an audio track; use \
             audio.extract first",
            found.track.kind
        ),
    ))
}

/// `doc` with only `item` left on the timeline and everything that shapes its level at unity.
fn isolated(doc: &Project, sequence: SequenceId, item: ItemId) -> Option<Project> {
    let mut copy = doc.clone();
    let seq = copy.sequences.get_mut(&sequence)?;
    let tracks: Vec<TrackId> = seq.tracks.keys().copied().collect();
    for id in tracks {
        let track = seq.track_mut(&id)?;
        let others: Vec<ItemId> = track
            .items
            .iter_by_id()
            .map(|(other, _)| *other)
            .filter(|other| *other != item)
            .collect();
        for other in others {
            track.items.remove(&other);
        }
        track.muted = false;
        track.solo = false;
        track.gain = Animatable::from(0.0);
        track.pan = 0.0;
        track.items.update(&item, |i| {
            if let Some(clip) = i.as_clip_mut() {
                clip.audio.gain = Animatable::from(0.0);
                clip.audio.fade_in = Fade::default();
                clip.audio.fade_out = Fade::default();
            }
        });
    }
    seq.mix = None;
    Some(copy)
}

/// What a clip sounds like, as a cache key: the media's content hash (its path when it has
/// none) and every clip setting that changes the sound.
fn clip_key(doc: &Project, sequence: SequenceId, clip: &Clip) -> Option<String> {
    let media = doc.media.get(&clip.media)?;
    let identity = media
        .content_hash
        .as_deref()
        .or(media.path_abs.as_deref())?;
    let rate = doc.sequences.get(&sequence)?.format.sample_rate;
    Some(format!(
        "clip|{identity}|{:?}|{}|{:?}|{:?}|{}|{:?}|{rate:?}|{}",
        clip.source_in,
        clip.duration.flicks(),
        clip.speed,
        clip.freeze,
        clip.reverse,
        clip.audio.pan,
        clip.enabled,
    ))
}

fn measure_clip(
    doc: &Project,
    analyzer: &dyn LevelsAnalyzer,
    sequence: SequenceId,
    item: ItemId,
) -> Result<LevelReading, CmdError> {
    let (_, _, clip) = audible_clip(doc, "/items", item)?;
    let flat = isolated(doc, sequence, clip.id)
        .ok_or_else(|| CmdError::invalid("/items", "the sequence is gone"))?;
    let end = Time::from_flicks(clip.start.flicks() + clip.duration.flicks())
        .map_err(|_| CmdError::invalid("/items", "the clip ends past the timeline's limit"))?;
    let measured = analyzer.analyze(
        &flat,
        &LevelsRequest {
            sequence,
            start: clip.start,
            end,
            limiter: false,
        },
    )?;
    if measured.source_errors > 0 {
        return Err(CmdError::invalid(
            "/items",
            format!(
                "the sound of item `{}` could not be decoded (is the file missing?)",
                clip.id
            ),
        ));
    }
    Ok(measured.master)
}

fn measure_mix(
    doc: &Project,
    analyzer: &dyn LevelsAnalyzer,
    request: &LevelsRequest,
) -> Result<LevelReading, CmdError> {
    let mut flat = doc.clone();
    if let Some(seq) = flat.sequences.get_mut(&request.sequence) {
        seq.mix = None;
    }
    let measured = analyzer.analyze(
        &flat,
        &LevelsRequest {
            limiter: false,
            ..*request
        },
    )?;
    if measured.source_errors > 0 {
        return Err(CmdError::invalid(
            "/sequence",
            "some of the sound could not be decoded (is a file missing?)",
        ));
    }
    Ok(measured.master)
}

/// Measures `subjects` as a job of kind `analysis` labelled `loudness` (clips already in the
/// cache are answered without one) and returns their readings in order.
pub(crate) fn measure(
    ctx: &LoudnessCtx,
    subjects: &[Subject],
    media: Option<MediaId>,
) -> Result<Vec<Reading>, CmdError> {
    let doc = &ctx.snapshot.doc;
    let keys: Vec<Option<String>> = subjects
        .iter()
        .map(|s| match s {
            Subject::Clip { sequence, item } => audible_clip(doc, "/items", *item)
                .ok()
                .and_then(|(_, _, clip)| clip_key(doc, *sequence, clip)),
            Subject::Mix(_) => None,
        })
        .collect();
    let mut out: Vec<Option<Reading>> = keys
        .iter()
        .map(|k| {
            k.as_deref()
                .and_then(|k| ctx.cache.get(k))
                .map(|levels| Reading {
                    levels,
                    cached: true,
                })
        })
        .collect();
    if out.iter().all(Option::is_some) {
        return Ok(out.into_iter().flatten().collect());
    }
    let analyzer = ctx.analyzer.clone().ok_or_else(|| {
        CmdError::unsupported(
            "measuring loudness needs the media subsystem (decoders), which this engine does \
             not run",
        )
    })?;
    let missing: Vec<(usize, Subject, Option<String>)> = subjects
        .iter()
        .enumerate()
        .filter(|(i, _)| out[*i].is_none())
        .map(|(i, s)| (i, s.clone(), keys[i].clone()))
        .collect();
    let slot: Slot = Arc::new(Mutex::new(None));
    let job_slot = Arc::clone(&slot);
    let snapshot = Arc::clone(&ctx.snapshot);
    let cache = Arc::clone(&ctx.cache);
    let mut spec = JobSpec::new(JobKind::Analysis, "loudness");
    spec.media_id = media;
    let total = missing.len();
    let handle = ctx.jobs.submit(spec, move |job| {
        let mut done = Vec::with_capacity(total);
        for (n, (index, subject, key)) in missing.into_iter().enumerate() {
            job.check()?;
            job.progress(
                f64::from(u32::try_from(n).unwrap_or(u32::MAX))
                    / f64::from(u32::try_from(total.max(1)).unwrap_or(u32::MAX)),
                Some("loudness"),
            );
            let reading = match &subject {
                Subject::Clip { sequence, item } => {
                    measure_clip(&snapshot.doc, &*analyzer, *sequence, *item)
                }
                Subject::Mix(request) => measure_mix(&snapshot.doc, &*analyzer, request),
            };
            match reading {
                Ok(levels) => {
                    if let Some(key) = key {
                        cache.put(key, levels);
                    }
                    done.push((index, levels));
                }
                Err(e) => {
                    let message = e.message();
                    *job_slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Err(e));
                    return Err(JobError::failed(message));
                }
            }
        }
        job.progress(1.0, Some("loudness"));
        *job_slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(Ok(done));
        Ok(())
    });
    loop {
        match handle.wait(WallDuration::from_millis(250)) {
            Some(info) if !info.state.is_terminal() => {}
            _ => break,
        }
    }
    let result = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    match result {
        Some(Ok(done)) => {
            for (index, levels) in done {
                out[index] = Some(Reading {
                    levels,
                    cached: false,
                });
            }
            Ok(out.into_iter().flatten().collect())
        }
        Some(Err(e)) => Err(e),
        None => Err(CmdError::internal("the loudness analysis was cancelled")),
    }
}

// ----- audio.analyze_loudness ------------------------------------------------------------------

/// The loudness of one clip, measured alone.
#[wire]
pub struct ClipLoudness {
    /// The clip measured: the item asked for, or the sound linked to it when that is a picture.
    pub item: ItemId,
    /// Its media.
    pub media: MediaId,
    /// Integrated loudness in LUFS (EBU R 128 / ITU-R BS.1770); null when it is silent (below
    /// the −70 LUFS gate).
    pub integrated_lufs: Option<f64>,
    /// True peak in dBTP at unity gain; null when silent.
    pub true_peak_dbtp: Option<f64>,
    /// Loudness range in LU; null when too short or silent.
    pub loudness_range_lu: Option<f64>,
    /// Answered from the cache (no decoding).
    pub cached: bool,
}

/// The loudness of the mix over a range.
#[wire]
pub struct MixLoudness {
    /// The sequence.
    pub sequence: SequenceId,
    /// Range start (flicks).
    #[serde(rename = "in")]
    pub start: Time,
    /// Range end, exclusive.
    #[serde(rename = "out")]
    pub end: Time,
    /// Integrated loudness in LUFS before the master gain and limiter; null when silent.
    pub integrated_lufs: Option<f64>,
    /// True peak in dBTP before the master gain and limiter; null when silent.
    pub true_peak_dbtp: Option<f64>,
    /// Loudness range in LU; null when too short or silent.
    pub loudness_range_lu: Option<f64>,
}

/// Result of `audio.analyze_loudness`.
#[wire]
pub struct AnalyzeLoudnessOutput {
    /// The clips, in the order asked (with `item` or `items`).
    pub items: Vec<ClipLoudness>,
    /// The mix of the range (without `item` and `items`).
    pub mix: Option<MixLoudness>,
}

/// Measures loudness: of clips (`item` or `items`; each alone at its own settings, volume keys
/// and fades aside) or, without them, of the whole mix over `in`..`out` of `sequence` as the
/// tracks have it, before the master gain and limiter. Gives integrated loudness (LUFS), true
/// peak (dBTP) and loudness range (LU); silent audio reads null. A picture clip is measured by
/// its linked sound. Runs as a background `analysis` job labelled `loudness` and waits for it;
/// a clip measured before (same media content, range, speed, pan) is answered at once from the
/// cache. Read-only: `audio.normalize` is the command that changes gain.
///
/// Every reading here is **before the master gain and limiter**, which is what makes a gain
/// computed from it absolute. To read the mix as an export would hear it, and so to check that a
/// `master_gain` normalize met its target, use `audio.get_levels`: after such a normalize the
/// two queries differ by the master gain that was written.
#[wire]
pub struct AnalyzeLoudness {
    /// One clip.
    #[serde(default)]
    pub item: Option<ItemId>,
    /// Clips to measure.
    #[serde(default)]
    pub items: Option<Vec<ItemId>>,
    /// Sequence of the mix; optional when the project has one.
    #[serde(default)]
    pub sequence: Option<SequenceId>,
    /// Mix range start: flicks, "2.5s", "f:60" or a timecode (default: 0).
    #[serde(default, rename = "in", alias = "start")]
    pub start: Option<TimeInput>,
    /// Mix range end, exclusive (default: the sequence end).
    #[serde(default, rename = "out", alias = "end")]
    pub end: Option<TimeInput>,
}

impl Described for AnalyzeLoudness {
    const SPEC: CommandSpec = CommandSpec {
        name: "audio.analyze_loudness",
        summary: "Measure the integrated loudness (LUFS) and true peak of clips, or of the mix before the master gain, cached",
        kind: EntryKind::Engine,
        undoable: false,
        view: false,
        scope: Scope::Any,
        mcp: McpExposure::Catalog,
        annotations: Annotations {
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type: "AnalyzeLoudness",
    };
}

impl Registrable for AnalyzeLoudness {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<AnalyzeLoudness>().map(drop)
    }
}

/// The clips an `item`/`items` pair names (`None`: neither was given).
pub(crate) fn requested_items(
    item: Option<ItemId>,
    items: Option<&[ItemId]>,
) -> Result<Option<Vec<ItemId>>, CmdError> {
    let mut all: Vec<ItemId> = Vec::new();
    if let Some(i) = item {
        all.push(i);
    }
    if let Some(list) = items {
        all.extend(list.iter().copied());
    }
    if item.is_none() && items.is_none() {
        return Ok(None);
    }
    if all.is_empty() {
        return Err(CmdError::invalid("/items", "give at least one item"));
    }
    let mut seen = std::collections::BTreeSet::new();
    all.retain(|i| seen.insert(*i));
    Ok(Some(all))
}

fn clip_loudness(clip: &Clip, reading: Reading) -> ClipLoudness {
    ClipLoudness {
        item: clip.id,
        media: clip.media,
        integrated_lufs: reading.levels.integrated_lufs,
        true_peak_dbtp: reading.levels.true_peak_dbtp,
        loudness_range_lu: reading.levels.loudness_range_lu,
        cached: reading.cached,
    }
}

impl EngineCommand for AnalyzeLoudness {
    type Context = LoudnessCtx;
    type Output = AnalyzeLoudnessOutput;

    fn run(&self, ctx: &mut LoudnessCtx) -> Result<AnalyzeLoudnessOutput, CmdError> {
        let doc = &ctx.snapshot.doc;
        if let Some(items) = requested_items(self.item, self.items.as_deref())? {
            let mut subjects = Vec::with_capacity(items.len());
            let mut clips = Vec::with_capacity(items.len());
            for id in &items {
                let (sequence, _, clip) = audible_clip(doc, "/items", *id)?;
                subjects.push(Subject::Clip {
                    sequence,
                    item: clip.id,
                });
                clips.push(clip);
            }
            let media = (clips.len() == 1).then(|| clips[0].media);
            let readings = measure(ctx, &subjects, media)?;
            return Ok(AnalyzeLoudnessOutput {
                items: clips
                    .into_iter()
                    .zip(readings)
                    .map(|(clip, reading)| clip_loudness(clip, reading))
                    .collect(),
                mix: None,
            });
        }
        let request = GetLevels {
            sequence: self.sequence,
            start: self.start,
            end: self.end,
            limiter: Some(false),
        }
        .request(doc)?;
        let reading = measure(ctx, &[Subject::Mix(request)], None)?.remove(0);
        Ok(AnalyzeLoudnessOutput {
            items: Vec::new(),
            mix: Some(MixLoudness {
                sequence: request.sequence,
                start: request.start,
                end: request.end,
                integrated_lufs: reading.levels.integrated_lufs,
                true_peak_dbtp: reading.levels.true_peak_dbtp,
                loudness_range_lu: reading.levels.loudness_range_lu,
            }),
        })
    }
}
