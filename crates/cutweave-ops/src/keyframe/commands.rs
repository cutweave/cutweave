// SPDX-License-Identifier: GPL-3.0-or-later
//! `keyframe.set`, `keyframe.delete`, `keyframe.move`, `keyframe.set_interp` and
//! `keyframe.clear` (keyframes §9.2, §9.4 to §9.7).

use std::collections::BTreeMap;

use cutweave_commands::{CmdError, Command, QueryCtx, Tx, command, wire};
use cutweave_model::{Easing, ItemId, Project, PropId, Rounding, Time, TimeInput, TrackId};

use super::{
    InterpInput, KeyRef, KeyReq, KeyTarget, KeyValue, Keyed, MAX_KEYS_PER_CALL, Owned, Owner, Span,
    Spanned, TimeArg, Wire, check_fine, check_value_type, key_targets, map_error, on_prop,
    on_prop_mut, one_key_target, outside, resolve_interp, sequence_time, set_keys, update_owner,
};

/// The properties a list of key references names, each once.
fn props_of(keys: &[KeyRef]) -> Vec<PropId> {
    let mut props: Vec<PropId> = keys.iter().map(|k| k.prop).collect();
    props.sort_unstable();
    props.dedup();
    props
}

// ----- keyframe.set ----------------------------------------------------------------------------

/// A key to write.
#[wire]
pub struct KeyInput {
    /// Item time (flicks, seconds like "1.5s", or "f:N" frames from the item's start). Item
    /// end is exclusive: the last frame an N-frame item shows is "f:N-1", so `t` equal to the
    /// item's length is already past it.
    pub t: Option<TimeInput>,
    /// Sequence time; inside the item is `[start, end)`, end exclusive. Give `t` or `at`;
    /// both snap to frames.
    pub at: Option<TimeInput>,
    /// The value; omitted: the property's current value there.
    pub value: Option<KeyValue>,
    /// Shapes the move to the next key; or use `easing`.
    pub interp: Option<InterpInput>,
    /// A preset name, `linear` or `hold`.
    pub easing: Option<Easing>,
    /// Preset name hint for `interp`.
    pub preset: Option<String>,
}

/// One key `keyframe.set` wrote.
#[wire]
pub struct SetKey {
    /// The item (absent for a track's gain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
    /// The track, for a track's gain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackId>,
    /// The property.
    pub prop: PropId,
    /// Item time after snapping.
    pub t: Time,
    /// Sequence time after snapping.
    pub at: Time,
    /// The value the key holds.
    pub value: KeyValue,
    /// A new key (`false`: an existing key's value changed).
    pub created: bool,
    /// The key lies outside the item's `[0, duration)`, whose end is exclusive: a key at
    /// the item's length is outside. It is kept, but never shown.
    pub outside: bool,
}

/// Result of `keyframe.set`.
#[wire]
pub struct KeyframeSetOutput {
    /// The keys written, per item and key in request order.
    pub keys: Vec<SetKey>,
}

/// Add or replace keys on one property. `t` = item time, `at` = sequence time; both snap to
/// frames. A key's `easing` shapes the move to the next key. Example: `{item, prop:"opacity",
/// keys:[{at:"10s", value:0, easing:"ease_out"}, {at:"12s", value:1}]}`.
///
/// A static property becomes animated with exactly these keys; a key at an occupied time is
/// replaced; a new key inherits the previous key's easing; `replace` makes the result exactly
/// these keys; `fine` snaps audio properties to samples. `Locked` if the track is locked.
///
/// An item's range is `[0, duration)` in item time, **end exclusive**: a key at the item's
/// length sits on a frame the item never shows, so "fade out at the end of a 5 s clip" is not
/// `t: "5s"`. The last frame an N-frame item shows is `t: "f:N-1"` (a 5 s clip at 30 fps:
/// `"f:149"`). Such a key is still written, and flagged `outside: true` in the result so the
/// mistake is visible; `item_set_props` refuses an `at` outside the item instead.
///
/// `track` instead of `item` keys an audio track's gain (`prop: "audio_gain"`) in sequence
/// time: `{track, prop:"audio_gain", keys:[{at:"4s", value:0}, {at:"5s", value:-12}]}`.
#[command(
    name = "keyframe.set",
    summary = "Add or replace keys on one property of an item",
    undoable,
    mcp = "core",
    annotations(destructive = false, idempotent = true)
)]
pub struct KeyframeSet {
    /// The item (or `items`, or `track`).
    pub item: Option<ItemId>,
    /// Items to give the same keys.
    pub items: Option<Vec<ItemId>>,
    /// An audio track: keys its gain (`audio_gain`) in sequence time.
    pub track: Option<TrackId>,
    /// The property.
    pub prop: PropId,
    /// The keys, 1 to 10,000.
    pub keys: Vec<KeyInput>,
    /// Make the result exactly these keys.
    pub replace: Option<bool>,
    /// Snap to audio samples (audio properties).
    pub fine: Option<bool>,
}

