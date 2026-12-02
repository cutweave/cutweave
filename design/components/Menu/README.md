Menu is a floating list of commands for a clip, track or selection, with shortcuts shown at the right edge; the editor builds every menu, in the menu bar and on right-click, from registered commands, so a menu row can only be a command that exists.

**When to use**
- Right-click context menus on clips, tracks, assets, panels, the preview and text fields (opened by the editor's context-menu host, see "Opening").
- The application menus of the title bar (File, Edit, Timeline, Clip, View, Help; the `MenuBar` draws their lists with these same rows).
- Overflow ("more") menus from IconButtons, and small dropdowns such as the title bar's Workspaces.
- Not for choosing a value in a form (use a select) or searching commands (use CommandPalette).

**Anatomy**
`.cw-menu` (`surface-2`, `radius-md`, `shadow-popover`, `space-1` padding, `z-dropdown`, at least `layer-width-sm` wide, scrolling when taller than its window).
- `.cw-menu__item`: `control-md` tall, `radius-sm`, type: body. In order:
  - `.cw-menu__check`, an `icon-md` slot showing `check` in `marigold-text` on a checked row.
  - The leading `icon-md` icon in `text-secondary`, or an empty `.cw-menu__gutter`.
  - `__label`.
  - `__kbd` (type: numeric, `text-muted`).
- A list reserves the check slot when any row in it can be checked, and the icon slot when any row has an icon, so every label starts in one column.
- `.cw-menu__heading`: a heading row (type: label, `text-muted`, not focusable).
- `.cw-menu__sep`: 1px `border-subtle`.
- Variants: `--agent` ("Ask agent..." in `agent-text` with sparkles) and `--danger` (a destructive command in `danger`).
- A submenu row ends in a `chevron-right` icon, stays lit (`surface-3`) while its list is open, and opens a second `.cw-menu`.

**The consumer provides**
- A surface registers a table of rows with the menu registry. Each row names a command, a group and an order, and may add:
  - a `when` clause that turns the row off, with a one-line `reason`;
  - a `visible` clause that leaves it out;
  - a label naming the object ("Delete 3 clips");
  - a checked state, as a check or a radio;
  - a submenu of its own rows.
- From the command itself come the label, the icon, the destructive flag and its own `when`. The shortcut comes from the live keymap.
- The host gives the target, resolved once when the menu opens (by IDs), and the context keys a `when` clause reads.
- The menu bar's order and separators come from one layout file (`menuLayout.json`), which also builds the macOS menu. A catalog command that declares a menu place (`menu = "Clip/Split"`) joins it with no UI code.

**Entry kinds**
`item` (a command; `checked` makes it a choice, and `choice: "radio"` one of a group), `separator`, `label` (a heading, not focusable) and `submenu` (a row with its own list of items, separators and headings). One submenu level only.

**How a menu is built**
- **Rows and groups.** Rows sort by order within their group, groups show in the surface's order, and a separator goes between two groups that both have rows.
- **Left out (`visible`).** A row is left out when its `visible` clause does not hold: it makes no sense for the target ("Break apart" on a clip that is not compound).
- **Left out, other cases.**
  - A row is left out when its command is not registered yet, so nothing shows broken.
  - A submenu whose rows are all left out goes too.
  - In the menu bar, a separator with nothing on one side is dropped.
- **Off with a reason (`when`).** A row is off when its `when` clause or its own check fails. Its reason is the most specific one, such as "Track is locked" or "Select one clip".
- **Off for every edit.** Any command that changes the document is off while the project is read-only ("The project is read-only") or the engine is not running ("The engine is not running").
- **The `when` language.** It is a small boolean language over published context keys (`selection.count`, `selection.kind`, `item.compound`, `track.locked`, `engine.live`, `project.readOnly`…): `!track.locked`, `selection.videoCount == 2`. A key that is not in the list reads as false and is logged once. The palette and plugin manifests read the same clauses.
- **Menu bar.** It turns a catalog command off by the command's own `when` clause; while no engine is ready or a project action runs; during a recovery; and, for an edit, while the project is read-only. Each off row carries its reason in one line, read the same way as in a context menu ("The project is read-only", "Nothing to undo", "Add a clip to the timeline first"). A destructive catalog command (Delete) is drawn in the danger style and sits last in its menu, after a separator.
- **Shortcuts.** They are the first key the keymap gives the command now, written out: `S`, `Shift+Delete`, `Ctrl+D` (`⌘` on macOS). A row that runs a command differently from its key shows none.
- **Plugins.**
  - A plugin's rows form a trailing group: three at most, then a submenu named for the plugin.
  - Labels are plain text, one line, 48 characters at most.
  - A row whose command the plugin's manifest does not permit is left out.

**Opening**
- `mode="context"`: right-click or the context-menu key over the children (Radix opens it at the pointer).
- `mode="dropdown"`: a click on the trigger button.
- `mode="point"`: controlled (`open`, `onOpenChange`), no children, hangs from `anchor` (a viewport point) through a zero-size, hidden anchor. This is what the editor's `ContextMenuHost` uses for every surface (DOM, canvas, keyboard, touch), so one code path serves them all. It is not modal: a second right-click elsewhere closes the menu and still reaches the surface under it. `onCloseAutoFocus` lets the host return focus to the surface instead of the anchor.
- A right-click outside every surface shows nothing, not the browser's menu. In a detached panel's window the menu opens in that window.

**States**
- Default; hover or keyboard-active (`surface-3`, `data-active="true"`); focus-visible.
- Disabled: `text-disabled`, skipped by the arrows, no hover. A disabled item carries its reason: it is the row's description (`aria-describedby`, so a screen reader hears it), and a tooltip shows it on hover.
- Checked: the check slot shows `check` in `marigold-text`. The label never changes with the state: a muted track's row still reads "Mute", with the check showing that it is on ("Unmute" is not a label).
- Submenu open: its row stays `surface-3`.
- Opens with `duration-base` and `easing-enter`; no motion under reduced motion.

**Keyboard & accessibility**
- `role="menu"` with `menuitem`, `menuitemcheckbox` or `menuitemradio` rows.
- Up/Down move, Home/End jump, Enter activates, Right opens a submenu and Left closes it, and type-ahead matches labels.
- Escape closes and returns focus to the anchor, or to the surface with `onCloseAutoFocus`. A chosen row runs once the menu has closed and the focus is back.
- Shift+F10 and the Menu key open a context menu from the focused surface. In the menu bar, Alt or F10 moves to the first menu and underlines the access letters.
- The menu is named for its target: `aria-label` "Clip actions for interview_A.mov", "Clip actions for 3 clips".
- Shortcuts are real text. Danger and agent items carry words and icons, not color alone.

**Command mapping**
- Each item dispatches a registered command by its registry name, or an editor-side UI command (`workspace.*`, copy, reveal) in the same shape.
- Label, icon and the destructive flag come from the command; the shortcut hint comes from the keymap.
- Examples:
  - Split -> `clip.split`, Delete -> `item.delete`, Ripple delete -> `timeline.ripple_delete`.
  - Mute and Lock -> `track.set`, Color label ▸ -> `item.set_label_color`, Insert at playhead -> `timeline.insert`.
  - Move playhead here -> the transport's seek (`view.seek`: it also draws the frame; `view.set_playhead` only stores the position).
  - Undo -> `edit.undo`, Close panel -> `workspace.close_panel`.
  - Ask agent... -> `agent.ask {context:selection}`, shown once the chat exists.
- The surfaces and their context keys are in ADR-0026.

**Do**
- Group with `border-subtle` separators; keep danger last and separated.
- Show shortcuts from the live keymap, in mono.
- Use `agent-text` only for the agent entry point.
- Disable an item that applies but cannot run now, and say why in one line ("Track is locked"). Leave out an item that makes no sense for the target (audio fades on a text clip).
- Name the object when it helps: "Delete 3 clips".
- Add a row by registering it against a command; never draw a row by hand.

**Don't**
- Don't nest more than one submenu level.
- Don't use marigold for hover; hover is `surface-3`.
- Don't hide unavailable commands that apply to the target; disable them so users learn they exist.
- Don't show more than about 12 rows at once; move the long tail into a submenu.
- Don't put markup in a label (plugin-supplied labels are plain text).
