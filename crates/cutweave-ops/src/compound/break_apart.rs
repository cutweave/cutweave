// SPDX-License-Identifier: GPL-3.0-or-later
//! `compound.break_apart` (WP-2B.04): the inverse of [`super::create`]. The inner sequence's
//! items come back onto the outer timeline where the compound clip played them, and the clip
//! (with its linked sound) goes away.
//!
//! The command only takes a compound clip that plays its whole inner sequence at normal speed:
//! `source_in` at zero, the clip as long as the sequence, no speed change, no reverse, no
//! freeze. Anything else would mean flattening what the clip *shows* rather than putting back
//! what it holds — trimming, retiming and resampling every inner item — so it is refused with a
//! message saying what to undo first. That is what makes the round trip with `compound.create`
//! exact.
//!
//! Each inner track goes onto an outer track of the same kind that is free over the whole
//! range, searched from the compound clip's own track downwards; when none is, a track is
//! created above it. The inner sequence is removed with the clip when nothing else plays it.

use cutweave_commands::CompoundReason;
use cutweave_commands::{CmdError, Command, QueryCtx, Tx, command, wire};
use cutweave_model::{
    EntityKind, GroupId, ItemId, MediaId, Project, Sequence, SequenceId, Speed, Time, TrackId,
    TrackKind,
};

use crate::report::EditReport;
use crate::timeline::placement::{DryIds, Edit, Ids};

/// Result of `compound.break_apart`.
#[wire]
pub struct CompoundBreakApartOutput {
    /// The timeline that changed.
    pub sequence: SequenceId,
    /// The items that came back, in track order then start order.
    pub items: Vec<ItemId>,
    /// The compound clips that were removed (the picture and its linked sound).
    pub removed_clips: Vec<ItemId>,
    /// Tracks created to make room, in creation order.
    pub created_tracks: Vec<TrackId>,
    /// The inner sequence, when it was removed with the clip (nothing else played it).
    pub removed_sequence: Option<SequenceId>,
    /// The `sequence_ref` asset, when it was removed with the sequence.
    pub removed_media: Option<MediaId>,
    /// What changed on the timeline.
    pub report: EditReport,
}

/// Puts a compound clip's contents back on the timeline and removes the clip.
///
/// The inner items return at their own positions relative to the clip's start, keeping their
/// links, attachments and markers. Each inner track lands on an outer track of the same kind
/// that is free over the range, or on a new track above. The inner sequence is deleted when no
/// other compound clip plays it.
///
/// Fails with `Invalid` when the item is not a compound clip, or when it does not play its whole
/// inner sequence at normal speed (trim, speed, reverse or a freeze frame): reset those first.
#[command(
    name = "compound.break_apart",
    menu = "Clip/BreakApart",
    summary = "Put a compound clip's items back on the timeline and remove the clip",
    undoable,
    mcp = "catalog",
    annotations(destructive = true, idempotent = false)
)]
pub struct CompoundBreakApart {
    /// The compound clip.
    pub item: ItemId,
}

/// What the command will do.
struct Plan {
    outer: SequenceId,
    inner: SequenceId,
    /// The compound clips to remove (the one asked for and its linked partners that play the
    /// same sequence).
    remove: Vec<ItemId>,
    /// The track the clip asked for sits on: where the search for room starts.
    home: TrackId,
    /// Where the inner time zero lands on the outer timeline.
    at: i64,
    media: MediaId,
}

