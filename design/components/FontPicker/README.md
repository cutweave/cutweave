FontPicker chooses the font family of a text item: a trigger in the inspector row opens a searchable list where every family is written in its own face.

**When to use**
- The Family row of the text inspector's Font section ([TextInspector](../TextInspector/README.md)). Later, any surface that picks a font for content: caption styles (WP-3E), presets (WP-3C.05).
- Not for the interface's own type, which uses its three bundled families only. Not for the weight: the Weight Select sits under it.

**Anatomy**
- **Trigger:** a `.cw-select.cw-select--sm`, `field-width` wide like every control in its column, showing the family name in the interface font (`label`) and a `chevron-down`. A missing family puts a `triangle-alert` in `warning` before the name, and the row adds a note under it.
- **Popover** `.cw-fontpicker`: `layer-width-sm` wide, at most 10 × `space-12` tall, `surface-2`, `radius-md`, `shadow-popover`, `z-dropdown`.
  - It drops from its row like a Select's list: under the trigger, right edges aligned, over the inspector's lower rows. It flips above the row when the window has no room below. It never covers the Preview, so the frame shows each font in full while you choose.
  - **Head** (`space-2` padding, `border-subtle` rule under it): a SearchField ("Search fonts", focused when the popover opens), then a full-width `--sm` Select of categories: All fonts, Sans serif, Serif, Display, Handwriting, Monospace, Other. Emoji joins once font packs load (WP-3G.01).
  - **Missing notice** (only when the current family is missing): `triangle-alert` in `warning`, the sentence, and a "Find font file…" button.
  - **List**, in groups whose headings are Menu headings (`label`, `text-muted`):
    - **Recent:** the last 5 families you applied, in any project (a preference). Only with an empty search and All fonts.
    - **In this project:** the project's imported font files, a missing one included.
    - **All fonts:** bundled and installed families, A to Z.
  - **Row** `.cw-fontpicker__item`, `control-lg` tall:
    - a check slot: `check` in `marigold-text` on the family the item uses;
    - the name in its own face at the `title` size and regular weight, cut with an ellipsis;
    - a caption in `text-muted`: "4 styles", "1 style" or "Variable", and `monitor` for a family that is only installed on this computer.
  - **Foot** (`border-subtle` rule above): an "Add font file…" ghost button (`folder-plus`) and, while the system scan runs, "Finding fonts…" with a `loader-circle`.

**The consumer provides**
- The family in use (or "mixed"), the `font.list` answer (`fonts`, `scanning`, `warnings`), the recent families, and `onPreview`, `onCommit` and `onCancel`.
- Each family's face, loaded as a web font so its name can be drawn in it (see the notes for WP-3A.07 in [TextInspector](../TextInspector/README.md)).

**States**
- **Trigger:** default; hover and open (`surface-3`); focus-visible; mixed (placeholder "Mixed"); missing (warning icon, and the note "Not on this computer. Shows in Inter."); disabled on a locked track.
- **Row:** default; hover and keyboard-highlighted (`surface-3`); current (check); only on this computer (`monitor`, tooltip "Installed on this computer. Other computers may not have it."); missing (name in `text-secondary`, caption "Missing" in `warning`, not selectable).
- **List:**
  - Loading, before the first answer: "Loading fonts…".
  - Scanning: the foot's status.
  - No match: "No font matches "gothm"" with a "Clear search" button.
- **Missing notice:** "Gotham is not on this computer. The text shows in Inter until you pick another font or find the file."

**Keyboard & accessibility**
- The trigger is a button with `aria-haspopup="dialog"`, named with its row and value ("Font family Inter").
- The popover is a dialog. The search is a combobox that controls the list (`aria-controls`, `aria-activedescendant`); rows are `option`s, and the current family has `aria-selected`.
- Typing filters. Arrow Up and Down move the highlight and **preview that family on the canvas**; Enter applies it and closes; Escape puts the previous font back and closes. Tab reaches the category Select and the foot.
- The pointer highlights without previewing: sweeping across the list would load a face for every row it crosses.
- Each name is real text; its face is decoration. A missing row says "Missing" in words.

**Command mapping**
- **Preview while arrowing:** one `gesture` transaction of `text.set_style{item, patch:{font:{family, weight}}}`, each update replacing the last (`_meta.replace`), so the frame shows each family. Enter or a click commits it as one undo step, "Change font"; Escape cancels it and leaves no step.
- **Weight:** the patch carries the family's nearest weight to the current one (from `font.list` `weights`), so the Weight row never shows a weight the family lacks.
- **Selected characters** (while editing on the canvas): `text.set_run_style{item, start, end, patch:{font}}` instead.
- **Several items:** one transaction with one `text.set_style` per item, one undo step.
- **Find font file… / Add font file…:** the system file dialog, then `font.import{path}`, then the new family is applied.
- **The list:** `font.list{category?, limit: 500}`, searched locally, asked again when `scanning` turns false.

**Do**
- Write every family name in its own face, and the trigger in the interface font so the column stays calm.
- Say when a family exists only on this computer: a project that uses it looks different elsewhere.
- Keep Recent short (5) and personal.

**Don't**
- Don't preview on hover, and don't apply a font before Enter or a click.
- Don't hide a missing family: list it, say "Missing", and offer to find the file.
- Don't use the native `<select>` or the browser's font list.

**Preview**
Family names use each family's own name as the face with a generic fallback (serif, cursive, fantasy), so a viewer without the font installed sees a stand-in face, not the real one.
