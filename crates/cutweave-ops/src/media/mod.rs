// SPDX-License-Identifier: GPL-3.0-or-later
//! The `media` namespace (WP-1B.05, WP-1D.07; arch §5.1, §7): `media.register`,
//! `media.import`, `media.import_sequence` (WP-2F.05c, ADR-0035: [`sequence`]), `media.list`,
//! `media.remove`, and the `media.indexed` /
//! `media.analysis_failed` events of background analysis (which never mutates the document);
//! the proxy commands of WP-2F.01 ([`proxy`]); the folders of the bin (WP-2F.07, ADR-0020:
//! [`folders`]); relinking missing media (WP-2F.03: [`relink`]); slideshows and frames saved
//! to the bin (WP-2F.05d, ADR-0035: [`slideshow`], [`frame`]); tags, ratings, notes and
//! collections (WP-2F.06a, ADR-0036: [`tags`], [`collections`]).
//!
//! **Import (arch §7, R21).** `media.import` returns `media_ids` synchronously: it checks the
//! caller's path allowlist, probes the files through a [`MediaProbe`] (in parallel, each with a
//! timeout; [`ImportPolicy`]) and registers the readable ones with `media.register` in one
//! transaction through a [`MediaSink`]; unreadable files are reported in `failed[]`. It then
//! queues background analysis jobs for the new assets ([`Analyzer`], [`AnalysisStage`]) and
//! returns their `job_ids`, which callers await with `job.wait`. It runs against an
//! [`ImportCtx`], so the engine decides how registrations are committed and who may read
//! which folders. With `copy_to_project` (WP-2F.04c) each new file is first copied into the
//! project's `media/` folder ([`on_import`](crate::project::collect::on_import)) and
//! registered there.

mod analysis;
pub mod collections;
mod extract_audio;
mod find;
pub mod folders;
mod frame;
pub(crate) mod policy;
mod probe;
pub mod proxy;
pub mod relink;
mod sequence;
mod slideshow;
pub mod tags;
mod tree;
mod walk;

use std::{cmp::Ordering, sync::Arc};

use cutweave_commands::{
    CmdError, Command, EngineCommand, Query, QueryCtx, QuotedText, Registry, RegistryError, Tx,
    command, query, wire,
};
use cutweave_jobs::JobId;
use cutweave_model::{
    Duration, FolderId, FrameRate, ImageSequence, MediaAsset, MediaId, MediaKind, ProbeInfo,
    Project, StreamKind,
};

pub use analysis::{
    AnalysisInput, AnalysisSink, AnalysisStage, AnalysisStages, Analyzer, EVENTS,
    MediaAnalysisFailed, MediaEvent, MediaImportProgress, MediaIndexed, StageError,
};
pub use collections::{
    CollectionDeleted, CollectionFilterSet, CollectionNamed, CollectionSummary, CollectionType,
    MediaAddToCollection, MediaAddedToCollection, MediaCreateCollection, MediaDeleteCollection,
    MediaListCollections, MediaListCollectionsOutput, MediaRemoveFromCollection,
    MediaRemovedFromCollection, MediaRenameCollection, MediaSetCollectionFilter,
};
pub use extract_audio::{
    MediaExtractAudio, MediaExtractAudioOutput, SoundFormat, SoundWriter, WrittenSound, sound_label,
};
pub use find::{
    Keyed, MAX_FILTER_TEXT_CHARS, Matcher, MediaFilter, MediaSort, MediaSortBy, MediaSortOrder,
    asset_name, collection_members, compare, find_collection, fold, folder_scope, is_problem,
    needs_used, used_media,
};
pub use folders::{
    FolderContents, FolderRenamed, FolderSummary, MediaCreateFolder, MediaDeleteFolder,
    MediaFolderCreated, MediaFolderDeleted, MediaFolderRenamed, MediaListFolders,
    MediaListFoldersOutput, MediaMove, MediaMoved, MediaRename, MediaRenameFolder, MediaRenamed,
    OnConflict, find_folder, unique_folder_name,
};
pub use frame::{
    FrameGrabber, FrameOf, FrameRegistered, GrabbedFrame, MediaImportFrame, MediaImportFrameOutput,
    frame_label, has_frames, register_frame,
};
pub use policy::{
    AllowedRoots, DEFAULT_PROBE_PARALLELISM, DEFAULT_PROBE_TIMEOUT, ImportPolicy,
    OUTSIDE_ROOTS_HINT,
};
pub use probe::{FakeProbe, MediaProbe, ProbeError, Probed};
pub use proxy::{ImportProxy, ProxyService};
pub use relink::{
    DiskFiles, FolderFiles, MAX_RELINK_FILES, MAX_RELINK_MEDIA, MediaFindMissing,
    MediaFindMissingOutput, MediaLocationSet, MediaRelink, MediaRelinkFolder,
    MediaRelinkFolderOutput, MediaSetLocation, MediaStatus, MemoryFiles, MissingMedia, RelinkCtx,
    RelinkFiles, RelinkMatch, RelinkSink, Relinked, relocate_batch,
};
pub use sequence::{MediaImportSequence, MediaImportSequenceOutput};
pub(crate) use slideshow::announce;
pub use slideshow::{
    MediaImportImagesAsSlideshow, MediaSlideshowOutput, SlideshowBatch, SlideshowOrder,
    SlideshowPlaced, SlideshowSteps, place_slideshow,
};
pub use tags::{
    MAX_TAG_MEDIA, MAX_TAGS_PER_CALL, MediaAddTags, MediaListTags, MediaListTagsOutput,
    MediaNoteSet, MediaRemoveTags, MediaRenameTag, MediaSetNote, MediaSetRating, MediaTagged,
    TagCount,
};
pub use tree::{MediaRegisterTree, MediaTreeRegistered, TreeEntry};
pub use walk::{MAX_IMPORT_FILES, MAX_WALK_DEPTH};

