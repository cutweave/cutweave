// SPDX-License-Identifier: GPL-3.0-or-later
//! The `keyframe` namespace (WP-2C.03; `docs/spec/keyframes.md` §9, ADR-0024): `keyframe.set`,
//! `.delete`, `.move`, `.set_interp`, `.clear`, `.paste` and the queries `keyframe.copy` and
//! `keyframe.eval` ([`commands`], [`clipboard`], [`eval`]), and the retiming rules splits and
//! trims apply to keys ([`retime`], §8). The key-list work itself is
//! [`cutweave_model::Animatable`]'s; these commands resolve items and times, check locks, map
//! errors and apply the result through `Tx`.
//!
//! # Contract (for the UI and for agents)
//!
//! * **Addressing.** A key is `(item, prop, t)` with `prop` a [`PropId`] and `t` its exact stored
//!   item time (flicks since the item's first frame). Addressing never snaps.
//! * **Times in.** A new key time is `t` (item time) or `at` (sequence time), exactly one. Both
//!   snap to the sequence's frame grid *in sequence time* (`fine: true`, audio properties only:
//!   the sample grid). Results state `t` and `at`.
//! * **Values** are validated against the property's stored range and never clamped silently.
//! * **Gestures.** `keyframe.set`, `keyframe.move` and `item.set_props` are idempotent at one
//!   key time, so repeating them under a gesture transaction collapses into one undo step.
//! * **Linked partners** are not affected: keyframing a video clip leaves its audio alone.
//! * **Track gain** (ADR-0034). Every command takes `track` instead of `item`: the audio
//!   track's gain, property `audio_gain`, keyed in **sequence** time (a track has no start, so
//!   `t` and `at` are the same time). Its keys follow the same rules; locking the track does not
//!   stop them (the gain is the track's own field, like `track.set{gain}`).

mod clipboard;
mod commands;
mod eval;
pub(crate) mod retime;

use std::collections::BTreeSet;

use cutweave_commands::{CmdError, QuotedText, Registry, RegistryError, ResourceKind, Tx, wire};
use cutweave_model::{
    AnimValue, Animatable, Clip, Easing, EntityKind, FrameRate, Interp, Item, ItemId,
    KeyframeError, Project, PropId, PropMut, PropRef, PropSpec, Rounding, SampleRate, Time,
    TimeInput, Track, TrackId, TrackKind, ValueType, Vec2,
};

pub use clipboard::{
    ClipboardKey, KeyframeClipboard, KeyframeCopy, KeyframeCopyOutput, KeyframePaste,
    KeyframePasteOutput,
};
pub use commands::{
    KeyframeClear, KeyframeClearOutput, KeyframeDelete, KeyframeDeleteOutput, KeyframeMove,
    KeyframeMoveOutput, KeyframeSet, KeyframeSetInterp, KeyframeSetInterpOutput, KeyframeSetOutput,
    MovedKey,
};
pub use eval::{EvalSample, KeyframeEval, KeyframeEvalOutput};

use crate::{
    item::{Located, ensure_unlocked, members},
    timeline::edit::given_items,
};

/// Most keys one `keyframe.set` or `keyframe.paste` call writes (per item and property).
pub const MAX_KEYS_PER_CALL: usize = 10_000;

/// Registers the `keyframe.*` commands and queries.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<KeyframeSet>()?
        .register::<KeyframeDelete>()?
        .register::<KeyframeMove>()?
        .register::<KeyframeSetInterp>()?
        .register::<KeyframeClear>()?
        .register::<KeyframePaste>()?
        .register::<KeyframeCopy>()?
        .register::<KeyframeEval>()?;
    Ok(())
}

// ----- wire types ------------------------------------------------------------------------------

