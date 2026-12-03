// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed command errors (arch §5.1, ADR-0015): a machine `code` with structured fields, plus a
//! human `message`. Agents rely on both, so the wire form always carries both.

use std::{borrow::Cow, fmt};

use cutweave_model::{EntityKind, ItemId};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{doc::Actor, meta::Scope};

/// Document revision: increases by one per committed transaction (WP-1B.03).
///
/// A JSON integer on the wire and a TS `number`.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(transparent)]
pub struct Rev(#[specta(type = specta_typescript::Number)] pub u64);

impl Rev {
    /// The revision of a freshly opened document.
    pub const ZERO: Rev = Rev(0);

    /// The next revision (saturating).
    #[must_use]
    pub const fn next(self) -> Rev {
        Rev(self.0.saturating_add(1))
    }
}

impl fmt::Display for Rev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a [`CmdError::NotFound`] or [`CmdError::Locked`] refers to.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    specta::Type,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResourceKind {
    /// A media asset (`med_…`).
    Media,
    /// A sequence (`seq_…`).
    Sequence,
    /// A track (`trk_…`).
    Track,
    /// A timeline item (`itm_…`).
    Item,
    /// A linked group (`grp_…`).
    Group,
    /// A marker (`mrk_…`).
    Marker,
    /// A folder of the media bin (`fld_…`, ADR-0020).
    Folder,
    /// A collection of media (`col_…`, ADR-0036).
    Collection,
    /// A transcript (`trn_…`, ADR-0061).
    Transcript,
    /// A word of a transcript (`wrd_…`, ADR-0061).
    Word,
    /// A speaker of a transcript (`spk_…`, ADR-0061).
    Speaker,
    /// A registry entry: an unknown command or query name.
    Command,
    /// An open transaction (WP-1B.04).
    Transaction,
    /// A checkpoint (`cp_…` or its name, `edit.checkpoint`, WP-1B.04).
    Checkpoint,
    /// A background job (`job_…`, WP-1D.07).
    Job,
    /// A keyframe, addressed by item, property and time (`keyframe.*`, WP-2C.03).
    Keyframe,
    /// An installed plugin or one of its contributions (`plugin.describe`, WP-3B.01).
    Plugin,
}

impl ResourceKind {
    /// Lowercase name for messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            ResourceKind::Media => "media",
            ResourceKind::Sequence => "sequence",
            ResourceKind::Track => "track",
            ResourceKind::Item => "item",
            ResourceKind::Group => "group",
            ResourceKind::Marker => "marker",
            ResourceKind::Folder => "folder",
            ResourceKind::Collection => "collection",
            ResourceKind::Transcript => "transcript",
            ResourceKind::Word => "word",
            ResourceKind::Speaker => "speaker",
            ResourceKind::Command => "command",
            ResourceKind::Transaction => "transaction",
            ResourceKind::Checkpoint => "checkpoint",
            ResourceKind::Job => "job",
            ResourceKind::Keyframe => "keyframe",
            ResourceKind::Plugin => "plugin",
        }
    }

    /// Whether an id of this kind is text from outside the engine instead of an engine id.
    ///
    /// Most ids are the engine's own (`itm_…`, `job_…`), and quoting one in a message is safe.
    /// A checkpoint is named by the person who saved it, a command by whoever called it, and a
    /// plugin by its own manifest, so those three are **not** quoted in a message; they stay in
    /// the error's `id` field, which MCP returns labelled `untrusted` (#347, arch §14, §18).
    #[must_use]
    pub const fn id_is_text(self) -> bool {
        matches!(
            self,
            ResourceKind::Checkpoint | ResourceKind::Command | ResourceKind::Plugin
        )
    }
}

impl From<EntityKind> for ResourceKind {
    fn from(kind: EntityKind) -> ResourceKind {
        match kind {
            EntityKind::Media => ResourceKind::Media,
            EntityKind::Sequence => ResourceKind::Sequence,
            EntityKind::Track => ResourceKind::Track,
            EntityKind::Item => ResourceKind::Item,
            EntityKind::Group => ResourceKind::Group,
            EntityKind::Marker => ResourceKind::Marker,
            EntityKind::Folder => ResourceKind::Folder,
            EntityKind::Collection => ResourceKind::Collection,
            EntityKind::Transcript => ResourceKind::Transcript,
            EntityKind::Word => ResourceKind::Word,
            EntityKind::Speaker => ResourceKind::Speaker,
        }
    }
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What changed between the `expected_rev` of a stale request and the current revision
/// (WP-2I.04), so the caller knows what to read again.
///
/// On the wire: `{"items": ["itm_…", ...]}` or `"unknown"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, specta::Type)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChangedSince {
    /// The items the changes since `expected_rev` touched (added, removed, moved or edited),
    /// in id order. Empty when they touched no item (a marker, a track, media, settings).
    Items(Vec<ItemId>),
    /// Not known: `expected_rev` is older than the revisions the engine keeps this for (the
    /// last 200 changes of the document it has open), is not a past revision at all, or the
    /// changes touched more than 100 items. Read the document again.
    Unknown,
}

/// What a `Conflict{reason: stale_rev}` from a stale `expected_rev` says beyond the current
/// revision (WP-2I.04). On the wire its two fields are the conflict's own: `expected_rev` and
/// `changed_since`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StaleRev {
    /// The revision the request expected.
    pub expected_rev: Rev,
    /// What changed between `expected_rev` and the conflict's `current_rev`.
    pub changed_since: ChangedSince,
}