use crate::audio::{Recorder, RecordingBatch, RecordingPlaced};
use crate::detail::{Detail, present};
use crate::project::collect::on_import::{
    CopyOutcome, ImportedFile, ProjectFolder, copy_into_project,
};
use crate::util::check_abs_path;

/// Most files one `media.import` call accepts.
pub const MAX_IMPORT_PATHS: usize = 256;
/// Default and largest page size of `media.list`.
pub const DEFAULT_LIST_LIMIT: u32 = 50;
/// Largest page size of `media.list`.
pub const MAX_LIST_LIMIT: u32 = 500;
/// Longest accepted content hash.
pub const MAX_HASH_CHARS: usize = 128;

/// Registers the `media.*` commands and queries.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<MediaRegister>()?
        .register::<MediaImport>()?
        .register::<MediaImportSequence>()?
        .register::<MediaRegisterTree>()?
        .register::<MediaList>()?
        .register::<MediaRemove>()?
        .register::<MediaImportImagesAsSlideshow>()?
        .register::<MediaImportFrame>()?
        .register::<MediaExtractAudio>()?;
    folders::register(registry)?;
    tags::register(registry)?;
    collections::register(registry)?;
    relink::register(registry)?;
    proxy::register(registry)
}

/// The kind a probe result describes: pictures with a duration are video, pictures without
/// one are stills, sound alone is audio. `None` if there is nothing playable.
#[must_use]
pub fn kind_of_probe(probe: &ProbeInfo) -> Option<MediaKind> {
    let has = |k| probe.streams.iter().any(|s| s.kind == k);
    if has(StreamKind::Video) {
        Some(if probe.duration.is_some() {
            MediaKind::Video
        } else {
            MediaKind::Image
        })
    } else if has(StreamKind::Audio) || probe.audio.is_some() {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

/// Whether a video file also carries sound (so inserting it creates a linked audio clip).
#[must_use]
pub fn has_audio_stream(media: &MediaAsset) -> bool {
    media.kind == MediaKind::Video
        && (media.probe.audio.is_some()
            || media
                .probe
                .streams
                .iter()
                .any(|s| s.kind == StreamKind::Audio))
}

// ----- media.register ------------------------------------------------------------------------

/// Result of `media.register`.
#[wire]
#[derive(Copy)]
pub struct MediaRegistered {
    /// The asset: the new one, or the existing one with the same content hash.
    pub media_id: MediaId,
    /// What the asset is.
    pub kind: MediaKind,
    /// `false` when an asset with the same content hash already existed and nothing changed.
    pub created: bool,
}

/// Registers a probed media file. Internal plumbing of `media.import` and the import job
/// (WP-1D.07): the kind (video, audio or image) derives from the probe streams. If an asset
/// with the same `content_hash` already exists it is returned unchanged (`created: false`,
/// and it stays in its folder).
#[command(
    name = "media.register",
    summary = "Register a probed media file (used by import; deduplicates by content hash)",
    undoable,
    mcp = "hidden",
    annotations(destructive = false, idempotent = true)
)]
pub struct MediaRegister {
    /// ID for the new asset; minted by the engine when absent. Must not exist yet.
    pub media_id: Option<MediaId>,
    /// Absolute path of the file.
    pub path: String,
    /// What probing found.
    pub probe: ProbeInfo,
    /// Content hash used to relink and deduplicate (non-empty, no whitespace).
    pub content_hash: String,
    /// The folder of the bin to put the new asset in; absent: the top level.
    pub folder: Option<FolderId>,
    /// For an image sequence (ADR-0035): the run. `path` is then its first picture and `probe`
    /// the picture with the run's duration and frame rate; the asset's kind is
    /// `image_sequence`. Absent for every other file.
    pub image_sequence: Option<ImageSequence>,
}

fn check_hash(hash: &str) -> Result<(), CmdError> {
    if hash.is_empty() || hash.len() > MAX_HASH_CHARS || hash.chars().any(char::is_whitespace) {
        return Err(CmdError::invalid(
            "/content_hash",
            format!("the hash must be 1..={MAX_HASH_CHARS} characters without whitespace"),
        ));
    }
    Ok(())
}

fn by_hash<'a>(doc: &'a Project, hash: &str) -> Option<&'a MediaAsset> {
    doc.media
        .values()
        .find(|m| m.content_hash.as_deref() == Some(hash))
}

impl MediaRegister {
    /// What the probe says the file is, after the checks a registration must pass (an absolute
    /// path, a usable content hash, and a stream this editor plays).
    pub(crate) fn kind(&self) -> Result<MediaKind, CmdError> {
        check_abs_path("/path", &self.path)?;
        check_hash(&self.content_hash)?;
        if let Some(d) = self.probe.duration
            && d.is_zero()
        {
            return Err(CmdError::invalid(
                "/probe/duration",
                "the duration must be positive",
            ));
        }
        if !matches!(self.probe.rotation, 0 | 90 | 180 | 270) {
            return Err(CmdError::invalid(
                "/probe/rotation",
                "the rotation must be 0, 90, 180 or 270",
            ));
        }
        if let Some(run) = &self.image_sequence {
            if let Some(problem) = run.problem() {
                return Err(CmdError::invalid("/image_sequence", problem));
            }
            if !self
                .probe
                .streams
                .iter()
                .any(|s| s.kind == StreamKind::Video)
            {
                return Err(CmdError::invalid(
                    "/probe/streams",
                    "the first file of the run is not a picture",
                ));
            }
            if self.probe.duration != run.duration() || self.probe.fps != Some(run.fps) {
                return Err(CmdError::invalid(
                    "/probe/duration",
                    "the probe of an image sequence must have the run's duration (count / fps) \
                     and frame rate",
                ));
            }
            return Ok(MediaKind::ImageSequence);
        }
        kind_of_probe(&self.probe).ok_or_else(|| {
            CmdError::invalid(
                "/probe/streams",
                "the file has no video or audio stream, so it cannot be used as media",
            )
        })
    }
}