struct SetPlan {
    per_item: Vec<(KeyTarget, Vec<KeyReq>)>,
}

impl KeyframeSet {
    fn plan(&self, doc: &Project) -> Result<SetPlan, CmdError> {
        if self.keys.is_empty() || self.keys.len() > MAX_KEYS_PER_CALL {
            return Err(CmdError::invalid(
                "/keys",
                format!("give 1 to {MAX_KEYS_PER_CALL} keys"),
            ));
        }
        let fine = self.fine.unwrap_or(false);
        check_fine(self.prop, fine)?;
        let mut per_item = Vec::new();
        let all = key_targets(
            doc,
            self.item,
            self.items.as_deref(),
            self.track,
            &[self.prop],
        )?;
        for target in all {
            let mut reqs = Vec::with_capacity(self.keys.len());
            for (i, k) in self.keys.iter().enumerate() {
                let pointer = format!("/keys/{i}");
                if let Some(v) = &k.value {
                    check_value_type(&format!("{pointer}/value"), self.prop, v)?;
                }
                let t = TimeArg {
                    t: k.t,
                    at: k.at,
                    pointer: &pointer,
                }
                .item_time(&target, Some(self.prop), fine)?;
                let interp =
                    resolve_interp(&pointer, k.interp.as_ref(), k.easing, k.preset.as_deref())?;
                reqs.push(KeyReq {
                    t,
                    value: k.value.clone(),
                    interp,
                });
            }
            per_item.push((target, reqs));
        }
        Ok(SetPlan { per_item })
    }
}

impl Command for KeyframeSet {
    type Output = KeyframeSetOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let plan = self.plan(ctx.doc())?;
        for (target, reqs) in &plan.per_item {
            let mut owned = Owned::of(ctx.doc(), target.owner)?;
            set_keys(
                owned.keyed(),
                self.prop,
                reqs,
                self.replace.unwrap_or(false),
                &|i| format!("/keys/{i}"),
            )?;
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<KeyframeSetOutput, CmdError> {
        let plan = self.plan(tx.doc())?;
        let mut keys = Vec::new();
        for (target, reqs) in plan.per_item {
            let done = update_owner(tx, target.owner, |owner| {
                set_keys(
                    owner,
                    self.prop,
                    &reqs,
                    self.replace.unwrap_or(false),
                    &|i| format!("/keys/{i}"),
                )
                .map(|(set, _)| set)
            })?;
            keys.extend(done.into_iter().map(|k| SetKey {
                item: target.owner.item(),
                track: target.owner.track(),
                prop: self.prop,
                t: k.t,
                at: sequence_time(&target, k.t),
                value: k.value,
                created: k.created,
                outside: outside(&target, k.t),
            }));
        }
        Ok(KeyframeSetOutput { keys })
    }
}

// ----- keyframe.delete -------------------------------------------------------------------------

/// Result of `keyframe.delete`.
#[wire]
pub struct KeyframeDeleteOutput {
    /// The keys removed.
    pub deleted: Vec<KeyRef>,
    /// Properties that lost their last key and are static now (at their first key's value).
    pub now_static: Vec<PropId>,
}

/// Removes the keys at the exact item times given. Deleting every key of a property makes it
/// static at its first key's value. `NotFound` if a key does not exist; `Locked` if the item's
/// track is locked. `track` instead of `item`: keys of the track's gain (sequence times).
#[command(
    name = "keyframe.delete",
    summary = "Delete keys of an item's properties",
    undoable,
    mcp = "catalog",
    annotations(destructive = true, idempotent = false)
)]
pub struct KeyframeDelete {
    /// The item (or `track`).
    pub item: Option<ItemId>,
    /// An audio track: keys of its gain.
    pub track: Option<TrackId>,
    /// The keys to delete, by property and exact item time.
    pub keys: Vec<KeyRef>,
}

