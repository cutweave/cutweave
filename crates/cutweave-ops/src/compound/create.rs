// SPDX-License-Identifier: GPL-3.0-or-later
//! `compound.create` (WP-2B.04): the selected items move into a new sequence and one clip
//! playing that sequence takes their place.
//!
//! The inner sequence keeps the relative layout exactly: it gets a track per track the
//! selection touched, in the same order and with the same kind, name and mix settings, and every
//! item keeps its position relative to the earliest selected one, with its linked groups,
//! attachments and markers. The outer timeline gets one compound clip over the whole span, plus
//! a linked audio clip when the selection had sound, so a compound behaves like any other clip
//! with picture and sound.
//!
//! The replacement must fit where the selection was: an unselected item inside the span is
//! refused rather than moved, because moving it would change the edit the user can see.

use cutweave_commands::CompoundReason;
use cutweave_commands::{CmdError, Command, QueryCtx, Tx, command, wire};
use cutweave_model::{
    Clip, Duration, EntityKind, GroupId, Item, ItemId, MarkerId, MediaAsset, MediaId, Sequence,
    SequenceId, Time, Track, TrackId, TrackKind,
};

use crate::report::EditReport;
use crate::timeline::placement::{DryIds, Edit, Ids};
use crate::util::{MAX_NAME_CHARS, check_name};

/// Most items one compound clip can be made of.
pub const MAX_COMPOUND_ITEMS: usize = 2_000;

/// Result of `compound.create`.
#[wire]
pub struct CompoundCreateOutput {
    /// The new sequence holding the items.
    pub sequence: SequenceId,
    /// The `sequence_ref` asset the compound clip plays.
    pub media: MediaId,
    /// The compound clips that replaced the selection: the picture first, then its linked sound.
    pub clips: Vec<ItemId>,
    /// The group the two share, when the selection had sound.
    pub linked_group: Option<GroupId>,
    /// Where the compound clip starts.
    pub at: Time,
    /// How long it is (the inner sequence's length).
    pub duration: Duration,
    /// How many items moved into the inner sequence (linked partners included).
    pub moved_items: u32,
    /// What changed on the outer timeline.
    pub report: EditReport,
}

/// Replaces the given items with one clip that plays a new sequence holding them.
///
/// The items must all be in one sequence. Linked partners of a selected item come along, so a
/// video and its sound are never split up. The new clip covers the whole span of the selection,
/// from the earliest start to the latest end, and the inner sequence keeps the relative layout:
/// the same tracks in the same order, the same gaps, the same links. A selection with sound also
/// gets a linked audio clip on the outer timeline.
///
/// Fails with `Invalid` when the items are in different sequences, when an unselected item sits
/// inside the span (select it too, or move it first), or when the nesting would be too deep.
#[command(
    name = "compound.create",
    menu = "Clip/CompoundClip",
    summary = "Replace the selected items with one clip playing a new sequence of them",
    undoable,
    // WP-2B.04 calls this one "core-eligible". The standard list (which `full` mirrors since
    // ADR-0040) has little room left in the 8,600 tokens ADR-0053 gave it, and this tool costs
    // about 110, so promoting it means raising that budget or dropping another tool: a decision
    // for the core tool table, not for this package.
    mcp = "catalog",
    annotations(destructive = true, idempotent = false)
)]
pub struct CompoundCreate {
    /// The items to pack, `1..=2000`; linked partners are added.
    pub items: Vec<ItemId>,
    /// Name of the new sequence (default `Compound <n>`).
    pub name: Option<String>,
}

/// What the command will do, worked out from the document alone.
struct Plan {
    outer: SequenceId,
    /// The items to move, by track, in the outer sequence's track order (top to bottom), each
    /// track's items in start order.
    by_track: Vec<(TrackId, Vec<ItemId>)>,
    earliest: i64,
    span: i64,
    /// Where the compound clip's picture goes: the touched magnetic main track if there is one,
    /// else the topmost touched video track.
    video: Option<TrackId>,
    /// The topmost touched audio track, where its sound goes.
    audio: Option<TrackId>,
}

/// The one sequence every named item is in: the first decides which, the rest must agree.
fn one_sequence(items: &[ItemId], doc: &cutweave_model::Project) -> Result<SequenceId, CmdError> {
    if items.is_empty() || items.len() > MAX_COMPOUND_ITEMS {
        return Err(CmdError::invalid(
            "/items",
            format!("give between 1 and {MAX_COMPOUND_ITEMS} items"),
        ));
    }
    let mut outer = None;
    for (i, id) in items.iter().enumerate() {
        let found = doc
            .sequences
            .iter()
            .find(|(_, s)| s.find_item(id).is_some())
            .map(|(seq, _)| *seq)
            .ok_or_else(|| CmdError::not_found(EntityKind::Item, *id))?;
        match outer {
            None => outer = Some(found),
            Some(first) if first == found => {}
            Some(first) => {
                return Err(CmdError::invalid(
                    format!("/items/{i}"),
                    format!(
                        "every item must be in one sequence; `{id}` is in `{found}`, not `{first}`"
                    ),
                ));
            }
        }
    }
    outer.ok_or_else(|| CmdError::invalid("/items", "give at least one item"))
}