impl Command for MediaRegister {
    type Output = MediaRegistered;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        self.kind()?;
        if let Some(folder) = self.folder {
            folders::find_folder(ctx.doc(), folder)?;
        }
        if let Some(id) = self.media_id
            && ctx.doc().media.contains_key(&id)
            && by_hash(ctx.doc(), &self.content_hash).is_none_or(|m| m.id != id)
        {
            return Err(CmdError::invalid(
                "/media_id",
                format!("media `{id}` already exists"),
            ));
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<MediaRegistered, CmdError> {
        self.validate(&tx.query_ctx())?;
        let kind = self.kind()?;
        if let Some(existing) = by_hash(tx.doc(), &self.content_hash) {
            return Ok(MediaRegistered {
                media_id: existing.id,
                kind: existing.kind,
                created: false,
            });
        }
        let id = match self.media_id {
            Some(id) => id,
            None => tx.new_id(),
        };
        let mut media = match &self.image_sequence {
            Some(run) => {
                MediaAsset::image_sequence(id, self.path.clone(), run.clone(), self.probe.clone())
            }
            None => MediaAsset::file(id, kind, self.path.clone(), self.probe.clone()),
        };
        media.content_hash = Some(self.content_hash.clone());
        media.folder = self.folder;
        tx.insert_media(&media)?;
        Ok(MediaRegistered {
            media_id: id,
            kind,
            created: true,
        })
    }
}

/// Applies `batch` in order inside `tx` and returns each result. For [`MediaSink`]
/// implementations: the engine runs it in one transaction, so the import is one undo step. A
/// failing entry fails the batch (the caller cancels the transaction).
pub fn register_batch(
    tx: &mut Tx<'_>,
    batch: &[MediaRegister],
) -> Result<Vec<MediaRegistered>, CmdError> {
    batch
        .iter()
        .enumerate()
        .map(|(i, r)| {
            r.validate(&tx.query_ctx())
                .and_then(|()| r.apply(tx))
                .map_err(|e| match e {
                    CmdError::Invalid { path, msg, .. } => {
                        CmdError::invalid(format!("/paths/{i}{path}"), msg)
                    }
                    other => other,
                })
        })
        .collect()
}

// ----- media.import --------------------------------------------------------------------------

/// Applies registrations produced by `media.import`: the engine implements it by running
/// [`register_batch`] in one document transaction on the doc actor.
pub trait MediaSink: Send {
    /// Registers `batch` atomically (all or none) and returns one result per entry.
    fn register(&mut self, batch: Vec<MediaRegister>) -> Result<Vec<MediaRegistered>, CmdError>;

    /// Registers `tree` atomically: the files and the bin folders that mirror their
    /// directories (`media.register_tree`, WP-2F.09). A sink that cannot create folders keeps
    /// this default, which refuses.
    fn register_tree(&mut self, tree: MediaRegisterTree) -> Result<MediaTreeRegistered, CmdError> {
        let _ = tree;
        Err(CmdError::internal(
            "this media sink cannot create bin folders (import with keep_structure off)",
        ))
    }

    /// Registers the pictures of a slideshow and inserts them on a track, atomically
    /// (`media.import_images_as_slideshow`, WP-2F.05d): run [`place_slideshow`] in one
    /// transaction. A sink that cannot edit the timeline keeps this default, which refuses.
    fn slideshow(&mut self, batch: SlideshowBatch) -> Result<SlideshowPlaced, CmdError> {
        let _ = batch;
        Err(CmdError::internal(
            "this media sink cannot place a slideshow on the timeline",
        ))
    }

    /// Registers a recorded take and places its clip, atomically (`audio.record_stop`,
    /// WP-2E.04): run [`place_recording`](crate::audio::place_recording) in one transaction. A
    /// sink that cannot edit the timeline keeps this default, which refuses.
    fn recording(&mut self, batch: RecordingBatch) -> Result<RecordingPlaced, CmdError> {
        let _ = batch;
        Err(CmdError::internal(
            "this media sink cannot place a recording on the timeline",
        ))
    }

    /// Registers the picture of `media.import_frame` and gives it the bin name `name`,
    /// atomically ([`register_frame`]). A sink that cannot rename keeps this default, which
    /// refuses.
    fn register_frame(
        &mut self,
        register: MediaRegister,
        name: String,
    ) -> Result<FrameRegistered, CmdError> {
        let _ = (register, name);
        Err(CmdError::internal(
            "this media sink cannot register an imported frame",
        ))
    }
}

/// What `media.import` runs against (the [`EngineCommand::Context`]). The engine builds one
/// per call, with the caller's [`ImportPolicy`].
pub struct ImportCtx {
    /// Reads the files.
    pub prober: Arc<dyn MediaProbe>,
    /// Commits the registrations.
    pub sink: Box<dyn MediaSink>,
    /// The caller's allowlist, the probe timeout and parallelism.
    pub policy: ImportPolicy,
    /// Queues background analysis of new assets; `None` queues nothing.
    pub analysis: Option<Analyzer>,
    /// Queues the proxies the policy wants (WP-2F.01); `None` makes none.
    pub proxies: Option<Arc<dyn ProxyService>>,
    /// Where `media.import_progress` goes; `None` announces nothing.
    pub events: Option<Arc<dyn AnalysisSink>>,
    /// Renders and stores the frames of `media.import_frame`; `None`: no renderer.
    pub frames: Option<Arc<dyn FrameGrabber>>,
    /// Decodes and stores the sounds of `media.extract_audio`; `None`: no decoders.
    pub sounds: Option<Arc<dyn SoundWriter>>,
    /// The frame rate of the sequence the editor shows: what `media.import_sequence` gives a
    /// run when the caller names no `fps` (`None`: 30).
    pub sequence_fps: Option<FrameRate>,
    /// The open project's folder, where `copy_to_project` copies to; `None` for an untitled
    /// document, which has no folder.
    pub project: Option<ProjectFolder>,
    /// Stops the take of `audio.record_stop` (WP-2E.04); `None`: no audio subsystem.
    pub recorder: Option<Arc<dyn Recorder>>,
}

impl ImportCtx {
    /// A context from a prober and a sink, with the default (unrestricted) policy and no
    /// analysis.
    #[must_use]
    pub fn new(prober: Arc<dyn MediaProbe>, sink: Box<dyn MediaSink>) -> ImportCtx {
        ImportCtx {
            prober,
            sink,
            policy: ImportPolicy::default(),
            analysis: None,
            proxies: None,
            events: None,
            frames: None,
            sounds: None,
            sequence_fps: None,
            project: None,
            recorder: None,
        }
    }

