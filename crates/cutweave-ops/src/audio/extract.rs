// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.extract` (WP-2E.03; CapCut's "extract audio"): the sound of a picture clip as an audio
//! clip of its own on an audio track.
//!
//! A video placed with `link: false` (or whose sound was unlinked and deleted) plays no sound:
//! only clips on audio tracks reach the mixer. Extracting puts a clip of the same media, source
//! range, speed and direction on an audio track at the picture's start, to the flick, with the
//! picture's gain, pan and fades. `link: keep` joins it to the picture's linked group (made if
//! the picture had none) so the two move and trim together; `unlink` leaves it free. The
//! picture's own sound is muted afterwards (`mute_original`, default on) so that linking it
//! again later cannot double the sound.
//!
//! A clip that already has its sound linked on an audio track has nothing to extract: the
//! command says so rather than make a second copy.
//!
//! The sound goes to `audio_track`, else the first unlocked audio track that is free over the
//! range, else a new audio track above the first unlocked one (the placement rule of
//! `timeline.insert`). Writing the file of the sound is `media.extract_audio`, not this command.

use cutweave_commands::{CmdError, Command, QueryCtx, Tx, command, wire};
use cutweave_model::{
    Animatable, Clip, EntityKind, GroupId, Item, ItemId, Project, Sequence, TrackId, TrackKind,
};

use super::MIN_VOLUME_DB;
use crate::{
    media::has_audio_stream,
    report::EditReport,
    timeline::placement::{DryIds, Edit, Ids, Plan},
};

/// Whether the extracted sound stays linked to its picture.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExtractLink {
    /// Linked: they move, trim and delete together (default).
    Keep,
    /// Free of the picture.
    Unlink,
}

/// Puts the sound of a picture clip on an audio track as its own clip: `{item, link: "keep"}`.
/// The new clip has the picture's media, source range, speed, direction, gain, pan and fades
/// and starts exactly where the picture does. `link` is `keep` (default: joined to the
/// picture's linked group) or `unlink`. `mute_original` (default true) silences the picture's
/// own sound. `audio_track` names the target; by default the first unlocked audio track that is
/// free there, else a new one. A linked sound is attached to the picture's parent, if it has
/// one. Fails if the clip is already on an audio track, has no sound or is a freeze frame, or
/// already has its sound linked on an audio track. `Locked` if a track it would change is
/// locked.
#[command(
    name = "audio.extract",
    summary = "Put the sound of a picture clip on an audio track as its own clip",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct AudioExtract {
    /// The picture clip.
    pub item: ItemId,
    /// `keep` (default) or `unlink`.
    pub link: Option<ExtractLink>,
    /// Silence the picture's own sound (default true).
    pub mute_original: Option<bool>,
    /// The audio track for the sound.
    pub audio_track: Option<TrackId>,
}

/// Result of `audio.extract`.
#[wire]
pub struct AudioExtractOutput {
    /// The new audio clip.
    pub item: ItemId,
    /// The track it is on.
    pub track: TrackId,
    /// The group it shares with the picture, with `link: keep`.
    pub linked_group: Option<GroupId>,
    /// The picture's own sound was muted.
    pub muted_original: bool,
    /// Tracks created by the placement.
    pub created_tracks: Vec<TrackId>,
    /// What changed (timeline spec §3.1).
    pub report: EditReport,
}

struct Planned {
    plan: Plan,
    item: ItemId,
    track: TrackId,
    group: Option<GroupId>,
    muted: bool,
}

/// The audio track the sound goes to and whether it is a new one above it (see the module docs).
fn target_track(
    cmd: &AudioExtract,
    sequence: &Sequence,
    e: &Edit<'_>,
    start: i64,
    end: i64,
) -> Result<(TrackId, bool), CmdError> {
    if let Some(a) = cmd.audio_track {
        let track = sequence.track(&a).ok_or_else(|| {
            CmdError::invalid(
                "/audio_track",
                format!("track `{a}` is not in the sequence"),
            )
        })?;
        if track.kind != TrackKind::Audio {
            return Err(CmdError::invalid(
                "/audio_track",
                format!("track `{a}` is not an audio track"),
            ));
        }
        if track.locked {
            return Err(CmdError::locked(EntityKind::Track, a));
        }
        if let Some(other) = e.blocker(a, start, end, None) {
            return Err(CmdError::invalid(
                "/audio_track",
                format!(
                    "the sound would overlap item `{other}` on track `{}`",
                    track.id
                ),
            ));
        }
        return Ok((a, false));
    }
    let unlocked: Vec<TrackId> = sequence
        .tracks_in_order()
        .filter(|t| t.kind == TrackKind::Audio && !t.locked)
        .map(|t| t.id)
        .collect();
    if let Some(free) = unlocked
        .iter()
        .find(|t| e.blocker(**t, start, end, None).is_none())
    {
        return Ok((*free, false));
    }
    unlocked.first().map(|first| (*first, true)).ok_or_else(|| {
        CmdError::invalid(
            "/audio_track",
            "the sequence has no unlocked audio track; add one with track.add",
        )
    })
}