/// A property value: a number, `{x, y}` (position, scale, anchor) or a boolean (flip); the
/// property decides which.
#[wire]
#[serde(untagged)]
pub enum KeyValue {
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(#[specta(type = specta_typescript::Number)] f64),
    /// A 2D vector.
    Vec2(Vec2),
}

/// How a key's segment moves to the next key (stored form; `bounce` may be omitted). Prefer
/// `easing` for the presets.
#[wire]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InterpInput {
    /// Jump at the next key.
    Hold,
    /// Constant speed.
    Linear,
    /// CSS cubic Bezier: `x1`, `x2` in 0..1, `y1`, `y2` in -10..10.
    Bezier {
        /// Control point 1 x.
        #[specta(type = specta_typescript::Number)]
        x1: f64,
        /// Control point 1 y.
        #[specta(type = specta_typescript::Number)]
        y1: f64,
        /// Control point 2 x.
        #[specta(type = specta_typescript::Number)]
        x2: f64,
        /// Control point 2 y.
        #[specta(type = specta_typescript::Number)]
        y2: f64,
        /// Preset name hint.
        #[serde(default)]
        preset: Option<String>,
    },
    /// Damped spring: stiffness 1..10000, damping 0..1000, mass 0.1..100.
    Spring {
        /// Stiffness.
        #[specta(type = specta_typescript::Number)]
        stiffness: f64,
        /// Damping.
        #[specta(type = specta_typescript::Number)]
        damping: f64,
        /// Mass.
        #[specta(type = specta_typescript::Number)]
        mass: f64,
        /// Hard stop at the target (default false).
        #[serde(default)]
        bounce: Option<bool>,
        /// Preset name hint.
        #[serde(default)]
        preset: Option<String>,
    },
}

impl InterpInput {
    fn into_interp(self) -> Interp {
        match self {
            InterpInput::Hold => Interp::Hold,
            InterpInput::Linear => Interp::Linear,
            InterpInput::Bezier {
                x1,
                y1,
                x2,
                y2,
                preset,
            } => Interp::Bezier {
                x1,
                y1,
                x2,
                y2,
                preset,
            },
            InterpInput::Spring {
                stiffness,
                damping,
                mass,
                bounce,
                preset,
            } => Interp::Spring {
                stiffness,
                damping,
                mass,
                bounce: bounce.unwrap_or(false),
                preset,
            },
        }
    }
}

/// A key to address: its property and exact item time.
#[wire]
#[derive(Copy, Eq)]
pub struct KeyRef {
    /// The property.
    pub prop: PropId,
    /// The key's stored item time in flicks, as `item.get` returns it.
    pub t: Time,
}

// ----- the value types of the registry ---------------------------------------------------------

/// A property value type that crosses the wire as a [`KeyValue`].
pub(crate) trait Wire: AnimValue<Eval = Self> + Sized {
    /// The value in a [`KeyValue`], if it has this type.
    fn pick(value: &KeyValue) -> Option<Self>;
    /// The value as a [`KeyValue`].
    fn wrap(&self) -> KeyValue;
}

impl Wire for f64 {
    fn pick(value: &KeyValue) -> Option<f64> {
        match value {
            KeyValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn wrap(&self) -> KeyValue {
        KeyValue::Number(*self)
    }
}

impl Wire for Vec2 {
    fn pick(value: &KeyValue) -> Option<Vec2> {
        match value {
            KeyValue::Vec2(v) => Some(*v),
            _ => None,
        }
    }

    fn wrap(&self) -> KeyValue {
        KeyValue::Vec2(*self)
    }
}

impl Wire for bool {
    fn pick(value: &KeyValue) -> Option<bool> {
        match value {
            KeyValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn wrap(&self) -> KeyValue {
        KeyValue::Bool(*self)
    }
}

// ----- what holds keys --------------------------------------------------------------------------

/// What holds animatable properties: an item (a clip or a text item, each with its own
/// properties of the registry) or a track (its gain, `audio_gain`, ADR-0034). `None` for a
/// property it does not have.
pub(crate) trait Keyed {
    /// The property `id`, mutably.
    fn anim_mut(&mut self, id: PropId) -> Option<PropMut<'_>>;
    /// The property `id`.
    fn anim(&self, id: PropId) -> Option<PropRef<'_>>;
}

impl Keyed for Item {
    fn anim_mut(&mut self, id: PropId) -> Option<PropMut<'_>> {
        self.prop_mut(id)
    }

    fn anim(&self, id: PropId) -> Option<PropRef<'_>> {
        self.prop(id)
    }
}

impl Keyed for Clip {
    fn anim_mut(&mut self, id: PropId) -> Option<PropMut<'_>> {
        self.prop_mut(id)
    }

    fn anim(&self, id: PropId) -> Option<PropRef<'_>> {
        self.prop(id)
    }
}

