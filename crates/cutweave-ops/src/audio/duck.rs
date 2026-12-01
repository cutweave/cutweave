// SPDX-License-Identifier: GPL-3.0-or-later
//! Auto-ducking (WP-2E.06): `track.set_role`, `audio.set_ducking`, `audio.auto_duck` and the
//! engine query `audio.get_duck_curve`.
//!
//! A track's ducking is stored on the track (`Track.ducking`, absent while it has none) next to
//! its gain and pan, and `Track.role` says what a track is for. The mixer reads both through
//! `BusGraph::of_sequence`, so the preview and every export duck the same way; this module only
//! edits the document and asks the engine for the gain-reduction curve.
//!
//! `audio.auto_duck{track}` is the one-click form: the sources are every audio track whose role is
//! `voice` (the target excepted) and every number is a default, so running it again resets a
//! hand-tuned ducker; `audio.set_ducking` is the one that changes single numbers.

use std::sync::Arc;

use cutweave_commands::{
    Annotations, CmdError, Command, CommandSpec, Described, EngineCommand, EntryKind, McpExposure,
    QueryCtx, Registrable, Registry, RegistryError, Scope, Tx, command, wire,
};
use cutweave_model::{
    Ducking, EntityKind, Project, Sequence, SequenceId, Time, TimeInput, TrackId, TrackKind,
    TrackRole,
};

use super::levels::LevelsCtx;
use crate::util::resolve_time;

// ----- track.set_role ---------------------------------------------------------------------------

/// Result of `track.set_role`.
#[wire]
pub struct TrackSetRoleOutput {
    /// The track.
    pub track: TrackId,
    /// Its role now.
    pub role: TrackRole,
    /// Whether the role changed.
    pub changed: bool,
}

/// Says what an audio track is for: `voice`, `music`, `sfx` or `none`. A `voice` track is a source
/// of `audio.auto_duck`. The role changes no sound by itself. Works on a locked track.
#[command(
    name = "track.set_role",
    summary = "Set an audio track's role (voice, music, sfx, none), which auto-ducking reads",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct TrackSetRole {
    /// The audio track.
    pub track: TrackId,
    /// Its role.
    pub role: TrackRole,
}

fn audio_track(ctx: &QueryCtx<'_>, pointer: &str, id: TrackId) -> Result<(), CmdError> {
    let (_, track) = ctx.track(id)?;
    check_audio(pointer, track.kind)
}

fn check_audio(pointer: &str, kind: TrackKind) -> Result<(), CmdError> {
    if kind == TrackKind::Audio {
        Ok(())
    } else {
        Err(CmdError::unsupported(format!(
            "{pointer}: only audio tracks have a role or are ducked"
        )))
    }
}

impl Command for TrackSetRole {
    type Output = TrackSetRoleOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        audio_track(ctx, "/track", self.track)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<TrackSetRoleOutput, CmdError> {
        self.validate(&tx.query_ctx())?;
        tx.update_track(self.track, |t| {
            let changed = t.role != self.role;
            t.role = self.role;
            Ok(TrackSetRoleOutput {
                track: t.id,
                role: t.role,
                changed,
            })
        })
    }
}

// ----- audio.set_ducking ------------------------------------------------------------------------

/// Result of `audio.set_ducking` and `audio.auto_duck`.
#[wire]
pub struct DuckingOutput {
    /// The ducked track.
    pub track: TrackId,
    /// Its ducking now (`null`: none).
    pub ducking: Option<Ducking>,
    /// Whether anything changed.
    pub changed: bool,
}

