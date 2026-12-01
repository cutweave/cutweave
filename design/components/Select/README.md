Select picks one value from a short list behind a compact trigger: the trigger shows the current value, and a menu lists every option with the current one ticked.

**When to use**
- 4 to about 12 options, or fewer when the row has no room to show them all: a track's role in the mixer, a frame rate, a preset.
- Use SegmentedControl instead when 2 to 5 short options fit on one line and seeing them all at once helps.
- Not for commands (use Menu) and not for a value that needs typing or searching (use TextField or the command palette).
- Never the browser's `<select>`: its list is drawn by the operating system and ignores the tokens.

**Anatomy**
`.cw-select` trigger (`surface-2` fill, `border-control` outline, `radius-sm`), in two sizes:
- `md`: `control-md` tall with `body` text.
- `--sm`: `control-sm` tall with `label` text, for mixer strips and inspector rows.

Inside the trigger: `.cw-select__value` (the current option's label, cut with an ellipsis) and a `chevron-down` icon at `icon-sm` in `text-secondary`. `--fill` makes it as wide as its column.

The list is a `.cw-menu.cw-select__menu`: at least as wide as the trigger and never narrower than half of `layer-width-sm`. Each option is a `.cw-menu__item--check` row with the check slot, so labels line up. The current option's check is `marigold-text`.

**The consumer provides**
- `value` and `options` (`value`, sentence-case `label`, optional `disabled`), and optionally `groups` (a heading over its options, after the ungrouped ones, with a rule between groups).
- A `placeholder` shown while no option has the value ("Mixed", "Custom"); the list then ticks nothing.
- An `id` when a `<label htmlFor>` names it: a click on that label opens the list.
- An `onValueChange` that dispatches the setting's command.
- An `aria-label` naming the choice with its subject ("A1 role").
- Optionally `size`, `disabled` and a `className` (`cw-select--fill`).

**States**
- Default; hover and open (`surface-3`); focus-visible (`focus-ring`).
- Disabled: `text-disabled` value and icon, `border-subtle` outline, no list.
- In the list: highlighted row (`surface-3`), current row (marigold check), disabled row (`text-disabled`, skipped by the arrows).

**Keyboard & accessibility**
- The trigger is a real button with a menu popup, named by the `aria-label` followed by the current value ("A1 role Music"), so the value is heard before it is opened.
- Enter, Space or Arrow Down opens the list on the current option. Arrows move (and wrap), Home and End jump, and typing a letter jumps to the option that starts with it.
- Enter chooses; Escape closes without a change. Focus returns to the trigger either way.
- Options are `menuitemradio` with `aria-checked`. The list opens in the window its trigger is in, a detached panel's too.

**Command mapping**
Choosing an option dispatches the setting's command once, for example a mixer strip's role sets `track.set_role {track, role:"music"}`. Choosing the current option again dispatches nothing. An agent setting the same value over MCP updates the trigger.

**Do**
- Name options as the person would say them ("No role", "Effects"); keep them short enough not to cut in a `--sm` trigger.
- Put the unit in the option ("25 fps"), not in the label.
- Keep a disabled option visible when knowing it exists helps; say why next to the control.

**Don't**
- Don't use a Select for two options; use Switch or SegmentedControl.
- Don't open a Select to run a command; that is a Menu.
- Don't colour the trigger: marigold appears only as the check on the current option.
