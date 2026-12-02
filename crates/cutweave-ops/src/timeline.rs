// SPDX-License-Identifier: GPL-3.0-or-later
//! The `timeline` namespace (WP-1B.05, WP-2A.02, WP-2A.03; arch §4.3, §5.1; timeline spec §4):
//! `timeline.insert` and `timeline.overwrite` ([`insert`]), `timeline.lift`, `timeline.extract`,
//! `timeline.ripple_delete` and `timeline.delete_gap` ([`edit`]), the marker and in/out commands
//! ([`markers`]) and the `timeline.get` query.
//!
//! Every placement command computes its result with the shared placement core
//! ([`placement`]: ripple, cut, split, placement modes, locks, links and attachments in one
//! place) and the magnetic main track's rules ([`magnetic`]), and returns an
//! [`EditReport`](crate::report::EditReport) of exactly what changed.

use cutweave_commands::{CmdError, Query, QueryCtx, Registry, RegistryError, query, wire};
use cutweave_model::{
    Animatable, AudioProps, BlendMode, Color, Duration, Fade, GroupId, Item, ItemId, MediaId,
    Sequence, SequenceFormat, SequenceId, Time, TimeInput, TrackId, TrackKind, Vec2, VisualProps,
};

use crate::detail::{Detail, present};

/// Length of a still image when `duration` is omitted and the project stores no still
/// duration: five seconds (ADR-0035).
pub const DEFAULT_STILL_SECS: i64 = cutweave_model::DEFAULT_STILL_DURATION_SECS;

/// The frames a still gets when it is placed without a length: the project's still duration
/// (`settings.still_duration`, ADR-0035) snapped to the nearest frame of `rate`, at least one
/// frame (INV-25).
pub(crate) fn default_still_frames(
    doc: &cutweave_model::Project,
    rate: cutweave_model::FrameRate,
) -> Result<i64, cutweave_commands::CmdError> {
    let length = cutweave_model::Time::from_flicks(doc.settings.still_duration().flicks())
        .map_err(|e| cutweave_commands::CmdError::internal(e.to_string()))?;
    Ok(rate
        .time_to_frame(length, cutweave_model::Rounding::Nearest)
        .max(1))
}

pub mod clipboard;
pub mod edit;
mod insert;
pub(crate) mod magnetic;
pub mod markers;
pub mod placement;

pub use edit::{
    DeletedOutput, TimelineDeleteGap, TimelineDeleteGapOutput, TimelineExtract, TimelineLift,
    TimelineRange, TimelineRangesOutput, TimelineRippleDelete, UsedRange,
};
pub use insert::{TimelineInsert, TimelineInsertOutput, TimelineOverwrite};
pub use placement::PlacementMode;

/// Registers the `timeline.*` commands and queries.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<TimelineInsert>()?
        .register::<TimelineOverwrite>()?
        .register::<TimelineLift>()?
        .register::<TimelineExtract>()?
        .register::<TimelineRippleDelete>()?
        .register::<TimelineDeleteGap>()?
        .register::<clipboard::TimelineCopy>()?
        .register::<clipboard::TimelinePaste>()?
        .register::<TimelineGet>()?;
    markers::register(registry)
}

/// What to do when an item would overlap another one on its target track: the P1 `overlap`
/// param, an alias of the placement `mode` (spec INV-40). `reject` fails with `Invalid`
/// (default on free tracks); `new_track` places on a new track of the same kind directly above
/// the target.
// Variants documented above: a plain string `enum` keeps the MCP core tools small (R33).
#[allow(missing_docs)]
#[wire]
#[derive(Copy, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    #[default]
    Reject,
    NewTrack,
}

// ----- timeline.get --------------------------------------------------------------------------

/// Deepest `depth` of `timeline.get`.
pub const MAX_GET_DEPTH: u8 = 2;

/// Largest `limit` of `timeline.get`.
pub const MAX_GET_LIMIT: u32 = 1000;

