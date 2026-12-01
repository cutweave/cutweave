SchemaForm turns a command's JSON Schema into an accessible form: one row per field, the widget chosen from the schema and its `x-ui` hints, grouped into collapsible sections, with keyframes, mixed values, resets and refusals built in.

**When to use**
- Any panel whose fields are a command's parameters: the Inspector's Video and Audio sections, the sequence's format, project settings, export settings.
- Options the engine describes at run time, such as an encoder's own options in the export dialog's Advanced section.
- Not for a form that is not one command's parameters (compose rows by hand from InspectorRow, SettingRow or `.cw-row`), and not for the curve itself (the `curve` widget hands that to CurveEditor).

**Anatomy**
`.cw-sf` (a `group` named by `aria-label`, a column, `space-2` gaps) > ungrouped rows first (`.cw-sf-plain`), then one InspectorSection per `group`, then a collapsed "Advanced" section. Each row is `.cw-row.cw-sf-row` (`control-sm` tall, `space-1` gaps): the label (`.cw-row__label`, `label`, `text-secondary`; the schema's description is its tooltip), the control, then a KeyframeGroup (previous, diamond, next) and a reset IconButton (`undo-2`) when the value differs from its default. Wide controls (an object, an array, a tuple, a textarea, or a pair with keyframes beside it) put the label on its own line (`data-layout="stack"`). Every select, number field and text field in the column is `field-width` wide with its unit inside, and every row keeps the places for the keyframe group and the reset button, so values line up and never shift when a reset appears (design/README.md, Stacked fields). A refused value adds `.cw-sf-error` under its row (`caption`, `danger`, with a `circle-alert` icon).

Widgets: `number` (NumberScrubber), `slider` (Slider), `angle` (a `.cw-sf-dial`: a `surface-2` ring with a `marigold-fill` needle, beside a NumberScrubber in degrees), `color` (a `.cw-sf-swatch` picker, a hex field and an alpha number), `toggle` (Switch), `segmented` (SegmentedControl: an enum of at most four short values), `select` (the design system's Select), `vec2` (two NumberScrubbers, X and Y, with a link toggle between them), `tuple`, `array` (rows with a remove button and a ghost "Add …" button), `object` (a titled group, indented behind a `border-subtle` rule, its title in `overline`), `text` and `textarea` (TextField, TextArea), `asset` (a select of bin media), `font` (text until the font picker), `curve` (a select, or the host's CurveEditor). A shape with no editor is shown read-only, never dropped.

**The consumer provides**
`schema` (with `x-ui` hints written by `#[ui(...)]` in Rust; see `packages/ui/SCHEMA_HINTS.md`), `value` (the form is controlled), `onChange(path, value, {gesture})`, and optionally `hints` by path, `mixed` paths, `keyframes` per path (state, toggle, previous, next), `defaults`, `onReset` and `onResetGroup`, `assets`, `errors` by path (the engine's reasons), `renderers.curve`, `disabled`, `strings` for every visible word, and `aria-label`.

**States**
Default; modified (the row's reset appears; a section with a modified field shows its own reset); animated (a key at the playhead: the label turns `marigold-text` and the diamond fills; keys elsewhere: an outlined `marigold-text` diamond); mixed (a multi-selection disagrees: "—" in numbers, "Mixed" in selects and beside a switch, a dimmed swatch; reset is offered to unify); refused (label in `danger`, the reason under the row with an icon, read out as an alert); hidden (`visibleWhen` false: not rendered); disabled (every control disabled). A committed value stays shown for a moment while the host catches up, so a field never flickers back.

**Keyboard & accessibility**
Every control is a real form control or an ARIA widget with its row's label: a `<label for>` where a native control can take it, otherwise `aria-labelledby` or the control's own name ("Position X", "Rotation dial"). The dial is a `role="slider"`: arrows step it (Shift: ten steps) and dragging it turns it (Shift snaps to 15°). Sections are InspectorSections (a button that expands and collapses). Keyframe buttons name their action and property ("Add keyframe for Opacity"); previous and next say their shortcuts (Alt+Left, Alt+Right). Errors are `role="alert"`, so a refusal is heard.

**Command mapping**
The form reports edits by params path; the host turns them into its command. A drag is one gesture: `start`, `update`s (at most 60 per second) and one `end`, which the host sends as one gesture transaction and one undo step; a toggle, a typed value or a reset is a single change. A vec2 or tuple reports the whole value, so one command carries both axes. In the editor: the Inspector's Video and Audio sections are forms over the `item.set_props` schema (section resets are `item.reset_props`), the sequence form sends `sequence.set_format` and `sequence.set_background`, project settings send `project.set_settings`, and the encoder options come from `export.describe_options` and go with the export. The engine's refusal comes back as `errors` by path and is shown under that field.

**Do**
- Put presentation in `x-ui` hints (label, unit, scale, group, order, advanced), never in the form's caller.
- Write the unit as a hint (`%`, `px`, `dB`, `°`); it shows after the value and is spoken with it.
- Send the engine's reason as the error, at the path it names.

**Don't**
- Don't hand-build a form for a command that has a schema; the parity between the panel, MCP and the CLI depends on one source.
- Don't hide a field because it is the default; hide it only when `visibleWhen` says it does not apply.
- Don't colour labels for anything but a key at the playhead (`marigold-text`) and a refusal (`danger`, with its reason).
