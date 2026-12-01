// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.normalize` (WP-2E.03; arch §9): sets gain so the measured integrated loudness meets a
//! target, without touching the media.
//!
//! * **`gain_per_clip`** (the default with `item` or `items`): each clip gets one flat clip gain
//!   (its volume keys are cleared) of `target − measured`. The measurement
//!   is the clip alone at unity ([`super::loudness`]), so the gain is absolute: running it again
//!   changes nothing.
//! * **`master_gain`** (without items): the sequence's master gain (`audio.set_master`, through
//!   [`update_mix`](super::update_mix)'s writer) is set so the whole mix, as its tracks have it,
//!   meets the target.
//!
//! **The true-peak ceiling wins.** The gain is never more than what puts the true peak at
//! `ceiling` (default −1 dBTP), nor more than the property allows (+24 dB, the mixer's limit, for a clip
//! and for the master). When it is reduced the loudness ends below the target and the result says
//! `limited: true`; the limiter is not used to hit a target.
//!
//! **One undo step.** All gains are written in one batch transaction through [`AudioEdits`], so
//! one undo restores every clip.

use cutweave_commands::{
    Annotations, CmdError, CommandSpec, Described, EngineCommand, EntryKind, McpExposure,
    Registrable, Registry, RegistryError, Scope, wire,
};
use cutweave_model::{
    ItemId, MAX_MASTER_GAIN_DB, MIN_MASTER_GAIN_DB, PropId, SequenceId, TimeInput,
};
use serde_json::json;

use super::MIN_VOLUME_DB;
use super::levels::GetLevels;
use super::loudness::{
    DEFAULT_CEILING_DBTP, LoudnessCtx, LoudnessPreset, Subject, audible_clip, measure,
    requested_items, resolve_target,
};

/// What the gain is written to.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NormalizeMode {
    /// Each clip's own gain (with `item` or `items`).
    GainPerClip,
    /// The sequence's master gain, for the whole mix (without items).
    MasterGain,
}

/// Normalizes loudness: `{items: [...], target: -14}`, `{item, preset: "podcast"}` or, for the
/// whole mix, `{mode: "master_gain", preset: "broadcast"}`. The target is in LUFS (or a
/// `preset`: `social` −14, `podcast` −16, `broadcast` −23, `streaming_music` −14; default −14).
/// Per clip, each clip gets one flat gain so its integrated loudness (measured alone, see
/// `audio.analyze_loudness`) equals the target; its volume keys are replaced, fades are kept. With
/// `master_gain` the sequence's master gain is set so the whole mix meets it. The gain never
/// takes the true peak above `ceiling` (dBTP, default −1) or past the +24 dB limit of the mixer: then it is reduced and the result says `limited`. Silent clips are skipped.
/// One undo step. Needs the media subsystem to measure.
///
/// The clip gain it writes can be up to +24 dB, past the +12 dB that `audio.set_volume` and
/// `audio.set_gain` accept: that limit guards a number someone types, while this one is computed
/// from a measurement and held by the true-peak ceiling (the mixer applies at most +24 dB).
#[wire]
pub struct AudioNormalize {
    /// One clip.
    #[serde(default)]
    pub item: Option<ItemId>,
    /// Clips to normalize each on its own.
    #[serde(default)]
    pub items: Option<Vec<ItemId>>,
    /// The loudness to reach, in LUFS (`-60..=0`). Not with `preset`.
    #[serde(default)]
    pub target: Option<f64>,
    /// A named target instead of `target`: `social`, `podcast`, `broadcast`, `streaming_music`.
    #[serde(default)]
    pub preset: Option<LoudnessPreset>,
    /// `gain_per_clip` (default with items) or `master_gain` (default without).
    #[serde(default)]
    pub mode: Option<NormalizeMode>,
    /// The true-peak ceiling in dBTP the result must not pass (default −1).
    #[serde(default)]
    pub ceiling: Option<f64>,
    /// Sequence for `master_gain`; optional when the project has one.
    #[serde(default)]
    pub sequence: Option<SequenceId>,
    /// `master_gain` only: the mix range to measure, start (default 0).
    #[serde(default, rename = "in", alias = "start")]
    pub start: Option<TimeInput>,
    /// `master_gain` only: the mix range end, exclusive (default: the sequence end).
    #[serde(default, rename = "out", alias = "end")]
    pub end: Option<TimeInput>,
}