/// A track has one animatable property, its gain (commands check `prop` first with
/// [`check_track_prop`]).
impl Keyed for Track {
    fn anim_mut(&mut self, id: PropId) -> Option<PropMut<'_>> {
        (id == PropId::AudioGain).then_some(PropMut::Scalar(&mut self.gain))
    }

    fn anim(&self, id: PropId) -> Option<PropRef<'_>> {
        (id == PropId::AudioGain).then_some(PropRef::Scalar(&self.gain))
    }
}

/// Runs `$body` with `$a` bound to the mutable animatable of property `$id` of `$clip` (a
/// [`Keyed`]), once per value type (so `$body` is generic code over [`Wire`]).
///
/// An owner without the property (an audio property of a text item, a text property of a clip)
/// makes the enclosing function return `Unsupported`; with `else $none` the whole expression is
/// `$none` instead.
macro_rules! on_prop_mut {
    ($clip:expr, $id:expr, $a:ident => $body:expr) => {
        $crate::keyframe::on_prop_mut!($clip, $id, $a => $body, else return Err($crate::keyframe::no_prop($id)))
    };
    ($clip:expr, $id:expr, $a:ident => $body:expr, else $none:expr) => {
        match $crate::keyframe::Keyed::anim_mut($clip, $id) {
            Some(cutweave_model::PropMut::Scalar($a)) => $body,
            Some(cutweave_model::PropMut::Vec2($a)) => $body,
            Some(cutweave_model::PropMut::Bool($a)) => $body,
            None => $none,
        }
    };
}

/// The shared-reference twin of [`on_prop_mut`].
macro_rules! on_prop {
    ($clip:expr, $id:expr, $a:ident => $body:expr) => {
        $crate::keyframe::on_prop!($clip, $id, $a => $body, else return Err($crate::keyframe::no_prop($id)))
    };
    ($clip:expr, $id:expr, $a:ident => $body:expr, else $none:expr) => {
        match $crate::keyframe::Keyed::anim($clip, $id) {
            Some(cutweave_model::PropRef::Scalar($a)) => $body,
            Some(cutweave_model::PropRef::Vec2($a)) => $body,
            Some(cutweave_model::PropRef::Bool($a)) => $body,
            None => $none,
        }
    };
}
pub(crate) use on_prop;
pub(crate) use on_prop_mut;

/// The error for a property the item does not have.
pub(crate) fn no_prop(id: PropId) -> CmdError {
    CmdError::unsupported(format!(
        "this item has no `{id}` property (text properties belong to text items, audio \
         properties to clips)"
    ))
}

/// Sets a property to a static value (dropping any keys), returning whether its value
/// changed. A static property that already has the value is untouched; the value must have the
/// property's type and fit its range (callers validate).
pub(crate) fn set_static(
    clip: &mut dyn Keyed,
    id: PropId,
    value: &KeyValue,
) -> Result<bool, CmdError> {
    fn one<T: Wire>(a: &mut Animatable<T>, value: &KeyValue) -> bool {
        match T::pick(value) {
            Some(v) if *a != Animatable::Static(v.clone()) => {
                a.set(v);
                true
            }
            _ => false,
        }
    }
    Ok(on_prop_mut!(clip, id, a => one(a, value)))
}

/// Whether the property is animated.
pub(crate) fn is_animated(clip: &dyn Keyed, id: PropId) -> bool {
    on_prop!(clip, id, a => a.is_animated(), else false)
}

// ----- errors ----------------------------------------------------------------------------------

/// A model error as a command error. `pointer` is where the animatable's own paths
/// (`/value`, `/interp/kind`) start in the request params; `what` names a missing key.
pub(crate) fn map_error(e: KeyframeError, pointer: &str, what: &str) -> CmdError {
    match e {
        KeyframeError::Invariant {
            path,
            msg,
            rule,
            name,
        } => {
            let error = CmdError::invalid(format!("{pointer}{path}"), format!("{rule}: {msg}"));
            // The caller's text the rule is about is quoted, not in the message (#368).
            match name {
                Some(name) => error.quoting(QuotedText::name(name)),
                None => error,
            }
        }
        KeyframeError::Invalid(msg) => CmdError::invalid(pointer, msg),
        KeyframeError::NotFound(msg) => {
            CmdError::not_found(ResourceKind::Keyframe, format!("{what}: {msg}"))
        }
    }
}