fn plan(cmd: &CompoundBreakApart, doc: &Project) -> Result<Plan, CmdError> {
    let (outer, inner) = super::compound_clip("/item", doc, cmd.item)?;
    let sequence = doc
        .sequences
        .get(&outer)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, outer))?;
    let (home, item) = sequence
        .find_item(&cmd.item)
        .ok_or_else(|| CmdError::not_found(EntityKind::Item, cmd.item))?;
    let home = home.id;
    let clip = item
        .as_clip()
        .ok_or_else(|| CmdError::invalid("/item", "that item is not a clip"))?;
    let whole = doc
        .sequences
        .get(&inner)
        .map_or(cutweave_model::Duration::ZERO, Sequence::duration);
    let problem = if clip.source_in != Time::ZERO {
        Some((
            "it starts part-way into the sequence",
            CompoundReason::TrimmedStart,
        ))
    } else if clip.duration != whole {
        Some((
            "it is not as long as the sequence it plays",
            CompoundReason::TrimmedEnd,
        ))
    } else if clip.speed != Speed::ONE {
        Some(("its speed is not normal", CompoundReason::Speed))
    } else if clip.reverse {
        Some(("it plays backwards", CompoundReason::Reversed))
    } else if clip.freeze.is_some() {
        Some(("it is a freeze frame", CompoundReason::Frozen))
    } else {
        None
    };
    if let Some((problem, reason)) = problem {
        return Err(CmdError::invalid(
            "/item",
            format!(
                "this compound clip cannot be broken apart because {problem}; reset its trim, \
                 speed, direction and freeze first, or enter the sequence and edit it there"
            ),
        )
        .with_reason(reason));
    }
    // The linked partners that play the same sequence are the other half of the pair
    // `compound.create` made; anything else linked to it keeps its own life.
    let mut remove = vec![cmd.item];
    if let Some(group) = clip.linked_group {
        for track in sequence.tracks_in_order() {
            for other in track.items.iter() {
                if other.id() != cmd.item
                    && other.linked_group() == Some(group)
                    && other.media().and_then(|m| doc.compound_target(m)) == Some(inner)
                {
                    remove.push(other.id());
                }
            }
        }
    }
    Ok(Plan {
        outer,
        inner,
        remove,
        home,
        at: clip.start.flicks(),
        media: clip.media,
    })
}

fn time(flicks: i64) -> Time {
    Time::from_flicks(flicks).unwrap_or(Time::MAX)
}

/// Removes the compound clips and puts the inner items back. The returned IDs are in the order
/// they were minted, so `validate` and `apply` plan the same edit.
fn unpack(
    e: &mut Edit<'_>,
    ids: &mut dyn Ids,
    doc: &Project,
    p: &Plan,
) -> Result<(Vec<ItemId>, Vec<TrackId>), CmdError> {
    for id in &p.remove {
        e.remove(*id);
    }
    let inner = doc
        .sequences
        .get(&p.inner)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, p.inner))?;
    // New IDs first, in a fixed order, so links and attachments can follow.
    let mut items: std::collections::BTreeMap<ItemId, ItemId> = std::collections::BTreeMap::new();
    let mut groups: std::collections::BTreeMap<GroupId, GroupId> =
        std::collections::BTreeMap::new();
    for track in inner.tracks_in_order() {
        for item in track.items.iter() {
            items.insert(item.id(), e.mint(ids));
            if let Some(g) = item.linked_group() {
                groups.entry(g).or_insert_with(|| e.mint(ids));
            }
        }
    }
    let mut placed = Vec::new();
    let mut taken: Vec<TrackId> = Vec::new();
    let mut created = Vec::new();
    for source in inner.tracks_in_order() {
        if source.items.is_empty() {
            continue;
        }
        let (first, last) = extent(source, p.at);
        let target = if let Some(id) = room(e, source.kind, p.home, &taken, first, last) {
            id
        } else {
            // A new track takes the kind of the one it goes above, so the anchor has to be of
            // the inner track's kind: the compound clip's own track when it matches, else the
            // topmost track of that kind.
            let anchor = anchor_of(e, source.kind, p.home).ok_or_else(|| {
                CmdError::invalid(
                    "/item",
                    format!(
                        "the sequence has no {} track to put the inner items back on; add one                          first",
                        source.kind
                    ),
                )
                .with_reason(CompoundReason::NoRoom)
            })?;
            let id = e.new_track_above(ids, anchor);
            created.push(id);
            id
        };
        taken.push(target);
        for item in source.items.iter() {
            let mut back = item.clone();
            back.set_id(items[&item.id()]);
            back.set_start(time(p.at.saturating_add(item.start().flicks())));
            back.set_linked_group(item.linked_group().and_then(|g| groups.get(&g).copied()));
            back.set_attached_to(
                item.attached_to()
                    .and_then(|parent| items.get(&parent).copied()),
            );
            let markers = back
                .markers()
                .values()
                .map(|m| {
                    let mut m = m.clone();
                    m.id = e.mint(ids);
                    (m.id, m)
                })
                .collect::<cutweave_model::Markers>();
            *back.markers_mut() = markers;
            placed.push(back.id());
            e.insert(target, back);
        }
    }
    Ok((placed, created))
}

