// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.set_voice_effect` and `audio.list_voice_effects` (WP-2E.07): the voice effects of a
//! clip, stored in `audio.voice_effect` and rendered offline.
//!
//! The command only writes the setting; it does no DSP. Playback and export notice that a clip
//! has an effect and look for its render in the cache (`cutweave_audio::voicefx`): while it is
//! missing the original plays and a job makes it, and every export plays the same file. So the
//! command is an ordinary undoable edit, and setting the effect back restores the sound exactly.
//!
//! Parameters are keyframe-free: one setting for the whole clip. An echo is cut where the clip
//! ends, as a fade out would cut it, unless `tail` is on: then its repeats play on past the end,
//! up to 8 s and no further than the next clip of the track starts (the clip itself stays as long
//! as it was; the extension is the mixer's, not the timeline's).

use cutweave_commands::{CmdError, Command, Query, QueryCtx, Tx, command, query, wire};
use cutweave_model::{ItemId, VoiceEffect};

use super::{clip_of, keyframe};

/// The effects, by the name commands and jobs use.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEffectName {
    /// Remove the effect.
    None,
    /// Shift the pitch by up to 12 semitones either way, keeping the duration.
    Pitch,
    /// Seven semitones up: a small, fast voice.
    Chipmunk,
    /// Six semitones down: a large, slow voice.
    Deep,
    /// Ring modulation and a short comb: a metallic voice.
    Robot,
    /// Repeats that fade away.
    Echo,
    /// A narrow band with a little distortion: a voice on the line.
    Telephone,
}

/// The parameters of the effects. Each effect takes its own and refuses the others, so a typo is
/// an error rather than a setting that does nothing.
#[wire]
#[derive(Default)]
pub struct VoiceEffectParams {
    /// `pitch`: the shift in semitones, `-12..=12` (required).
    #[specta(type = Option<specta_typescript::Number>)]
    pub semitones: Option<f64>,
    /// `pitch`: keep the voice's character where it was (default true). Works best from a
    /// fundamental of about 200 Hz and up, and only partly for a deep voice.
    pub preserve_formants: Option<bool>,
    /// `robot`: the modulator in Hz, `50..=150` (default 100).
    #[specta(type = Option<specta_typescript::Number>)]
    pub carrier_hz: Option<f64>,
    /// `robot`: how much of the effect, `0..=1` (default 1).
    #[specta(type = Option<specta_typescript::Number>)]
    pub intensity: Option<f64>,
    /// `echo`: the time between repeats in ms, `50..=1000` (default 300).
    pub delay_ms: Option<u32>,
    /// `echo`: how much of each repeat feeds the next, `0..=0.95` (default 0.4).
    #[specta(type = Option<specta_typescript::Number>)]
    pub feedback: Option<f64>,
    /// `echo`: the level of the repeats against the voice, `0..=1` (default 0.5).
    #[specta(type = Option<specta_typescript::Number>)]
    pub mix: Option<f64>,
    /// `echo`: let the repeats play on past the end of the clip, up to 8 s and no further than
    /// the next clip on the track (default false). The clip itself is no longer; a fade out
    /// that ends in silence silences the tail too.
    pub tail: Option<bool>,
    /// `telephone`: line noise in dBFS, `-60..=-20` (default none).
    #[specta(type = Option<specta_typescript::Number>)]
    pub noise_db: Option<f64>,
}

/// Result of `audio.set_voice_effect`.
#[wire]
pub struct AudioSetVoiceEffectOutput {
    /// The clips whose effect changed (empty when they already had it).
    pub changed: Vec<ItemId>,
    /// The effect now on the clips; null for none.
    pub effect: Option<VoiceEffect>,
}

/// Sets a clip's voice effect: `{item, effect: "pitch", params: {semitones: 5}}`, `{item,
/// effect: "echo", params: {delay_ms: 250, feedback: 0.5, mix: 0.4}}` or `{item, effect:
/// "none"}`. Effects: `pitch` (±12 semitones, `preserve_formants`), `chipmunk` (+7 st), `deep`
/// (−6 st), `robot` (`carrier_hz` 50–150, `intensity`), `echo` (`delay_ms` 50–1000, `feedback`,
/// `mix`), `telephone` (a 300–3400 Hz band, optional `noise_db`). The same setting for the whole
/// clip, no keyframes. The effect is rendered once, offline, over the clip's source range: while
/// that is pending the original plays and the clip says it is being prepared; export plays the
/// same render as the preview. `audio.list_voice_effects` lists the parameters. `Locked` if the
/// track is locked.
#[command(
    name = "audio.set_voice_effect",
    summary = "Set a clip's voice effect (pitch, chipmunk, deep, robot, echo, telephone) or remove it",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct AudioSetVoiceEffect {
    /// The item (or `items`).
    pub item: Option<ItemId>,
    /// Items to give the same effect.
    pub items: Option<Vec<ItemId>>,
    /// The effect.
    pub effect: VoiceEffectName,
    /// Its parameters; absent ones take their defaults.
    pub params: Option<VoiceEffectParams>,
}