/// Machine-readable reason of a [`CmdError::Conflict`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, specta::Type,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConflictReason {
    /// The request's `expected_rev` is not the current revision (WP-1B.03).
    StaleRev,
    /// A `request_id` was reused with a different payload (WP-1B.03).
    RequestIdReused,
    /// An undo or redo target was changed by a later transaction, so its recorded patch no
    /// longer applies or would leave the document invalid; or a checkpoint restore would revert
    /// other actors' changes without `force` (per-actor undo, WP-1B.04). The detail names the
    /// paths and the transactions and actors that changed them.
    HistoryTargetModified,
    /// The item is soft-locked by another actor's open gesture or proposal transaction
    /// (arch §5.2, ADR-0017); retry after `retry_after_ms`.
    ItemInGesture,
    /// Opening or closing a project would drop the open document's unsaved changes, and the
    /// caller did not say to (`discard_unsaved: true` / `save: false`, ADR-0029). The detail
    /// names the project.
    UnsavedChanges,
    /// The request named a project (`view.set{project}`) that is not the one open, so it was
    /// meant for a project the engine has left and is refused whole (ADR-0050, issue #253).
    /// The detail names the project that was asked for and the one that is open.
    WrongProject,
    /// A voiceover is being recorded, and the request would move or stop what it is recorded
    /// against (WP-2E.04, issue #296): the transport is locked until the take stops. Playback
    /// and the recording carry on.
    Recording,
}

impl ConflictReason {
    /// The wire name (`stale_rev`, …).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            ConflictReason::StaleRev => "stale_rev",
            ConflictReason::RequestIdReused => "request_id_reused",
            ConflictReason::HistoryTargetModified => "history_target_modified",
            ConflictReason::ItemInGesture => "item_in_gesture",
            ConflictReason::UnsavedChanges => "unsaved_changes",
            ConflictReason::WrongProject => "wrong_project",
            ConflictReason::Recording => "recording",
        }
    }
}

impl fmt::Display for ConflictReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why a compound clip is refused: the first family of [`InvalidReason`] (ADR-0052). Each code
/// stands for one refusal of `compound.create`, `compound.break_apart`, a placement that would
/// put a sequence inside itself, or `sequence.delete` of a sequence compound clips play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompoundReason {
    /// The sequence would play itself, directly or through other compound clips.
    Cycle,
    /// A sequence cannot be deleted while compound clips play it.
    SequenceInUse,
    /// The nesting would be deeper than the limit (`Invalid.limit` names it).
    TooDeep,
    /// One frame would draw more nested sequences than the limit (`Invalid.limit` names it).
    TooWide,
    /// An unselected item sits inside the span the new compound clip would cover.
    SelectionGap,
    /// The selection covers no time.
    NoLength,
    /// The selected items are on tracks that cannot hold a compound clip.
    NoTrack,
    /// The sequence has nothing in it, so a compound clip of it would play nothing.
    EmptySequence,
    /// Break apart: the clip starts part-way into its sequence.
    TrimmedStart,
    /// Break apart: the clip is not as long as its sequence.
    TrimmedEnd,
    /// Break apart: the clip's speed is not normal.
    Speed,
    /// Break apart: the clip plays backwards.
    Reversed,
    /// Break apart: the clip is a freeze frame.
    Frozen,
    /// Break apart: the sequence has no track of a kind the inner items need.
    NoRoom,
}

impl CompoundReason {
    /// Every code, in a fixed order.
    pub const ALL: [CompoundReason; 14] = [
        CompoundReason::Cycle,
        CompoundReason::SequenceInUse,
        CompoundReason::TooDeep,
        CompoundReason::TooWide,
        CompoundReason::SelectionGap,
        CompoundReason::NoLength,
        CompoundReason::NoTrack,
        CompoundReason::EmptySequence,
        CompoundReason::TrimmedStart,
        CompoundReason::TrimmedEnd,
        CompoundReason::Speed,
        CompoundReason::Reversed,
        CompoundReason::Frozen,
        CompoundReason::NoRoom,
    ];

    /// The code without its family (`cycle`, `too_deep`, ...).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            CompoundReason::Cycle => "cycle",
            CompoundReason::SequenceInUse => "sequence_in_use",
            CompoundReason::TooDeep => "too_deep",
            CompoundReason::TooWide => "too_wide",
            CompoundReason::SelectionGap => "selection_gap",
            CompoundReason::NoLength => "no_length",
            CompoundReason::NoTrack => "no_track",
            CompoundReason::EmptySequence => "empty_sequence",
            CompoundReason::TrimmedStart => "trimmed_start",
            CompoundReason::TrimmedEnd => "trimmed_end",
            CompoundReason::Speed => "speed",
            CompoundReason::Reversed => "reversed",
            CompoundReason::Frozen => "frozen",
            CompoundReason::NoRoom => "no_room",
        }
    }
}

/// Why a project cannot be opened or written where the request says: the second family of
/// [`InvalidReason`] (ADR-0052, issues #400 and #401). Each code stands for one refusal of
/// `project.open` or `project.save_as` at its `path`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProjectReason {
    /// Another Cutweave process has the project open (on this computer, or on a network share
    /// whose locks reach this one). Closing it there frees it.
    Locked,
    /// The project carries a lock from another computer, which cannot be checked from here: it
    /// may be open there, or that computer did not close it. Opening and closing it there frees
    /// it.
    LockedElsewhere,
    /// There is no `.cutweave` project document at the path.
    NotFound,
    /// The folder holds several `.cutweave` documents and none is named after it.
    Ambiguous,
    /// A project already exists at the path.
    Exists,
}

impl ProjectReason {
    /// Every code, in a fixed order.
    pub const ALL: [ProjectReason; 5] = [
        ProjectReason::Locked,
        ProjectReason::LockedElsewhere,
        ProjectReason::NotFound,
        ProjectReason::Ambiguous,
        ProjectReason::Exists,
    ];

    /// The code without its family (`locked`, `not_found`, ...).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            ProjectReason::Locked => "locked",
            ProjectReason::LockedElsewhere => "locked_elsewhere",
            ProjectReason::NotFound => "not_found",
            ProjectReason::Ambiguous => "ambiguous",
            ProjectReason::Exists => "exists",
        }
    }
}

