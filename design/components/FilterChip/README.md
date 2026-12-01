FilterChip shows one active filter as a pill: what is filtered, and a button that takes the filter away.

**When to use**
- The media bin's active filters, in a row under the search field ("Video", "Unused", "Name contains "interview""), with a ghost "Clear all" button after the last chip.
- One chip per filter the person set and can take back on its own.
- Not for an asset's tags (use TagInput, which draws the same pill), a status (StatusChip) or a cost (CostChip).

**Anatomy**
`.cw-chip` (`control-sm` tall, `surface-3`, `border-control` outline, `radius-full`; `space-2` padding before the label, `space-1` after the button) > `.cw-chip__label` (`label`, `text-primary`, one line, ellipsis) and `.cw-chip__remove` (an `icon-lg` round button holding the `x` at `icon-sm`, `text-secondary`; hover `surface-1` and `text-primary`). The chip is as wide as its label, at most the width of its row.

**The consumer provides**
`label` (what is filtered: "Audio", "Not used", "10 s to 1 min"), `removeLabel` (the button's name: "Remove filter Audio") and `onRemove`. The bin also wraps each chip in its context-menu surface (`bin.chip`).

**States**
Default; remove button hover (`surface-1`); remove button focus-visible (`focus-ring`); a long label truncates with an ellipsis. The chip has no selected or disabled state of its own: it exists only while its filter is on, and goes away when it is removed.

**Keyboard & accessibility**
The chip itself takes no focus; its remove button is a real button in the tab order, named by `removeLabel`, and Enter or Space removes the filter. The bin puts the chips in a group named "Active filters". The `x` is decorative (`aria-hidden`); the name carries the meaning.

**Command mapping**
The chips mirror the bin's filter, which is the same filter `media.list {filter}` takes, so an agent sees the list a person sees. Right-click on a chip offers `bin.remove_filter {chip}` and `bin.clear_filters`; the "Clear all" button does the same as the second.

**Do**
- Name the filter in the person's words, the way the filter menu names it.
- Name the remove button with the filter: "Remove filter Audio", never just "Remove".
- Put "Clear all" after the last chip once there is at least one.

**Don't**
- Don't use a chip as a toggle that stays on screen when off; a removed filter's chip goes away.
- Don't colour chips by filter kind; they are neutral `surface-3`.
- Don't use marigold here; nothing in a chip is "here".