/// What happened to one clip.
#[wire]
pub struct NormalizedClip {
    /// The clip whose gain was set (the linked sound when a picture clip was given).
    pub item: ItemId,
    /// Its integrated loudness before, at unity gain, in LUFS; null when silent.
    pub measured_lufs: Option<f64>,
    /// Its true peak at unity gain in dBTP; null when silent.
    pub true_peak_dbtp: Option<f64>,
    /// The gain now set, in dB; null when skipped.
    pub gain_db: Option<f64>,
    /// The loudness the clip now has, in LUFS (the target unless limited); null when skipped.
    pub resulting_lufs: Option<f64>,
    /// The gain was reduced to keep the true peak under the ceiling (or within the property's
    /// range), so the loudness is below the target.
    pub limited: bool,
    /// Why nothing was done (`silent`).
    pub skipped: Option<String>,
}

/// What happened to the master gain.
#[wire]
pub struct NormalizedMaster {
    /// The sequence.
    pub sequence: SequenceId,
    /// The mix's integrated loudness before the master gain, in LUFS; null when silent.
    pub measured_lufs: Option<f64>,
    /// The mix's true peak before the master gain in dBTP; null when silent.
    pub true_peak_dbtp: Option<f64>,
    /// The master gain now set, in dB; null when skipped.
    pub gain_db: Option<f64>,
    /// The loudness the mix now has, in LUFS; null when skipped.
    pub resulting_lufs: Option<f64>,
    /// The gain was reduced (see [`NormalizedClip::limited`]).
    pub limited: bool,
    /// Why nothing was done (`silent`).
    pub skipped: Option<String>,
}

/// Result of `audio.normalize`.
#[wire]
pub struct AudioNormalizeOutput {
    /// What was written to.
    pub mode: NormalizeMode,
    /// The target, in LUFS.
    #[specta(type = specta_typescript::Number)]
    pub target_lufs: f64,
    /// The true-peak ceiling, in dBTP.
    #[specta(type = specta_typescript::Number)]
    pub ceiling_dbtp: f64,
    /// The clips (`gain_per_clip`).
    pub items: Vec<NormalizedClip>,
    /// The master (`master_gain`).
    pub master: Option<NormalizedMaster>,
    /// Any gain was reduced.
    pub limited: bool,
}

impl Described for AudioNormalize {
    const SPEC: CommandSpec = CommandSpec {
        name: "audio.normalize",
        summary: "Set clip or master gain so the loudness meets a LUFS target without passing the true-peak ceiling",
        kind: EntryKind::Engine,
        undoable: true,
        view: false,
        scope: Scope::Any,
        mcp: McpExposure::Catalog,
        annotations: Annotations {
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type: "AudioNormalize",
    };
}

impl Registrable for AudioNormalize {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<AudioNormalize>().map(drop)
    }
}

/// The most gain the mixer applies to a clip or the master, in dB (`cutweave-audio` clamps
/// there): a larger stored value would read as loud as this one, so it is never written.
pub const MIXER_MAX_GAIN_DB: f64 = 24.0;

/// The loudest clip gain `audio.normalize` writes: the mixer's limit, which is well past the
/// +12 dB that `audio.set_volume` and `audio.set_gain` accept for manual changes (the property
/// itself stores up to +48).
#[must_use]
pub fn clip_gain_max() -> f64 {
    PropId::AudioGain.spec().stored.max.min(MIXER_MAX_GAIN_DB)
}