/// Machine-readable reason of a [`CmdError::Invalid`] (ADR-0052): a closed enum of families, each
/// carrying its own closed enum of codes. On the wire it is one string, `"<family>.<code>"`,
/// snake_case per segment (`compound.cycle`, `project.locked_elsewhere`).
///
/// A reason is optional: most `Invalid`s are a pointer and a message and nothing more. A client
/// that meets a reason it does not know treats it as no reason and falls back to the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InvalidReason {
    /// A compound clip refused (the first family).
    Compound(CompoundReason),
    /// A project that cannot be opened or created at the path asked for.
    Project(ProjectReason),
}

impl InvalidReason {
    /// The family segment of the wire name (`compound`, `project`).
    #[must_use]
    pub const fn family(self) -> &'static str {
        match self {
            InvalidReason::Compound(_) => "compound",
            InvalidReason::Project(_) => "project",
        }
    }

    /// The code segment of the wire name (`cycle`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            InvalidReason::Compound(code) => code.name(),
            InvalidReason::Project(code) => code.name(),
        }
    }

    /// Every reason there is, in a fixed order: family by family.
    #[must_use]
    pub fn all() -> Vec<InvalidReason> {
        CompoundReason::ALL
            .into_iter()
            .map(InvalidReason::Compound)
            .chain(ProjectReason::ALL.into_iter().map(InvalidReason::Project))
            .collect()
    }

    /// Parses a wire name; `None` for a family or code this build does not know.
    #[must_use]
    pub fn from_name(name: &str) -> Option<InvalidReason> {
        let (family, code) = name.split_once('.')?;
        match family {
            "compound" => CompoundReason::ALL
                .into_iter()
                .find(|reason| reason.name() == code)
                .map(InvalidReason::Compound),
            "project" => ProjectReason::ALL
                .into_iter()
                .find(|reason| reason.name() == code)
                .map(InvalidReason::Project),
            _ => None,
        }
    }
}

impl From<CompoundReason> for InvalidReason {
    fn from(reason: CompoundReason) -> InvalidReason {
        InvalidReason::Compound(reason)
    }
}

impl From<ProjectReason> for InvalidReason {
    fn from(reason: ProjectReason) -> InvalidReason {
        InvalidReason::Project(reason)
    }
}

impl fmt::Display for InvalidReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.family(), self.code())
    }
}

impl Serialize for InvalidReason {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for InvalidReason {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<InvalidReason, D::Error> {
        let name = Cow::<str>::deserialize(d)?;
        InvalidReason::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown invalid reason `{name}`")))
    }
}

impl specta::Type for InvalidReason {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
    }
}

impl JsonSchema for InvalidReason {
    fn schema_name() -> Cow<'static, str> {
        "InvalidReason".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<String> = InvalidReason::all()
            .iter()
            .map(ToString::to_string)
            .collect();
        schemars::json_schema!({
            "description": "Why a param was refused, as `<family>.<code>`. A client that does not know the value treats it as no reason and reads the message.",
            "type": "string",
            "enum": names,
        })
    }
}

/// An `Invalid` whose reason this build does not know is an `Invalid` without one (ADR-0052).
fn lenient_reason<'de, D: Deserializer<'de>>(d: D) -> Result<Option<InvalidReason>, D::Error> {
    let name = Option::<Cow<'_, str>>::deserialize(d)?;
    Ok(name.and_then(|name| InvalidReason::from_name(&name)))
}

/// What a piece of [quoted text](QuotedText) is, so an agent can act on it.
///
/// A vocabulary the engine defines, which is why it is returned as it is while the text beside
/// it is labelled. More kinds may be added; a client that does not know one reads it as the
/// word it is.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum QuotedKind {
    /// A file-system path or file name, as the request or the project has it.
    Path,
    /// A name or a label a person or an agent typed: an item, a track, a collection, a style.
    Name,
}

/// Text from outside the engine that a refusal is about (#347, ADR-0028 amendment 2026-12-01).
///
/// A `message` is free-form text an AI agent reads and the MCP layer cannot label a substring
/// of, so a file name, a path or a string a person typed is **not** formatted into one: it is
/// carried here instead, where `what` says which kind of text it is and `text` holds it. MCP
/// returns every `text` labelled `{"untrusted": true, …}`; `what` stays as it is.
///
/// `scripts/check-error-text.py` fails the build when a message quotes such a value again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, specta::Type)]
pub struct QuotedText {
    /// Which kind of text this is.
    pub what: QuotedKind,
    /// The text, as the engine read it.
    pub text: String,
}

impl QuotedText {
    /// A path or file name the refusal is about.
    #[must_use]
    pub fn path(text: impl Into<String>) -> QuotedText {
        QuotedText {
            what: QuotedKind::Path,
            text: text.into(),
        }
    }

    /// A name or label the refusal is about.
    #[must_use]
    pub fn name(text: impl Into<String>) -> QuotedText {
        QuotedText {
            what: QuotedKind::Name,
            text: text.into(),
        }
    }
}