fn plan(cmd: &AudioExtract, doc: &Project, ids: &mut dyn Ids) -> Result<Planned, CmdError> {
    let found = doc
        .find_item(&cmd.item)
        .ok_or_else(|| CmdError::not_found(EntityKind::Item, cmd.item))?;
    let clip = found
        .item
        .as_clip()
        .ok_or_else(|| CmdError::unsupported("only clips have audio"))?;
    if found.track.kind == TrackKind::Audio {
        return Err(CmdError::invalid(
            "/item",
            "the clip is already on an audio track",
        ));
    }
    let media = doc
        .media
        .get(&clip.media)
        .ok_or_else(|| CmdError::not_found(EntityKind::Media, clip.media))?;
    if !has_audio_stream(media) {
        return Err(CmdError::invalid("/item", "the clip's media has no sound"));
    }
    if clip.freeze.is_some() {
        return Err(CmdError::invalid(
            "/item",
            "a freeze frame is silent: there is no sound to extract",
        ));
    }
    let sequence = found.sequence;
    if let Some(group) = clip.linked_group {
        let partner = sequence
            .tracks_in_order()
            .filter(|t| t.kind == TrackKind::Audio)
            .flat_map(|t| t.items.iter_by_id().map(move |(_, i)| (t, i)))
            .find(|(_, other)| {
                other
                    .as_clip()
                    .is_some_and(|c| c.linked_group == Some(group) && c.media == clip.media)
            });
        if let Some((track, other)) = partner {
            return Err(CmdError::invalid(
                "/item",
                format!(
                    "the clip already has its sound: item `{}` on audio track `{}` is linked to                      it and plays the same media, so there is nothing to extract (to extract                      again, unlink and delete that clip first)",
                    other.id(),
                    track.id
                ),
            ));
        }
    }
    let link = cmd.link.unwrap_or(ExtractLink::Keep);
    let mute = cmd.mute_original.unwrap_or(true);
    if (link == ExtractLink::Keep || mute) && found.track.locked {
        return Err(CmdError::locked(EntityKind::Track, found.track.id));
    }
    let (start, end) = (
        clip.start.flicks(),
        clip.start.flicks() + clip.duration.flicks(),
    );
    let mut e = Edit::new(doc, sequence.id, "/item")?;
    let (target, fresh) = target_track(cmd, sequence, &e, start, end)?;
    let group = match link {
        ExtractLink::Keep => Some(clip.linked_group.unwrap_or_else(|| e.mint::<GroupId>(ids))),
        ExtractLink::Unlink => None,
    };
    let track = if fresh {
        e.new_track_above(ids, target)
    } else {
        target
    };
    let item: ItemId = e.mint(ids);
    let mut sound = Clip::new(item, clip.media, clip.start, clip.duration);
    sound.source_in = clip.source_in;
    sound.speed = clip.speed;
    sound.reverse = clip.reverse;
    sound.audio = clip.audio.clone();
    sound.linked_group = group;
    // Linked partners share a parent (INV-9). The sound joins the clip's group, so this command
    // attaches it to the clip's parent itself: the helpful reading of the rule, where
    // `item.link`, which has no parent to choose for the items it is given, refuses instead
    // (#374). A free sound (`unlink`) stays unattached. `audio_extract.rs` pins both.
    sound.attached_to = group.and(clip.attached_to);
    e.insert(track, Item::Clip(sound));
    if let Some(g) = group
        && clip.linked_group.is_none()
    {
        e.update(cmd.item, |i| {
            if let Some(c) = i.as_clip_mut() {
                c.linked_group = Some(g);
            }
        });
    }
    if mute {
        e.update(cmd.item, |i| {
            if let Some(c) = i.as_clip_mut() {
                c.audio.gain = Animatable::from(MIN_VOLUME_DB);
            }
        });
    }
    Ok(Planned {
        plan: e.finish(ids)?,
        item,
        track,
        group,
        muted: mute,
    })
}

impl Command for AudioExtract {
    type Output = AudioExtractOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        plan(self, ctx.doc(), &mut DryIds::default()).map(drop)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<AudioExtractOutput, CmdError> {
        let doc = tx.doc().clone();
        let planned = plan(self, &doc, tx)?;
        let report = planned.plan.commit(tx)?;
        Ok(AudioExtractOutput {
            item: planned.item,
            track: planned.track,
            linked_group: planned.group,
            muted_original: planned.muted,
            created_tracks: planned.plan.created_tracks.clone(),
            report,
        })
    }
}