/// A gain that meets a target, and whether it had to be held back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainPlan {
    /// The gain to set, in dB.
    pub gain_db: f64,
    /// It is less than what the target asks for.
    pub limited: bool,
}

/// The gain that takes a signal of integrated loudness `measured` (LUFS) and true peak
/// `true_peak` (dBTP, `None` when silent) to `target`, held to what keeps the peak under
/// `ceiling` and to `[min, max]`. Rounded to 0.01 dB, so the result is within 0.005 LU of the
/// target.
#[must_use]
pub fn plan_gain(
    measured: f64,
    true_peak: Option<f64>,
    target: f64,
    ceiling: f64,
    (min, max): (f64, f64),
) -> GainPlan {
    let wanted = target - measured;
    let room = true_peak.map_or(f64::INFINITY, |tp| ceiling - tp);
    let held = wanted.min(room).clamp(min, max);
    let gain_db = (held * 100.0).round() / 100.0;
    GainPlan {
        gain_db,
        // Rounding is not a limit: only a gain more than a rounding step short is.
        limited: gain_db < wanted - 0.006,
    }
}

fn resolve(cmd: &AudioNormalize) -> Result<(NormalizeMode, f64, f64), CmdError> {
    let items = requested_items(cmd.item, cmd.items.as_deref())?;
    let mode = match (cmd.mode, &items) {
        (Some(NormalizeMode::GainPerClip), None) => {
            return Err(CmdError::invalid(
                "/items",
                "gain_per_clip needs item or items; use master_gain for the whole mix",
            ));
        }
        (Some(NormalizeMode::MasterGain), Some(_)) => {
            return Err(CmdError::invalid(
                "/mode",
                "master_gain normalizes the whole mix: leave out item and items",
            ));
        }
        (Some(mode), _) => mode,
        (None, Some(_)) => NormalizeMode::GainPerClip,
        (None, None) => NormalizeMode::MasterGain,
    };
    let target = resolve_target(cmd.target, cmd.preset)?;
    let ceiling = cmd.ceiling.unwrap_or(DEFAULT_CEILING_DBTP);
    if !(-24.0..=0.0).contains(&ceiling) {
        return Err(CmdError::invalid(
            "/ceiling",
            "the true-peak ceiling must be between -24 and 0 dBTP",
        ));
    }
    Ok((mode, target, ceiling))
}

impl EngineCommand for AudioNormalize {
    type Context = LoudnessCtx;
    type Output = AudioNormalizeOutput;

    fn run(&self, ctx: &mut LoudnessCtx) -> Result<AudioNormalizeOutput, CmdError> {
        let (mode, target, ceiling) = resolve(self)?;
        match mode {
            NormalizeMode::GainPerClip => self.per_clip(ctx, target, ceiling),
            NormalizeMode::MasterGain => self.master(ctx, target, ceiling),
        }
    }
}