/// Most keyframes `timeline.get` returns across every included property of every listed item
/// in one call (ADR-0056). A keyed property may hold up to
/// [`MAX_KEYFRAMES`](cutweave_model::MAX_KEYFRAMES) keys *each*, so without this an `include`
/// read of a long timeline could answer with megabytes; over it the call fails `Invalid` at
/// `/include` and says to narrow the read with `range` or `limit`. Exactly this many keys is
/// allowed.
pub const MAX_INCLUDED_KEYS: usize = 200;

/// What `timeline.get` adds to each listed item on request (`include`, depth 2; ADR-0056):
/// `visual` is the item's transform, opacity, crop, flip and blend mode, `audio` its gain, pan
/// and fades. Only the properties that are *not* at their default are returned, so an item
/// nobody has touched costs nothing.
// Variants documented above: a plain string `enum` keeps the MCP core tools small (R33).
#[allow(missing_docs)]
#[wire]
#[derive(Copy, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ItemInclude {
    Visual,
    Audio,
}

/// `value`, unless it is `default`: then `None`, and the field is left out. The `include` rule
/// (ADR-0056), which — unlike [`Detail::unless_default`] — does not depend on `detail`: a
/// property at its default is never returned, and a keyed property never equals a static
/// default, so keys always come through.
fn set_only<T: PartialEq>(value: T, default: &T) -> Option<T> {
    (value != *default).then_some(value)
}

/// Keys of one included property, or 0 when it is absent or static ([`MAX_INCLUDED_KEYS`]).
fn key_count<T>(value: Option<&Animatable<T>>) -> usize {
    value.map_or(0, |v| v.sample_times().count())
}

/// Placement on the canvas that is not at its default, with `include: ["visual"]`. A keyed
/// property is `{"keyframes": [...]}`, as `item.get` serves it.
#[wire]
#[derive(Default)]
pub struct TransformValues {
    /// Offset of the anchor from the canvas center; left out while centred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<Vec2>")]
    pub position: Option<Animatable<Vec2>>,
    /// Size multiplier per axis; left out while unscaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<Vec2>")]
    pub scale: Option<Animatable<Vec2>>,
    /// Clockwise rotation in degrees; left out while unrotated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub rotation: Option<Animatable<f64>>,
    /// The point `position` places and rotation turns around; left out at the item's centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<Vec2>")]
    pub anchor: Option<Animatable<Vec2>>,
}

/// Edges of the source picture cut away that are not at their default (no crop), with
/// `include: ["visual"]`.
#[wire]
#[derive(Default)]
pub struct CropValues {
    /// Fraction removed from the left edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub left: Option<Animatable<f64>>,
    /// Fraction removed from the top edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub top: Option<Animatable<f64>>,
    /// Fraction removed from the right edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub right: Option<Animatable<f64>>,
    /// Fraction removed from the bottom edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub bottom: Option<Animatable<f64>>,
}

/// Mirroring that is not at its default (no mirroring), with `include: ["visual"]`.
#[wire]
#[derive(Default)]
pub struct FlipValues {
    /// Mirror left-right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<bool>")]
    pub horizontal: Option<Animatable<bool>>,
    /// Mirror top-bottom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<bool>")]
    pub vertical: Option<Animatable<bool>>,
}

/// An item's visual properties that are not at their default, with `include: ["visual"]`
/// (ADR-0056). Every member is left out at its default, and the whole object is left out when
/// all of them are; `item.get` returns them all, default or not.
#[wire]
#[derive(Default)]
pub struct VisualValues {
    /// Placement on the canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "TransformValues")]
    pub transform: Option<TransformValues>,
    /// Opacity `0.0..=1.0`; left out while fully opaque.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub opacity: Option<Animatable<f64>>,
    /// Edges cut away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "CropValues")]
    pub crop: Option<CropValues>,
    /// Mirroring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "FlipValues")]
    pub flip: Option<FlipValues>,
    /// How the item combines with what is below; left out while `normal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "BlendMode")]
    pub blend_mode: Option<BlendMode>,
}

