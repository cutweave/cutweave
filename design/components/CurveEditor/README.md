CurveEditor sets how one keyframe moves to the next: a kind switch (hold, linear, bezier, spring), a preset picker, a graph of progress over time with two bezier handles, and the spring's numbers.

**When to use**
- The keyframe easing dialog, opened by "Bezier…" in a keyframe's menu, "Easing…" in an Inspector row's menu, and Enter in the graph editor.
- The `curve` widget of a SchemaForm, through its `renderers.curve` slot.
- Not for many keys at once over time (GraphEditor) or a plain value (Slider, NumberScrubber).

**Anatomy**
`.cw-curve` (a column, `space-2` gaps) >
- `.cw-curve__bar`: an icon-only SegmentedControl ("Interpolation": `ease-hold`, `ease-linear`, `ease-bezier`, `ease-spring`), then the `caption` label "Preset" (`text-secondary`) and a native `select.cw-curve__select` (`body`, `control-sm`, `surface-2`, `border-control`, `radius-sm`) that reads "Custom" when the numbers match no preset.
- `.cw-curve__plot`: `.cw-curve__axis` captions ("Value" turned upright, "Time" under) around `svg.cw-curve__graph` (`surface-0`, `border-subtle`, `radius-sm`, a 240 × 200 box that scales to its width). Inside: the unit square from the key to the next key in `surface-2` (`.cw-curve__unit`), `border-subtle` grid lines at quarter times and at 0, ½ and 1, room above and below for overshoot, the curve in `marigold-fill` at `border-thick` (`.cw-curve__line`), and for a bezier two arms (`text-secondary`) to round knobs (`.cw-curve__knob`: `surface-1` with a `text-primary` ring) with a larger invisible hit circle.
- `.cw-curve__spring` (spring only): NumberScrubbers for Stiffness, Damping and Mass, and a Switch for Bounce.

**The consumer provides**
`value` (the engine's stored form: `{kind: "hold"}`, `{kind: "linear"}`, `{kind: "bezier", x1, y1, x2, y2}` or `{kind: "spring", stiffness, damping, mass, bounce}`), `onCommit` (once per gesture), optionally `onChange` (live while dragging), `presets` (the engine's easings with their names), `sample` (progress at evenly spaced times, from the engine's own math in the shared wasm module, so the curve shown is what renders), `kinds` (the kinds the property accepts: a flip takes only `hold`), `disabled` and `labels` for every visible string.

**States**
Bezier (graph with both handles); hold, linear or spring (graph without handles; spring adds its numbers); a preset or "Custom"; a kind the property does not accept (its segment disabled); handle hover (`surface-3` knob); handle focus-visible (the knob fills `marigold` with a `focus-ring` edge); dragging (the curve follows; Escape drops the drag and shows the committed value again); disabled (every control disabled, knobs ringed in `text-disabled`). A handle's time stays between the two keys; its value may overshoot to -0.75 or 1.75.

**Keyboard & accessibility**
The graph is a `group` named "Easing curve"; each handle is a `role="slider"` ("Start handle", "End handle") whose value text says both numbers ("time 0.42, value 0.00"). Arrow keys nudge the focused handle by 0.01 (Shift: 0.1) and commit each step. The kind switch, the preset select, the spring numbers and Bounce are ordinary controls with their own names; the kind icons have tooltips.

**Command mapping**
Every commit (a released handle, a nudge, a preset or a kind) is one `keyframe.set_interp {item, keys, interp}`, one undo step; a preset is sent by its name, custom numbers as numbers. The dialog follows the document, so an undo or an agent's edit shows at once.

**Do**
- Show the engine's curve, never an approximation drawn by the panel.
- Offer the presets first; numbers are for fine tuning.
- Disable the kinds a property cannot take rather than hiding them.

**Don't**
- Don't commit on every pointer move; one gesture is one undo step.
- Don't clip overshoot; the graph has room above and below.
- Don't use agent blue for the curve, even when an agent set it.