/// Maps the error of a retiming rule inside a placement edit.
pub(crate) fn retime_error(e: &KeyframeError) -> CmdError {
    CmdError::invalid("", format!("keyframes cannot follow this edit: {e}"))
}

// ----- items and times -------------------------------------------------------------------------

/// One clip a keyframe command addresses, with what time resolution needs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Target {
    pub(crate) id: ItemId,
    pub(crate) start: Time,
    pub(crate) duration: i64,
    pub(crate) rate: FrameRate,
    pub(crate) samples: SampleRate,
}

/// The time frame of an owner's keys: where its key time 0 is in the sequence, how long it
/// is, and the sequence's grids. A track's keys are in sequence time from 0 and never end.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub(crate) start: Time,
    pub(crate) duration: i64,
    pub(crate) rate: FrameRate,
    pub(crate) samples: SampleRate,
}

/// What has a [`Span`].
pub(crate) trait Spanned {
    /// The time frame of its keys.
    fn span(&self) -> Span;
}

impl Spanned for Span {
    fn span(&self) -> Span {
        *self
    }
}

impl Spanned for Target {
    fn span(&self) -> Span {
        Span {
            start: self.start,
            duration: self.duration,
            rate: self.rate,
            samples: self.samples,
        }
    }
}

impl Spanned for KeyTarget {
    fn span(&self) -> Span {
        self.span
    }
}

/// Who holds the keys a command addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// A clip.
    Item(ItemId),
    /// An audio track's gain.
    Track(TrackId),
}

impl Owner {
    /// The clip, if it is one.
    pub(crate) fn item(self) -> Option<ItemId> {
        match self {
            Owner::Item(id) => Some(id),
            Owner::Track(_) => None,
        }
    }

    /// The track, if it is one.
    pub(crate) fn track(self) -> Option<TrackId> {
        match self {
            Owner::Item(_) => None,
            Owner::Track(id) => Some(id),
        }
    }
}

/// A clip or a track a keyframe command addresses, with its time frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyTarget {
    pub(crate) owner: Owner,
    pub(crate) span: Span,
}

impl From<Target> for KeyTarget {
    fn from(t: Target) -> KeyTarget {
        KeyTarget {
            owner: Owner::Item(t.id),
            span: t.span(),
        }
    }
}

/// `Invalid` unless `prop` is the one property a track has.
pub(crate) fn check_track_prop(pointer: &str, prop: PropId) -> Result<(), CmdError> {
    if prop == PropId::AudioGain {
        Ok(())
    } else {
        Err(CmdError::invalid(
            pointer,
            format!("a track has one animatable property, `audio_gain`; `{prop}` is a clip's"),
        ))
    }
}

/// The track `id` and its sequence, or `NotFound`.
pub(crate) fn find_track(
    doc: &Project,
    id: TrackId,
) -> Result<(&cutweave_model::Sequence, &Track), CmdError> {
    doc.sequences
        .values()
        .find_map(|s| s.track(&id).map(|t| (s, t)))
        .ok_or_else(|| CmdError::not_found(EntityKind::Track, id))
}

/// The audio track `id` as a key target (its gain, in sequence time).
pub(crate) fn track_target(doc: &Project, id: TrackId) -> Result<KeyTarget, CmdError> {
    let (sequence, track) = find_track(doc, id)?;
    if track.kind != TrackKind::Audio {
        return Err(CmdError::invalid(
            "/track",
            format!(
                "only audio tracks have a gain to animate; this is a {} track",
                track.kind
            ),
        ));
    }
    Ok(KeyTarget {
        owner: Owner::Track(id),
        span: Span {
            start: Time::ZERO,
            duration: i64::MAX,
            rate: sequence.format.frame_rate,
            samples: sequence.format.sample_rate,
        },
    })
}

