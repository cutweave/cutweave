Fader sets a level or a pan by dragging: a tall track with a desk-style cap for gain, or a rotary knob for pan, each with the keys of a slider.

**When to use**
- A mixer strip's level (vertical, next to its dB scale) and pan (rotary), and the master's level.
- Not for ordinary settings with a numeric value (use Slider or NumberScrubber): a fader works in a level law, not a linear range.

**Anatomy**
- `.cw-fader` with `data-orientation`:
  - `vertical`: `hit-min` wide. `.cw-fader__rail` is a `space-1` groove in `meter-well` with a `border-default` edge. `.cw-fader__thumb` is the cap: `space-4` × `space-6`, `radius-xs`, `border-control`, a `surface-3` to `text-muted` face, `shadow-popover`, and a `border-thick` line in `text-primary` across its middle at the level. The cap's centre sits at `--at` (0 to 100%).
  - `rotary` (the pan knob): `space-8 + space-1` square. A `surface-3` body with a `border-control` edge, a `text-primary` hand, and an arc in `text-secondary` from the top to where the hand points, so off-centre reads at a glance. It turns 135° each side. Its L and R marks (caption, `text-muted`) sit under its two ends.
  - `horizontal`: a plain track with a round-cornered thumb (kept for narrow uses).
- The fader's dB scale (`.cw-scale--fader`) sits to its left: +12, +6, 0 (in `text-secondary`, unity), -6, -12, -20, -30, -40 and -∞ at the bottom stop. The marks are placed by the fader's own law, so each one is where the cap puts that level; a short strip keeps every other one.

**The consumer provides**
- `label` ("A1 level", "A1 pan") and `valueText` in words ("-6.0 dB", "30 L").
- `position` (0 to 1).
- `begin` (a drag starts: returns where it reports and how it ends), `step` (a key) and `reset` (double-click and Home).
- Optionally `marks` for the knob, `menuRef` for a context menu, `disabled` and `keyStep`.

**States**
- At rest; dragging (it shows where the pointer is before the document answers); focus-visible (`focus-ring`).
- Disabled: no drag, no keys, `aria-disabled`.
- The level law (taper.ts): fine near unity, 0 dB at three quarters of the travel, +12 at the top. The bottom stop is silence, as on any desk.

**Keyboard & accessibility**
- `role="slider"` with `aria-valuetext`; `aria-orientation` on the straight forms.
- Arrows step one hundredth (Shift: five), Home and a double-click reset, Esc during a drag rolls it back.
- The knob turns clockwise when dragged up or right, and it has a detent at the centre.
- The pointer is captured on the control, so a drag follows it out of a detached panel's window.

**Command mapping**
A drag is one undo step, and none if it ends where it began (`audioEdits.ts`): the mixer's gain is `track.set_gain` and the master's is `audio.set_master`. The knob's pan is `track.set {pan}`.

**Do**
- Pair a vertical fader with its scale and the level written under it.
- Name the subject in the label ("A1 level", not "Level").

**Don't**
- Don't colour the cap or the knob; level colours belong to the meter.
- Don't use a fader for a linear setting; use Slider.