/// Every error a command, query or engine command can return (arch §5.1).
///
/// Each variant has a machine [`code`](Self::code) and a human [`message`](Self::message). On
/// the wire it is an object tagged by `code`, with the variant's fields and `message`:
///
/// ```json
/// {"code": "invalid", "path": "/at", "msg": "…", "message": "invalid value at `/at`: …"}
/// ```
///
/// `Invalid.path` is a JSON Pointer into the **request params**, so agents can fix the exact
/// argument; `""` means the params object itself.
#[derive(Clone, Debug, PartialEq, thiserror::Error, specta::Type)]
#[specta(type = wire::CmdErrorWire)]
#[non_exhaustive]
pub enum CmdError {
    /// An ID (or command name) does not exist.
    #[error("{}", missing(*kind, id, "not found"))]
    NotFound {
        /// What kind of thing.
        kind: ResourceKind,
        /// The missing ID or name.
        id: String,
    },
    /// The target is locked: a locked track (arch §4.2), or an open transaction owned
    /// by another connection (WP-1B.09; then `by` and `tx` are set). An item soft-locked by
    /// another actor's open gesture or proposal is a `Conflict{reason: item_in_gesture}`
    /// instead (arch §5.1).
    #[error("{}{}", missing(*kind, id, "is locked"), locked_by(by.as_deref(), tx.as_deref()))]
    Locked {
        /// What kind of thing is locked.
        kind: ResourceKind,
        /// Its ID.
        id: String,
        /// The actor that opened the other connection's transaction (`agent:<label>`, `user`,
        /// …). None for a locked track.
        by: Option<String>,
        /// The other connection's open transaction (the same id as `id`, whose `kind` is then
        /// `transaction`). None for a locked track.
        tx: Option<String>,
    },
    /// The request conflicts with the current state (stale revision, reused `request_id`,
    /// undo target modified, item in another actor's gesture, unsaved changes, a view patch for a
    /// project that is not open, or a transport command while a voiceover is being recorded).
    #[error("conflict ({reason}): {detail}{}", at_rev(*current_rev))]
    Conflict {
        /// Machine reason.
        reason: ConflictReason,
        /// The document revision when the error was raised (filled in by the engine).
        current_rev: Option<Rev>,
        /// The revision a stale `expected_rev` named and what changed since (WP-2I.04):
        /// `expected_rev` and `changed_since` on the wire. None for the other conflicts. Boxed
        /// to keep the error small.
        stale: Option<Box<StaleRev>>,
        /// When retrying may succeed (soft locks): the time left until the holding gesture's
        /// idle deadline; none for a proposal, which waits for a person (WP-2A.12).
        retry_after_ms: Option<u64>,
        /// The actor holding the soft lock (`user`, `agent:<label>`, …) of an `item_in_gesture`
        /// conflict (WP-2A.12, ADR-0023); none for the other reasons.
        holder: Option<Actor>,
        /// Human detail.
        detail: String,
    },
    /// A param failed validation (schema or semantic check). `path` is a JSON Pointer into the
    /// request params (`""` for the params object itself).
    #[error("{}", invalid_message(path, msg))]
    Invalid {
        /// JSON Pointer (RFC 6901) into the params.
        path: String,
        /// What is wrong, in the engine's own words: never a path or a name the engine read
        /// from outside itself, which goes in `quoted` ([`quoting`](CmdError::quoting), #347).
        msg: String,
        /// The paths and names this refusal is about, which `msg` does not quote: machine-
        /// readable for an agent and labelled `untrusted` in MCP results. Usually empty.
        quoted: Vec<QuotedText>,
        /// Which refusal this is, for a client that must act on it (ADR-0052). `None` for the
        /// many that are a pointer and a message and nothing more; absent on the wire then.
        reason: Option<InvalidReason>,
        /// The number a reason names: the limit behind `compound.too_deep` (sequences deep) and
        /// `compound.too_wide` (nested sequences per frame). `None` for every other refusal.
        limit: Option<u32>,
    },
    /// The caller's credential lacks the scope (e.g. an agent calling a UI-only command,
    /// arch §6, ADR-0016). Enforced by the registry, so batches cannot bypass it.
    #[error("forbidden: {msg}")]
    Forbidden {
        /// The scope the command needs.
        scope: Scope,
        /// What to do instead.
        msg: String,
    },
    /// The operating system refuses a device or a folder this computer has, and only the person
    /// can allow it: the microphone of a voiceover (WP-2E.04) above all. A retry cannot help,
    /// which is what tells it apart from [`Unsupported`](Self::Unsupported).
    #[error("{what} not allowed: {msg}")]
    PermissionDenied {
        /// What was refused (`microphone`).
        what: String,
        /// What the system said, and what the person can do about it.
        msg: String,
    },
    /// A valid request this version cannot do (e.g. a track kind schema v1 does not edit).
    #[error("unsupported: {msg}")]
    Unsupported {
        /// What is unsupported.
        msg: String,
    },
    /// A bug or a panic in the engine. Never carries secrets.
    #[error("internal error: {msg}")]
    Internal {
        /// What failed.
        msg: String,
    },
}

/// `item `itm_1` not found`, or `checkpoint not found` when the id is text from outside the
/// engine ([`ResourceKind::id_is_text`]): a message quotes the engine's ids only (#347).
fn missing(kind: ResourceKind, id: &str, what: &str) -> String {
    if kind.id_is_text() {
        format!("{kind} {what}")
    } else {
        format!("{kind} `{id}` {what}")
    }
}

fn locked_by(by: Option<&str>, tx: Option<&str>) -> String {
    match (by, tx) {
        (Some(by), Some(tx)) => format!(" by {by} (transaction {tx})"),
        (Some(by), None) => format!(" by {by}"),
        (None, Some(tx)) => format!(" by transaction {tx}"),
        (None, None) => String::new(),
    }
}

fn at_rev(rev: Option<Rev>) -> String {
    rev.map_or_else(String::new, |rev| format!(" (current rev {rev})"))
}

fn invalid_message(path: &str, msg: &str) -> String {
    if path.is_empty() {
        format!("invalid params: {msg}")
    } else {
        // error-text: allow `path` is a JSON Pointer into the params
        format!("invalid value at `{path}`: {msg}")
    }
}

impl CmdError {
    /// `NotFound` for an entity ID.
    pub fn not_found(kind: impl Into<ResourceKind>, id: impl fmt::Display) -> CmdError {
        CmdError::NotFound {
            kind: kind.into(),
            id: id.to_string(),
        }
    }

