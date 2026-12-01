ChannelStrip is one column of the Mixer panel: a track's role, ducking, pan, mute, solo and record arm above a tall fader and meter, with the track's name at the bottom; the master strip has the same anatomy with the limiter and loudness on top.

**When to use**
- The Mixer panel (View > Panels > Mixer): one strip per audio track of the shown sequence, in timeline order, then the master.
- Not for a clip's own level (that is the clip's volume line, AudioOverlay) and not for the inspector (use InspectorSection rows).

**Anatomy**
- **The panel** `.cw-mixer`: a grid of columns `calc(space-12 × 2 + space-6)` wide, packed left; the master sits right after the last strip and stays in view at the right edge when the strips scroll. Its three rows (top, body, name) run through every strip (`subgrid`), so every fader starts at the same height. `surface-1`.
- **A strip** `.cw-strip`: `space-2` / `space-1-5` padding, a `border-subtle` rule on its right, and the audio family's colour (`clip-audio`, `clip-strip` tall) across its top.
- **The top** `.cw-strip__top`, top to bottom, `space-1-5` apart:
  - `.cw-strip__slot` (caption, `text-muted`): the audio icon in `clip-audio` and the slot (`A1`) when the name is not the slot.
  - The role: a `Select` (`--sm`, `--fill`): No role, Voice, Music, Effects.
  - `.cw-duck`: the Duck toggle, the live gain reduction (`numeric`) and the settings button (`sliders-horizontal`), which folds `.cw-duck__panel` open over the fader: Ducked by (Checkboxes), Amount, Attack and Release fields with their units inside.
  - `.cw-strip__pan`: the pan knob (Fader, rotary) with L and R marks and its value under it ("Centre", "30 L").
  - `.cw-strip__switches`: M, S and R toggles (`.cw-mixer__toggle`, `control-sm`).
- **The body** `.cw-strip__body`, a grid: the fader's scale | the fader | the meter | the meter's scale, and under them the level (`numeric`, `text-primary`) and the meter's peak or Clip button.
- **The name plate** `.cw-strip__plate` (label, `surface-2`, `border-default`, `radius-sm`), cut with an ellipsis.
- **The master** `.cw-strip--master`: `surface-2`, a `border-default` rule on its left, `text-muted` top strip. Its top holds the Limiter label and Switch, then `.cw-readout`: "Loudness (LUFS)" over Momentary, Short-term and Integrated, and Limiting (dB).

**The consumer provides**
The tracks come from the document; the panel needs nothing but the shown sequence. Each control reads its own track and dispatches its own command (below). Meters and readouts follow `playback.meters` on their own, without renders.

**States**
- Toggles: off (`surface-2`, `border-control`, `text-secondary`); on (`marigold-subtle` fill, `marigold` edge, `marigold-text`); R armed (`danger` fill with `on-danger`, like the record button, because the next take lands there); disabled (`text-disabled`): R while a take is recording.
- A muted strip, and a strip silenced because another is soloed, dims its body to `opacity-disabled`; the M or the other strip's S says why.
- A track with level keys: the fader shows and keys the level at the playhead.
- No audio tracks: the panel shows the EmptyState ("No audio tracks").

**Keyboard & accessibility**
- Each strip is a `group` named by its track; the master is "Master".
- Faders and the knob are `slider`s with the level or pan in words (`aria-valuetext` "-6.0 dB", "30 L"). Arrows step, Shift takes five steps, Home or a double-click puts it back, Esc during a drag rolls it back.
- M, S, R and Duck are toggle buttons with full names ("Mute A1", "Record voiceover on A1", "Duck A1 under the voice tracks") and tooltips. The limiter is a `switch` named "Master limiter".
- The scales and the readouts under the fader and meter are pictures of numbers the sliders already say; the meter is an `img` named "A1 meter", and its Clip button is a real button.

**Command mapping**
- Fader: `track.set_gain {track, db, at?}` (the master: `audio.set_master {gain}`), one undo step per drag or key.
- Knob: `track.set {track, pan}`. M and S: `track.set {muted}` / `{solo}`.
- Role: `track.set_role`. Duck: `audio.auto_duck` the first time, then `audio.set_ducking {enabled}`; the settings send `audio.set_ducking {sources | reduction_db | attack_ms | release_ms}`.
- Limiter: `audio.set_master {limiter}`.
- R is not an edit: it picks the track `audio.record_start {track}` records onto (an agent passes `track` itself).
- Right-click a fader for its context menu (`mixer.fader`).

**Do**
- Keep every strip the same width and anatomy, so the faders line up.
- Write levels in dB with one decimal and silence as -∞.
- Put the role and ducking in the top slot; nothing goes between the fader and the meter.

**Don't**
- Don't use the browser's `<select>` or checkboxes in a strip.
- Don't colour a strip by its role; the top strip is the audio family's colour.
- Don't animate anything in a strip but the meters.