/// `Invalid` when an item the selection leaves behind sits inside the span the compound clip
/// will cover: the replacement would have to move it, and that changes an edit the user can see.
fn span_is_free(
    sequence: &Sequence,
    by_track: &[(TrackId, Vec<ItemId>)],
    (earliest, latest): (i64, i64),
) -> Result<(), CmdError> {
    let selected: std::collections::BTreeSet<ItemId> = by_track
        .iter()
        .flat_map(|(_, i)| i.iter().copied())
        .collect();
    for (track_id, _) in by_track {
        let Some(track) = sequence.track(track_id) else {
            continue;
        };
        if let Some(other) = track
            .items
            .overlapping(time(earliest), time(latest))
            .find(|i| !selected.contains(&i.id()))
        {
            return Err(CmdError::invalid(
                "/items",
                format!(
                    "item `{}` on track `{}` sits inside the selection's span but is not \
                     selected; add it, or move it out of the way first",
                    other.id(),
                    track.name
                ),
            )
            .with_reason(CompoundReason::SelectionGap));
        }
    }
    Ok(())
}

fn plan(cmd: &CompoundCreate, doc: &cutweave_model::Project) -> Result<Plan, CmdError> {
    let outer = one_sequence(&cmd.items, doc)?;
    let sequence = doc
        .sequences
        .get(&outer)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, outer))?;

    // Linked partners come along: a group is never split between the inner and outer timeline.
    let groups: std::collections::BTreeSet<GroupId> = cmd
        .items
        .iter()
        .filter_map(|id| sequence.find_item(id).and_then(|(_, i)| i.linked_group()))
        .collect();
    let wanted: std::collections::BTreeSet<ItemId> = cmd.items.iter().copied().collect();
    let mut by_track: Vec<(TrackId, Vec<ItemId>)> = Vec::new();
    let (mut earliest, mut latest) = (i64::MAX, i64::MIN);
    let (mut video, mut audio) = (None, None);
    for track in sequence.tracks_in_order() {
        let mut taken: Vec<ItemId> = Vec::new();
        for item in track.items.iter() {
            let linked = item.linked_group().is_some_and(|g| groups.contains(&g));
            if !wanted.contains(&item.id()) && !linked {
                continue;
            }
            taken.push(item.id());
            earliest = earliest.min(item.start().flicks());
            latest = latest.max(
                item.start()
                    .flicks()
                    .saturating_add(item.duration().flicks()),
            );
        }
        if taken.is_empty() {
            continue;
        }
        match track.kind {
            // The magnetic main track has to stay gap-free from zero (INV-6, INV-7), so when
            // the selection touches it the compound clip goes there and fills the hole the
            // items leave; otherwise the topmost touched video track takes it.
            TrackKind::Video if video.is_none() || track.magnetic => video = Some(track.id),
            TrackKind::Audio if audio.is_none() => audio = Some(track.id),
            _ => {}
        }
        by_track.push((track.id, taken));
    }
    if by_track.is_empty() || earliest > latest {
        return Err(CmdError::invalid("/items", "give at least one item"));
    }
    let span = latest - earliest;
    if span <= 0 {
        return Err(
            CmdError::invalid("/items", "the selection has no length to play")
                .with_reason(CompoundReason::NoLength),
        );
    }
    if video.is_none() && audio.is_none() {
        return Err(CmdError::invalid(
            "/items",
            "the items are on tracks that cannot hold a compound clip",
        )
        .with_reason(CompoundReason::NoTrack));
    }
    span_is_free(sequence, &by_track, (earliest, latest))?;
    Ok(Plan {
        outer,
        by_track,
        earliest,
        span,
        video,
        audio,
    })
}

impl Plan {
    /// A media ID the document really has, for the dry run's stand-in clip.
    fn first_media(&self, doc: &cutweave_model::Project) -> MediaId {
        self.by_track
            .iter()
            .find_map(|(track, items)| {
                let track = doc.sequences.get(&self.outer)?.track(track)?;
                items.iter().find_map(|id| track.items.get(id)?.media())
            })
            .unwrap_or_else(|| MediaId::from_u128(1))
    }
}

fn time(flicks: i64) -> Time {
    Time::from_flicks(flicks).unwrap_or(Time::MAX)
}