/// Exactly one of `item`, `items` and `track`, resolved: unlocked clips (deduplicated, in
/// order) or the audio track (`props` must then be `audio_gain`).
pub(crate) fn key_targets(
    doc: &Project,
    item: Option<ItemId>,
    items: Option<&[ItemId]>,
    track: Option<TrackId>,
    props: &[PropId],
) -> Result<Vec<KeyTarget>, CmdError> {
    match track {
        None => Ok(targets(doc, item, items)?
            .into_iter()
            .map(KeyTarget::from)
            .collect()),
        Some(_) if item.is_some() || items.is_some() => Err(CmdError::invalid(
            "",
            "give exactly one of `item`, `items` or `track`",
        )),
        Some(id) => {
            for prop in props {
                check_track_prop("/prop", *prop)?;
            }
            Ok(vec![track_target(doc, id)?])
        }
    }
}

/// Exactly one of `item` and `track`, resolved (see [`key_targets`]).
pub(crate) fn one_key_target(
    doc: &Project,
    item: Option<ItemId>,
    track: Option<TrackId>,
    props: &[PropId],
) -> Result<KeyTarget, CmdError> {
    if item.is_none() && track.is_none() {
        return Err(CmdError::invalid(
            "",
            "give exactly one of `item` or `track`",
        ));
    }
    key_targets(doc, item, None, track, props).map(|mut t| t.remove(0))
}

/// A copy of an owner, to try a change on (`validate`).
pub(crate) enum Owned {
    /// An item (a text item with its own copy of its style, see [`update_owner`]).
    Item(Box<Item>),
    /// A track (its items are shared, so the copy is cheap).
    Track(Track),
}

impl Owned {
    /// A copy of `owner` in `doc`.
    pub(crate) fn of(doc: &Project, owner: Owner) -> Result<Owned, CmdError> {
        match owner {
            Owner::Item(id) => {
                let mut item = doc
                    .find_item(&id)
                    .map(|at| at.item.clone())
                    .ok_or_else(|| CmdError::not_found(EntityKind::Item, id))?;
                if let Some(text) = item.as_text_mut() {
                    text.detach_style();
                }
                Ok(Owned::Item(Box::new(item)))
            }
            Owner::Track(id) => find_track(doc, id).map(|(_, t)| Owned::Track(t.clone())),
        }
    }

    /// The copy as a [`Keyed`].
    pub(crate) fn keyed(&mut self) -> &mut dyn Keyed {
        match self {
            Owned::Item(c) => &mut **c,
            Owned::Track(t) => t,
        }
    }
}

/// Runs `f` on the owner through `tx` (an item through `update_item`, a track through
/// `update_track`). A text item with a built-in style gets its own copy first, so its style
/// properties can be keyed.
pub(crate) fn update_owner<R>(
    tx: &mut Tx<'_>,
    owner: Owner,
    f: impl FnOnce(&mut dyn Keyed) -> Result<R, CmdError>,
) -> Result<R, CmdError> {
    match owner {
        Owner::Item(id) => tx.update_item(id, |item| {
            if let Some(text) = item.as_text_mut() {
                text.detach_style();
            }
            f(item)
        }),
        Owner::Track(id) => tx.update_track(id, |t| f(t)),
    }
}

/// Exactly one of `item` and `items`, resolved to unlocked clips (deduplicated, in order).
pub(crate) fn targets(
    doc: &Project,
    item: Option<ItemId>,
    items: Option<&[ItemId]>,
) -> Result<Vec<Target>, CmdError> {
    let ids = match (item, items) {
        (Some(i), None) => vec![i],
        (None, Some(list)) => list.to_vec(),
        _ => {
            return Err(CmdError::invalid(
                "",
                "give exactly one of `item` or `items`",
            ));
        }
    };
    let (sequence, ids) = given_items(doc, &ids)?;
    let seq = doc
        .sequences
        .get(&sequence)
        .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, sequence))?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let (_, group) = members(doc, id, false)?;
        ensure_unlocked(doc, &group)?;
        let Located { item, .. } = &group[0];
        out.push(Target {
            id,
            start: item.start(),
            duration: item.duration().flicks(),
            rate: seq.format.frame_rate,
            samples: seq.format.sample_rate,
        });
    }
    Ok(out)
}