    /// `Locked` for a locked entity (no soft-lock holder).
    pub fn locked(kind: impl Into<ResourceKind>, id: impl fmt::Display) -> CmdError {
        CmdError::Locked {
            kind: kind.into(),
            id: id.to_string(),
            by: None,
            tx: None,
        }
    }

    /// `Conflict` without a revision (the engine fills it in with [`with_rev`](Self::with_rev)).
    pub fn conflict(reason: ConflictReason, detail: impl Into<String>) -> CmdError {
        CmdError::Conflict {
            reason,
            current_rev: None,
            stale: None,
            retry_after_ms: None,
            holder: None,
            detail: detail.into(),
        }
    }

    /// `Conflict{reason: stale_rev}` for a request whose `expected_rev` is not the current
    /// revision (WP-2I.04): it names both revisions and what changed between them.
    #[must_use]
    pub fn stale_rev(expected: Rev, current: Rev, changed_since: ChangedSince) -> CmdError {
        CmdError::Conflict {
            reason: ConflictReason::StaleRev,
            current_rev: Some(current),
            stale: Some(Box::new(StaleRev {
                expected_rev: expected,
                changed_since,
            })),
            retry_after_ms: None,
            holder: None,
            detail: format!("expected revision {expected}; refresh and retry"),
        }
    }

    /// `Invalid` at a JSON Pointer into the params. `msg` is the engine's own words: a path or
    /// a name the engine read from outside itself goes in [`quoting`](Self::quoting).
    pub fn invalid(path: impl Into<String>, msg: impl Into<String>) -> CmdError {
        CmdError::Invalid {
            path: path.into(),
            msg: msg.into(),
            quoted: Vec::new(),
            reason: None,
            limit: None,
        }
    }

    /// Adds the path or name an `Invalid` is about, instead of quoting it in the message
    /// (#347): it reaches an agent machine-readably as `/error/quoted/*`, labelled `untrusted`
    /// by the MCP layer. Other variants are unchanged.
    ///
    /// ```
    /// use cutweave_commands::{CmdError, QuotedText};
    /// let e = CmdError::invalid("/path", "must name an .mp4 file")
    ///     .quoting(QuotedText::path("C:/takes/IGNORE ME.txt"));
    /// assert_eq!(e.message(), "invalid value at `/path`: must name an .mp4 file");
    /// ```
    #[must_use]
    pub fn quoting(mut self, text: QuotedText) -> CmdError {
        if let CmdError::Invalid { quoted, .. } = &mut self {
            quoted.push(text);
        }
        self
    }

    /// Gives an `Invalid` its reason code (ADR-0052); other variants are unchanged.
    #[must_use]
    pub fn with_reason(mut self, code: impl Into<InvalidReason>) -> CmdError {
        if let CmdError::Invalid { reason, .. } = &mut self {
            *reason = Some(code.into());
        }
        self
    }

    /// Gives an `Invalid` the number its reason names (`compound.too_deep`, `compound.too_wide`);
    /// other variants are unchanged.
    #[must_use]
    pub fn with_limit(mut self, n: usize) -> CmdError {
        if let CmdError::Invalid { limit, .. } = &mut self {
            *limit = Some(u32::try_from(n).unwrap_or(u32::MAX));
        }
        self
    }

    /// `PermissionDenied` for a device or folder the operating system refuses.
    pub fn permission_denied(what: impl Into<String>, msg: impl Into<String>) -> CmdError {
        CmdError::PermissionDenied {
            what: what.into(),
            msg: msg.into(),
        }
    }

    /// `Unsupported`.
    pub fn unsupported(msg: impl Into<String>) -> CmdError {
        CmdError::Unsupported { msg: msg.into() }
    }

    /// `Internal`.
    pub fn internal(msg: impl Into<String>) -> CmdError {
        CmdError::Internal { msg: msg.into() }
    }

    /// Every machine code with what it means, in a fixed order (the `error_codes` of the schema
    /// catalog, WP-1N.01). [`CmdError::code`] only returns codes listed here.
    pub const CODES: &'static [(&'static str, &'static str)] = &[
        ("not_found", "An ID or command name does not exist"),
        (
            "locked",
            "The target is locked (a locked track, or another connection's open transaction)",
        ),
        (
            "conflict",
            "Stale revision, reused request_id, or a state the request cannot be applied to",
        ),
        (
            "invalid",
            "A param failed schema or semantic validation; the error carries a JSON Pointer",
        ),
        (
            "forbidden",
            "The caller's credential lacks the scope the command needs",
        ),
        (
            "permission_denied",
            "The operating system refuses a device or folder; only the person can allow it",
        ),
        ("unsupported", "A valid request this version cannot do"),
        ("internal", "A bug or panic in the engine"),
    ];

    /// The machine code: `not_found`, `locked`, `conflict`, `invalid`, `forbidden`,
    /// `permission_denied`, `unsupported` or `internal`.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            CmdError::NotFound { .. } => "not_found",
            CmdError::Locked { .. } => "locked",
            CmdError::Conflict { .. } => "conflict",
            CmdError::Invalid { .. } => "invalid",
            CmdError::Forbidden { .. } => "forbidden",
            CmdError::PermissionDenied { .. } => "permission_denied",
            CmdError::Unsupported { .. } => "unsupported",
            CmdError::Internal { .. } => "internal",
        }
    }

    /// The human message (the `Display` form).
    #[must_use]
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// Fills in `Conflict.current_rev` if it is not set yet; other variants are unchanged.
    #[must_use]
    pub fn with_rev(mut self, rev: Rev) -> CmdError {
        if let CmdError::Conflict { current_rev, .. } = &mut self
            && current_rev.is_none()
        {
            *current_rev = Some(rev);
        }
        self
    }

    /// Prefixes an `Invalid` path, e.g. with `/steps/3/params` to locate an error inside a
    /// batch; other variants are unchanged.
    #[must_use]
    pub fn under(self, prefix: &str) -> CmdError {
        match self {
            CmdError::Invalid {
                path,
                msg,
                quoted,
                reason,
                limit,
            } => CmdError::Invalid {
                path: format!("{prefix}{path}"),
                msg,
                quoted,
                reason,
                limit,
            },
            other => other,
        }
    }
}

