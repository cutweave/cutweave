Meter shows a stereo signal's level as it plays: two bars in dark wells, green through yellow to red, with a peak-hold line, a clip light and the peak written under it.

**When to use**
- Mixer strips (each track and the master), next to the fader. The voiceover record meter uses the same zones.
- Not for progress (use ProgressBar or JobProgress) and not for a value someone sets.

**Anatomy**
- `.cw-meter__bars`: two `.cw-meter__well`s, `space-2` wide and one `border-thin` apart, in `meter-well` with a `border-default` edge and `radius-xs`. The wells show in silence too, so a quiet meter reads as at rest, not missing.
- In each well:
  - `.cw-meter__led`, the clip light at the top: `surface-3`, and `meter-over` once the channel reached 0 dBFS.
  - `.cw-meter__bar`: the level, as a gradient clipped from the top (`--cut`). `meter-safe` below -18 dBFS, `meter-hot` from -18 to -6, and `meter-over` above -6.
  - `.cw-meter__hold`: a `border-thick` line in `meter-peak` at the highest recent level (`--hold`). It holds for a moment, then falls.
- `.cw-scale--meter` to the right: 0 at the top of the bars down to -54, then the unit "dB". Its marks follow the meter's own law, -60 to 0 dBFS linear, which is not the fader's.
- `.cw-meter__foot`: the peak (`numeric`, `text-secondary`, -∞ in silence), or the Clip button (`danger` fill, `on-danger`, the word "Clip").

**The consumer provides**
A `pick` that reads the left and right peaks out of a `playback.meters` frame (a track's bus, or the master), and a `label` ("A1 meter").

**States**
- At rest: empty wells, no hold line, "-∞".
- Playing: bars rise at once and fall at most the whole scale in about 1.5 s; the hold line keeps the recent peak.
- Clipped: the clip light of that channel and a Clip button, both until the button is pressed.
- In a muted strip, the meter dims with the strip.

**Keyboard & accessibility**
- The bars are an `img` named "A1 meter". The Clip button is a real button that says the word.
- Colour never carries the level alone: the peak is written under the meter, and a clip says "Clip". This is the brand book's one place status-like colours run without a word beside each zone.
- Nothing moves while the project is still.

**Command mapping**
None: a meter reads `playback.meters` events. It draws on the animation frames of the window it is in, without a render, and asks for no frames while nothing plays.

**Do**
- Keep the meter beside its fader with its own scale.
- Use the `meter-*` tokens, which are the same in both themes because the well is dark in both.

**Don't**
- Don't use `success`, `warning` and `danger` for the zones (they are text colours, darker in the light theme), and never marigold.
- Don't put the meter's scale on the fader's law, or the fader's on the meter's.