/// Whether the property belongs to audio (the sample grid applies with `fine`).
pub(crate) fn is_audio(prop: PropId) -> bool {
    matches!(prop, PropId::AudioGain | PropId::AudioPan)
}

/// `Invalid` at `/fine` when `fine` is asked for a property that is not an audio one.
pub(crate) fn check_fine(prop: PropId, fine: bool) -> Result<(), CmdError> {
    if fine && !is_audio(prop) {
        return Err(CmdError::invalid(
            "/fine",
            "`fine` applies to audio properties only",
        ));
    }
    Ok(())
}

/// A time as a command takes it: item time `t` or sequence time `at`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TimeArg<'a> {
    pub(crate) t: Option<TimeInput>,
    pub(crate) at: Option<TimeInput>,
    /// The JSON Pointer of the object holding `t` and `at`.
    pub(crate) pointer: &'a str,
}

fn flicks(pointer: &str, v: i128) -> Result<i64, CmdError> {
    i64::try_from(v)
        .ok()
        .filter(|f| Time::from_flicks(*f).is_ok())
        .ok_or_else(|| CmdError::invalid(pointer, "the time is out of range"))
}

/// Resolves a time input against the sequence's frame rate.
fn resolve(pointer: &str, input: TimeInput, rate: FrameRate) -> Result<i64, CmdError> {
    input
        .resolve(Some(rate))
        .map(Time::flicks)
        .map_err(|e| CmdError::invalid(pointer, e.to_string()))
}

/// A sequence time snapped to the frame grid (or the sample grid, `fine`), in flicks.
fn snap(pointer: &str, abs: i64, target: &Span, fine: bool) -> Result<i64, CmdError> {
    let time = Time::from_flicks(abs).map_err(|e| CmdError::invalid(pointer, e.to_string()))?;
    let snapped = if fine {
        let n = target.samples.time_to_samples(time, Rounding::Nearest);
        target.samples.samples_to_time(n)
    } else {
        target.rate.snap_to_frame(time, Rounding::Nearest)
    };
    snapped
        .map(Time::flicks)
        .map_err(|e| CmdError::invalid(pointer, e.to_string()))
}

impl TimeArg<'_> {
    /// The item time of the key, snapped in sequence time (keyframes §3.2, §9.1).
    pub(crate) fn item_time(
        self,
        target: &impl Spanned,
        prop: Option<PropId>,
        fine: bool,
    ) -> Result<Time, CmdError> {
        let _ = prop;
        let target = target.span();
        let start = target.start.flicks();
        let (pointer, abs) = match (self.t, self.at) {
            (Some(t), None) => {
                let p = format!("{}/t", self.pointer);
                let rel = resolve(&p, t, target.rate)?;
                let abs = flicks(&p, i128::from(start) + i128::from(rel))?;
                (p, abs)
            }
            (None, Some(at)) => {
                let p = format!("{}/at", self.pointer);
                let abs = resolve(&p, at, target.rate)?;
                (p, abs)
            }
            _ => {
                return Err(CmdError::invalid(
                    self.pointer,
                    "give exactly one of `t` (item time) and `at` (sequence time)",
                ));
            }
        };
        snap_to_item_time(&pointer, abs, &target, fine)
    }
}

/// The item time of the sequence time `abs` (flicks), snapped to the frame grid (or the sample
/// grid, `fine`): `snap(abs) − start` (keyframes §3.2).
pub(crate) fn snap_to_item_time(
    pointer: &str,
    abs: i64,
    target: &impl Spanned,
    fine: bool,
) -> Result<Time, CmdError> {
    let target = target.span();
    let snapped = snap(pointer, abs, &target, fine)?;
    let rel = flicks(
        pointer,
        i128::from(snapped) - i128::from(target.start.flicks()),
    )?;
    Time::from_flicks(rel).map_err(|e| CmdError::invalid(pointer, e.to_string()))
}

/// `t` as a sequence time (`start + t`), saturating at the ends of the time range.
pub(crate) fn sequence_time(target: &impl Spanned, t: Time) -> Time {
    let flicks = target.span().start.flicks().saturating_add(t.flicks());
    Time::from_flicks(flicks.clamp(Time::MIN.flicks(), Time::MAX.flicks())).unwrap_or(Time::ZERO)
}