impl AudioNormalize {
    fn per_clip(
        &self,
        ctx: &LoudnessCtx,
        target: f64,
        ceiling: f64,
    ) -> Result<AudioNormalizeOutput, CmdError> {
        let doc = &ctx.snapshot.doc;
        let asked = requested_items(self.item, self.items.as_deref())?.unwrap_or_default();
        let mut subjects = Vec::new();
        let mut ids: Vec<ItemId> = Vec::new();
        for id in &asked {
            let (sequence, _, clip) = audible_clip(doc, "/items", *id)?;
            // A picture clip and its sound both named: measure the sound once.
            if !ids.contains(&clip.id) {
                ids.push(clip.id);
                subjects.push(Subject::Clip {
                    sequence,
                    item: clip.id,
                });
            }
        }
        let media = (ids.len() == 1)
            .then(|| audible_clip(doc, "/items", ids[0]).map(|(_, _, c)| c.media))
            .and_then(Result::ok);
        let readings = measure(ctx, &subjects, media)?;
        let mut items = Vec::with_capacity(ids.len());
        let mut steps = Vec::new();
        for (id, reading) in ids.iter().zip(&readings) {
            let levels = reading.levels;
            let Some(measured) = levels.integrated_lufs else {
                items.push(NormalizedClip {
                    item: *id,
                    measured_lufs: None,
                    true_peak_dbtp: levels.true_peak_dbtp,
                    gain_db: None,
                    resulting_lufs: None,
                    limited: false,
                    skipped: Some("silent".to_owned()),
                });
                continue;
            };
            let plan = plan_gain(
                measured,
                levels.true_peak_dbtp,
                target,
                ceiling,
                (MIN_VOLUME_DB, clip_gain_max()),
            );
            // `audio.set_gain` stops at +12 dB, which is not enough to bring a quiet recording
            // to −14 LUFS (−31 LUFS needs +17), so the gain is set as the property itself allows:
            // volume keys are cleared first, then one flat value is written.
            if audible_clip(doc, "/items", *id)?.2.audio.gain.is_animated() {
                steps.push((
                    "keyframe.clear".to_owned(),
                    json!({"item": id, "prop": "audio_gain"}),
                ));
            }
            steps.push((
                "item.set_props".to_owned(),
                json!({"item": id, "props": {"audio_gain": plan.gain_db}}),
            ));
            items.push(NormalizedClip {
                item: *id,
                measured_lufs: Some(measured),
                true_peak_dbtp: levels.true_peak_dbtp,
                gain_db: Some(plan.gain_db),
                resulting_lufs: Some(measured + plan.gain_db),
                limited: plan.limited,
                skipped: None,
            });
        }
        write(ctx, "Normalize audio", steps)?;
        let limited = items.iter().any(|i| i.limited);
        Ok(AudioNormalizeOutput {
            mode: NormalizeMode::GainPerClip,
            target_lufs: target,
            ceiling_dbtp: ceiling,
            items,
            master: None,
            limited,
        })
    }

    fn master(
        &self,
        ctx: &LoudnessCtx,
        target: f64,
        ceiling: f64,
    ) -> Result<AudioNormalizeOutput, CmdError> {
        let request = GetLevels {
            sequence: self.sequence,
            start: self.start,
            end: self.end,
            limiter: Some(false),
        }
        .request(&ctx.snapshot.doc)?;
        let reading = measure(ctx, &[Subject::Mix(request)], None)?.remove(0);
        let levels = reading.levels;
        let master = if let Some(measured) = levels.integrated_lufs {
            let plan = plan_gain(
                measured,
                levels.true_peak_dbtp,
                target,
                ceiling,
                (MIN_MASTER_GAIN_DB, MAX_MASTER_GAIN_DB),
            );
            write(
                ctx,
                "Normalize audio",
                vec![(
                    "audio.set_master".to_owned(),
                    json!({"sequence": request.sequence, "gain": plan.gain_db}),
                )],
            )?;
            NormalizedMaster {
                sequence: request.sequence,
                measured_lufs: Some(measured),
                true_peak_dbtp: levels.true_peak_dbtp,
                gain_db: Some(plan.gain_db),
                resulting_lufs: Some(measured + plan.gain_db),
                limited: plan.limited,
                skipped: None,
            }
        } else {
            NormalizedMaster {
                sequence: request.sequence,
                measured_lufs: None,
                true_peak_dbtp: levels.true_peak_dbtp,
                gain_db: None,
                resulting_lufs: None,
                limited: false,
                skipped: Some("silent".to_owned()),
            }
        };
        let limited = master.limited;
        Ok(AudioNormalizeOutput {
            mode: NormalizeMode::MasterGain,
            target_lufs: target,
            ceiling_dbtp: ceiling,
            items: Vec::new(),
            master: Some(master),
            limited,
        })
    }
}