/// The keys grouped by property, in property order; each time once.
fn by_prop(keys: &[KeyRef]) -> BTreeMap<PropId, Vec<Time>> {
    let mut out: BTreeMap<PropId, Vec<Time>> = BTreeMap::new();
    for k in keys {
        out.entry(k.prop).or_default().push(k.t);
    }
    out
}

fn check_keys(keys: &[KeyRef]) -> Result<(), CmdError> {
    if keys.is_empty() || keys.len() > MAX_KEYS_PER_CALL {
        return Err(CmdError::invalid(
            "/keys",
            format!("give 1 to {MAX_KEYS_PER_CALL} keys"),
        ));
    }
    Ok(())
}

fn missing(owner: Owner, prop: PropId, t: Time) -> CmdError {
    let who = match owner {
        Owner::Item(id) => id.to_string(),
        Owner::Track(id) => id.to_string(),
    };
    CmdError::not_found(
        cutweave_commands::ResourceKind::Keyframe,
        format!("{who} {prop} at t = {}", t.flicks()),
    )
}

/// `NotFound` for the first addressed key that does not exist on the owner.
fn check_exist(clip: &dyn Keyed, owner: Owner, keys: &[KeyRef]) -> Result<(), CmdError> {
    for k in keys {
        let found = on_prop!(clip, k.prop, a => a
            .keyframes()
            .is_some_and(|ks| ks.index_of(k.t).is_some()));
        if !found {
            return Err(missing(owner, k.prop, k.t));
        }
    }
    Ok(())
}

/// Runs `run` on a copy of the owner (`validate`).
fn try_on<R>(
    ctx: &QueryCtx<'_>,
    target: &KeyTarget,
    run: impl FnOnce(&mut dyn Keyed) -> Result<R, CmdError>,
) -> Result<(), CmdError> {
    let mut owned = Owned::of(ctx.doc(), target.owner)?;
    run(owned.keyed()).map(drop)
}

impl KeyframeDelete {
    fn target(&self, doc: &Project) -> Result<KeyTarget, CmdError> {
        one_key_target(doc, self.item, self.track, &props_of(&self.keys))
    }

    fn run(&self, clip: &mut dyn Keyed, owner: Owner) -> Result<KeyframeDeleteOutput, CmdError> {
        check_keys(&self.keys)?;
        check_exist(clip, owner, &self.keys)?;
        let mut now_static = Vec::new();
        for (prop, ts) in by_prop(&self.keys) {
            let was_static = on_prop_mut!(clip, prop, a => {
                let next = a
                    .delete_keys(&ts)
                    .map_err(|e| map_error(e, "/keys", &prop.to_string()))?;
                let now = !next.is_animated();
                *a = next;
                now
            });
            if was_static {
                now_static.push(prop);
            }
        }
        let mut deleted = self.keys.clone();
        deleted.sort_by_key(|k| (k.prop, k.t));
        deleted.dedup();
        Ok(KeyframeDeleteOutput {
            deleted,
            now_static,
        })
    }
}

impl Command for KeyframeDelete {
    type Output = KeyframeDeleteOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let target = self.target(ctx.doc())?;
        try_on(ctx, &target, |k| self.run(k, target.owner))
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<KeyframeDeleteOutput, CmdError> {
        let target = self.target(tx.doc())?;
        update_owner(tx, target.owner, |k| self.run(k, target.owner))
    }
}