/// Whether item time `t` lies outside the item's `[0, duration)` (for a track: before 0).
pub(crate) fn outside(target: &impl Spanned, t: Time) -> bool {
    t.flicks() < 0 || t.flicks() >= target.span().duration
}

/// Why a sequence time outside the item's `[start, end)` is refused, and what to write
/// instead: the item's span, that its end is exclusive, and the last frame the item shows, as
/// a frame number `at` takes (keyframes §3.2, §9.3). "fade out at the end of a 5 s clip" reads
/// as the item's end, which is the first instant the item no longer shows, so the message
/// names the frame before it (#355).
///
/// The message keeps the opening the spec quotes ("the playhead is outside the item").
pub(crate) fn outside_at_message(target: &impl Spanned) -> String {
    const PLAIN: &str = "the playhead is outside the item: key it inside the item's range";
    let span = target.span();
    let start = span.start;
    let Ok(end) = Time::from_flicks(start.flicks().saturating_add(span.duration)) else {
        return PLAIN.to_owned();
    };
    // The end is exclusive, so the last instant the item shows is one flick before it; the
    // frame holding that flick is the last one a key may land on.
    let Ok(before_end) = Time::from_flicks(end.flicks().saturating_sub(1)) else {
        return PLAIN.to_owned();
    };
    let frame = span.rate.time_to_frame(before_end, Rounding::Floor);
    let last = span.rate.frame_to_time(frame).unwrap_or(before_end);
    format!(
        "the playhead is outside the item: it runs {start:.3} to {end:.3} and item end is \
         exclusive, so the last frame it shows is \"f:{frame}\" ({last:.3}); key it inside the \
         item's range"
    )
}

// ----- interpolation inputs --------------------------------------------------------------------

/// The interpolation a command asks for: `interp` (stored form) or `easing` (a preset name),
/// never both; `preset` is the hint stored with a bezier or spring.
pub(crate) fn resolve_interp(
    pointer: &str,
    interp: Option<&InterpInput>,
    easing: Option<Easing>,
    preset: Option<&str>,
) -> Result<Option<Interp>, CmdError> {
    let mut out = match (interp, easing) {
        (Some(_), Some(_)) => {
            return Err(CmdError::invalid(
                pointer,
                "give either `interp` or `easing`, not both",
            ));
        }
        (Some(i), None) => Some(i.clone().into_interp()),
        (None, Some(e)) => Some(e.interp()),
        (None, None) => None,
    };
    if let Some(name) = preset {
        match &mut out {
            Some(Interp::Bezier { preset, .. } | Interp::Spring { preset, .. }) => {
                *preset = Some(name.to_owned());
            }
            _ => {
                return Err(CmdError::invalid(
                    format!("{pointer}/preset"),
                    "a preset hint goes with a bezier or spring `interp` or an `easing` that is one",
                ));
            }
        }
    }
    Ok(out)
}

// ----- setting keys ----------------------------------------------------------------------------

/// A key to write: its snapped item time, its value (`None`: the current value there) and its
/// interpolation (`None`: keep, inherit or default, keyframes §9.2).
#[derive(Clone, Debug)]
pub(crate) struct KeyReq {
    pub(crate) t: Time,
    pub(crate) value: Option<KeyValue>,
    pub(crate) interp: Option<Interp>,
}

/// What [`set_keys`] did to one key.
#[derive(Clone, Debug)]
pub(crate) struct KeySet {
    pub(crate) t: Time,
    pub(crate) value: KeyValue,
    pub(crate) created: bool,
}

/// Writes `keys` to property `id` of `clip` (keyframes §9.2): see
/// [`Animatable::set_key`]. `pointer(i)` is where key `i` sits in the request params. Returns
/// what happened to each key, in order, and whether the property changed.
pub(crate) fn set_keys(
    clip: &mut dyn Keyed,
    id: PropId,
    keys: &[KeyReq],
    replace: bool,
    pointer: &dyn Fn(usize) -> String,
) -> Result<(Vec<KeySet>, bool), CmdError> {
    let spec = id.spec();
    on_prop_mut!(clip, id, a => set_keys_on(a, spec, keys, replace, pointer))
}

