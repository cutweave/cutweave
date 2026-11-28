// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.set_master` (WP-2E.02b, ADR-0034): a sequence's master bus, stored in `Sequence.mix`
//! and exported. The monitoring volume (`view.set{master_gain}`) is a different level: it comes
//! after the limiter, only changes what playback sounds like and is never saved or exported.
//!
//! [`update_mix`] is the one writer of `Sequence.mix`: it stores `None` while the settings are
//! the defaults, so a sequence set back to them saves as it was before. WP-2E.03
//! (`audio.normalize{mode: master_gain}`) writes the master gain through it.

use cutweave_commands::{CmdError, Command, QueryCtx, Tx, command, wire};
use cutweave_model::{
    EntityKind, MAX_LIMITER_CEILING_DBTP, MAX_MASTER_GAIN_DB, MIN_LIMITER_CEILING_DBTP,
    MIN_MASTER_GAIN_DB, MixSettings, Project, Sequence, SequenceId,
};

/// A change of the master limiter: absent fields keep their value.
#[wire]
pub struct LimiterChange {
    /// Switch the limiter on or off. Off, the mix passes unchanged (its timing does not move).
    pub enabled: Option<bool>,
    /// The true-peak ceiling in dBTP, `-24..=0` (default −1).
    pub ceiling: Option<f64>,
}

/// The master limiter in a result.
#[wire]
#[derive(Copy)]
pub struct MasterLimiter {
    /// On.
    pub enabled: bool,
    /// The true-peak ceiling in dBTP.
    #[specta(type = specta_typescript::Number)]
    pub ceiling: f64,
}

/// Result of `audio.set_master`: the sequence's master bus now.
#[wire]
pub struct AudioSetMasterOutput {
    /// The sequence.
    pub sequence: SequenceId,
    /// The master gain before the limiter, in dB.
    #[specta(type = specta_typescript::Number)]
    pub gain: f64,
    /// The master limiter.
    pub limiter: MasterLimiter,
    /// Whether anything changed.
    pub changed: bool,
}

impl AudioSetMasterOutput {
    fn of(sequence: &Sequence, changed: bool) -> AudioSetMasterOutput {
        let mix = sequence.mix();
        AudioSetMasterOutput {
            sequence: sequence.id,
            gain: mix.master_gain_db,
            limiter: MasterLimiter {
                enabled: mix.limiter.enabled,
                ceiling: mix.limiter.ceiling_dbtp,
            },
            changed,
        }
    }
}

/// Sets a sequence's master bus, saved with the project and exported: `gain`, the level of the
/// summed tracks before the limiter in dB (`-144..=24`), and `limiter`, the true-peak limiter
/// (`enabled`, on by default; `ceiling` in dBTP, `-24..=0`, default −1). Absent fields keep
/// their value. An export's `advanced.audio.limiter` overrides `enabled` for that export. The
/// playback volume (`view.set{master_gain}`) is separate and never exported. `sequence` is
/// optional when the project has one. Example: `{gain: -3, limiter: {ceiling: -2}}`.
#[command(
    name = "audio.set_master",
    summary = "Set a sequence's master gain and limiter (saved and exported)",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct AudioSetMaster {
    /// Sequence; optional when the project has one.
    pub sequence: Option<SequenceId>,
    /// The master gain before the limiter, in dB (`-144..=24`, 0 = unchanged).
    pub gain: Option<f64>,
    /// The limiter: `enabled`, `ceiling` (dBTP).
    pub limiter: Option<LimiterChange>,
}

/// The sequence named by `id`, or the project's only sequence.
pub(crate) fn mix_sequence(doc: &Project, id: Option<SequenceId>) -> Result<&Sequence, CmdError> {
    if let Some(id) = id {
        return doc
            .sequences
            .get(&id)
            .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, id));
    }
    let mut all = doc.sequences.values();
    match (all.next(), all.next()) {
        (Some(s), None) => Ok(s),
        (None, _) => Err(CmdError::invalid(
            "/sequence",
            "the project has no sequence",
        )),
        (Some(_), Some(_)) => Err(CmdError::invalid(
            "/sequence",
            format!(
                "the project has {} sequences; name the one to change",
                doc.sequences.len()
            ),
        )),
    }
}

/// Changes `sequence`'s master settings through `tx` with `f` (which starts from the settings
/// in effect) and returns whether they changed. Defaults are stored as no `mix`, and an invalid
/// result is `Invalid` at `pointer` plus the field. The hook for every command that writes the
/// master (`audio.set_master`, WP-2E.03's `audio.normalize{mode: master_gain}`).
pub fn update_mix(
    tx: &mut Tx<'_>,
    sequence: SequenceId,
    pointer: &str,
    f: impl FnOnce(&mut MixSettings),
) -> Result<bool, CmdError> {
    tx.update_sequence(sequence, |s| {
        let mut mix = s.mix().into_owned();
        f(&mut mix);
        if let Some((field, reason)) = mix.problem() {
            return Err(CmdError::invalid(format!("{pointer}{field}"), reason));
        }
        let next = (!mix.is_default()).then_some(mix);
        let changed = next != s.mix;
        s.mix = next;
        Ok(changed)
    })
}

impl AudioSetMaster {
    fn check(&self) -> Result<(), CmdError> {
        let limiter = self.limiter.as_ref();
        if self.gain.is_none() && limiter.is_none() {
            return Err(CmdError::invalid("", "give at least one of gain, limiter"));
        }
        if let Some(g) = self.gain
            && !(MIN_MASTER_GAIN_DB..=MAX_MASTER_GAIN_DB).contains(&g)
        {
            return Err(CmdError::invalid(
                "/gain",
                format!(
                    "the master gain must be between {MIN_MASTER_GAIN_DB} and {MAX_MASTER_GAIN_DB} dB"
                ),
            ));
        }
        if let Some(l) = limiter {
            if l.enabled.is_none() && l.ceiling.is_none() {
                return Err(CmdError::invalid(
                    "/limiter",
                    "give at least one of enabled, ceiling",
                ));
            }
            if let Some(c) = l.ceiling
                && !(MIN_LIMITER_CEILING_DBTP..=MAX_LIMITER_CEILING_DBTP).contains(&c)
            {
                return Err(CmdError::invalid(
                    "/limiter/ceiling",
                    format!(
                        "the limiter ceiling must be between {MIN_LIMITER_CEILING_DBTP} and {MAX_LIMITER_CEILING_DBTP} dBTP"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn change(&self, mix: &mut MixSettings) {
        if let Some(g) = self.gain {
            mix.master_gain_db = g;
        }
        if let Some(l) = &self.limiter {
            if let Some(e) = l.enabled {
                mix.limiter.enabled = e;
            }
            if let Some(c) = l.ceiling {
                mix.limiter.ceiling_dbtp = c;
            }
        }
    }
}

impl Command for AudioSetMaster {
    type Output = AudioSetMasterOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        self.check()?;
        mix_sequence(ctx.doc(), self.sequence).map(drop)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<AudioSetMasterOutput, CmdError> {
        self.check()?;
        let id = mix_sequence(tx.doc(), self.sequence)?.id;
        let changed = update_mix(tx, id, "", |mix| self.change(mix))?;
        Ok(AudioSetMasterOutput::of(tx.sequence(id)?, changed))
    }
}