// ----- keyframe.move ---------------------------------------------------------------------------

/// One key that moved.
#[wire]
pub struct MovedKey {
    /// The property.
    pub prop: PropId,
    /// Where the key was (item time).
    pub from_t: Time,
    /// Where it is now (item time).
    pub t: Time,
    /// Where it is now (sequence time).
    pub at: Time,
    /// The key lies outside the item's `[0, duration)`, whose end is exclusive: a key at
    /// the item's length is outside. It is kept, but never shown.
    pub outside: bool,
}

/// Result of `keyframe.move`.
#[wire]
pub struct KeyframeMoveOutput {
    /// The keys moved.
    pub moved: Vec<MovedKey>,
}

/// Moves keys in time, by `delta`, or to `to_t` (item time) or `to_at` (sequence time) for a
/// single key; give exactly one. Keys keep their value and interpolation, may pass their
/// neighbours (the list re-sorts), and land on frames: a `delta` is rounded to whole frames
/// (`fine`: samples). Landing on a key that stays, or two keys on one time, is `Invalid`.
/// `NotFound` if a key does not exist; `Locked` if the item's track is locked. `track` instead
/// of `item`: keys of the track's gain (sequence times).
#[command(
    name = "keyframe.move",
    summary = "Move keys of an item's properties in time",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct KeyframeMove {
    /// The item (or `track`).
    pub item: Option<ItemId>,
    /// An audio track: keys of its gain.
    pub track: Option<TrackId>,
    /// The keys to move, by property and exact item time.
    pub keys: Vec<KeyRef>,
    /// How far to move them (negative: earlier). Use seconds or flicks for negative values.
    pub delta: Option<TimeInput>,
    /// The new item time of the single key.
    pub to_t: Option<TimeInput>,
    /// The new sequence time of the single key.
    pub to_at: Option<TimeInput>,
    /// Snap to the audio sample grid (audio properties only).
    pub fine: Option<bool>,
}

impl KeyframeMove {
    /// The shared delta per property, in flicks.
    fn deltas(&self, target: &Span) -> Result<BTreeMap<PropId, Time>, CmdError> {
        check_keys(&self.keys)?;
        let fine = self.fine.unwrap_or(false);
        let given = [
            self.delta.is_some(),
            self.to_t.is_some(),
            self.to_at.is_some(),
        ]
        .into_iter()
        .filter(|g| *g)
        .count();
        if given != 1 {
            return Err(CmdError::invalid(
                "",
                "give exactly one of `delta`, `to_t` and `to_at`",
            ));
        }
        let props = by_prop(&self.keys);
        for prop in props.keys() {
            check_fine(*prop, fine)?;
        }
        let mut out = BTreeMap::new();
        for (prop, ts) in &props {
            let delta = if let Some(d) = self.delta {
                let rel = d
                    .resolve(Some(target.rate))
                    .map_err(|e| CmdError::invalid("/delta", e.to_string()))?;
                let rel = round_delta(rel.flicks(), target, fine, "/delta")?;
                Time::from_flicks(rel).map_err(|e| CmdError::invalid("/delta", e.to_string()))?
            } else {
                if self.keys.len() != 1 {
                    return Err(CmdError::invalid(
                        "/keys",
                        "`to_t` and `to_at` move a single key: give exactly one key",
                    ));
                }
                let from = ts[0];
                let (t, at) = (self.to_t, self.to_at);
                let to = TimeArg { t, at, pointer: "" }
                    .item_time(target, Some(*prop), fine)
                    .map_err(|e| match (t.is_some(), e) {
                        (true, CmdError::Invalid { msg, .. }) => CmdError::invalid("/to_t", msg),
                        (false, CmdError::Invalid { msg, .. }) => CmdError::invalid("/to_at", msg),
                        (_, other) => other,
                    })?;
                Time::from_flicks(to.flicks() - from.flicks())
                    .map_err(|e| CmdError::invalid("/to_t", e.to_string()))?
            };
            out.insert(*prop, delta);
        }
        Ok(out)
    }