    /// The same context, stopping the take of `audio.record_stop` through `recorder`.
    #[must_use]
    pub fn with_recorder(mut self, recorder: Option<Arc<dyn Recorder>>) -> ImportCtx {
        self.recorder = recorder;
        self
    }

    /// The same context, rendering the frames of `media.import_frame` through `frames`.
    #[must_use]
    pub fn with_frames(mut self, frames: Arc<dyn FrameGrabber>) -> ImportCtx {
        self.frames = Some(frames);
        self
    }

    /// The same context, writing the sounds of `media.extract_audio` through `sounds`.
    #[must_use]
    pub fn with_sounds(mut self, sounds: Arc<dyn SoundWriter>) -> ImportCtx {
        self.sounds = Some(sounds);
        self
    }

    /// The same context with the open project's folder (for `copy_to_project`).
    #[must_use]
    pub fn with_project(mut self, project: Option<ProjectFolder>) -> ImportCtx {
        self.project = project;
        self
    }

    /// The same context with the frame rate of the sequence the editor shows.
    #[must_use]
    pub fn with_sequence_fps(mut self, fps: Option<FrameRate>) -> ImportCtx {
        self.sequence_fps = fps;
        self
    }

    /// The same context with `policy`.
    #[must_use]
    pub fn with_policy(mut self, policy: ImportPolicy) -> ImportCtx {
        self.policy = policy;
        self
    }

    /// The same context, queueing analysis jobs through `analyzer`.
    #[must_use]
    pub fn with_analysis(mut self, analyzer: Analyzer) -> ImportCtx {
        self.analysis = Some(analyzer);
        self
    }

    /// The same context, announcing `media.import_progress` through `events`.
    #[must_use]
    pub fn with_events(mut self, events: Arc<dyn AnalysisSink>) -> ImportCtx {
        self.events = Some(events);
        self
    }

    /// The same context, queueing proxies through `proxies`.
    #[must_use]
    pub fn with_proxies(mut self, proxies: Arc<dyn ProxyService>) -> ImportCtx {
        self.proxies = Some(proxies);
        self
    }
}

/// One imported file.
#[wire]
pub struct ImportedMedia {
    /// The path as requested.
    pub path: String,
    /// The asset; an existing one if the same content was imported before.
    pub media_id: MediaId,
    /// What the asset is.
    pub kind: MediaKind,
    /// `true` when the content was already in the project and nothing was added.
    pub duplicate: bool,
    /// Whether a proxy (a small copy the preview scrubs, WP-2F.01) was queued for it, or is
    /// already in the cache.
    pub proxy: ImportProxy,
}

/// Why a file was not imported.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportFailureCode {
    /// There is no readable file at the path.
    NotFound,
    /// The file holds no playable audio or video.
    Unsupported,
    /// Probing took longer than the per-file timeout.
    TimedOut,
    /// Reading the file failed.
    Io,
    /// The probe result cannot be registered (for example a zero duration).
    Invalid,
}

/// A file that was not imported (no asset was created for it).
#[wire]
pub struct ImportFailure {
    /// The path as requested.
    pub path: String,
    /// Machine-readable reason.
    pub code: ImportFailureCode,
    /// Human-readable reason.
    pub error: String,
}

/// Files and folders found inside imported folders that were left out, by reason. (A file you
/// named yourself that cannot be imported is in `failed` instead.)
#[wire]
#[derive(Copy, Default)]
pub struct ImportSkipped {
    /// Files that hold no playable audio, video or picture.
    pub unsupported: u32,
    /// Files and folders that could not be read (or whose probe timed out).
    pub unreadable: u32,
    /// Folders nested deeper than 16 levels below the one you gave, which were not entered.
    pub too_deep: u32,
}

/// Result of `media.import`.
#[wire]
pub struct MediaImportOutput {
    /// One entry per imported path, in request order.
    pub media: Vec<ImportedMedia>,
    /// The assets of `media`, in the same order (duplicates name the existing asset).
    pub media_ids: Vec<MediaId>,
    /// The paths that could not be imported, in request order.
    pub failed: Vec<ImportFailure>,
    /// Background analysis jobs queued for the new assets, in asset order and within an asset
    /// in stage order: one job per analysis stage that applies to the asset, so the number per
    /// file is not fixed. The stages are `index` (the frame index; it announces
    /// `media.indexed`), `thumbnails` (poster and filmstrip, after `index`) and `waveform`
    /// (peak pyramid), so a video with sound queues three jobs, a silent video two, an audio
    /// file one and a still picture none. A duplicate queues none, and the list is empty when
    /// no analysis stage is installed. Which stage a job is, is its `label` (`job.status`, or
    /// `job.list` with `media_id` for every job of one asset). `job.wait_all` waits for the
    /// whole list in one call (`job.wait` takes one id at a time). Only `index`
    /// gates reading frames; `thumbnails` and `waveform` fill caches, and a stage that fails
    /// leaves the asset usable. A proxy build the import queues is not in this list:
    /// `media[].proxy` is `queued` for it and `media.proxy_status` has its job.
    pub job_ids: Vec<JobId>,
    /// What was left out of the folders in the request.
    pub skipped: ImportSkipped,
    /// How many bin folders were created for the directories of imported folders.
    pub folders: u32,
}

