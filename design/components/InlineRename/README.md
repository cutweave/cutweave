InlineRename edits a name where it is shown, in a tile's caption or a list row: the text starts selected, Enter or leaving the field keeps the new name, Escape keeps the old one.

**When to use**
- Renaming a folder or an asset in the media bin (F2, or Rename in the menu), a collection in the bin's sidebar, or a sequence on its tab above the timeline, in place of the name.
- Any name that is shown in a grid or a list and is renamed often enough that a dialog would be in the way.
- Not for a form field (TextField), a track name in the track header (it has its own field over the name) or a name that needs a reason or a preview before it is kept (use a Dialog).

**Anatomy**
`input.cw-inline-rename` (`body`, full width of the caption it replaces, `control-sm` tall, `space-1` side padding, `surface-1`, a `marigold` edge at all times, `radius-sm`). The marigold edge marks the one name being edited; the focus ring sits on it, with no offset.

**The consumer provides**
`value` (the current name, selected when the field opens), `label` (the field's name: "Folder name", "Media name"), `onCommit` (Enter or blur; the host decides whether a blank or unchanged name does anything) and `onCancel` (Escape).

**States**
Editing (the only state: the field exists while the name is being edited, then the caption comes back). It opens focused with all the text selected. A blank or unchanged name is not a command; a name the engine refuses comes back as a toast with the engine's reason, and the old name stays.

**Keyboard & accessibility**
Enter commits, Escape cancels, and leaving the field commits; it finishes once, so Enter followed by the blur that comes with it is one change. Keys, clicks, double-clicks and pointer presses stay inside the field, so the grid around it does not move the selection, open the folder or start a drag. The field is named by `label`. A tile being renamed changes its role from `option` to `group`, because an option may not hold a text field.

**Command mapping**
In the bin: a folder -> `media.rename_folder {folder, name}`, an asset -> `media.rename {media, name}` (its display name; the file on disk keeps its own), a collection -> `media.rename_collection {collection, name}`. A sequence tab -> `sequence.rename {sequence, name}`. Each is one undo step. The rename key is `bin.rename` (F2 by default).

**Do**
- Select the whole name when the field opens, so typing replaces it.
- Trim the name before it is sent, and treat blank as "keep the old one".
- Size the field to the caption it replaces, so nothing around it moves.

**Don't**
- Don't add OK and Cancel buttons; Enter, Escape and the blur are the whole interface.
- Don't let the grid's keys (arrows, Delete, Space) act while the field has focus.
- Don't show more than one name in edit at a time; the marigold edge means "this one".
