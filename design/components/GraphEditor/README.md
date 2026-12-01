GraphEditor draws the animated properties of the selected clips as curves of value over time on one canvas, where keys are selected, dragged in time and value, and shaped with bezier handles.

**When to use**
- The Graph editor panel (WP-2C.07), beside its toolbar (interpolation, tangent handles, normalize, snapping, fit, zoom, Time and Value fields) and its list of curves.
- Shaping motion across several keys and properties at once, where one key's easing is not enough.
- Not for one key's easing (CurveEditor) or for placing keys at the playhead (the KeyframeToggle in the Inspector and the timeline's keyframe lanes).

**Anatomy**
`.cw-graph` (fills its room, `surface-0`) > `canvas.cw-graph__canvas`, drawn from tokens read once per theme change (so the draw loop holds no literal colour or size):
- **Rulers:** a time ruler `control-sm` tall along the top and a value ruler 64 px (`space-12` + `space-4`) wide on the left, both `surface-1`, with tick labels in `numeric` and `text-muted` (timecode on top; values, or percentages when normalized, on the left).
- **Grid:** `border-subtle` lines at each tick; the zero line in `border-default`.
- **Curves:** one stroke per property component at `border-thick`, coloured in order `graph-curve-1` to `graph-curve-8` (their own tokens, 3:1 on `surface-0` in both themes; the `label-*` colours are reserved for what a person chooses); the panel's curve list shows the same colour as a swatch beside each name. A locked curve dims to `opacity-disabled`.
- **Keys:** `space-2` diamonds, `surface-0` inside and the curve's colour outside; a selected key fills `marigold-fill` with an `on-marigold` edge. Too dense to tell apart, only selected keys are drawn.
- **Handles:** for selected keys with a bezier segment, `marigold-fill` arms to `space-1-5` dots (`surface-0` inside).
- **Playhead:** a 1 px `playhead` line across the ruler and the plot. **Box select:** `marigold-subtle` with a `marigold-fill` edge. **Snap guide:** a 1 px `overlay-guide` line while a dragged key snaps.

**The consumer provides**
`options` (time units per second and per frame, how to write a time and a value, and an optional snap function), the curves, the key selection, the playhead, the viewport (`null` fits the curves), `normalized`, `tangentMode` (free, aligned, mirrored) and `events` (select, edit, add, nudge, scrub, view and actions). A host that changes them often (the panel) leaves the props out and drives the view directly through `onView`, so new data redraws the canvas without rendering anything. Optionally `labels` for the canvas's name and keyboard help.

**States**
Empty (rulers only; the panel shows "No animated properties" with what to do instead); curves; keys selected (handles show); dragging keys (Shift keeps to one axis, Ctrl or Cmd skips snapping) or a handle (Alt breaks the tangent for that drag); box selecting; panning and zooming; normalized (each curve runs from its lowest key to its highest); locked curve (dimmed, cannot be edited); focus-visible (the `focus-ring` inside the canvas edge).

**Keyboard & accessibility**
The canvas is one focusable `role="application"` named "Graph editor", described by its keyboard help. Alt+Left and Alt+Right select the previous or next key; the arrows move selected keys a frame in time or a step in value (Shift: ten times), and with nothing selected they are left to the app (the playhead steps); Delete removes the selected keys; Enter opens the easing; F fits the curves (Shift+F the selected keys); + and − zoom; Escape cancels a drag, then clears the selection; Ctrl or Cmd with A, C and V select all, copy and paste. The pointer: click or Shift/Ctrl-click to select, drag to box-select, double-click on a curve to add a key, Alt-drag or middle-drag to pan, the wheel to pan (Shift: sideways) and Ctrl/Cmd or Alt with the wheel to zoom, a click or drag in the time ruler to move the playhead. The selection is announced in words through a polite live region. Right-click or the menu key on a key opens its menu.

**Command mapping**
Nothing here is new to the engine. Keys dragged in time -> `keyframe.move {item, keys, delta}`; in value -> `keyframe.set {item, prop, keys}`; a handle -> `keyframe.set_interp {item, keys, interp}` (aligned and mirrored tangents also write the segment on the key's other side). A drag sends these as steps of one gesture transaction, one undo step; arrow keys and the Time and Value fields send them once. Delete -> `keyframe.delete {item, keys}`, a double-click on a curve -> `keyframe.set` with a key at that time, copy and paste -> `keyframe.copy` / `keyframe.paste`. The time ruler moves the playhead with the transport's seek.

**Do**
- Feed the canvas through its view when data changes often; never re-render it per frame.
- Keep marigold for what is selected and for the handles you are shaping.
- Say the selection in words for screen readers ("Position X, keyframe 2 of 3, time 00:00:02:00, value 100"; "3 keyframes selected").

**Don't**
- Don't draw curves with marigold or agent blue; those mean "here" and "agent".
- Don't animate the view during playback beyond the playhead line.
- Don't let the arrows move keys when none are selected.