/// A clip's gain, pan and fades that are not at their default, with `include: ["audio"]`
/// (ADR-0056). `preserve_pitch` and `voice_effect` are not included at any `include`:
/// `item.get` returns them. Absent for an item that is not a clip.
#[wire]
#[derive(Default)]
pub struct AudioValues {
    /// Clip gain in dB; left out at `0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub gain: Option<Animatable<f64>>,
    /// Stereo position, `-1` (left) to `1` (right); left out while centred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub pan: Option<Animatable<f64>>,
    /// Fade from silence at the start; left out when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Fade")]
    pub fade_in: Option<Fade>,
    /// Fade to silence at the end; left out when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Fade")]
    pub fade_out: Option<Fade>,
}

/// One item of a track (depth 2).
#[wire]
pub struct ItemSummary {
    /// The item.
    pub id: ItemId,
    /// Its own name (`item.set_props`), or a text item's first line; absent when it has
    /// neither; a clip never shows its media's name here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Item kind (`clip`).
    pub kind: String,
    /// Timeline position of the first frame.
    pub start: Time,
    /// Length on the timeline.
    pub duration: Duration,
    /// The media a clip plays.
    pub media: Option<MediaId>,
    /// The linked group, if any.
    pub linked_group: Option<GroupId>,
    /// Whether the item is rendered and heard.
    pub enabled: bool,
    /// The color label, `#rrggbb`, when it has one (`item.set_label_color`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_label: Option<Color>,
}

/// One item of a track as `timeline.get` lists it (depth 2). With `detail: "concise"` it is
/// `id`, `name` (when it has one), `start` and `duration`, plus `kind` when it is not `clip`
/// and `enabled` when it is `false`; `item.get` or a full read returns the rest.
///
/// `visual` and `audio` are there only with `include` (ADR-0056) and are the same in both
/// detail levels: `detail` decides how much of the item's *structure* is listed, `include`
/// whether its *properties* are.
#[wire]
pub struct TimelineItem {
    /// The item.
    pub id: ItemId,
    /// Its own name (`item.set_props`), or a text item's first line; absent when it has
    /// neither; a clip never shows its media's name here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Item kind (`clip`). Concise leaves out `clip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub kind: Option<String>,
    /// Timeline position of the first frame.
    pub start: Time,
    /// Length on the timeline.
    pub duration: Duration,
    /// The media a clip plays. Concise leaves it out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<MediaId>")]
    #[specta(type = Option<MediaId>)]
    pub media: Option<Option<MediaId>>,
    /// The linked group, if any. Concise leaves it out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<GroupId>")]
    #[specta(type = Option<GroupId>)]
    pub linked_group: Option<Option<GroupId>>,
    /// Whether the item is rendered and heard. Concise leaves out `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    /// The color label, `#rrggbb`, when it has one (`item.set_label_color`). Concise leaves it
    /// out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_label: Option<Color>,
    /// The visual properties that are not at their default, with `include: ["visual"]`; absent
    /// without it, and absent when every one of them is at its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "VisualValues")]
    pub visual: Option<VisualValues>,
    /// A clip's gain, pan and fades that are not at their default, with `include: ["audio"]`;
    /// absent without it, when every one of them is at its default, and for an item that is
    /// not a clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "AudioValues")]
    pub audio: Option<AudioValues>,
}

/// One track (depth 1 and 2). With `detail: "concise"` the toggles, `height` and `gain` are
/// left out at their defaults (`false`, `null`, `0`).
#[wire]
pub struct TrackSummary {
    /// The track.
    pub id: TrackId,
    /// What it holds.
    pub kind: TrackKind,
    /// Display name.
    pub name: String,
    /// Silenced. Concise leaves out `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub muted: Option<bool>,
    /// Not rendered. Concise leaves out `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub hidden: Option<bool>,
    /// Item edits fail with `Locked`. Concise leaves out `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub locked: Option<bool>,
    /// Solo. Concise leaves out `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub solo: Option<bool>,
    /// The magnetic main track. Concise leaves out `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub magnetic: Option<bool>,
    /// Row height in pixels; `None` is the default. Concise leaves out `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Option<u32>")]
    #[specta(type = Option<u32>)]
    pub height: Option<Option<u32>>,
    /// Gain in dB: a number, or its keys over sequence time. Concise leaves out `0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Animatable<f64>")]
    #[specta(type = Option<Animatable<specta_typescript::Number>>)]
    pub gain: Option<Animatable<f64>>,
    /// Bus balance, `-1` (left) to `1` (right); left out while centred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "f64")]
    pub pan: Option<f64>,
    /// Number of items.
    pub item_count: u32,
    /// End of its last item.
    pub end: Time,
    /// The items in start order (depth 2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<TimelineItem>>,
}