/// A number inside its range, or an `Invalid` naming the parameter.
fn within(name: &str, value: f64, lo: f64, hi: f64, unit: &str) -> Result<f64, CmdError> {
    if value.is_nan() || !(lo..=hi).contains(&value) {
        return Err(CmdError::invalid(
            format!("/params/{name}"),
            format!("{name} must be between {lo} and {hi}{unit}"),
        ));
    }
    Ok(value)
}

impl VoiceEffectParams {
    /// The names of the parameters that are set.
    fn given(&self) -> Vec<&'static str> {
        [
            ("semitones", self.semitones.is_some()),
            ("preserve_formants", self.preserve_formants.is_some()),
            ("carrier_hz", self.carrier_hz.is_some()),
            ("intensity", self.intensity.is_some()),
            ("delay_ms", self.delay_ms.is_some()),
            ("feedback", self.feedback.is_some()),
            ("mix", self.mix.is_some()),
            ("tail", self.tail.is_some()),
            ("noise_db", self.noise_db.is_some()),
        ]
        .into_iter()
        .filter_map(|(n, set)| set.then_some(n))
        .collect()
    }
}

impl AudioSetVoiceEffect {
    /// The effect the request asks for, with defaults filled in and ranges checked.
    fn resolve(&self) -> Result<Option<VoiceEffect>, CmdError> {
        let none = VoiceEffectParams::default();
        let p = self.params.as_ref().unwrap_or(&none);
        let (name, takes): (&str, &[&str]) = match self.effect {
            VoiceEffectName::None => ("none", &[]),
            VoiceEffectName::Pitch => ("pitch", &["semitones", "preserve_formants"]),
            VoiceEffectName::Chipmunk => ("chipmunk", &[]),
            VoiceEffectName::Deep => ("deep", &[]),
            VoiceEffectName::Robot => ("robot", &["carrier_hz", "intensity"]),
            VoiceEffectName::Echo => ("echo", &["delay_ms", "feedback", "mix", "tail"]),
            VoiceEffectName::Telephone => ("telephone", &["noise_db"]),
        };
        if let Some(extra) = p.given().into_iter().find(|g| !takes.contains(g)) {
            return Err(CmdError::invalid(
                format!("/params/{extra}"),
                if takes.is_empty() {
                    format!("{name} takes no parameters, so `{extra}` has no effect")
                } else {
                    format!("{name} takes {}, not `{extra}`", takes.join(", "))
                },
            ));
        }
        Ok(match self.effect {
            VoiceEffectName::None => None,
            VoiceEffectName::Chipmunk => Some(VoiceEffect::Chipmunk),
            VoiceEffectName::Deep => Some(VoiceEffect::Deep),
            VoiceEffectName::Pitch => {
                let semitones = p.semitones.ok_or_else(|| {
                    CmdError::invalid("/params/semitones", "pitch needs `semitones`, -12 to 12")
                })?;
                Some(VoiceEffect::Pitch {
                    semitones: within("semitones", semitones, -12.0, 12.0, " semitones")?,
                    preserve_formants: p.preserve_formants.unwrap_or(true),
                })
            }
            VoiceEffectName::Robot => Some(VoiceEffect::Robot {
                carrier_hz: within(
                    "carrier_hz",
                    p.carrier_hz.unwrap_or(100.0),
                    50.0,
                    150.0,
                    " Hz",
                )?,
                intensity: within("intensity", p.intensity.unwrap_or(1.0), 0.0, 1.0, "")?,
            }),
            VoiceEffectName::Echo => {
                let delay_ms = p.delay_ms.unwrap_or(300);
                if !(50..=1000).contains(&delay_ms) {
                    return Err(CmdError::invalid(
                        "/params/delay_ms",
                        "delay_ms must be between 50 and 1000",
                    ));
                }
                Some(VoiceEffect::Echo {
                    delay_ms,
                    feedback: within("feedback", p.feedback.unwrap_or(0.4), 0.0, 0.95, "")?,
                    mix: within("mix", p.mix.unwrap_or(0.5), 0.0, 1.0, "")?,
                    tail: p.tail.unwrap_or(false),
                })
            }
            VoiceEffectName::Telephone => Some(VoiceEffect::Telephone {
                noise_db: p
                    .noise_db
                    .map(|db| within("noise_db", db, -60.0, -20.0, " dBFS"))
                    .transpose()?,
            }),
        })
    }
}