    fn run(
        &self,
        clip: &mut dyn Keyed,
        target: &KeyTarget,
    ) -> Result<KeyframeMoveOutput, CmdError> {
        let deltas = self.deltas(&target.span)?;
        check_exist(clip, target.owner, &self.keys)?;
        let mut moved = Vec::new();
        for (prop, ts) in by_prop(&self.keys) {
            let delta = deltas[&prop];
            on_prop_mut!(clip, prop, a => {
                let next = a
                    .move_keys(&ts, delta)
                    .map_err(|e| map_error(e, "/keys", &prop.to_string()))?;
                *a = next;
            });
            let mut seen = Vec::new();
            for from in ts {
                if seen.contains(&from) {
                    continue;
                }
                seen.push(from);
                let t = Time::from_flicks(from.flicks() + delta.flicks())
                    .map_err(|e| CmdError::invalid("/keys", e.to_string()))?;
                moved.push(MovedKey {
                    prop,
                    from_t: from,
                    t,
                    at: sequence_time(target, t),
                    outside: outside(target, t),
                });
            }
        }
        Ok(KeyframeMoveOutput { moved })
    }
}

/// A delta rounded to whole frames (or samples, `fine`), ties away from zero.
fn round_delta(delta: i64, target: &Span, fine: bool, pointer: &str) -> Result<i64, CmdError> {
    let sign = delta.signum();
    let mag = Time::from_flicks(delta.saturating_abs())
        .map_err(|e| CmdError::invalid(pointer, e.to_string()))?;
    let snapped = if fine {
        let n = target.samples.time_to_samples(mag, Rounding::Nearest);
        target.samples.samples_to_time(n)
    } else {
        target.rate.snap_to_frame(mag, Rounding::Nearest)
    }
    .map_err(|e| CmdError::invalid(pointer, e.to_string()))?;
    Ok(sign * snapped.flicks())
}

impl Command for KeyframeMove {
    type Output = KeyframeMoveOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let target = one_key_target(ctx.doc(), self.item, self.track, &props_of(&self.keys))?;
        try_on(ctx, &target, |k| self.run(k, &target))
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<KeyframeMoveOutput, CmdError> {
        let target = one_key_target(tx.doc(), self.item, self.track, &props_of(&self.keys))?;
        update_owner(tx, target.owner, |k| self.run(k, &target))
    }
}

// ----- keyframe.set_interp ---------------------------------------------------------------------

/// Result of `keyframe.set_interp`.
#[wire]
pub struct KeyframeSetInterpOutput {
    /// The keys whose segment changed.
    pub changed: Vec<KeyRef>,
}

/// Sets how the segments that start at the given keys move to the next key: `interp` (stored
/// form) or `easing` (a preset name, `linear` or `hold`), not both. An explicit `interp`
/// carries no preset hint unless it gives one. Flips accept only hold. `NotFound` if a key does
/// not exist; `Locked` if the item's track is locked. `track` instead of `item`: keys of the
/// track's gain (sequence times).
#[command(
    name = "keyframe.set_interp",
    summary = "Set the easing of the segments starting at keys",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct KeyframeSetInterp {
    /// The item (or `track`).
    pub item: Option<ItemId>,
    /// An audio track: keys of its gain.
    pub track: Option<TrackId>,
    /// The keys, by property and exact item time.
    pub keys: Vec<KeyRef>,
    /// The interpolation (stored form).
    pub interp: Option<InterpInput>,
    /// A preset name, `linear` or `hold`.
    pub easing: Option<Easing>,
}

