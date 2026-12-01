Workspaces is the title bar's way to switch panel layouts: the Short-form and Long-form switcher, a menu of the person's own saved layouts, and the small dialogs that save, rename and delete them.

**When to use**
- Switching between the two built-in layouts, or to a layout the person saved.
- Saving the panels on screen as a workspace of their own, renaming it or deleting it.
- Not for moving single panels (that is the dock and View > Panels) or for project settings.

**Anatomy**
- **The group.** The centre of the title bar, one context-menu surface:
  - A `SegmentedControl`, icons only: Short-form (`smartphone`) and Long-form (`monitor`), with their names as tooltips.
  - The Workspaces trigger.
  - Reset layout: an `IconButton` `sm` with `refresh-cw`.
- **The trigger.** It says where the person is:
  - While a built-in shows, it is an `IconButton` `sm` with `layout-grid` and the tooltip "Workspaces".
  - While one of the person's own shows, it is a ghost `sm` `Button` with `layout-grid` and that workspace's name, and the segmented control has no value. The button has no `aria-label` of its own, so its accessible name is the visible workspace name (WCAG 2.5.3).
- **The menu.** A dropdown `Menu` named "Workspaces":
  - When the person has saved any: the heading "Your workspaces" (`.cw-menu__heading`, type: label, `text-muted`), one radio row per saved workspace (checked: the one showing), then a separator.
  - "Save layout as…" with `plus`.
  - "Rename “Colour and audio”…" and, after a separator, "Delete “Colour and audio”…", the danger row with `trash-2`. While Short-form or Long-form shows they read "Rename workspace…" and "Delete workspace…" and are off, with the reason below (disable, never hide).
- **Save layout as… dialog.**
  - Title, and a `cw-note` description: "Keeps the panels as they are now as a workspace you can switch to. It is kept on this computer, and in each project that uses it."
  - One `.cw-row` with the name field (placeholder "Colour and audio", at most 40 characters). A problem appears beside the field as a `caption` with `role="alert"`, and the field takes its `danger` edge (`aria-invalid`).
  - Footer: Cancel (ghost, `lg`) and Save (primary, `lg`).
- **Rename workspace dialog.** The same field, filled with the current name; Cancel and Rename.
- **Delete dialog.**
  - Titled "Delete “Colour and audio”?", with the line "The workspace and its layout are removed. A project that was showing it opens in Long-form. Your clips are not touched."
  - Cancel (ghost) and Delete (danger, `lg`).

**The consumer provides**
- The workspace showing and the person's saved workspaces, from the view store.
- The layout on screen, which Save layout as copies.
- The name typed.

**States**
- **Switcher.** One built-in selected (`marigold-subtle`, the segmented control's selected state), or none while a saved workspace shows.
- **Name field.**
  - The field is focused and its text selected when a dialog opens.
  - Save or Rename stays off while the field is empty or the typed name has a problem.
  - Names are compared without regard to case, and Short-form and Long-form count as taken.
- **Problems, beside the field.** Each says what is wrong and what to do:
  - Taken, shown while typing: "A workspace with this name already exists. Choose another."
  - Empty, shown only after a try such as Enter on an empty field: "Give the workspace a name."
  - Limit, after a try: "You can keep up to 16 workspaces. Delete one first."
  - Not ready, after a try: "The panels are not ready yet. Try again in a moment."
  - Typing again clears a problem that came from a try.
- **Gone meanwhile.** If the workspace being renamed or deleted disappears (another window, a reset), its dialog closes.
- The built-ins cannot be renamed or deleted:
  - In the title-bar menu and in the group's context menu those rows are listed but off, with the reason "Short-form and Long-form stay as they are. Save a layout of your own first."

**Keyboard & accessibility**
- The switcher is a radio group named "Workspace"; the arrows move between its two options.
- The trigger opens its menu with Enter, Space or Down. The menu follows `Menu`: the saved workspaces are `menuitemradio` rows with their checked state.
- In a dialog, Enter submits, and Escape or Cancel closes without a change. The problem text is an alert, so it is read out when it appears.
- Shift+F10 or the Menu key on the group opens: Reset this workspace, Reset all workspaces, Save layout as…, Rename workspace…, Delete workspace….

**Command mapping**
These are UI commands (`workspace.*`). They never touch the project document, so they are not undo steps and not in the engine's catalog; the palette and the keymap list them.
- Switch: `workspace.switch_workspace {workspace}`.
- Save layout as…: `workspace.save_layout_as`. With `name`, it saves at once; without, it asks.
- Rename: `workspace.rename_workspace`. Same rule for `name`.
- Delete: `workspace.delete_workspace`. With `confirmed: true` it does not ask (for scripts).
- Reset layout: `workspace.reset_layout`. Reset all workspaces: `workspace.reset_all`.
- View > Save layout as…, Reset layout and Reset all workspaces run the same commands.

**Do**
- Put the saved workspace's name on the trigger, so the bar says where the person is.
- Say a name problem in one line beside the field, with the next step.
- Name the workspace in the Rename and Delete rows and in the Delete title.

**Don't**
- Don't let a built-in be renamed or deleted.
- Don't show "Give the workspace a name" before the person has tried to save.
- Don't remove a workspace without the Delete question, unless a script asked with `confirmed`.