/// Ducks a track under other tracks (WP-2E.06): while the `sources` are louder than
/// `threshold_db` the track is pulled down by `reduction_db`, `attack_ms` to get there, `hold_ms`
/// kept after the sources fall quiet, then `release_ms` to come back; `lookahead_ms` starts it
/// early. Absent fields keep their value (a first call starts from the defaults: -35 dB, -12 dB,
/// 50 ms, 400 ms, 100 ms, 10 ms; enabled; no sources). `enabled: false` plays the track unducked
/// and keeps the settings; `clear: true` removes them. `audio.auto_duck` picks the sources by
/// role. Example: `{track, sources: [voice_track], reduction_db: -9}`.
#[command(
    name = "audio.set_ducking",
    summary = "Duck an audio track under other tracks (sources, threshold, reduction, attack, release)",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct AudioSetDucking {
    /// The track to pull down (the music).
    pub track: TrackId,
    /// Switch the ducking on or off.
    pub enabled: Option<bool>,
    /// The tracks whose level ducks it (the voices); not the track itself.
    pub sources: Option<Vec<TrackId>>,
    /// Level of the sources in dB RMS above which the track is ducked, `-80..=0`.
    pub threshold_db: Option<f64>,
    /// Gain reduction in dB, `-60..=0`.
    pub reduction_db: Option<f64>,
    /// Milliseconds to pull the whole reduction down, `0..=2000`.
    pub attack_ms: Option<f64>,
    /// Milliseconds to give the whole reduction back, `0..=5000`.
    pub release_ms: Option<f64>,
    /// Milliseconds the reduction stays after the sources fall quiet, `0..=2000`.
    pub hold_ms: Option<f64>,
    /// Milliseconds the reduction starts before the sources arrive, `0..=20`.
    pub lookahead_ms: Option<f64>,
    /// Remove the ducking (the other fields must be absent).
    pub clear: Option<bool>,
}

impl AudioSetDucking {
    fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.sources.is_none()
            && self.threshold_db.is_none()
            && self.reduction_db.is_none()
            && self.attack_ms.is_none()
            && self.release_ms.is_none()
            && self.hold_ms.is_none()
            && self.lookahead_ms.is_none()
            && self.clear.is_none()
    }

    fn check(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        audio_track(ctx, "/track", self.track)?;
        if self.is_empty() {
            return Err(CmdError::invalid(
                "",
                "give at least one of enabled, sources, threshold_db, reduction_db, attack_ms, \
                 release_ms, hold_ms, lookahead_ms, clear",
            ));
        }
        if self.clear == Some(true) && self.clear.is_some() && self.has_settings() {
            return Err(CmdError::invalid(
                "/clear",
                "clear removes the ducking: give no other field with it",
            ));
        }
        if let Some(sources) = &self.sources {
            let (sequence, _) = ctx.track(self.track)?;
            check_sources(sequence, self.track, sources)?;
        }
        // The numbers: build the result and let the model say what is wrong.
        let mut d = Ducking::default();
        self.change(&mut d);
        if let Some((field, reason)) = d.problem() {
            return Err(CmdError::invalid(field, reason));
        }
        Ok(())
    }

    fn has_settings(&self) -> bool {
        self.enabled.is_some()
            || self.sources.is_some()
            || self.threshold_db.is_some()
            || self.reduction_db.is_some()
            || self.attack_ms.is_some()
            || self.release_ms.is_some()
            || self.hold_ms.is_some()
            || self.lookahead_ms.is_some()
    }

    fn change(&self, d: &mut Ducking) {
        d.enabled = self.enabled.unwrap_or(d.enabled);
        if let Some(s) = &self.sources {
            d.sources.clone_from(s);
        }
        d.threshold_db = self.threshold_db.unwrap_or(d.threshold_db);
        d.reduction_db = self.reduction_db.unwrap_or(d.reduction_db);
        d.attack_ms = self.attack_ms.unwrap_or(d.attack_ms);
        d.release_ms = self.release_ms.unwrap_or(d.release_ms);
        d.hold_ms = self.hold_ms.unwrap_or(d.hold_ms);
        d.lookahead_ms = self.lookahead_ms.unwrap_or(d.lookahead_ms);
    }
}

/// `Invalid` unless every source is another audio track of `sequence`.
fn check_sources(
    sequence: &Sequence,
    target: TrackId,
    sources: &[TrackId],
) -> Result<(), CmdError> {
    for (i, s) in sources.iter().enumerate() {
        let pointer = format!("/sources/{i}");
        if *s == target {
            return Err(CmdError::invalid(pointer, "a track cannot duck itself"));
        }
        match sequence.tracks.get(s) {
            Some(t) if t.kind == TrackKind::Audio => {}
            Some(_) => {
                return Err(CmdError::invalid(
                    pointer,
                    "a source must be an audio track",
                ));
            }
            None => {
                return Err(CmdError::invalid(
                    pointer,
                    "a source must be a track of the same sequence",
                ));
            }
        }
    }
    Ok(())
}

impl Command for AudioSetDucking {
    type Output = DuckingOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        self.check(ctx)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<DuckingOutput, CmdError> {
        self.check(&tx.query_ctx())?;
        tx.update_track(self.track, |t| {
            let before = t.ducking.clone();
            if self.clear == Some(true) {
                t.ducking = None;
            } else {
                let mut d = t.ducking.take().unwrap_or_default();
                self.change(&mut d);
                t.ducking = Some(d);
            }
            Ok(DuckingOutput {
                track: t.id,
                changed: t.ducking != before,
                ducking: t.ducking.as_deref().cloned(),
            })
        })
    }
}