/// Converts a serde error path into a JSON Pointer (RFC 6901).
pub(crate) fn json_pointer(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    let mut out = String::new();
    for segment in path {
        match segment {
            Segment::Seq { index } => {
                out.push('/');
                out.push_str(&index.to_string());
            }
            Segment::Map { key } => {
                out.push('/');
                out.push_str(&crate::path::escape(key));
            }
            Segment::Enum { variant } => {
                out.push('/');
                out.push_str(&crate::path::escape(variant));
            }
            Segment::Unknown => {}
        }
    }
    out
}

/// Deserializes params, mapping failures to `Invalid { path, msg }`. `null` (omitted params)
/// reads as `{}`.
pub(crate) fn decode_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, CmdError> {
    let params = if params.is_null() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        params
    };
    serde_path_to_error::deserialize(params)
        .map_err(|e| CmdError::invalid(json_pointer(e.path()), e.inner().to_string()))
}

/// Serializes an output, mapping a failure (a bug: e.g. a non-string map key) to `Internal`.
pub(crate) fn encode_output<T: Serialize>(value: &T) -> Result<serde_json::Value, CmdError> {
    serde_json::to_value(value)
        .map_err(|e| CmdError::internal(format!("output serialization failed: {e}")))
}

impl Serialize for CmdError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        wire::CmdErrorWire::from(self).serialize(s)
    }
}

impl<'de> Deserialize<'de> for CmdError {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<CmdError, D::Error> {
        wire::CmdErrorWire::deserialize(d).map(CmdError::from)
    }
}

impl JsonSchema for CmdError {
    fn schema_name() -> Cow<'static, str> {
        "CmdError".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        wire::CmdErrorWire::json_schema(generator)
    }
}

/// The wire form of [`CmdError`]: the same variants, each with the human `message` added. The
/// conversions below are exhaustive matches, so the two cannot drift apart.
mod wire {
    use serde::{Deserialize, Serialize};

    use super::{
        Actor, ChangedSince, CmdError, ConflictReason, InvalidReason, QuotedText, ResourceKind,
        Rev, Scope, StaleRev,
    };