/// Result of `timeline.get`.
#[wire]
pub struct TimelineGetOutput {
    /// The sequence.
    pub id: SequenceId,
    /// Its name (unless `fields` leaves it out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its format (unless `fields` leaves it out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<SequenceFormat>,
    /// End of the last item on any track (unless `fields` leaves it out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<Duration>,
    /// Number of tracks.
    pub track_count: u32,
    /// Number of items on all tracks.
    pub item_count: u32,
    /// The tracks in display order, top to bottom (depth >= 1, unless `fields` leaves them
    /// out).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracks: Option<Vec<TrackSummary>>,
    /// More items follow: pass it as `cursor` for the next page (only with `limit`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<ItemId>,
}

/// The part of the timeline whose items `timeline.get` lists: `[from, to)`.
#[wire]
pub struct GetRange {
    /// Start (default 0).
    pub from: Option<TimeInput>,
    /// End, exclusive (default: the sequence end).
    pub to: Option<TimeInput>,
}

/// Sections `timeline.get` can be limited to with `fields`.
pub const GET_FIELDS: [&str; 4] = ["name", "format", "duration", "tracks"];

/// Reads a sequence in layers: `depth` 0 is the sequence summary, 1 adds its tracks (summaries
/// only, small), 2 adds the items. `fields` limits the sections returned (`name`, `format`,
/// `duration`, `tracks`); the id and the counts are always included and always describe the
/// whole sequence. At depth 2, `range` lists only the items that overlap `[from, to)`, and
/// `limit` pages them in track order, then start order: `next_cursor` is the `cursor` of the
/// next page (absent on the last one). A long timeline is best read as the depth 1 overview,
/// then depth 2 pages of the part that matters. `detail: "concise"` makes each track and item
/// smaller: it keeps ids, names, kinds, counts and times, and leaves out a track's toggles,
/// `height` and `gain` at their defaults and an item's `media`, `linked_group`, `color_label`,
/// `kind: "clip"` and `enabled: true` (`item.get` or a full read returns them). The sequence's
/// own fields are the same in both.
///
/// An item's `name` is always listed. Its properties are not, unless `include` asks for them
/// (depth 2 only, ADR-0056): `include: ["visual"]` adds each item's transform, opacity, crop,
/// flip and blend mode, `["audio"]` its gain, pan and fades, and **only the ones that are not
/// at their default**, so the items nobody has touched cost nothing and a read without
/// `include` returns exactly the bytes it did before the parameter existed. A keyed property
/// comes as `{"keyframes": [...]}`, the shape `item.get` serves, so verifying a reframe or a
/// fade needs no further call. One call returns at most [`MAX_INCLUDED_KEYS`] keys in all;
/// past that it fails and asks for a narrower `range` or `limit`. What `include` leaves out —
/// a clip's source position and speed, the fields of a newer file this version does not know,
/// `preserve_pitch`, `voice_effect`, and every property at its default — is in `item.get`
/// (`fields` picks `name`, `source`, `audio` or `visual`), and `keyframe.eval` samples one
/// property over a range.
#[query(
    name = "timeline.get",
    summary = "Get a sequence: summary (depth 0), tracks (1) or tracks with items (2)",
    mcp = "core"
)]
pub struct TimelineGet {
    /// The sequence.
    pub sequence: SequenceId,
    /// Detail level `0..=2` (default 1).
    pub depth: Option<u8>,
    /// Sections to include: any of `name`, `format`, `duration`, `tracks` (default all).
    pub fields: Option<Vec<String>>,
    /// Depth 2: list only the items that overlap `{from, to}` (flicks, "2.5s" or "f:60").
    pub range: Option<GetRange>,
    /// Depth 2: most items to list, `1..=1000` (default: all); see `next_cursor`.
    pub limit: Option<u32>,
    /// Depth 2 with `limit`: the previous page's `next_cursor`.
    pub cursor: Option<ItemId>,
    /// `full` (default) or `concise`: ids, names and times, without track and item values at
    /// their defaults or an item's media, link and color label.
    pub detail: Option<Detail>,
    /// Depth 2: add each item's properties that are not at their default: `visual`, `audio`.
    pub include: Option<Vec<ItemInclude>>,
}