/// Writes `steps` as one undo step (nothing to write is not an error: everything was silent).
fn write(
    ctx: &LoudnessCtx,
    label: &str,
    steps: Vec<(String, serde_json::Value)>,
) -> Result<(), CmdError> {
    if steps.is_empty() {
        return Ok(());
    }
    let edits = ctx.edits.as_ref().ok_or_else(|| {
        CmdError::unsupported("normalizing needs the document session, which this engine lacks")
    })?;
    edits.batch(label, steps).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A range that stops at +12 dB, to see the gain held to it.
    const CLIP: (f64, f64) = (MIN_VOLUME_DB, 12.0);

    #[test]
    fn the_gain_is_the_distance_to_the_target() {
        let plan = plan_gain(-30.0, Some(-26.0), -14.0, -1.0, CLIP);
        assert_eq!(
            plan,
            GainPlan {
                gain_db: 12.0,
                limited: true
            },
            "+16 dB is more than this range takes, so it stops at +12"
        );
        let plan = plan_gain(-24.0, Some(-20.0), -14.0, -1.0, CLIP);
        assert_eq!(
            plan,
            GainPlan {
                gain_db: 10.0,
                limited: false
            }
        );
        // Loud material comes down.
        let plan = plan_gain(-8.0, Some(-1.0), -14.0, -1.0, CLIP);
        assert_eq!(plan.gain_db, -6.0);
        assert!(!plan.limited);
    }

    #[test]
    fn the_true_peak_ceiling_wins_over_the_target() {
        let plan = plan_gain(-20.0, Some(-6.0), -14.0, -1.0, CLIP);
        assert_eq!(
            plan,
            GainPlan {
                gain_db: 5.0,
                limited: true
            },
            "the peak is 5 dB from the ceiling"
        );
    }

    #[test]
    fn a_gain_is_rounded_to_a_hundredth_without_counting_as_limited() {
        let plan = plan_gain(-23.456, Some(-30.0), -14.0, -1.0, CLIP);
        assert_eq!(plan.gain_db, 9.46);
        assert!(!plan.limited);
        // No peak (nothing measured to hold it back): only the property's range limits.
        let plan = plan_gain(
            -80.0,
            None,
            -14.0,
            -1.0,
            (MIN_MASTER_GAIN_DB, MAX_MASTER_GAIN_DB),
        );
        assert_eq!(
            plan,
            GainPlan {
                gain_db: 24.0,
                limited: true
            }
        );
    }

    #[test]
    fn targets_come_from_a_number_a_preset_or_the_default() {
        assert_eq!(resolve_target(None, None).unwrap(), -14.0);
        assert_eq!(resolve_target(Some(-18.5), None).unwrap(), -18.5);
        for (preset, lufs) in [
            (LoudnessPreset::Social, -14.0),
            (LoudnessPreset::Podcast, -16.0),
            (LoudnessPreset::Broadcast, -23.0),
            (LoudnessPreset::StreamingMusic, -14.0),
        ] {
            assert_eq!(resolve_target(None, Some(preset)).unwrap(), lufs);
        }
        assert!(resolve_target(Some(-16.0), Some(LoudnessPreset::Podcast)).is_err());
        assert!(resolve_target(Some(3.0), None).is_err());
        assert!(resolve_target(Some(-90.0), None).is_err());
    }

    fn cmd(v: serde_json::Value) -> AudioNormalize {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_mode_follows_the_items_and_conflicts_are_refused() {
        let item = "itm_00000000000000000000000000000001";
        assert_eq!(
            resolve(&cmd(json!({"item": item}))).unwrap().0,
            NormalizeMode::GainPerClip
        );
        assert_eq!(
            resolve(&cmd(json!({}))).unwrap(),
            (NormalizeMode::MasterGain, -14.0, -1.0)
        );
        assert!(resolve(&cmd(json!({"mode": "gain_per_clip"}))).is_err());
        assert!(resolve(&cmd(json!({"mode": "master_gain", "item": item}))).is_err());
        assert!(resolve(&cmd(json!({"ceiling": 1.0}))).is_err());
        assert!(resolve(&cmd(json!({"items": []}))).is_err());
    }
}
