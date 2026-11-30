// SPDX-License-Identifier: GPL-3.0-or-later
//! The `compound` namespace (WP-2B.04; arch §4.3, §5.1): a sequence used as media.
//!
//! A compound clip is an ordinary [`Clip`](cutweave_model::Clip) playing a `sequence_ref` asset,
//! which names another sequence of the same project. The model side landed with WP-1A.02
//! ([`MediaKind::SequenceRef`], the load-time cycle check, `sequence.delete` refusing a
//! referenced sequence); this is the way in and out:
//!
//! * `compound.create`: replaces a selection with one clip playing a new sequence that holds it.
//! * `compound.break_apart` ([`break_apart`]): the inverse, putting the inner items back.
//! * `sequence.insert_as_compound`: drops a sequence the project already has onto a timeline.
//! * `compound.open` (`view`): shows the inner sequence, for editing it. The registry reserves the
//!   `view` flag for `view.*` names, so it is registered as `view.enter_compound` (the name
//!   WP-2B.05 already names as its interface).
//! * `sequence.references`: which timelines play a sequence (what the UI warns with before a
//!   delete, WP-2B.05).
//!
//! **Cycles and depth.** A sequence may not play itself, directly or through other compound
//! clips, and a chain of them may hold at most [`MAX_COMPOUND_DEPTH`] sequences. Every command
//! here that creates or retargets a reference asks
//! [`Project::compound_edge_allowed`](cutweave_model::Project::compound_edge_allowed) first, so
//! the refusal is the same wherever the reference comes from — including `timeline.insert`,
//! `timeline.paste` and `sequence.create_from_media`, which place a compound asset like any
//! other.
//!
//! The depth limit is what keeps the recursive render finite: every level is another offscreen
//! canvas, re-evaluated for each frame of the timeline above it, so the cost of a frame grows
//! with the nesting and the limit is where that growth stops.

pub mod break_apart;
pub mod create;

use cutweave_commands::CompoundReason;
use cutweave_commands::{
    CmdError, EngineCommand, Query, QueryCtx, Registry, RegistryError, command, query, wire,
};
use cutweave_model::{
    CompoundEdgeError, Duration, EntityKind, ItemId, MAX_COMPOUND_DEPTH, MediaAsset, MediaId,
    MediaKind, Project, SequenceId, Time, TimeInput, TrackId, TrackKind,
};

use crate::timeline::{PlacementMode, TimelineInsert, TimelineInsertOutput};
use crate::view::{ViewCtx, ViewSetActiveSequenceOutput};

/// Registers the `compound.*` commands, `sequence.insert_as_compound` and
/// `sequence.references`.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<create::CompoundCreate>()?
        .register::<break_apart::CompoundBreakApart>()?
        .register::<SequenceInsertAsCompound>()?
        .register::<ViewEnterCompound>()?
        .register::<SequenceReferences>()?;
    Ok(())
}

// ----- shared checks -------------------------------------------------------------------------

/// `Invalid` at `path` unless `outer` may play `inner` as a compound clip: a cycle, nesting past
/// [`MAX_COMPOUND_DEPTH`], or a frame that would draw more nested canvases than
/// [`MAX_COMPOUND_SCENES`](cutweave_model::MAX_COMPOUND_SCENES).
pub(crate) fn check_edge(
    path: &str,
    doc: &Project,
    outer: SequenceId,
    inner: SequenceId,
) -> Result<(), CmdError> {
    let refused = |e: &CompoundEdgeError, reason: CompoundReason| {
        CmdError::invalid(path, e.to_string()).with_reason(reason)
    };
    match doc.compound_edge_allowed(outer, inner) {
        Ok(()) => Ok(()),
        Err(e @ CompoundEdgeError::Cycle { .. }) => Err(refused(&e, CompoundReason::Cycle)),
        Err(e @ CompoundEdgeError::TooDeep { limit, .. }) => {
            Err(refused(&e, CompoundReason::TooDeep).with_limit(limit))
        }
        Err(e @ CompoundEdgeError::TooWide { limit, .. }) => {
            Err(refused(&e, CompoundReason::TooWide).with_limit(limit))
        }
    }
}

/// The length a compound clip of `inner` plays: the inner sequence's own length. A sequence with
/// nothing in it has nothing to play.
pub(crate) fn inner_duration(doc: &Project, inner: SequenceId) -> Result<Duration, CmdError> {
    let sequence = doc
        .sequences
        .get(&inner)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, inner))?;
    let duration = sequence.duration();
    if duration == Duration::ZERO {
        return Err(CmdError::invalid(
            "/sequence",
            format!("sequence `{inner}` is empty, so there is nothing to play"),
        )
        .with_reason(CompoundReason::EmptySequence));
    }
    Ok(duration)
}

/// The length a clip of `media` plays when it is a compound asset, for the places that resolve a
/// clip's bounds from its media ([`crate::timeline::insert`]).
#[must_use]
pub fn compound_duration(doc: &Project, media: MediaId) -> Option<Duration> {
    let inner = doc.compound_target(media)?;
    let duration = doc.sequences.get(&inner)?.duration();
    (duration > Duration::ZERO).then_some(duration)
}