/// The items `timeline.get` lists at depth 2: which of them, how many, and what each carries.
struct ItemPage {
    /// `[from, to)` in flicks.
    range: Option<(i64, i64)>,
    limit: Option<usize>,
    cursor: Option<ItemId>,
    detail: Detail,
    /// `include: ["visual"]`.
    visual: bool,
    /// `include: ["audio"]`.
    audio: bool,
}

/// The listed items of each track, in track order, and the next page's cursor.
type Picked = (Vec<Vec<TimelineItem>>, Option<ItemId>);

impl ItemPage {
    fn of(get: &TimelineGet, sequence: &Sequence, depth: u8) -> Result<ItemPage, CmdError> {
        if depth < 2 {
            for (given, pointer) in [
                (get.range.is_some(), "/range"),
                (get.limit.is_some(), "/limit"),
                (get.cursor.is_some(), "/cursor"),
            ] {
                if given {
                    return Err(CmdError::invalid(
                        pointer,
                        "it selects items, which only depth 2 lists",
                    ));
                }
            }
            if get.include.is_some() {
                return Err(CmdError::invalid(
                    "/include",
                    "it adds properties to items, which only depth 2 lists",
                ));
            }
        }
        let rate = sequence.format.frame_rate;
        let range = match &get.range {
            None => None,
            Some(range) => {
                let from = match range.from {
                    Some(t) => crate::util::resolve_time("/range/from", t, rate)?.flicks(),
                    None => 0,
                };
                let to = match range.to {
                    Some(t) => crate::util::resolve_time("/range/to", t, rate)?.flicks(),
                    None => i64::MAX,
                };
                if to <= from {
                    return Err(CmdError::invalid(
                        "/range/to",
                        "the range must end after it starts",
                    ));
                }
                Some((from, to))
            }
        };
        let limit = match get.limit {
            None => None,
            Some(n) if (1..=MAX_GET_LIMIT).contains(&n) => usize::try_from(n).ok(),
            Some(_) => {
                return Err(CmdError::invalid(
                    "/limit",
                    format!("the limit must be 1..={MAX_GET_LIMIT}"),
                ));
            }
        };
        if get.cursor.is_some() && limit.is_none() {
            return Err(CmdError::invalid(
                "/cursor",
                "a cursor continues a paged read: pass the same `limit` again",
            ));
        }
        let asked = |what: ItemInclude| get.include.as_ref().is_some_and(|i| i.contains(&what));
        Ok(ItemPage {
            range,
            limit,
            cursor: get.cursor,
            detail: get.detail.unwrap_or_default(),
            visual: asked(ItemInclude::Visual),
            audio: asked(ItemInclude::Audio),
        })
    }

    fn overlaps(&self, item: &Item) -> bool {
        self.range.is_none_or(|(from, to)| {
            let start = item.start().flicks();
            let end = start.saturating_add(item.duration().flicks());
            start < to && end > from
        })
    }

    fn pick(&self, sequence: &Sequence) -> Result<Picked, CmdError> {
        // Nothing is listed up to the cursor's item: it is the last one of the previous page.
        let mut waiting = self.cursor;
        let mut left = self.limit.unwrap_or(usize::MAX);
        let mut last = None;
        let mut next_cursor = None;
        let mut tracks = Vec::new();
        // Keys of the included properties of every item listed so far: MAX_INCLUDED_KEYS caps it.
        let mut keys = 0usize;
        for track in sequence.tracks_in_order() {
            let mut items = Vec::new();
            for item in track.items.iter().filter(|i| self.overlaps(i)) {
                if let Some(cursor) = waiting {
                    if item.id() == cursor {
                        waiting = None;
                    }
                    continue;
                }
                if left == 0 {
                    next_cursor = next_cursor.or(last);
                    break;
                }
                left -= 1;
                last = Some(item.id());
                let listed = timeline_item(item, self.detail, self.visual, self.audio);
                keys = keys.saturating_add(included_keys(&listed));
                if keys > MAX_INCLUDED_KEYS {
                    return Err(CmdError::invalid(
                        "/include",
                        format!(
                            "the included properties of the listed items hold more than \
                             {MAX_INCLUDED_KEYS} keyframes: read a narrower `range`, or page \
                             with `limit`"
                        ),
                    ));
                }
                items.push(listed);
            }
            tracks.push(items);
        }
        if waiting.is_some() {
            return Err(CmdError::invalid(
                "/cursor",
                "no listed item has this id any more (the timeline changed): read again \
                 without a cursor",
            ));
        }
        Ok((tracks, next_cursor))
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The words of a text item as a label: the first line, at most 60 characters.
fn text_label(text: &cutweave_model::TextItem) -> Option<String> {
    let plain = text.content.to_plain();
    let line = plain.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return None;
    }
    let mut label: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        label.push('…');
    }
    Some(label)
}