/// The outer range `track`'s items will occupy once shifted to `at`.
fn extent(track: &cutweave_model::Track, at: i64) -> (i64, i64) {
    let (mut first, mut last) = (i64::MAX, i64::MIN);
    for item in track.items.iter() {
        let s = at.saturating_add(item.start().flicks());
        first = first.min(s);
        last = last.max(s.saturating_add(item.duration().flicks()));
    }
    (first.min(last), last)
}

/// An outer track of `kind` that is free over `[first, last)` and not already taken by another
/// inner track: the clip's own track first, then the rest top to bottom.
fn room(
    e: &Edit<'_>,
    kind: TrackKind,
    home: TrackId,
    taken: &[TrackId],
    first: i64,
    last: i64,
) -> Option<TrackId> {
    let order: Vec<TrackId> = e
        .seq
        .tracks_in_order()
        .filter(|t| t.kind == kind && !t.locked)
        .map(|t| t.id)
        .collect();
    let home_first = order.iter().copied().filter(|t| *t == home);
    home_first
        .chain(order.iter().copied().filter(|t| *t != home))
        .find(|t| !taken.contains(t) && e.blocker(*t, first, last, None).is_none())
}

/// A track of `kind` to create a new one above: the compound clip's own track when it is of
/// that kind, else the topmost one of that kind.
fn anchor_of(e: &Edit<'_>, kind: TrackKind, home: TrackId) -> Option<TrackId> {
    if e.seq.track(&home).is_some_and(|t| t.kind == kind) {
        return Some(home);
    }
    e.seq
        .tracks_in_order()
        .find(|t| t.kind == kind)
        .map(|t| t.id)
}

impl Command for CompoundBreakApart {
    type Output = CompoundBreakApartOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let p = plan(self, ctx.doc())?;
        let mut ids = DryIds::default();
        let mut e = Edit::new(ctx.doc(), p.outer, "/item")?;
        unpack(&mut e, &mut ids, ctx.doc(), &p)?;
        e.finish(&mut ids).map(drop)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<CompoundBreakApartOutput, CmdError> {
        let doc = tx.doc().clone();
        let p = plan(self, &doc)?;
        let mut e = Edit::new(&doc, p.outer, "/item")?;
        let (items, created_tracks) = unpack(&mut e, tx, &doc, &p)?;
        let plan = e.finish(tx)?;
        let report = plan.commit(tx)?;
        // Once the clips are gone, the inner sequence may have no users left; then it goes with
        // them, so that breaking apart what `compound.create` made leaves the project as it was.
        let orphan = tx.doc().compound_refs(p.inner).is_empty();
        let (removed_sequence, removed_media) = if orphan {
            tx.remove_sequence(p.inner)?;
            tx.remove_media(p.media)?;
            (Some(p.inner), Some(p.media))
        } else {
            (None, None)
        };
        Ok(CompoundBreakApartOutput {
            sequence: p.outer,
            items,
            removed_clips: p.remove,
            created_tracks,
            removed_sequence,
            removed_media,
            report,
        })
    }
}