fn dur(flicks: i64) -> Result<Duration, CmdError> {
    Duration::from_flicks(flicks.max(0))
        .map_err(|e| CmdError::invalid("/items", format!("the span is not a valid length: {e}")))
}

/// `Invalid` when packing the selection would break one of the nesting limits: the chain would
/// be deeper than `MAX_COMPOUND_DEPTH`, or a frame would come to draw more nested canvases than
/// `MAX_COMPOUND_SCENES`.
fn limits_check(p: &Plan, doc: &cutweave_model::Project) -> Result<(), CmdError> {
    let sequence = doc
        .sequences
        .get(&p.outer)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, p.outer))?;
    let mut inside = 0;
    for (track_id, taken) in &p.by_track {
        let Some(track) = sequence.track(track_id) else {
            continue;
        };
        for id in taken {
            if let Some(target) = track
                .items
                .get(id)
                .and_then(Item::media)
                .and_then(|m| doc.compound_target(m))
            {
                inside = inside.max(doc.compound_depth_below(target));
            }
        }
    }
    let depth = doc
        .compound_depth_above(p.outer)
        .saturating_add(1)
        .saturating_add(inside);
    if depth > cutweave_model::MAX_COMPOUND_DEPTH {
        return Err(CmdError::invalid(
            "/items",
            format!(
                "compound clips may nest {} sequences deep; packing these items would make {depth}",
                cutweave_model::MAX_COMPOUND_DEPTH
            ),
        )
        .with_reason(CompoundReason::TooDeep)
        .with_limit(cutweave_model::MAX_COMPOUND_DEPTH));
    }
    // A frame must not come to cost more than the budget either (`MAX_COMPOUND_SCENES`). The
    // new sequence costs what the compound clips among the selection cost, and the clips
    // replacing them pay that again — once for the picture, once for its linked sound. The
    // check is against the dearest sequence in the document, which over-states the rise for a
    // sequence that does not play this one; erring that way refuses a shade early rather than
    // letting a frame grow without bound, and no real edit comes near the limit anyway.
    let moved: usize = packed_cost(p, doc);
    let pairs = usize::from(p.video.is_some()) + usize::from(p.audio.is_some());
    let rise = pairs.saturating_mul(moved.saturating_add(1));
    let dearest = doc
        .sequences
        .keys()
        .map(|seq| doc.compound_scene_cost(*seq))
        .max()
        .unwrap_or(0);
    let scenes = dearest.saturating_add(rise);
    if scenes > cutweave_model::MAX_COMPOUND_SCENES {
        return Err(CmdError::invalid(
            "/items",
            format!(
                "one frame may draw at most {} nested sequences; packing these items would need                  {scenes}. Break a compound clip apart, or pack fewer of them at once",
                cutweave_model::MAX_COMPOUND_SCENES
            ),
        )
        .with_reason(CompoundReason::TooWide)
        .with_limit(cutweave_model::MAX_COMPOUND_SCENES));
    }
    Ok(())
}

/// What the new inner sequence will cost in nested canvases: one per compound clip among the
/// selected items, plus whatever each of those sequences costs.
fn packed_cost(p: &Plan, doc: &cutweave_model::Project) -> usize {
    let Some(sequence) = doc.sequences.get(&p.outer) else {
        return 0;
    };
    let mut total: usize = 0;
    for (track_id, taken) in &p.by_track {
        let Some(track) = sequence.track(track_id) else {
            continue;
        };
        for id in taken {
            if let Some(target) = track
                .items
                .get(id)
                .and_then(Item::media)
                .and_then(|m| doc.compound_target(m))
            {
                total = total
                    .saturating_add(1)
                    .saturating_add(doc.compound_scene_cost(target));
            }
        }
    }
    total
}