/// Imports media files and returns their `media_ids` at once (arch §7, R21). Each file is
/// probed synchronously (up to 4 at a time, 5 s each by default) and every readable one is
/// registered in one transaction (one undo step); files that are missing, unsupported, corrupt
/// or too slow to probe are listed in `failed` and get no asset. Files whose content is
/// already in the project are returned as duplicates. Background analysis (frame index,
/// thumbnails, waveform) then runs as jobs whose ids are returned in `job_ids`: one job per
/// stage that applies to each new file, which `job.wait_all` waits for in one call. Agents and
/// headless callers may only import from the project folder and user-approved folders; any
/// other path fails the call with `Invalid` at `/paths/<i>`.
///
/// A path may also be a folder (WP-2F.09): the engine imports the files it can read inside it
/// (up to 16 levels down, no links, no hidden files, at most 2,000 files per call; more fails
/// with `Invalid`), counts the rest in `skipped`, and with `keep_structure` (default true)
/// creates a bin folder for each directory that holds new media, named after it, inside
/// `folder`. One undo removes the media and those folders; files already in the project stay
/// where they are.
///
/// With `copy_to_project` (WP-2F.04c) each new file is first copied into the project's
/// `media/` folder (`media/<source folder name>/<file>`, a taken name gets ` (2)`; a file from
/// an imported folder keeps its place in that folder's tree) and the asset points at the copy,
/// so the project keeps working when the original moves. The copy is compared with the
/// original before it is used. A file already inside the project folder is not copied, and
/// neither is one whose content the project already has (it is returned as a duplicate). The
/// call fails with `Invalid` at `/copy_to_project` when the project has not been saved yet (it
/// has no folder) or when the files do not fit on its drive; nothing is copied then. A file
/// that cannot be copied is listed in `failed`. Undoing the import removes the assets; the
/// copied files stay on disk (undo never deletes a file).
#[command(
    name = "media.import",
    summary = "Import media files: probe and register them now, return media ids and analysis job ids",
    engine,
    undoable = false,
    mcp = "core",
    annotations(destructive = false, idempotent = true)
)]
pub struct MediaImport {
    /// Absolute paths of files or folders (1..=256, no repeats).
    pub paths: Vec<String>,
    /// Bin folder (default: top level).
    pub folder: Option<FolderId>,
    /// For folders in `paths`: mirror their directories as bin folders (default true); false
    /// puts every file straight into `folder`.
    pub keep_structure: Option<bool>,
    /// Copy each new file into the project's `media/` folder first (default false).
    pub copy_to_project: Option<bool>,
}

/// What `copy_to_project` answers for an untitled document.
pub const SAVE_FIRST: &str = "this project has not been saved yet, so it has no folder to copy \
                              files into; save the project first, or import without copying";

impl MediaImport {
    fn check(&self, policy: &ImportPolicy) -> Result<(), CmdError> {
        if self.paths.is_empty() || self.paths.len() > MAX_IMPORT_PATHS {
            return Err(CmdError::invalid(
                "/paths",
                format!("give 1..={MAX_IMPORT_PATHS} paths"),
            ));
        }
        for (i, path) in self.paths.iter().enumerate() {
            let pointer = format!("/paths/{i}");
            check_abs_path(&pointer, path)?;
            if self.paths[..i].contains(path) {
                return Err(
                    CmdError::invalid(pointer, "listed twice").quoting(QuotedText::path(path))
                );
            }
            if let Some(roots) = &policy.allowed_roots
                && !roots.allows(path)
            {
                return Err(CmdError::invalid(
                    pointer,
                    format!(
                        "outside the folders you may import from (the project folder and the \
                         folders the user allowed); {OUTSIDE_ROOTS_HINT}"
                    ),
                )
                .quoting(QuotedText::path(path)));
            }
        }
        Ok(())
    }
}

