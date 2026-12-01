AudioOverlay is the volume line, its points, the fade curves and the fade handles of a selected audio clip, plus the status chips of audio clips, laid over the timeline canvas as real elements a person can point at and a screen reader can name.

**When to use**
- A selected audio clip: its volume line (the "rubber band") with its points, and a fade handle at each top corner.
- An audio clip that was normalized in this editing session, or whose voice effect is still being prepared: a status chip at its bottom right.
- Not for a track's level (the mixer's fader) or for the keyframe lanes of other properties.

**Anatomy**
- `.cw-audio`: one layer over the canvas (`z-overlay`), clipped under the ruler (`control-md`) and right of the headers (`track-header`). It lets the pointer through everywhere except the line's hit strokes and the handles.
- `.cw-audio__clip`: sits on one clip's box and holds the rest.
- `.cw-audio__svg` draws, back to front:
  - `.cw-audio__fade`: each fade's gain curve over its length, 1px `text-secondary`.
  - `.cw-audio__zero`: the 0 dB line, 1px `border-default`, dashed `space-1`.
  - `.cw-audio__line`: the volume, 2px `text-primary`.
  - `.cw-audio__hit`: one transparent stroke per stretch of the line, `hit-min` wide.
- `.cw-audio__handle.cw-audio__key`: one per point.
- `.cw-audio__handle.cw-audio__fade-handle`: one at the inner end of each fade, on the top edge of the band under the header strip.
- A handle is a `hit-min` target around a `space-2` dot: `surface-0` fill and a 2px `text-primary` ring. Fade handles are square with `radius-xs`. Hover and drag fill the dot with `text-primary`.
- `.cw-audio__badge`: `space-1` in from the bottom right, holding a `StatusChip`:
  - "Normalized", `neutral` with the info icon.
  - "Limited", `warning` with the alert icon.
  - "Preparing voice effect", `neutral`.

The line's height follows the fader's law (`mixer/taper.ts`): 0 dB sits three quarters up the band under the header strip, +12 dB at the top, and -60 dB and silence at the bottom. A clip's line and a track's fader put 0 dB at the same height. Everything here is neutral ink; nothing is marigold, because nothing here says where you are.

**The consumer provides**
- The clip's box on the canvas (`itemRect`), redrawn when the timeline scrolls, zooms or its lanes move.
- The clip's volume: a flat gain, or keys on `audio_gain` with their interpolation.
- Its fades: length and curve (`linear`, `log`, `equal_power`, `s_curve`).
- Whether its track is locked, and the sequence's frame length.
- The session's normalize notes and the clips whose voice effect is pending (`audio.voice_effects` events).

**States**
- Not selected: no line and no handles. A badge still shows when the clip has one.
- Selected: the line, the zero line, the fade curves (only fades longer than zero) and all handles. A flat line has no points; dragging it creates two, one at each end, which is how a clip first gets a rubber band.
- Hover and drag: the handle's dot fills. A drag shows where the pointer is and sends one command per move inside one undo step. A drag that ends where it began commits nothing, and Esc rolls it back.
- Locked track: handles are `aria-disabled` at `opacity-disabled` with a not-allowed cursor, and nothing moves.
- Badges show only on a clip wider than `space-12` × 4.
  - "Preparing voice effect" wins over a normalize badge while the effect renders; the original plays meanwhile.
  - "Normalized" and "Limited" last only while the clip keeps the gain the normalize wrote. A later volume change or an undo removes the badge, and a redo brings it back. They are not saved with the project; the badge's tooltip says so.
- No motion: the overlay follows the canvas and never animates.

**Keyboard & accessibility**
- Every stretch of the line is a `slider` named "Volume of interview_A.wav", -60 to 12, with the level as text ("-6.0 dB"). Up and Down nudge it by a fiftieth of the band (Shift: five times that). A flat line stays flat; a keyed stretch moves both of its points. Double-click adds a point there.
- Every point is a `slider` named "Volume point 2 of 4, interview_A.wav". Up and Down change the level, Left and Right move it a frame (Shift: ten frames), and Delete or Backspace removes it.
- Every fade handle is a `slider` named "Fade in of interview_A.wav", in frames, with the length as text ("0.40 s"). Right lengthens a fade in and shortens a fade out, so the handle goes where the key points (Shift: ten frames). Home, Delete, Backspace or a double-click removes the fade. A fade never runs into the other one.
- Each line stretch, point and fade handle is a context-menu surface (Shift+F10 or the Menu key):
  - Fade handle: Linear, Logarithmic, Equal power and S-curve as a choice, then Remove fade.
  - Volume line: Reset to 0 dB and Add point here.
  - Point: Reset to 0 dB and Delete point.
- The badges are icon plus word, never colour alone, and are not focusable.

**Command mapping**
- Drag a point or a stretch, nudge a keyed stretch, or move a point: `keyframe.set {item, prop: "audio_gain", keys, replace: true}` (history "Change volume").
- Nudge a flat line: `audio.set_volume {item, db}`.
- Double-click the line or Add point here: `keyframe.set {item, prop: "audio_gain", keys}` ("Add volume point").
- Delete a point: `keyframe.delete {item, keys: [{prop: "audio_gain", t}]}` ("Delete volume point").
- Drag a fade handle, step it with keys, or remove the fade: `audio.set_fade {item, in | out}` ("Change fade in" / "Change fade out").
- A curve from the menu: `audio.set_fade {item, in | out, curve}`.
- Reset to 0 dB: `audio.set_gain {item, db: 0}`.

**Do**
- Keep the line, points and fades in neutral ink; the focus ring says what will act.
- Keep every handle a `hit-min` target even though its dot is `space-2`.
- Show the session-only nature of Normalized and Limited in the badge's tooltip.

**Don't**
- Don't draw these on the canvas: the overlay exists so each part is an element with a name.
- Don't use marigold or agent blue on the line, the points or the fades.
- Don't show a badge on a clip too narrow to hold it, and don't show more than one badge per clip.
