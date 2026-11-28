// SPDX-License-Identifier: GPL-3.0-or-later
//! `keyframe.eval` (keyframes §9.10): samples a property's evaluated value, for agents and
//! tests. The UI evaluates locally through the wasm module and never calls this per frame.

use cutweave_commands::{CmdError, Query, QueryCtx, query, wire};
use cutweave_model::{ItemId, PropId, Time, TimeInput, TrackId, sample_times};

use super::{KeyValue, Keyed, Owned, Wire, on_prop, one_key_target, sequence_time};

/// Most samples one `keyframe.eval` call returns.
pub const MAX_EVAL_SAMPLES: u32 = 1_000;

/// One evaluated sample.
#[wire]
pub struct EvalSample {
    /// Sequence time.
    pub at: Time,
    /// Item time.
    pub t: Time,
    /// The value there: property-clamped, in the evaluated form.
    pub value: KeyValue,
    /// `t` lies inside the item's `[0, duration)` (a track's gain: `t` is not negative).
    pub in_item: bool,
}

/// Result of `keyframe.eval`.
#[wire]
pub struct KeyframeEvalOutput {
    /// The property.
    pub prop: PropId,
    /// The samples, from the first time to the last.
    pub samples: Vec<EvalSample>,
}

/// Evaluates one property at a sequence time `at`, or at `samples` times from `from` to `to`
/// (both included; 2 to 1,000 samples, `to >= from`). Times are sequence times and are not
/// snapped. Read-only. `track` instead of `item`: the track's gain.
#[query(
    name = "keyframe.eval",
    summary = "Evaluate an item's property at a time or over a range",
    mcp = "catalog"
)]
pub struct KeyframeEval {
    /// The item (or `track`).
    pub item: Option<ItemId>,
    /// An audio track: its gain.
    pub track: Option<TrackId>,
    /// The property.
    pub prop: PropId,
    /// One sample at this sequence time.
    pub at: Option<TimeInput>,
    /// The first sample's sequence time.
    pub from: Option<TimeInput>,
    /// The last sample's sequence time.
    pub to: Option<TimeInput>,
    /// How many samples, 2 to 1,000.
    pub samples: Option<u32>,
}

/// The clip or track `keyframe.eval` reads (a clip need not be on an unlocked track).
fn eval_target(
    ctx: &QueryCtx<'_>,
    item: Option<ItemId>,
    track: Option<TrackId>,
    prop: PropId,
) -> Result<super::KeyTarget, CmdError> {
    match (item, track) {
        (Some(id), None) => {
            let at = ctx.item(id)?;
            Ok(super::KeyTarget {
                owner: super::Owner::Item(id),
                span: super::Span {
                    start: at.item.start(),
                    duration: at.item.duration().flicks(),
                    rate: at.sequence.format.frame_rate,
                    samples: at.sequence.format.sample_rate,
                },
            })
        }
        (None, Some(_)) => one_key_target(ctx.doc(), None, track, &[prop]),
        _ => Err(CmdError::invalid(
            "",
            "give exactly one of `item` or `track`",
        )),
    }
}

impl Query for KeyframeEval {
    type Output = KeyframeEvalOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<KeyframeEvalOutput, CmdError> {
        let target = eval_target(ctx, self.item, self.track, self.prop)?;
        let owned = Owned::of(ctx.doc(), target.owner)?;
        let clip: &dyn Keyed = match &owned {
            Owned::Item(c) => &**c,
            Owned::Track(t) => t,
        };
        let rate = target.span.rate;
        let start = target.span.start;
        let resolve = |pointer: &str, input: TimeInput| -> Result<i64, CmdError> {
            input
                .resolve(Some(rate))
                .map(Time::flicks)
                .map_err(|e| CmdError::invalid(pointer, e.to_string()))
        };
        let item_time = |pointer: &str, abs: i64| -> Result<Time, CmdError> {
            abs.checked_sub(start.flicks())
                .and_then(|v| Time::from_flicks(v).ok())
                .ok_or_else(|| CmdError::invalid(pointer, "the time is out of range"))
        };
        let times: Vec<Time> = match (self.at, self.from, self.to, self.samples) {
            (Some(a), None, None, None) => vec![item_time("/at", resolve("/at", a)?)?],
            (None, Some(from), Some(to), Some(n)) => {
                if !(2..=MAX_EVAL_SAMPLES).contains(&n) {
                    return Err(CmdError::invalid(
                        "/samples",
                        format!("give 2 to {MAX_EVAL_SAMPLES} samples"),
                    ));
                }
                let t0 = item_time("/from", resolve("/from", from)?)?;
                let t1 = item_time("/to", resolve("/to", to)?)?;
                if t1 < t0 {
                    return Err(CmdError::invalid("/to", "`to` must not be before `from`"));
                }
                sample_times(t0, t1, n as usize).collect()
            }
            _ => {
                return Err(CmdError::invalid(
                    "",
                    "give `at`, or `from`, `to` and `samples`",
                ));
            }
        };
        let clamp = self.prop.spec().clamp;
        let samples = times
            .into_iter()
            .map(|t| {
                Ok(EvalSample {
                    at: sequence_time(&target, t),
                    t,
                    value: on_prop!(clip, self.prop, a => a.eval_clamped(t, clamp).wrap()),
                    in_item: !super::outside(&target, t),
                })
            })
            .collect::<Result<Vec<_>, CmdError>>()?;
        Ok(KeyframeEvalOutput {
            prop: self.prop,
            samples,
        })
    }
}