// ----- audio.auto_duck --------------------------------------------------------------------------

/// "Duck under voice": ducks `track` under every audio track whose role is `voice`, with the
/// default numbers (any earlier numbers are reset). `Invalid` when no other track has the role:
/// set it with `track.set_role`.
#[command(
    name = "audio.auto_duck",
    summary = "Duck a track under every voice-role track with the default settings",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct AudioAutoDuck {
    /// The track to pull down (the music).
    pub track: TrackId,
}

/// The audio tracks of `sequence` with the voice role, other than `target`, top to bottom.
fn voices(sequence: &Sequence, target: TrackId) -> Vec<TrackId> {
    sequence
        .tracks_in_order()
        .filter(|t| t.kind == TrackKind::Audio && t.role == TrackRole::Voice && t.id != target)
        .map(|t| t.id)
        .collect()
}

impl AudioAutoDuck {
    fn sources(&self, ctx: &QueryCtx<'_>) -> Result<Vec<TrackId>, CmdError> {
        audio_track(ctx, "/track", self.track)?;
        let (sequence, _) = ctx.track(self.track)?;
        let sources = voices(sequence, self.track);
        if sources.is_empty() {
            return Err(CmdError::invalid(
                "/track",
                "no other audio track has the voice role: set it with track.set_role",
            ));
        }
        Ok(sources)
    }
}

impl Command for AudioAutoDuck {
    type Output = DuckingOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        self.sources(ctx).map(drop)
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<DuckingOutput, CmdError> {
        let sources = self.sources(&tx.query_ctx())?;
        tx.update_track(self.track, |t| {
            let before = t.ducking.clone();
            t.ducking = Some(Box::new(Ducking {
                sources,
                ..Ducking::default()
            }));
            Ok(DuckingOutput {
                track: t.id,
                changed: t.ducking != before,
                ducking: t.ducking.as_deref().cloned(),
            })
        })
    }
}

// ----- audio.get_duck_curve ---------------------------------------------------------------------

/// A breakpoint of the gain-reduction curve.
#[wire]
#[derive(Copy)]
pub struct DuckBreakpoint {
    /// Sequence time (flicks).
    pub t: Time,
    /// The gain reduction in dB (0 or negative).
    #[specta(type = specta_typescript::Number)]
    pub gr_db: f64,
}

/// Result of `audio.get_duck_curve`.
#[wire]
pub struct GetDuckCurveOutput {
    /// The ducked track.
    pub track: TrackId,
    /// Range start (sequence time).
    pub from: Time,
    /// Range end, exclusive.
    pub to: Time,
    /// The breakpoints, first at `from`: the reduction at a time between two is the straight
    /// line between them in dB (within 0.05 dB of the gain the mixer applies). A track with no
    /// ducker, or one that is switched off, has a flat curve at 0 dB.
    pub points: Vec<DuckBreakpoint>,
}

/// The gain reduction `audio.auto_duck` or `audio.set_ducking` gives a track over a range, as
/// breakpoints in sequence time, for drawing the shading on the music track. The engine runs the
/// mixer's own ducker over the sources' audio, so it is the gain playback and export apply.
/// Read-only; it decodes the sources of the range, so a long range takes a while.
#[wire]
pub struct GetDuckCurve {
    /// The ducked track.
    pub track: TrackId,
    /// Start: flicks, "2.5s", "f:60" or a timecode (default 0).
    #[serde(default)]
    pub from: Option<TimeInput>,
    /// End, exclusive, at most the sequence end (default: the sequence end).
    #[serde(default)]
    pub to: Option<TimeInput>,
}

impl Described for GetDuckCurve {
    const SPEC: CommandSpec = CommandSpec {
        name: "audio.get_duck_curve",
        summary: "The gain reduction a track's ducking applies over a range, as breakpoints",
        kind: EntryKind::Engine,
        undoable: false,
        view: false,
        scope: Scope::Any,
        mcp: McpExposure::Catalog,
        annotations: Annotations {
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type: "GetDuckCurve",
    };
}

impl Registrable for GetDuckCurve {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<GetDuckCurve>().map(drop)
    }
}