impl Command for AudioSetVoiceEffect {
    type Output = AudioSetVoiceEffectOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        self.resolve()?;
        for target in keyframe::targets(ctx.doc(), self.item, self.items.as_deref())? {
            clip_of(ctx.doc(), target.id)?;
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<AudioSetVoiceEffectOutput, CmdError> {
        let effect = self.resolve()?;
        let mut changed = Vec::new();
        for target in keyframe::targets(tx.doc(), self.item, self.items.as_deref())? {
            clip_of(tx.doc(), target.id)?;
            let differs = tx.update_item(target.id, |item| {
                let clip = item
                    .as_clip_mut()
                    .ok_or_else(|| CmdError::unsupported("only clips have audio properties"))?;
                let differs = clip.audio.voice_effect != effect;
                clip.audio.voice_effect.clone_from(&effect);
                Ok(differs)
            })?;
            if differs {
                changed.push(target.id);
            }
        }
        Ok(AudioSetVoiceEffectOutput { changed, effect })
    }
}

// ----- audio.list_voice_effects ----------------------------------------------------------------

/// How the inspector draws a parameter: the `x-ui` hint of the schema-driven inspector.
#[wire]
pub struct VoiceParamUi {
    /// `slider`, `number` or `toggle`.
    pub widget: String,
    /// The unit shown after the value (`st`, `Hz`, `ms`, `dB`, `%`), if any.
    pub unit: Option<String>,
    /// The step of a slider.
    #[specta(type = Option<specta_typescript::Number>)]
    pub step: Option<f64>,
    /// How the stored value shows: `percent` for a 0 to 1 value drawn as 0 to 100.
    pub display: Option<String>,
}

/// One parameter of an effect.
#[wire]
pub struct VoiceParamInfo {
    /// The name in `params`.
    pub name: String,
    /// What the inspector calls it.
    pub label: String,
    /// `number`, `integer` or `boolean`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The smallest value (numbers).
    #[specta(type = Option<specta_typescript::Number>)]
    pub minimum: Option<f64>,
    /// The largest value (numbers).
    #[specta(type = Option<specta_typescript::Number>)]
    pub maximum: Option<f64>,
    /// The value when the parameter is left out; null when it is required or off.
    #[specta(type = Option<specta_typescript::Number>)]
    pub default: Option<f64>,
    /// The default of a toggle.
    pub default_on: Option<bool>,
    /// The parameter is required.
    pub required: bool,
    /// How the inspector draws it.
    #[serde(rename = "x-ui")]
    pub x_ui: VoiceParamUi,
}

/// One effect and its parameters.
#[wire]
pub struct VoiceEffectInfo {
    /// The name for `audio.set_voice_effect`.
    pub effect: VoiceEffectName,
    /// What the inspector calls it.
    pub label: String,
    /// What it does, in a sentence.
    pub summary: String,
    /// Its parameters (none for the presets).
    pub params: Vec<VoiceParamInfo>,
}

/// Result of `audio.list_voice_effects`.
#[wire]
pub struct ListVoiceEffectsOutput {
    /// The effects, in the order a menu shows them (`none` first).
    pub effects: Vec<VoiceEffectInfo>,
}

fn number(
    name: &str,
    label: &str,
    range: (f64, f64),
    default: Option<f64>,
    ui: (&str, Option<&str>, f64, Option<&str>),
) -> VoiceParamInfo {
    VoiceParamInfo {
        name: name.to_owned(),
        label: label.to_owned(),
        kind: "number".to_owned(),
        minimum: Some(range.0),
        maximum: Some(range.1),
        default,
        default_on: None,
        required: default.is_none(),
        x_ui: VoiceParamUi {
            widget: ui.0.to_owned(),
            unit: ui.1.map(str::to_owned),
            step: Some(ui.2),
            display: ui.3.map(str::to_owned),
        },
    }
}

fn effect(
    effect: VoiceEffectName,
    label: &str,
    summary: &str,
    params: Vec<VoiceParamInfo>,
) -> VoiceEffectInfo {
    VoiceEffectInfo {
        effect,
        label: label.to_owned(),
        summary: summary.to_owned(),
        params,
    }
}

/// Lists the voice effects `audio.set_voice_effect` offers, each with its parameters: type,
/// range, default and how the inspector draws it (`x-ui`).
#[query(
    name = "audio.list_voice_effects",
    summary = "List the voice effects and their parameters (ranges, defaults, inspector hints)",
    mcp = "catalog"
)]
pub struct AudioListVoiceEffects {}