impl KeyframeSetInterp {
    fn run(&self, clip: &mut dyn Keyed, owner: Owner) -> Result<KeyframeSetInterpOutput, CmdError> {
        check_keys(&self.keys)?;
        let interp = resolve_interp("", self.interp.as_ref(), self.easing, None)?
            .ok_or_else(|| CmdError::invalid("", "give `interp` or `easing`"))?;
        check_exist(clip, owner, &self.keys)?;
        for (prop, ts) in by_prop(&self.keys) {
            on_prop_mut!(clip, prop, a => {
                let next = a
                    .set_interps(&ts, &interp)
                    .map_err(|e| map_error(e, "", &prop.to_string()))?;
                *a = next;
            });
        }
        let mut changed = self.keys.clone();
        changed.sort_by_key(|k| (k.prop, k.t));
        changed.dedup();
        Ok(KeyframeSetInterpOutput { changed })
    }
}

impl Command for KeyframeSetInterp {
    type Output = KeyframeSetInterpOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let target = one_key_target(ctx.doc(), self.item, self.track, &props_of(&self.keys))?;
        try_on(ctx, &target, |k| self.run(k, target.owner))
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<KeyframeSetInterpOutput, CmdError> {
        let target = one_key_target(tx.doc(), self.item, self.track, &props_of(&self.keys))?;
        update_owner(tx, target.owner, |k| self.run(k, target.owner))
    }
}

// ----- keyframe.clear --------------------------------------------------------------------------

/// Result of `keyframe.clear`.
#[wire]
pub struct KeyframeClearOutput {
    /// The static value the (first) item's property has now.
    pub value: KeyValue,
    /// The items processed (empty for a track's gain).
    pub items: Vec<ItemId>,
    /// The track, for a track's gain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackId>,
}

/// Makes an animated property static: at its value at the given time (`t` item time, `at`
/// sequence time), or at its first key's value without one. Does nothing to a property that is
/// already static. `Locked` if an item's track is locked. `track` instead of `item`: the
/// track's gain.
#[command(
    name = "keyframe.clear",
    summary = "Remove all keys of a property, keeping one value",
    undoable,
    mcp = "catalog",
    annotations(destructive = true, idempotent = true)
)]
pub struct KeyframeClear {
    /// The item (or `items`, or `track`).
    pub item: Option<ItemId>,
    /// Items to clear the same property of.
    pub items: Option<Vec<ItemId>>,
    /// An audio track: its gain.
    pub track: Option<TrackId>,
    /// The property.
    pub prop: PropId,
    /// Keep the value at this item time.
    pub t: Option<TimeInput>,
    /// Keep the value at this sequence time.
    pub at: Option<TimeInput>,
}

impl KeyframeClear {
    fn time(&self, target: &impl Spanned) -> Result<Option<Time>, CmdError> {
        match (self.t, self.at) {
            (None, None) => Ok(None),
            (t, at) => TimeArg { t, at, pointer: "" }
                .item_time(target, None, false)
                .map(Some),
        }
    }

    fn all(&self, doc: &Project) -> Result<Vec<KeyTarget>, CmdError> {
        key_targets(
            doc,
            self.item,
            self.items.as_deref(),
            self.track,
            &[self.prop],
        )
    }

    fn run(&self, clip: &mut dyn Keyed, t: Option<Time>) -> Result<KeyValue, CmdError> {
        let spec = self.prop.spec();
        Ok(on_prop_mut!(clip, self.prop, a => {
            let next = a.cleared(t, spec.clamp);
            let value = next.value().wrap();
            *a = next;
            value
        }))
    }
}

impl Command for KeyframeClear {
    type Output = KeyframeClearOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        for target in self.all(ctx.doc())? {
            self.time(&target)?;
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<KeyframeClearOutput, CmdError> {
        let all = self.all(tx.doc())?;
        let mut value = None;
        let mut items = Vec::new();
        for target in &all {
            let t = self.time(target)?;
            let v = update_owner(tx, target.owner, |k| self.run(k, t))?;
            value = value.or(Some(v));
            items.extend(target.owner.item());
        }
        let value = value.ok_or_else(|| CmdError::internal("keyframe.clear cleared nothing"))?;
        Ok(KeyframeClearOutput {
            value,
            items,
            track: self.track,
        })
    }
}