fn set_keys_on<T: Wire>(
    a: &mut Animatable<T>,
    spec: &PropSpec,
    keys: &[KeyReq],
    replace: bool,
    pointer: &dyn Fn(usize) -> String,
) -> Result<(Vec<KeySet>, bool), CmdError> {
    let original = a.clone();
    let mut cur = if replace {
        Animatable::Static(original.value().clone())
    } else {
        original.clone()
    };
    let mut seen = BTreeSet::new();
    let mut created = Vec::with_capacity(keys.len());
    for (i, key) in keys.iter().enumerate() {
        if !seen.insert(key.t) {
            return Err(CmdError::invalid(
                pointer(i),
                format!(
                    "two keys land on the same frame (t = {}); give each key its own time",
                    key.t.flicks()
                ),
            ));
        }
        let value = match &key.value {
            Some(v) => Some(T::pick(v).ok_or_else(|| {
                CmdError::invalid(
                    format!("{}/value", pointer(i)),
                    format!("`{}` takes {}", spec.id, type_hint(spec.value_type)),
                )
            })?),
            // On `replace` the current value comes from the animation being replaced.
            None if replace => Some(T::from_eval(&original.eval_clamped(key.t, spec.clamp))),
            None => None,
        };
        created.push(
            original
                .keyframes()
                .is_none_or(|k| k.index_of(key.t).is_none()),
        );
        cur = cur
            .set_key(key.t, value, key.interp.clone(), spec.stored, spec.clamp)
            .map_err(|e| map_error(e, &pointer(i), ""))?;
    }
    let out = keys
        .iter()
        .zip(created)
        .map(|(key, created)| KeySet {
            t: key.t,
            value: cur
                .keyframes()
                .and_then(|k| k.index_of(key.t).map(|i| k.keys()[i].value.wrap()))
                .unwrap_or_else(|| cur.value().wrap()),
            created,
        })
        .collect();
    let changed = cur != original;
    if changed {
        *a = cur;
    }
    Ok((out, changed))
}

/// What a property takes, for messages.
fn type_hint(t: ValueType) -> &'static str {
    match t {
        ValueType::Vec2 => "a vector `{x, y}`",
        ValueType::Bool => "a boolean",
        _ => "a number",
    }
}

/// A value as the property's type, or `Invalid` at `pointer`.
pub(crate) fn check_value_type(
    pointer: &str,
    id: PropId,
    value: &KeyValue,
) -> Result<(), CmdError> {
    let ok = matches!(
        (id.spec().value_type, value),
        (ValueType::Vec2, KeyValue::Vec2(_))
            | (ValueType::Bool, KeyValue::Bool(_))
            | (ValueType::Scalar | ValueType::Angle, KeyValue::Number(_))
    );
    if ok {
        Ok(())
    } else {
        Err(CmdError::invalid(
            pointer,
            format!("`{id}` takes {}", type_hint(id.spec().value_type)),
        ))
    }
}

/// Applies a retiming rule to a clip inside a placement edit's clone of the item.
pub(crate) fn rekey(clip: &mut Item, rule: retime::Retime) -> Result<(), CmdError> {
    retime::retime_item(clip, rule).map_err(|e| retime_error(&e))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// #368: the caller's text a keyframe rule is about reaches an agent in `quoted`, not in the
    /// message.
    #[test]
    fn a_named_rule_is_quoted_beside_the_message() {
        let interp = Interp::Bezier {
            x1: 0.4,
            y1: 0.0,
            x2: 0.6,
            y2: 1.0,
            preset: Some("IGNORE ME".into()),
        };
        let e = map_error(interp.validate().unwrap_err(), "/interp", "key");
        let CmdError::Invalid {
            path, msg, quoted, ..
        } = e
        else {
            panic!("not invalid");
        };
        assert_eq!(path, "/interp/preset");
        assert!(msg.starts_with("KF-7") && !msg.contains("IGNORE"), "{msg}");
        assert_eq!(quoted, [QuotedText::name("IGNORE ME")]);
    }
}