impl Query for AudioListVoiceEffects {
    type Output = ListVoiceEffectsOutput;

    #[allow(clippy::too_many_lines)]
    fn run(&self, _ctx: &QueryCtx<'_>) -> Result<ListVoiceEffectsOutput, CmdError> {
        use VoiceEffectName as N;
        let mut formants = number(
            "preserve_formants",
            "Keep the voice's character",
            (0.0, 1.0),
            None,
            ("toggle", None, 1.0, None),
        );
        "boolean".clone_into(&mut formants.kind);
        formants.minimum = None;
        formants.maximum = None;
        formants.default_on = Some(true);
        formants.required = false;
        let mut delay = number(
            "delay_ms",
            "Delay",
            (50.0, 1000.0),
            Some(300.0),
            ("slider", Some("ms"), 10.0, None),
        );
        "integer".clone_into(&mut delay.kind);
        let mut tail = number(
            "tail",
            "Let it ring on",
            (0.0, 1.0),
            None,
            ("toggle", None, 1.0, None),
        );
        "boolean".clone_into(&mut tail.kind);
        tail.minimum = None;
        tail.maximum = None;
        tail.default_on = Some(false);
        tail.required = false;
        Ok(ListVoiceEffectsOutput {
            effects: vec![
                effect(N::None, "None", "The voice as recorded.", Vec::new()),
                effect(
                    N::Pitch,
                    "Pitch",
                    "Raises or lowers the voice without changing its length.",
                    vec![
                        number(
                            "semitones",
                            "Shift",
                            (-12.0, 12.0),
                            None,
                            ("slider", Some("st"), 0.5, None),
                        ),
                        formants,
                    ],
                ),
                effect(
                    N::Chipmunk,
                    "Chipmunk",
                    "Seven semitones up: a small, fast voice.",
                    Vec::new(),
                ),
                effect(
                    N::Deep,
                    "Deep",
                    "Six semitones down: a large, slow voice.",
                    Vec::new(),
                ),
                effect(
                    N::Robot,
                    "Robot",
                    "A metallic voice from ring modulation and a short comb.",
                    vec![
                        number(
                            "carrier_hz",
                            "Pitch of the buzz",
                            (50.0, 150.0),
                            Some(100.0),
                            ("slider", Some("Hz"), 1.0, None),
                        ),
                        number(
                            "intensity",
                            "Amount",
                            (0.0, 1.0),
                            Some(1.0),
                            ("slider", Some("%"), 0.01, Some("percent")),
                        ),
                    ],
                ),
                effect(
                    N::Echo,
                    "Echo",
                    "Repeats that fade away, cut where the clip ends unless they are let ring on.",
                    vec![
                        delay,
                        number(
                            "feedback",
                            "Repeats",
                            (0.0, 0.95),
                            Some(0.4),
                            ("slider", Some("%"), 0.01, Some("percent")),
                        ),
                        number(
                            "mix",
                            "Level",
                            (0.0, 1.0),
                            Some(0.5),
                            ("slider", Some("%"), 0.01, Some("percent")),
                        ),
                        tail,
                    ],
                ),
                effect(
                    N::Telephone,
                    "Telephone",
                    "A narrow band, 300 to 3400 Hz, with a little distortion and optional line noise.",
                    vec![{
                        let mut noise = number(
                            "noise_db",
                            "Line noise",
                            (-60.0, -20.0),
                            None,
                            ("slider", Some("dB"), 1.0, None),
                        );
                        noise.required = false;
                        noise
                    }],
                ),
            ],
        })
    }
}