impl Command for CompoundCreate {
    type Output = CompoundCreateOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        if let Some(name) = &self.name {
            check_name("/name", name)?;
        }
        let p = plan(self, ctx.doc())?;
        let duration = dur(p.span)?;
        limits_check(&p, ctx.doc())?;
        // The outer edit, dry: locks and the layout after the swap. The asset does not exist
        // yet, so the dry clip stands in for it with one of the selection's own, which changes
        // nothing about the layout the edit checks.
        let mut ids = DryIds::default();
        let stand_in = p.first_media(ctx.doc());
        let mut e = Edit::new(ctx.doc(), p.outer, "/items")?;
        swap(&mut e, &mut ids, &p, stand_in, duration);
        e.finish(&mut ids).map(drop)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<CompoundCreateOutput, CmdError> {
        let p = plan(self, tx.doc())?;
        let duration = dur(p.span)?;
        limits_check(&p, tx.doc())?;
        let name = match &self.name {
            Some(n) => check_name("/name", n)?,
            None => format!("Compound {}", tx.doc().sequences.len() + 1)
                .chars()
                .take(MAX_NAME_CHARS)
                .collect(),
        };
        let inner = build_inner(tx, &p, name)?;
        let inner_id = inner.id;
        tx.insert_sequence(&inner)?;
        let asset = MediaAsset::sequence_ref(tx.new_id::<MediaId>(), inner_id);
        let media = asset.id;
        tx.insert_media(&asset)?;

        // The edit works on a snapshot (cheap: the document is persistent) so that the
        // transaction can mint the IDs it needs while the edit holds the sequence.
        let doc = tx.doc().clone();
        let mut e = Edit::new(&doc, p.outer, "/items")?;
        let swapped = swap(&mut e, tx, &p, media, duration);
        let plan = e.finish(tx)?;
        let report = plan.commit(tx)?;
        Ok(CompoundCreateOutput {
            sequence: inner_id,
            media,
            clips: swapped.clips,
            linked_group: swapped.group,
            at: time(p.earliest),
            duration,
            moved_items: u32::try_from(p.by_track.iter().map(|(_, i)| i.len()).sum::<usize>())
                .unwrap_or(u32::MAX),
            report,
        })
    }
}

/// The compound clips the swap created.
struct Swapped {
    clips: Vec<ItemId>,
    group: Option<GroupId>,
}

/// Removes the planned items from the outer timeline and puts the compound clip (and its linked
/// sound) in their place. `dry` only changes which IDs are minted.
fn swap(
    e: &mut Edit<'_>,
    ids: &mut dyn Ids,
    p: &Plan,
    media: MediaId,
    duration: Duration,
) -> Swapped {
    for (_, items) in &p.by_track {
        for id in items {
            e.remove(*id);
        }
    }
    let both = p.video.is_some() && p.audio.is_some();
    let group: Option<GroupId> = both.then(|| e.mint(ids));
    let mut clips = Vec::new();
    for track in [p.video, p.audio].into_iter().flatten() {
        let id: ItemId = e.mint(ids);
        let mut clip = Clip::new(id, media, time(p.earliest), duration);
        clip.linked_group = group;
        e.insert(track, Item::Clip(clip));
        clips.push(id);
    }
    Swapped { clips, group }
}

/// The inner sequence: a track per touched track, in the same order, holding the selected items
/// shifted so the earliest starts at zero.
fn build_inner(tx: &mut Tx<'_>, p: &Plan, name: String) -> Result<Sequence, CmdError> {
    let outer = tx.sequence(p.outer)?.clone();
    let mut inner = Sequence::new(tx.new_id(), name, outer.format.clone());
    inner.mix.clone_from(&outer.mix);
    // New IDs first, in a fixed order, so links and attachments can follow (as
    // `sequence::copy`).
    let mut items: std::collections::BTreeMap<ItemId, ItemId> = std::collections::BTreeMap::new();
    let mut groups: std::collections::BTreeMap<GroupId, GroupId> =
        std::collections::BTreeMap::new();
    for (track_id, taken) in &p.by_track {
        let Some(track) = outer.track(track_id) else {
            continue;
        };
        for id in taken {
            items.insert(*id, tx.new_id::<ItemId>());
            if let Some(g) = track.items.get(id).and_then(Item::linked_group) {
                groups.entry(g).or_insert_with(|| tx.new_id::<GroupId>());
            }
        }
    }
    for (index, (track_id, taken)) in p.by_track.iter().enumerate() {
        let Some(source) = outer.track(track_id) else {
            continue;
        };
        let mut track = Track::new(tx.new_id(), source.kind, source.name.clone());
        track.muted = source.muted;
        track.hidden = source.hidden;
        track.solo = source.solo;
        track.height = source.height;
        track.gain = source.gain.clone();
        track.pan = source.pan;
        // Never magnetic: a selection rarely starts at zero with no gaps, which is what the
        // magnetic main track requires (INV-6, INV-7).
        for id in taken {
            let Some(item) = source.items.get(id) else {
                continue;
            };
            let mut moved = item.clone();
            moved.set_id(items[id]);
            moved.set_start(time(
                item.start().flicks().saturating_sub(p.earliest).max(0),
            ));
            moved.set_linked_group(item.linked_group().and_then(|g| groups.get(&g).copied()));
            // A parent that stayed behind cannot be followed from in here.
            moved.set_attached_to(
                item.attached_to()
                    .and_then(|parent| items.get(&parent).copied()),
            );
            let markers = moved
                .markers()
                .values()
                .map(|m| {
                    let mut m = m.clone();
                    m.id = tx.new_id::<MarkerId>();
                    (m.id, m)
                })
                .collect();
            *moved.markers_mut() = markers;
            track.items.insert(moved);
        }
        inner.insert_track(index, track);
    }
    Ok(inner)
}