/// A checked `audio.get_duck_curve` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DuckCurveRequest {
    /// The sequence of the track.
    pub sequence: SequenceId,
    /// The ducked track.
    pub track: TrackId,
    /// Range start.
    pub start: Time,
    /// Range end, exclusive.
    pub end: Time,
}

impl GetDuckCurve {
    /// Resolves the track and the range against `doc`.
    pub fn request(&self, doc: &Project) -> Result<DuckCurveRequest, CmdError> {
        let sequence = doc
            .sequences
            .values()
            .find(|s| s.tracks.contains_key(&self.track))
            .ok_or_else(|| CmdError::not_found(EntityKind::Track, self.track))?;
        let rate = sequence.format.frame_rate;
        let seq_end = Time::from(sequence.duration());
        let start = match &self.from {
            Some(t) => resolve_time("/from", *t, rate)?,
            None => Time::ZERO,
        };
        let end = match &self.to {
            Some(t) => resolve_time("/to", *t, rate)?,
            None => seq_end,
        };
        if start < Time::ZERO {
            return Err(CmdError::invalid("/from", "must not be negative"));
        }
        if end > seq_end {
            return Err(CmdError::invalid("/to", "is past the end of the sequence"));
        }
        if end <= start {
            return Err(CmdError::invalid(
                "/to",
                "the range is empty: `to` must be after `from`",
            ));
        }
        Ok(DuckCurveRequest {
            sequence: sequence.id,
            track: self.track,
            start,
            end,
        })
    }
}

impl EngineCommand for GetDuckCurve {
    type Context = LevelsCtx;
    type Output = GetDuckCurveOutput;

    fn run(&self, ctx: &mut LevelsCtx) -> Result<GetDuckCurveOutput, CmdError> {
        let doc = &ctx.snapshot.doc;
        let request = self.request(doc)?;
        let analyzer: &Arc<dyn super::levels::LevelsAnalyzer> =
            ctx.analyzer.as_ref().ok_or_else(|| {
                CmdError::unsupported(
                    "computing a duck curve needs the media subsystem (decoders), which this \
                     engine does not run",
                )
            })?;
        let points = analyzer.duck_curve(doc, &request)?;
        Ok(GetDuckCurveOutput {
            track: request.track,
            from: request.start,
            to: request.end,
            points,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use cutweave_model::{FrameRate, SampleRate, SequenceFormat, Track};

    use super::*;

    fn doc() -> (Project, [TrackId; 3]) {
        let mut project = Project::new("Duck");
        let id = SequenceId::from_u128(1);
        let format = SequenceFormat::new(1280, 720, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut seq = Sequence::new(id, "Main", format);
        let ids = [10u128, 11, 12].map(TrackId::from_u128);
        for (i, t) in ids.iter().enumerate() {
            seq.insert_track(i, Track::new(*t, TrackKind::Audio, format!("A{i}")));
        }
        project.sequences.insert(id, seq);
        (project, ids)
    }

    #[test]
    fn voices_are_the_other_tracks_with_the_role() {
        let (mut project, [a, b, c]) = doc();
        let seq = project
            .sequences
            .get_mut(&SequenceId::from_u128(1))
            .unwrap();
        seq.track_mut(&a).unwrap().role = TrackRole::Voice;
        seq.track_mut(&c).unwrap().role = TrackRole::Voice;
        assert_eq!(voices(seq, b), [a, c]);
        assert_eq!(voices(seq, a), [c], "never the target itself");
        seq.track_mut(&a).unwrap().role = TrackRole::None;
        seq.track_mut(&c).unwrap().role = TrackRole::None;
        assert_eq!(voices(seq, b), Vec::<TrackId>::new());
    }

    #[test]
    fn sources_are_other_audio_tracks_of_the_sequence() {
        let (project, [a, b, _]) = doc();
        let seq = project.sequences.values().next().unwrap();
        assert!(check_sources(seq, b, &[a]).is_ok());
        assert!(check_sources(seq, b, &[b]).is_err());
        assert!(check_sources(seq, b, &[TrackId::from_u128(99)]).is_err());
    }

    #[test]
    fn the_numbers_are_checked_by_the_model() {
        let mut d = Ducking::default();
        assert_eq!(d.problem(), None);
        d.reduction_db = -80.0;
        assert_eq!(d.problem().map(|p| p.0), Some("/reduction_db"));
        d.reduction_db = f64::NAN;
        assert!(d.problem().is_some());
    }
}