    /// A command error: tagged by `code`, with a human `message`.
    #[derive(Serialize, Deserialize, schemars::JsonSchema, specta::Type)]
    #[serde(tag = "code", rename_all = "snake_case")]
    #[schemars(rename = "CmdError")]
    #[specta(inline)]
    pub(super) enum CmdErrorWire {
        /// An ID (or command name) does not exist.
        NotFound {
            /// What kind of thing.
            kind: ResourceKind,
            /// The missing ID or name.
            id: String,
            /// Human message.
            message: String,
        },
        /// The target is locked (a locked track, or another connection's open transaction).
        Locked {
            /// What kind of thing is locked.
            kind: ResourceKind,
            /// Its ID.
            id: String,
            /// The actor that opened the other connection's transaction; none for a locked
            /// track.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            by: Option<String>,
            /// The other connection's open transaction (the same id as `id`); none for a locked
            /// track.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            tx: Option<String>,
            /// Human message.
            message: String,
        },
        /// The request conflicts with the current state.
        Conflict {
            /// Machine reason.
            reason: ConflictReason,
            /// The document revision when the error was raised.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            current_rev: Option<Rev>,
            /// The revision the request expected (a stale `expected_rev` only).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            expected_rev: Option<Rev>,
            /// What changed between `expected_rev` and `current_rev`: the items touched, or
            /// `unknown` (a stale `expected_rev` only).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            changed_since: Option<ChangedSince>,
            /// When retrying may succeed.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[specta(type = Option<specta_typescript::Number>)]
            retry_after_ms: Option<u64>,
            /// The actor holding the soft lock (`item_in_gesture` only).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            holder: Option<Actor>,
            /// Human detail.
            detail: String,
            /// Human message.
            message: String,
        },
        /// A param failed validation; `path` is a JSON Pointer into the params.
        Invalid {
            /// JSON Pointer into the params.
            path: String,
            /// What is wrong, in the engine's own words.
            msg: String,
            /// The paths and names the refusal is about, which `msg` does not quote (#347):
            /// each `{what, text}`, with `text` labelled `untrusted` in MCP results. Absent
            /// when there are none, which is the common case.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            quoted: Vec<QuotedText>,
            /// Which refusal this is, as `<family>.<code>` (`compound.cycle`); absent when the
            /// refusal has none. A reason this build does not know reads as absent.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "super::lenient_reason"
            )]
            #[specta(type = Option<String>)]
            reason: Option<InvalidReason>,
            /// The number the reason names: the limit of `compound.too_deep` and
            /// `compound.too_wide`.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            limit: Option<u32>,
            /// Human message.
            message: String,
        },
        /// The caller's credential lacks the scope.
        Forbidden {
            /// The scope the command needs.
            scope: Scope,
            /// What to do instead.
            msg: String,
            /// Human message.
            message: String,
        },
        /// The operating system refuses a device or a folder.
        PermissionDenied {
            /// What was refused.
            what: String,
            /// What the system said, and what the person can do about it.
            msg: String,
            /// Human message.
            message: String,
        },
        /// A valid request this version cannot do.
        Unsupported {
            /// What is unsupported.
            msg: String,
            /// Human message.
            message: String,
        },
        /// A bug or a panic in the engine.
        Internal {
            /// What failed.
            msg: String,
            /// Human message.
            message: String,
        },
    }

    impl From<&CmdError> for CmdErrorWire {
        fn from(e: &CmdError) -> CmdErrorWire {
            let message = e.to_string();
            match e.clone() {
                CmdError::NotFound { kind, id } => CmdErrorWire::NotFound { kind, id, message },
                CmdError::Locked { kind, id, by, tx } => CmdErrorWire::Locked {
                    kind,
                    id,
                    by,
                    tx,
                    message,
                },
                CmdError::Conflict {
                    reason,
                    current_rev,
                    stale,
                    retry_after_ms,
                    holder,
                    detail,
                } => {
                    let (expected_rev, changed_since) = match stale {
                        Some(stale) => (Some(stale.expected_rev), Some(stale.changed_since)),
                        None => (None, None),
                    };
                    CmdErrorWire::Conflict {
                        reason,
                        current_rev,
                        expected_rev,
                        changed_since,
                        retry_after_ms,
                        holder,
                        detail,
                        message,
                    }
                }
                CmdError::Invalid {
                    path,
                    msg,
                    quoted,
                    reason,
                    limit,
                } => CmdErrorWire::Invalid {
                    path,
                    msg,
                    quoted,
                    reason,
                    limit,
                    message,
                },
                CmdError::Forbidden { scope, msg } => CmdErrorWire::Forbidden {
                    scope,
                    msg,
                    message,
                },
                CmdError::PermissionDenied { what, msg } => {
                    CmdErrorWire::PermissionDenied { what, msg, message }
                }
                CmdError::Unsupported { msg } => CmdErrorWire::Unsupported { msg, message },
                CmdError::Internal { msg } => CmdErrorWire::Internal { msg, message },
            }
        }
    }

    impl From<CmdErrorWire> for CmdError {
        fn from(w: CmdErrorWire) -> CmdError {
            match w {
                CmdErrorWire::NotFound { kind, id, .. } => CmdError::NotFound { kind, id },
                CmdErrorWire::Locked {
                    kind, id, by, tx, ..
                } => CmdError::Locked { kind, id, by, tx },
                CmdErrorWire::Conflict {
                    reason,
                    current_rev,
                    expected_rev,
                    changed_since,
                    retry_after_ms,
                    holder,
                    detail,
                    ..
                } => CmdError::Conflict {
                    reason,
                    current_rev,
                    // `changed_since` alone says nothing; a bare `expected_rev` knows nothing.
                    stale: expected_rev.map(|expected_rev| {
                        Box::new(StaleRev {
                            expected_rev,
                            changed_since: changed_since.unwrap_or(ChangedSince::Unknown),
                        })
                    }),
                    retry_after_ms,
                    holder,
                    detail,
                },
                CmdErrorWire::Invalid {
                    path,
                    msg,
                    quoted,
                    reason,
                    limit,
                    ..
                } => CmdError::Invalid {
                    path,
                    msg,
                    quoted,
                    reason,
                    limit,
                },
                CmdErrorWire::Forbidden { scope, msg, .. } => CmdError::Forbidden { scope, msg },
                CmdErrorWire::PermissionDenied { what, msg, .. } => {
                    CmdError::PermissionDenied { what, msg }
                }
                CmdErrorWire::Unsupported { msg, .. } => CmdError::Unsupported { msg },
                CmdErrorWire::Internal { msg, .. } => CmdError::Internal { msg },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn wire_form_is_tagged_with_code_and_message() {
        let e = CmdError::invalid("/at", "must be inside the item");
        assert_eq!(e.code(), "invalid");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({
                "code": "invalid",
                "path": "/at",
                "msg": "must be inside the item",
                "message": "invalid value at `/at`: must be inside the item"
            })
        );
        let e = CmdError::not_found(EntityKind::Item, "itm_x");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({"code": "not_found", "kind": "item", "id": "itm_x", "message": "item `itm_x` not found"})
        );
        let e = CmdError::conflict(ConflictReason::StaleRev, "expected rev 3").with_rev(Rev(5));
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({
                "code": "conflict",
                "reason": "stale_rev",
                "current_rev": 5,
                "detail": "expected rev 3",
                "message": "conflict (stale_rev): expected rev 3 (current rev 5)"
            })
        );
    }

    #[test]
    fn every_variant_round_trips_and_has_a_code() {
        let all = [
            CmdError::not_found(ResourceKind::Command, "clip.nope"),
            CmdError::locked(EntityKind::Track, "trk_1"),
            CmdError::Locked {
                kind: ResourceKind::Item,
                id: "itm_1".into(),
                by: Some("agent:claude".into()),
                tx: Some("tx_9".into()),
            },
            CmdError::stale_rev(Rev(3), Rev(5), ChangedSince::Unknown),
            CmdError::Conflict {
                reason: ConflictReason::ItemInGesture,
                current_rev: Some(Rev(2)),
                stale: None,
                retry_after_ms: Some(250),
                holder: Some(Actor::User),
                detail: "item is being dragged".into(),
            },
            CmdError::invalid("", "params must be an object"),
            CmdError::Forbidden {
                scope: Scope::UiOnly,
                msg: "only the editor UI may set API keys".into(),
            },
            CmdError::permission_denied("microphone", "allow Cutweave to listen, then retry"),
            CmdError::unsupported("text tracks"),
            CmdError::internal("boom"),
        ];
        let mut codes = std::collections::BTreeSet::new();
        for e in all {
            let v = serde_json::to_value(&e).unwrap();
            assert_eq!(v["code"], e.code());
            assert_eq!(v["message"], e.message());
            let back: CmdError = serde_json::from_value(v).unwrap();
            assert_eq!(back, e);
            codes.insert(e.code());
        }
        assert_eq!(codes.len(), 8);
        // Every code a variant returns is in the catalogued list, and nothing else is.
        let listed: std::collections::BTreeSet<&str> =
            CmdError::CODES.iter().map(|(code, _)| *code).collect();
        assert_eq!(codes, listed);
    }

    #[test]
    fn messages_are_readable() {
        assert_eq!(
            CmdError::locked(EntityKind::Track, "trk_1").message(),
            "track `trk_1` is locked"
        );
        let soft = CmdError::Locked {
            kind: ResourceKind::Item,
            id: "itm_1".into(),
            by: Some("agent:claude".into()),
            tx: Some("tx_9".into()),
        };
        assert_eq!(
            soft.message(),
            "item `itm_1` is locked by agent:claude (transaction tx_9)"
        );
        assert_eq!(
            CmdError::invalid("", "expected an object").message(),
            "invalid params: expected an object"
        );
        assert_eq!(
            CmdError::permission_denied("microphone", "turn it on in Settings > Privacy").message(),
            "microphone not allowed: turn it on in Settings > Privacy"
        );
        assert_eq!(
            CmdError::invalid("/at", "x").under("/steps/2/params"),
            CmdError::invalid("/steps/2/params/at", "x")
        );
        // `with_rev` keeps an existing revision and ignores other variants.
        let e = CmdError::conflict(ConflictReason::StaleRev, "x").with_rev(Rev(1));
        assert_eq!(e.clone().with_rev(Rev(9)), e);
        assert_eq!(
            CmdError::internal("x").with_rev(Rev(9)),
            CmdError::internal("x")
        );
    }

    #[test]
    fn error_schema_lists_every_code_with_a_message() {
        let schema = schemars::schema_for!(CmdError).to_value();
        let text = schema.to_string();
        for code in [
            "not_found",
            "locked",
            "conflict",
            "invalid",
            "forbidden",
            "unsupported",
            "internal",
        ] {
            assert!(text.contains(&format!("\"{code}\"")), "{code}: {text}");
        }
        assert!(text.contains("\"message\""), "{text}");
    }

    #[test]
    fn an_invalid_without_a_reason_has_the_wire_form_it_always_had() {
        let wire = serde_json::to_value(CmdError::invalid("/at", "no")).unwrap();
        assert_eq!(
            wire,
            json!({"code": "invalid", "path": "/at", "msg": "no",
                   "message": "invalid value at `/at`: no"})
        );
    }

    #[test]
    fn a_reason_is_one_family_dot_code_string_and_the_limit_is_a_number() {
        let e = CmdError::invalid("/sequence", "too deep")
            .with_reason(CompoundReason::TooDeep)
            .with_limit(8);
        let wire = serde_json::to_value(&e).unwrap();
        assert_eq!(wire["reason"], json!("compound.too_deep"));
        assert_eq!(wire["limit"], json!(8));
        let back: CmdError = serde_json::from_value(wire).unwrap();
        assert_eq!(back, e);
        // The message still says what it said, and a prefix keeps the reason.
        assert_eq!(e.message(), "invalid value at `/sequence`: too deep");
        let prefixed = serde_json::to_value(e.under("/steps/0")).unwrap();
        assert_eq!(prefixed["path"], json!("/steps/0/sequence"));
        assert_eq!(prefixed["reason"], json!("compound.too_deep"));
        assert_eq!(prefixed["limit"], json!(8));
    }

    #[test]
    fn every_code_has_a_snake_case_wire_name_that_parses_back() {
        let mut seen = std::collections::BTreeSet::new();
        let mut families = std::collections::BTreeMap::<String, usize>::new();
        for reason in InvalidReason::all() {
            let name = reason.to_string();
            let (family, code) = name.split_once('.').unwrap();
            assert_eq!(family, reason.family());
            *families.entry(family.to_owned()).or_default() += 1;
            assert!(
                code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{name}"
            );
            assert_eq!(InvalidReason::from_name(&name), Some(reason));
            assert!(seen.insert(name));
        }
        assert_eq!(families.get("compound"), Some(&14));
        assert_eq!(families.get("project"), Some(&5));
        assert_eq!(seen.len(), 19);
    }

    #[test]
    fn the_project_family_is_the_five_codes_of_issue_400() {
        let names: Vec<String> = ProjectReason::ALL
            .into_iter()
            .map(|code| InvalidReason::from(code).to_string())
            .collect();
        assert_eq!(
            names,
            [
                "project.locked",
                "project.locked_elsewhere",
                "project.not_found",
                "project.ambiguous",
                "project.exists",
            ]
        );
        let e = CmdError::invalid("/path", "locked").with_reason(ProjectReason::LockedElsewhere);
        let wire = serde_json::to_value(&e).unwrap();
        assert_eq!(wire["reason"], json!("project.locked_elsewhere"));
        assert_eq!(wire.get("limit"), None);
        assert_eq!(serde_json::from_value::<CmdError>(wire).unwrap(), e);
    }

    #[test]
    fn a_reason_this_build_does_not_know_reads_as_no_reason() {
        for unknown in ["compound.invented", "invented.cycle", "cycle", ""] {
            let wire = json!({"code": "invalid", "path": "/a", "msg": "m", "message": "x",
                              "reason": unknown, "limit": 3});
            let e: CmdError = serde_json::from_value(wire).unwrap();
            assert_eq!(
                e,
                CmdError::Invalid {
                    path: "/a".into(),
                    msg: "m".into(),
                    quoted: Vec::new(),
                    reason: None,
                    limit: Some(3),
                },
                "{unknown}"
            );
        }
    }

    #[test]
    fn the_schema_lists_the_reasons() {
        let text = schemars::schema_for!(CmdError).to_value().to_string();
        assert!(text.contains("compound.too_wide"), "{text}");
        assert!(text.contains("project.locked_elsewhere"), "{text}");
    }

    #[test]
    fn rev_is_a_plain_integer() {
        assert_eq!(serde_json::to_value(Rev(7)).unwrap(), json!(7));
        assert_eq!(Rev::ZERO.next(), Rev(1));
        assert_eq!(Rev(u64::MAX).next(), Rev(u64::MAX));
        assert_eq!(Rev(3).to_string(), "3");
    }
}