/// Whether a compound asset's inner sequence has anything to hear: an audible audio track with
/// an item on it, at any depth. Bounded by [`MAX_COMPOUND_DEPTH`], so a cyclic document answers.
#[must_use]
pub fn compound_has_audio(doc: &Project, media: MediaId) -> bool {
    doc.compound_target(media)
        .is_some_and(|inner| sequence_has_audio(doc, inner, 1))
}

fn sequence_has_audio(doc: &Project, seq: SequenceId, depth: usize) -> bool {
    let Some(sequence) = doc.sequences.get(&seq) else {
        return false;
    };
    sequence.tracks_in_order().any(|track| {
        track.kind == TrackKind::Audio
            && track.items.iter().any(|item| {
                let media = item.media();
                match media.and_then(|m| doc.media.get(&m)).map(|a| a.kind) {
                    Some(MediaKind::SequenceRef) => {
                        depth < MAX_COMPOUND_DEPTH
                            && media
                                .and_then(|m| doc.compound_target(m))
                                .is_some_and(|i| sequence_has_audio(doc, i, depth + 1))
                    }
                    Some(_) => true,
                    None => false,
                }
            })
    })
}

/// The `sequence_ref` asset of `inner`, reusing the one the bin already has: a sequence dropped
/// twice is one asset with two clips, so the bin does not fill up with duplicates.
pub(crate) fn asset_for(doc: &Project, inner: SequenceId) -> Option<MediaId> {
    doc.media
        .values()
        .find(|a| a.kind == MediaKind::SequenceRef && a.sequence == Some(inner))
        .map(|a| a.id)
}

/// `(the timeline holding `item`, the sequence it plays)`, when `item` is a compound clip of
/// `doc`.
pub(crate) fn compound_clip(
    path: &str,
    doc: &Project,
    item: ItemId,
) -> Result<(SequenceId, SequenceId), CmdError> {
    let (sequence, clip) = doc
        .sequences
        .iter()
        .find_map(|(id, s)| s.find_item(&item).map(|(_, i)| (*id, i)))
        .ok_or_else(|| CmdError::not_found(EntityKind::Item, item))?;
    let clip = clip
        .as_clip()
        .ok_or_else(|| CmdError::invalid(path, "that item is not a clip"))?;
    let inner = doc.compound_target(clip.media).ok_or_else(|| {
        CmdError::invalid(
            path,
            format!("item `{item}` is not a compound clip (it plays no sequence)"),
        )
    })?;
    Ok((sequence, inner))
}

// ----- sequence.insert_as_compound -----------------------------------------------------------

/// Result of `sequence.insert_as_compound`.
#[wire]
pub struct SequenceInsertAsCompoundOutput {
    /// The sequence that was placed.
    pub sequence: SequenceId,
    /// The `sequence_ref` asset the clip plays (new, or the one the bin already had).
    pub media: MediaId,
    /// The placement, as `timeline.insert` reports it.
    pub placed: TimelineInsertOutput,
}

/// Places a sequence of this project on a timeline as a compound clip: one clip playing the
/// whole inner sequence, its length following it. The `sequence_ref` asset is reused when the
/// bin already has one for that sequence. Placement follows `timeline.insert`, so the mode, the
/// magnetic track and the linked audio of a sequence that has sound all behave as usual.
///
/// Fails with `Invalid` when the sequence would end up inside itself, when the nesting would be
/// deeper than the limit, or when the sequence is empty.
#[command(
    name = "sequence.insert_as_compound",
    summary = "Place a sequence on a timeline as a compound clip",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct SequenceInsertAsCompound {
    /// The sequence to place (the inner one).
    pub sequence: SequenceId,
    /// The target track; the timeline it belongs to is the outer sequence.
    pub track: TrackId,
    /// Timeline position of the clip's first frame, `>= 0`.
    pub at: TimeInput,
    /// What happens to what is already there (default: as `timeline.insert`).
    pub mode: Option<PlacementMode>,
    /// Also place the inner sequence's sound as a linked clip (default `true`).
    pub link: Option<bool>,
    /// Track for the linked sound.
    pub audio_track: Option<TrackId>,
}

impl SequenceInsertAsCompound {
    /// The outer sequence (the one holding `track`), checked against the inner one.
    fn outer(&self, doc: &Project) -> Result<SequenceId, CmdError> {
        let outer = doc
            .sequences
            .iter()
            .find(|(_, s)| s.track(&self.track).is_some())
            .map(|(id, _)| *id)
            .ok_or_else(|| CmdError::not_found(EntityKind::Track, self.track))?;
        inner_duration(doc, self.sequence)?;
        check_edge("/sequence", doc, outer, self.sequence)?;
        Ok(outer)
    }