/// Rewrites the `/paths/<batch index>` pointer of a sink error (see [`register_batch`]) to the
/// file's index in the request, since files that failed to probe are not in the batch.
fn request_pointer(error: CmdError, origin: &[usize]) -> CmdError {
    let CmdError::Invalid {
        path,
        msg,
        reason,
        limit,
        quoted,
    } = error
    else {
        return error;
    };
    let rewritten = path.strip_prefix("/paths/").and_then(|rest| {
        let (index, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let original = origin.get(index.parse::<usize>().ok()?)?;
        Some(format!("/paths/{original}{tail}"))
    });
    CmdError::Invalid {
        path: rewritten.unwrap_or(path),
        msg,
        reason,
        limit,
        // Only the pointer moves: the quoted texts (#347) belong to the same refusal and say
        // nothing about where in the request it is, so they are carried through untouched.
        quoted,
    }
}

fn failure(path: &str, error: &ProbeError) -> ImportFailure {
    let code = match error {
        ProbeError::NotFound(_) => ImportFailureCode::NotFound,
        ProbeError::Unsupported { .. } => ImportFailureCode::Unsupported,
        ProbeError::TimedOut(_) => ImportFailureCode::TimedOut,
        ProbeError::Io { .. } => ImportFailureCode::Io,
    };
    ImportFailure {
        path: path.to_owned(),
        code,
        error: error.to_string(),
    }
}

/// One file to probe: named in the request, or found inside a folder that was.
struct Item {
    path: String,
    /// The bin folders it goes into (empty for a file named in the request).
    dirs: Vec<String>,
    /// The index in `paths` it came from.
    origin: usize,
    from_folder: bool,
}

/// The files `paths` stand for: folders are walked, repeats dropped.
fn expand(paths: &[String], skipped: &mut ImportSkipped) -> Result<Vec<Item>, CmdError> {
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::with_capacity(paths.len());
    for (i, path) in paths.iter().enumerate() {
        if !walk::is_folder(path) {
            if seen.insert(path.clone()) {
                items.push(Item {
                    path: path.clone(),
                    dirs: Vec::new(),
                    origin: i,
                    from_folder: false,
                });
            }
            continue;
        }
        let walked = walk::walk(std::path::Path::new(path));
        let total = items.len() + walked.files.len();
        if walked.truncated || total > MAX_IMPORT_FILES {
            let count = if walked.truncated {
                format!("more than {total}")
            } else {
                total.to_string()
            };
            return Err(CmdError::invalid(
                format!("/paths/{i}"),
                format!(
                    "this import comes to {count} files, and one call takes at most \
                     {MAX_IMPORT_FILES}; import its subfolders one at a time instead"
                ),
            ));
        }
        skipped.too_deep += walked.too_deep;
        skipped.unreadable += walked.unreadable;
        for found in walked.files {
            if seen.insert(found.path.clone()) {
                items.push(Item {
                    path: found.path,
                    dirs: found.dirs,
                    origin: i,
                    from_folder: true,
                });
            }
        }
    }
    Ok(items)
}

/// What probing the files of an import gave.
struct Probing {
    /// The readable files, ready to register.
    batch: Vec<MediaRegister>,
    /// The bin folders each entry of `batch` goes into (empty: straight into the folder).
    dirs: Vec<Vec<String>>,
    /// The request index of each entry of `batch`.
    origin: Vec<usize>,
    /// For each entry of `batch` found inside an imported folder: the folders that lead to it
    /// (empty for a file named in the request).
    found_in: Vec<Vec<String>>,
    /// The path each entry of `batch` was asked for (its `path` may become a copy's).
    requested: Vec<String>,
    /// The files named in the request that could not be imported.
    failed: Vec<ImportFailure>,
}

/// The entries of `all` whose `keep` flag is set.
fn kept<T>(all: Vec<T>, keep: &[bool]) -> Vec<T> {
    all.into_iter()
        .zip(keep)
        .filter_map(|(entry, keep)| keep.then_some(entry))
        .collect()
}

impl MediaImport {
    /// Probes `items` (announcing progress) and sorts them into files to register, files named
    /// in the request that failed, and files found in folders that were left out (counted in
    /// `skipped`).
    fn probe_items(
        &self,
        ctx: &ImportCtx,
        items: Vec<Item>,
        keep: bool,
        skipped: &mut ImportSkipped,
    ) -> Probing {
        let files: Vec<String> = items.iter().map(|item| item.path.clone()).collect();
        let total = u32::try_from(files.len()).unwrap_or(u32::MAX);
        // At most about a hundred progress events per call.
        let step = (total / 100).max(1);
        let mut done = 0_u32;
        let probed = policy::probe_all(&ctx.prober, &files, &ctx.policy, &mut || {
            done += 1;
            if let Some(events) = &ctx.events
                && total > 1
                && (done.is_multiple_of(step) || done == total)
            {
                events.publish(MediaEvent::ImportProgress(MediaImportProgress {
                    done,
                    total,
                }));
            }
        });
        let mut out = Probing {
            batch: Vec::with_capacity(items.len()),
            dirs: Vec::with_capacity(items.len()),
            origin: Vec::with_capacity(items.len()),
            found_in: Vec::with_capacity(items.len()),
            requested: Vec::with_capacity(items.len()),
            failed: Vec::new(),
        };
        for (item, result) in items.into_iter().zip(probed) {
            let path = &item.path;
            let refused = match result {
                Ok(probed) => {
                    let register = MediaRegister {
                        media_id: None,
                        path: path.clone(),
                        probe: probed.probe,
                        content_hash: probed.content_hash,
                        folder: self.folder,
                        image_sequence: None,
                    };
                    match register.kind() {
                        Ok(_) => {
                            out.requested.push(path.clone());
                            out.batch.push(register);
                            out.dirs
                                .push(if keep { item.dirs.clone() } else { Vec::new() });
                            out.found_in.push(item.dirs);
                            out.origin.push(item.origin);
                            continue;
                        }
                        Err(e) => ImportFailure {
                            path: path.clone(),
                            code: ImportFailureCode::Invalid,
                            error: format!("`{path}` cannot be imported: {}", e.message()),
                        },
                    }
                }
                Err(e) => failure(path, &e),
            };
            if !item.from_folder {
                out.failed.push(refused);
            } else if matches!(
                refused.code,
                ImportFailureCode::Unsupported | ImportFailureCode::Invalid
            ) {
                skipped.unsupported += 1;
            } else {
                skipped.unreadable += 1;
            }
        }
        out
    }

    /// `copy_to_project`: copies the probed files that are new to the project into its
    /// `media/` folder and points their registrations at the copies. A file that cannot be
    /// copied leaves the batch (reported in `failed`, or counted in `skipped` when it came
    /// from a folder).
    fn copy_new_files(
        &self,
        project: &ProjectFolder,
        probing: &mut Probing,
        skipped: &mut ImportSkipped,
    ) -> Result<(), CmdError> {
        let files: Vec<ImportedFile<'_>> = probing
            .batch
            .iter()
            .zip(&probing.found_in)
            .map(|(register, dirs)| ImportedFile {
                from: &register.path,
                content_hash: &register.content_hash,
                dirs,
            })
            .collect();
        let outcomes = copy_into_project(project, &files)?;
        let mut keep = Vec::with_capacity(outcomes.len());
        for (i, outcome) in outcomes.into_iter().enumerate() {
            match outcome {
                CopyOutcome::Stays => keep.push(true),
                CopyOutcome::At(path) => {
                    probing.batch[i].path = path;
                    keep.push(true);
                }
                CopyOutcome::Failed(error) => {
                    if probing.found_in[i].is_empty() {
                        probing.failed.push(ImportFailure {
                            path: probing.requested[i].clone(),
                            code: ImportFailureCode::Io,
                            error,
                        });
                    } else {
                        skipped.unreadable += 1;
                    }
                    keep.push(false);
                }
            }
        }
        if keep.contains(&false) {
            let position = |path: &str| self.paths.iter().position(|p| p == path);
            probing.failed.sort_by_key(|f| position(&f.path));
            probing.batch = kept(std::mem::take(&mut probing.batch), &keep);
            probing.dirs = kept(std::mem::take(&mut probing.dirs), &keep);
            probing.origin = kept(std::mem::take(&mut probing.origin), &keep);
            probing.requested = kept(std::mem::take(&mut probing.requested), &keep);
        }
        Ok(())
    }
}

impl EngineCommand for MediaImport {
    type Context = ImportCtx;
    type Output = MediaImportOutput;

    fn run(&self, ctx: &mut ImportCtx) -> Result<MediaImportOutput, CmdError> {
        self.check(&ctx.policy)?;
        let copy = self.copy_to_project.unwrap_or(false);
        if copy && ctx.project.is_none() {
            return Err(CmdError::invalid("/copy_to_project", SAVE_FIRST));
        }
        let keep = self.keep_structure.unwrap_or(true);
        let mut skipped = ImportSkipped::default();
        let items = expand(&self.paths, &mut skipped)?;
        let mut probing = self.probe_items(ctx, items, keep, &mut skipped);
        if copy && let Some(project) = &ctx.project {
            self.copy_new_files(project, &mut probing, &mut skipped)?;
        }
        let Probing {
            batch,
            dirs,
            origin,
            requested,
            failed,
            ..
        } = probing;
        let mut folders = 0;
        let results = if batch.is_empty() {
            Vec::new()
        } else if dirs.iter().any(|d| !d.is_empty()) {
            let tree = MediaRegisterTree {
                folder: self.folder,
                entries: batch
                    .iter()
                    .cloned()
                    .zip(dirs)
                    .map(|(register, dirs)| TreeEntry { dirs, register })
                    .collect(),
            };
            let registered = ctx
                .sink
                .register_tree(tree)
                .map_err(|e| request_pointer(e, &origin))?;
            folders = registered.folders;
            registered.results
        } else {
            ctx.sink
                .register(batch.clone())
                .map_err(|e| request_pointer(e, &origin))?
        };
        if results.len() != batch.len() {
            return Err(CmdError::internal(
                "the media sink returned a different number of results than requested",
            ));
        }
        let mut out = MediaImportOutput {
            media: Vec::with_capacity(batch.len()),
            media_ids: Vec::with_capacity(batch.len()),
            failed,
            job_ids: Vec::new(),
            skipped,
            folders,
        };
        for ((register, requested), r) in batch.into_iter().zip(requested).zip(results) {
            let mut index_job = Vec::new();
            if r.created
                && let Some(analyzer) = &ctx.analysis
            {
                let stages = analyzer.spawn_stages(AnalysisInput {
                    media_id: r.media_id,
                    kind: r.kind,
                    path: register.path.clone(),
                    content_hash: register.content_hash,
                    probe: register.probe,
                });
                index_job.extend(
                    stages
                        .iter()
                        .filter(|(stage, _)| *stage == "index")
                        .map(|(_, id)| *id),
                );
                out.job_ids.extend(stages.into_iter().map(|(_, id)| id));
            }
            let proxy = ctx
                .proxies
                .as_ref()
                .map_or(ImportProxy::None, |p| p.imported(r.media_id, &index_job));
            out.media_ids.push(r.media_id);
            out.media.push(ImportedMedia {
                path: requested,
                media_id: r.media_id,
                kind: r.kind,
                duplicate: !r.created,
                proxy,
            });
        }
        Ok(out)
    }
}

// ----- media.list ----------------------------------------------------------------------------

/// Summary of one media asset. With `detail: "concise"` it is `id`, `kind` and `name`, plus
/// `folder`, `duration`, `tags` and `rating` when they have a value (and `note` with
/// `include`); a full read returns `path`, `has_video` and `has_audio`.
#[wire]
pub struct MediaSummary {
    /// The asset.
    pub id: MediaId,
    /// What it is.
    pub kind: MediaKind,
    /// The name the bin shows: the display name, else the file name.
    pub name: String,
    /// The folder of the bin it is in; absent: the top level. Concise leaves out `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<FolderId>")]
    #[specta(type = Option<FolderId>)]
    pub folder: Option<Option<FolderId>>,
    /// Absolute path when it was last found (file kinds). Concise leaves it out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<String>")]
    #[specta(type = Option<String>)]
    pub path: Option<Option<String>>,
    /// Playable length, if known. Concise leaves out `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<Duration>")]
    #[specta(type = Option<Duration>)]
    pub duration: Option<Option<Duration>>,
    /// Whether it has pictures. Concise leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub has_video: Option<bool>,
    /// Whether it has sound. Concise leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub has_audio: Option<bool>,
    /// Its tags, sorted ignoring case and accents. Concise leaves out an empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Vec<String>")]
    pub tags: Option<Vec<String>>,
    /// Stars, 1 to 5; absent: unrated. Concise leaves out `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<u8>")]
    #[specta(type = Option<u8>)]
    pub rating: Option<Option<u8>>,
    /// Its note; only with `include: ["note"]`, and left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What `media.list` adds to each asset on request.
#[wire]
#[derive(Copy, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MediaInclude {
    /// The asset's note.
    Note,
}

/// Result of `media.list`.
#[wire]
pub struct MediaListOutput {
    /// The page, in the requested order (default: by ID).
    pub media: Vec<MediaSummary>,
    /// Pass as `cursor` to get the next page; absent on the last page.
    pub next_cursor: Option<MediaId>,
    /// Number of assets in the project.
    pub total: u32,
    /// Number of assets that pass `filter` (all of them without one).
    pub matched: u32,
}

/// Lists the media of the project, filtered (also by bin folder, tags, rating and collection)
/// and ordered, one page at a time. Each asset carries the name the bin shows, its folder, tags
/// and rating. `detail: "concise"` makes each asset smaller: it keeps `id`, `kind` and `name`,
/// leaves out `path`, `has_video` and `has_audio`, and leaves out `folder`, `duration`, `tags`
/// and `rating` when they are `null` or empty (a full read returns them). `next_cursor`,
/// `total` and `matched` are the same in both.
#[query(
    name = "media.list",
    summary = "List the project's media (filter, sort, paged; default by id)",
    mcp = "core"
)]
pub struct MediaList {
    /// Page size, `1..=500` (default 50).
    pub limit: Option<u32>,
    /// `next_cursor` of the previous page.
    pub cursor: Option<MediaId>,
    /// Keep only matching media.
    #[serde(default)]
    pub filter: Option<MediaFilter>,
    /// Order.
    #[serde(default)]
    pub sort: Option<MediaSort>,
    /// Extra fields per asset: `note`.
    #[serde(default)]
    pub include: Option<Vec<MediaInclude>>,
    /// `full` (default) or `concise`: id, kind and name, plus folder, duration, tags and
    /// rating when set; no path or stream flags.
    #[serde(default)]
    pub detail: Option<Detail>,
}

