TextField is a single line of text on `surface-2`: a name, a path, a typed time or number, with a marigold edge while it has focus.

**When to use**
- Names and words in dialogs and the inspector: a project name, a marker's name, a track's name.
- Typed times and numbers that are read whole, such as a start or a duration (`numeric`: mono, tabular digits, right-aligned).
- Not for a number people drag (NumberScrubber), a bounded value (Slider), a filter (SearchField), several lines (TextArea) or a name edited where it is shown (InlineRename).

**Anatomy**
`input.cw-field` (`control-sm` tall, `space-2` side padding, `surface-2`, `border-control` outline, `radius-sm`, text `text-primary` in `body`; placeholder `text-muted`). With `numeric` it takes `.cw-field--numeric` and the `numeric` type (mono, tabular digits, right-aligned). With `unit`, the field becomes a frame (`.cw-field.cw-field--unit`) holding the input (`.cw-field__input`) and the unit inside it at the right (`.cw-field__unit`, `caption`, `text-muted`, "dB", "ms", "GB"), so a column of fields keeps one width; the unit is part of the field's description. The label is a `.cw-row__label` beside it or above it; a helper or error line under it is a `.cw-note` with an icon.

**The consumer provides**
`value` and `onChange` (every keystroke; the host commits on Enter or blur), a name (`<label htmlFor>` or `aria-label`), and optionally `invalid`, `numeric`, `unit`, `placeholder`, `disabled`, `readOnly` and any other input attribute. Spell check and autocomplete are off.

**States**
Default; hover (`surface-3`); focus-visible (marigold edge plus the `focus-ring`); mixed (a multi-selection shows an empty field with the placeholder "Mixed"); invalid (`danger` edge and `aria-invalid`; the host says why in a note with an icon); read-only (`surface-1`, `border-subtle`, `text-secondary`: the value can be selected and copied); disabled (`border-subtle`, `text-disabled`, no hover).

**Keyboard & accessibility**
A native text input: typing, selection and the clipboard work as everywhere. The label is a real `<label>` or an `aria-label`. An invalid field carries `aria-invalid`; the host links the reason with `aria-describedby` or shows it as an alert. The red edge is never the only signal.

**Command mapping**
None by itself. The host sends the command when the value is committed, in one undo step: a track's name (inspector or the in-place rename in the track header) -> `track.set {name}`, a marker's name in its Edit… dialog -> `timeline.update_marker`. Fields of a settings page write a preference, not a command.

**Do**
- Commit on Enter or when the focus leaves, not on every keystroke.
- Use `numeric` for times and numbers, so the digits line up.
- Say what is wrong and what works: "Not a time. Try 00:00:02:00, 2.5s or f:60."

**Don't**
- Don't put the unit inside the value; it follows the field.
- Don't use read-only for something the person can never act on; plain text is enough.
- Don't colour the typed text; marigold is the focus edge only.