    fn insert(&self, sequence: SequenceId, media: MediaId) -> TimelineInsert {
        TimelineInsert {
            sequence,
            track: self.track,
            media,
            at: self.at,
            source_in: None,
            duration: None,
            overlap: None,
            link: self.link,
            mode: self.mode,
            audio_track: self.audio_track,
            ripple_all_tracks: None,
        }
    }
}

impl cutweave_commands::Command for SequenceInsertAsCompound {
    type Output = SequenceInsertAsCompoundOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let outer = self.outer(ctx.doc())?;
        // With no asset yet there is nothing to validate the placement against; the reference
        // checks above are what can fail before the asset exists.
        if let Some(media) = asset_for(ctx.doc(), self.sequence) {
            self.insert(outer, media).validate(ctx)?;
        }
        Ok(())
    }

    fn apply(
        &self,
        tx: &mut cutweave_commands::Tx<'_>,
    ) -> Result<SequenceInsertAsCompoundOutput, CmdError> {
        let outer = self.outer(tx.doc())?;
        let media = if let Some(id) = asset_for(tx.doc(), self.sequence) {
            id
        } else {
            let asset = MediaAsset::sequence_ref(tx.new_id::<MediaId>(), self.sequence);
            let id = asset.id;
            tx.insert_media(&asset)?;
            id
        };
        let placed = self.insert(outer, media).apply(tx)?;
        Ok(SequenceInsertAsCompoundOutput {
            sequence: self.sequence,
            media,
            placed,
        })
    }
}

// ----- view.enter_compound (WP-2B.04's compound.open) -------------------------------------------------------------------------

/// Shows the sequence a compound clip plays, so that it can be edited (the editor's breadcrumb
/// and the way back are WP-2B.05). A view command: it changes nothing in the project.
///
/// This is WP-2B.04's `compound.open`, registered under the `view.*` name the registry requires
/// for the `view` flag — the same move as `sequence.set_active` → `view.set_active_sequence`,
/// and the name WP-2B.05's interface line already uses.
#[command(
    name = "view.enter_compound",
    summary = "Show the sequence a compound clip plays",
    view,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct ViewEnterCompound {
    /// The compound clip to enter.
    pub item: ItemId,
}

impl EngineCommand for ViewEnterCompound {
    type Context = ViewCtx;
    type Output = ViewSetActiveSequenceOutput;
    fn run(&self, ctx: &mut ViewCtx) -> Result<ViewSetActiveSequenceOutput, CmdError> {
        let (_, inner) = compound_clip("/item", ctx.doc(), self.item)?;
        ctx.set_active_sequence(inner)?;
        Ok(ViewSetActiveSequenceOutput { sequence: inner })
    }
}

// ----- sequence.references -------------------------------------------------------------------

/// One compound clip playing a sequence.
#[wire]
pub struct SequenceReference {
    /// The timeline holding the clip.
    pub sequence: SequenceId,
    /// The track it sits on.
    pub track: TrackId,
    /// The clip.
    pub item: ItemId,
    /// The `sequence_ref` asset it plays.
    pub media: MediaId,
    /// Where it starts on that timeline.
    pub at: Time,
}

/// Result of `sequence.references`.
#[wire]
pub struct SequenceReferencesOutput {
    /// The sequence asked about.
    pub sequence: SequenceId,
    /// Every compound clip playing it, in document order.
    pub references: Vec<SequenceReference>,
    /// How many levels of nesting the sequence holds, itself counted (1 when it holds no
    /// compound clip).
    pub depth_below: u32,
    /// How many levels end at it, itself counted (1 when nothing plays it).
    pub depth_above: u32,
    /// Whether it can be deleted as far as compound clips are concerned (nothing plays it).
    pub deletable: bool,
}

/// Lists the compound clips that play a sequence, with how deep the nesting around it goes.
/// This is what tells the bin whether a sequence can be deleted and what a delete would break.
#[query(
    name = "sequence.references",
    summary = "List the compound clips that play a sequence",
    mcp = "catalog"
)]
pub struct SequenceReferences {
    /// The sequence.
    pub sequence: SequenceId,
}

impl Query for SequenceReferences {
    type Output = SequenceReferencesOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<SequenceReferencesOutput, CmdError> {
        let doc = ctx.doc();
        ctx.sequence(self.sequence)?;
        let references: Vec<SequenceReference> = doc
            .compound_refs(self.sequence)
            .into_iter()
            .filter_map(|r| {
                let at = doc
                    .sequences
                    .get(&r.sequence)?
                    .find_item(&r.item)
                    .map(|(_, i)| i.start())?;
                Some(SequenceReference {
                    sequence: r.sequence,
                    track: r.track,
                    item: r.item,
                    media: r.media,
                    at,
                })
            })
            .collect();
        Ok(SequenceReferencesOutput {
            sequence: self.sequence,
            deletable: references.is_empty(),
            depth_below: depth(doc.compound_depth_below(self.sequence)),
            depth_above: depth(doc.compound_depth_above(self.sequence)),
            references,
        })
    }
}

fn depth(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
