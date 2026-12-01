TagInput edits a list of tags: each tag is a removable chip, and a field after the chips adds more, with the project's matching tags offered under it.

**When to use**
- The tags of the media selected in the bin: in the Inspector's media info and in the "Add tag…" dialog.
- Any short list of free words a person types and removes one by one.
- Not for a filter the person can take back (use FilterChip alone), a single word (TextField) or a choice from a fixed list (SegmentedControl or a select).

**Anatomy**
`.cw-taginput` (a column, `space-1` gaps) > `.cw-taginput__box` (`control-lg` minimum height, `surface-2`, `border-control`, `radius-sm`, `space-1` padding; chips and field wrap inside it) > `ul.cw-taginput__chips` of `li.cw-chip` (the FilterChip pill: `.cw-chip__label` in `label`, a `.cw-chip__remove` with the `x`) and `input.cw-taginput__field` (`body`, `control-sm` tall, no border of its own, placeholder `text-muted`). Under the box: `.cw-taginput__error` (`caption`, `danger`) and the suggestion list `.cw-taginput__suggestions` of `.cw-taginput__option` pills (`label`, `surface-2`, `border-default`, `radius-full`, `text-secondary`). A partial chip (`.cw-chip--partial`) is transparent with a dashed outline and `text-secondary`, adds `.cw-chip__detail` ("2 of 3", `caption`, `text-muted`) and may carry a `plus` button before its `x`.

**The consumer provides**
`tags` (each `{tag, partial?, detail?}`), the typed `value` and `onValueChange`, `onAdd` (Enter, a comma, a chosen suggestion or a paste with commas or new lines: the host splits, checks, adds and clears the text), `onRemove`, optionally `onPromote` with `promoteLabel` ("Add interview to all"), `suggestions` (existing tags that fit, best first), the names `label` ("Add tag"), `tagsLabel` ("Tags"), `suggestionsLabel` ("Suggested tags") and `removeLabel` ("Remove tag interview"), and optionally `placeholder`, `error`, `disabled` and `autoFocus`.

**States**
Empty (the field and its placeholder); with tags; mixed selection (a tag all the selected assets have is solid; one only some have is dashed, says how many and offers "add to all"); typing with suggestions (the list opens under the box while the field has focus; the highlighted option is `marigold-subtle` with a marigold edge); focus (the whole box takes the `focus-ring` and a marigold edge); invalid (`danger` box edge and the reason under it, read out as an alert); disabled (`border-subtle` box, `text-disabled` field and buttons).

**Keyboard & accessibility**
The field is a combobox over the suggestion list: Down and Up walk the suggestions, Enter adds the highlighted one or the typed text, Escape puts the list away. Enter in the field never reaches a dialog's primary action. A comma adds what is typed. Backspace in an empty field removes the last chip. A click on the box's padding focuses the field; clicking a suggestion keeps the focus in the field. Each chip button is a real button with its own name and tooltip. The chips are a list named by `tagsLabel`; the error is linked to the field with `aria-describedby`.

**Command mapping**
Nothing is staged: each add is one `media.add_tags {media, tags}` and each removal one `media.remove_tags {media, tags}` for every selected asset, so each is one undo step. "Add to all" on a partial chip is `media.add_tags` with that tag for every selected asset.

**Do**
- Offer the project's own tags as suggestions, so the same word is not typed two ways.
- Say what is wrong in the error, with the limit: "Use 64 characters or fewer."
- Show a mixed selection honestly: dashed and counted, not hidden.

**Don't**
- Don't stage tags behind a Save button; each change is a command.
- Don't put the suggestions in a popover; they sit in the flow so a dialog or a narrow panel cannot clip them.
- Don't use marigold on the chips; marigold is the focused box edge and the highlighted suggestion only.
