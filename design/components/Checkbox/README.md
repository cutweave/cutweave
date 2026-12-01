Checkbox ticks one of several independent choices of things to act on, drawn by the design system instead of the browser's box.

**When to use**
- Choosing which things an action takes, several at once: the tracks that duck a track, the groups to paste, the fields to keep.
- A setting that takes effect at once is a Switch. One choice from a set is a RadioGroup, or a Select when the set is long.
- Never the browser's `<input type="checkbox">` drawn by the platform.

**Anatomy**
`.cw-checkbox` (a `<label>` when it has visible text, `space-2` gap, at least `hit-min` tall):
- `.cw-checkbox__control`: an `icon-md` box (`.cw-checkbox__box`, `radius-xs`, `surface-2` with a `border-control` edge). The real input lies invisibly over it and reaches out to `hit-min`.
- `.cw-checkbox__label`: the text, in `body` and `text-primary`.

Ticked and part-ticked boxes fill with `marigold` and draw an `on-marigold` tick or dash at `icon-sm`.

**The consumer provides**
- `checked` (`true`, `false` or `"indeterminate"`) and `onCheckedChange`, which gets the new state.
- A `label` (visible text, which also toggles on click). With no label, an `aria-label` or `aria-labelledby`.
- Optionally `disabled`, `id` (for a `<label htmlFor>` elsewhere) and `aria-describedby`.

**States**
- Unticked; hover (`surface-3`); ticked (`marigold`, hover `marigold-hover`).
- Indeterminate: part of a selection, the dash; a click ticks it.
- Focus-visible: `focus-ring` around the box, 1px out.
- Disabled: `text-disabled` label, `border-subtle` box, no hover.

**Keyboard & accessibility**
The platform's own checkbox under the drawing: Tab reaches it, Space toggles, and a screen reader hears checked, not checked or mixed. A click on the label toggles. The box's hit area is `hit-min` even though it draws at `icon-md`.

**Command mapping**
The checkbox itself runs nothing. Its consumer sends the command when the choice is the edit, for example a mixer strip's "Ducked by" list sends `audio.set_ducking {sources}`, one undo step per tick. Otherwise the consumer collects the choice for an action that runs later.

**Do**
- Name what is chosen, not the action ("Dialogue", not "Use Dialogue").
- Line a list of checkboxes up in one column, box edges aligned.
- Use indeterminate only for a parent whose children are partly ticked.

**Don't**
- Don't use a checkbox for an on/off setting that applies at once; use Switch.
- Don't use a checkbox for one of a set; use RadioGroup.
- Don't colour the label; marigold is the box alone.