fn summary(m: &MediaAsset, note: bool, detail: Detail) -> MediaSummary {
    MediaSummary {
        id: m.id,
        kind: m.kind,
        name: asset_name(m).into_owned(),
        folder: detail.unless_default(m.folder, &None),
        path: detail.full_only(m.path_abs.clone()),
        duration: detail.unless_default(m.probe.duration, &None),
        has_video: detail.full_only(m.has_video()),
        has_audio: detail.full_only(m.has_audio()),
        tags: detail.unless_default(m.tags.clone(), &Vec::new()),
        rating: detail.unless_default(m.rating, &None),
        note: if note { m.note.clone() } else { None },
    }
}

impl Query for MediaList {
    type Output = MediaListOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<MediaListOutput, CmdError> {
        let limit = self.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(CmdError::invalid(
                "/limit",
                format!("the limit must be 1..={MAX_LIST_LIMIT}"),
            ));
        }
        let limit = limit as usize;
        let doc = ctx.doc();
        let filter = self.filter.clone().unwrap_or_default();
        let sort = self.sort.unwrap_or_default();
        let desc = sort.order == MediaSortOrder::Desc;
        let used = needs_used(doc, &filter).then(|| used_media(doc));
        let matcher = Matcher::for_doc(doc, &filter, used.as_ref())?;
        let detail = self.detail.unwrap_or_default();
        let note = self
            .include
            .as_deref()
            .is_some_and(|i| i.contains(&MediaInclude::Note));