pub(crate) fn item_summary(item: &Item) -> ItemSummary {
    ItemSummary {
        id: item.id(),
        name: match item {
            Item::Clip(c) => c.name.clone(),
            Item::Text(t) => t.name.clone().or_else(|| text_label(t)),
            _ => None,
        },
        kind: match item {
            Item::Clip(_) => "clip",
            Item::Text(_) => "text",
            _ => "other",
        }
        .to_owned(),
        start: item.start(),
        duration: item.duration(),
        media: item.media(),
        linked_group: item.linked_group(),
        enabled: item.enabled(),
        color_label: item.color_label(),
    }
}

/// An item's visual properties that are away from the model's defaults, or `None` when none of
/// them is (`include: ["visual"]`, ADR-0056). The defaults come from [`VisualProps::default`],
/// so this cannot drift from the model.
fn visual_values(props: &VisualProps) -> Option<VisualValues> {
    let d = VisualProps::default();
    let transform = TransformValues {
        position: set_only(props.transform.position.clone(), &d.transform.position),
        scale: set_only(props.transform.scale.clone(), &d.transform.scale),
        rotation: set_only(props.transform.rotation.clone(), &d.transform.rotation),
        anchor: set_only(props.transform.anchor.clone(), &d.transform.anchor),
    };
    let crop = CropValues {
        left: set_only(props.crop.left.clone(), &d.crop.left),
        top: set_only(props.crop.top.clone(), &d.crop.top),
        right: set_only(props.crop.right.clone(), &d.crop.right),
        bottom: set_only(props.crop.bottom.clone(), &d.crop.bottom),
    };
    let flip = FlipValues {
        horizontal: set_only(props.flip.horizontal.clone(), &d.flip.horizontal),
        vertical: set_only(props.flip.vertical.clone(), &d.flip.vertical),
    };
    let values = VisualValues {
        transform: set_only(transform, &TransformValues::default()),
        opacity: set_only(props.opacity.clone(), &d.opacity),
        crop: set_only(crop, &CropValues::default()),
        flip: set_only(flip, &FlipValues::default()),
        blend_mode: set_only(props.blend_mode, &d.blend_mode),
    };
    set_only(values, &VisualValues::default())
}

/// A clip's gain, pan and fades that are away from the model's defaults, or `None` when none of
/// them is (`include: ["audio"]`, ADR-0056). `preserve_pitch` and `voice_effect` are never
/// included: `item.get` returns them.
fn audio_values(props: &AudioProps) -> Option<AudioValues> {
    let d = AudioProps::default();
    let values = AudioValues {
        gain: set_only(props.gain.clone(), &d.gain),
        pan: set_only(props.pan.clone(), &d.pan),
        fade_in: set_only(props.fade_in, &d.fade_in),
        fade_out: set_only(props.fade_out, &d.fade_out),
    };
    set_only(values, &AudioValues::default())
}