        // The matching assets, in the requested order. `doc.media` iterates by ID already.
        let mut found: Vec<Keyed<'_>> = doc
            .media
            .values()
            .filter(|m| matcher.matches(m))
            .map(|m| Keyed::new(sort.by, m))
            .collect();
        if sort.by != MediaSortBy::Imported {
            found.sort_by(|a, b| compare(sort.by, a, b));
        }
        if desc {
            found.reverse();
        }

        // The page starts after the cursor in that order; the cursor need not match the filter.
        let start = match self.cursor {
            None => 0,
            Some(c) if sort.by == MediaSortBy::Imported => found.partition_point(|k| {
                if desc {
                    k.media.id >= c
                } else {
                    k.media.id <= c
                }
            }),
            Some(c) => {
                let anchor = doc
                    .media
                    .get(&c)
                    .ok_or_else(|| CmdError::invalid("/cursor", "no such media asset"))?;
                let anchor = Keyed::new(sort.by, anchor);
                found.partition_point(|k| {
                    let o = compare(sort.by, k, &anchor);
                    if desc {
                        o != Ordering::Less
                    } else {
                        o != Ordering::Greater
                    }
                })
            }
        };
        let end = found.len().min(start.saturating_add(limit));
        let page = &found[start..end];
        let next_cursor = if end < found.len() {
            page.last().map(|k| k.media.id)
        } else {
            None
        };
        Ok(MediaListOutput {
            media: page
                .iter()
                .map(|k| summary(k.media, note, detail))
                .collect(),
            next_cursor,
            total: u32::try_from(doc.media.len()).unwrap_or(u32::MAX),
            matched: u32::try_from(found.len()).unwrap_or(u32::MAX),
        })
    }
}

// ----- media.remove --------------------------------------------------------------------------

/// Result of `media.remove`.
#[wire]
#[derive(Copy)]
pub struct MediaRemoveOutput {
    /// The removed asset.
    pub media_id: MediaId,
}

/// Removes a media asset from the project (the file on disk is untouched) and takes it off
/// every manual collection. Fails with `Invalid` while any clip uses it; delete those clips
/// first.
#[command(
    name = "media.remove",
    summary = "Remove an unused media asset from the project",
    undoable,
    mcp = "catalog",
    annotations(destructive = true, idempotent = false)
)]
pub struct MediaRemove {
    /// The asset to remove.
    pub id: MediaId,
}

fn uses(doc: &Project, id: MediaId) -> usize {
    doc.sequences
        .values()
        .flat_map(|s| s.tracks.values())
        .flat_map(|t| t.items.iter())
        .filter(|i| i.media() == Some(id))
        .count()
}

impl Command for MediaRemove {
    type Output = MediaRemoveOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let media = ctx.media(self.id)?;
        let n = uses(ctx.doc(), self.id);
        if n > 0 {
            return Err(CmdError::invalid(
                "/id",
                format!(
                    "media `{}` is used by {n} clip(s); delete them first",
                    media.id
                ),
            ));
        }
        let shows = |s: &&cutweave_model::Sequence| {
            s.format
                .background_fill
                .as_ref()
                .and_then(cutweave_model::BackgroundFill::media)
                == Some(self.id)
        };
        if let Some(s) = ctx.doc().sequences.values().find(shows) {
            return Err(CmdError::invalid(
                "/id",
                format!(
                    "media `{}` is the background image of sequence `{}`; change that background first",
                    media.id, s.id
                ),
            ));
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<MediaRemoveOutput, CmdError> {
        self.validate(&tx.query_ctx())?;
        collections::drop_members(tx, &[self.id])?;
        tx.remove_media(self.id)?;
        Ok(MediaRemoveOutput { media_id: self.id })
    }
}