/// Keyframes in one listed item's included properties ([`MAX_INCLUDED_KEYS`]). A fade and a
/// blend mode are not animatable, so they hold none.
fn included_keys(item: &TimelineItem) -> usize {
    let mut n = 0;
    if let Some(v) = &item.visual {
        if let Some(t) = &v.transform {
            n += key_count(t.position.as_ref())
                + key_count(t.scale.as_ref())
                + key_count(t.rotation.as_ref())
                + key_count(t.anchor.as_ref());
        }
        n += key_count(v.opacity.as_ref());
        if let Some(c) = &v.crop {
            n += key_count(c.left.as_ref())
                + key_count(c.top.as_ref())
                + key_count(c.right.as_ref())
                + key_count(c.bottom.as_ref());
        }
        if let Some(f) = &v.flip {
            n += key_count(f.horizontal.as_ref()) + key_count(f.vertical.as_ref());
        }
    }
    if let Some(a) = &item.audio {
        n += key_count(a.gain.as_ref()) + key_count(a.pan.as_ref());
    }
    n
}

/// An item as `timeline.get` lists it: all of [`item_summary`] in a full read, and what
/// [`TimelineItem`] says in a concise one, plus the properties `include` asked for (the same in
/// both detail levels).
fn timeline_item(item: &Item, detail: Detail, visual: bool, audio: bool) -> TimelineItem {
    let all = item_summary(item);
    TimelineItem {
        id: all.id,
        name: all.name,
        kind: detail.unless_default(all.kind, &"clip".to_owned()),
        start: all.start,
        duration: all.duration,
        media: detail.full_only(all.media),
        linked_group: detail.full_only(all.linked_group),
        enabled: detail.unless_default(all.enabled, &true),
        color_label: detail.full_only(all.color_label).flatten(),
        visual: visual.then(|| visual_values(item.visual())).flatten(),
        audio: audio
            .then(|| item.as_clip().and_then(|c| audio_values(&c.audio)))
            .flatten(),
    }
}

impl Query for TimelineGet {
    type Output = TimelineGetOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<TimelineGetOutput, CmdError> {
        let sequence = ctx.sequence(self.sequence)?;
        let depth = self.depth.unwrap_or(1);
        if depth > MAX_GET_DEPTH {
            return Err(CmdError::invalid(
                "/depth",
                format!("the depth must be 0..={MAX_GET_DEPTH}"),
            ));
        }
        let wants = |name: &str| {
            self.fields
                .as_ref()
                .is_none_or(|f| f.iter().any(|x| x == name))
        };
        if let Some(fields) = &self.fields {
            for (i, f) in fields.iter().enumerate() {
                if !GET_FIELDS.contains(&f.as_str()) {
                    return Err(CmdError::invalid(
                        format!("/fields/{i}"),
                        format!("unknown field `{f}`; use {}", GET_FIELDS.join(", ")),
                    ));
                }
            }
        }
        let page = ItemPage::of(self, sequence, depth)?;
        let detail = page.detail;
        let (listed, next_cursor) = if depth >= 2 && wants("tracks") {
            page.pick(sequence)?
        } else {
            (Vec::new(), None)
        };
        let mut listed = listed.into_iter();
        let tracks = (depth >= 1 && wants("tracks")).then(|| {
            sequence
                .tracks_in_order()
                .map(|t| TrackSummary {
                    id: t.id,
                    kind: t.kind,
                    name: t.name.clone(),
                    muted: detail.unless_default(t.muted, &false),
                    hidden: detail.unless_default(t.hidden, &false),
                    locked: detail.unless_default(t.locked, &false),
                    solo: detail.unless_default(t.solo, &false),
                    magnetic: detail.unless_default(t.magnetic, &false),
                    height: detail.unless_default(t.height, &None),
                    gain: detail.unless_default(t.gain.clone(), &Animatable::Static(0.0)),
                    pan: (t.pan != 0.0).then_some(t.pan),
                    item_count: count(t.items.len()),
                    end: t.items.end(),
                    items: (depth >= 2).then(|| listed.next().unwrap_or_default()),
                })
                .collect()
        });
        Ok(TimelineGetOutput {
            id: sequence.id,
            name: wants("name").then(|| sequence.name.clone()),
            format: wants("format").then(|| sequence.format.clone()),
            duration: wants("duration").then(|| sequence.duration()),
            track_count: count(sequence.tracks.len()),
            item_count: count(sequence.tracks.values().map(|t| t.items.len()).sum()),
            tracks,
            next_cursor,
        })
    }
}
