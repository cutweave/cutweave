MenuBar is the application menu drawn in the editor's title bar (File, Edit, Timeline, Clip, View, Help), and it behaves like a native menu bar.

**When to use**
- Once, at the left of the editor's title bar (`AppMenuBar`), on Windows and Linux. The macOS app keeps its native menu at the top of the screen, built from the same layout file, and shows no MenuBar.
- Not for a menu on a control (Menu with `mode="dropdown"`), a right-click menu (Menu) or searching commands (CommandPalette).

**Anatomy**
`.cw-menubar` (a row, `space-0-5` gaps, on the title bar's `surface-0`) > `button.cw-menubar__trigger` per menu (`body`, `control-md` tall, at least `hit-min` wide, `space-2` padding, `radius-sm`, `text-secondary`; the access letter wrapped in `.cw-menubar__key`). An open menu is a `.cw-menu` hung `space-1` below its trigger, with the Menu's rows: an optional check slot (`.cw-menu__check`, a `check` in `marigold-text` when on), an icon slot (`.cw-menu__gutter` keeps labels aligned when only some rows have icons), `.cw-menu__label`, and the shortcut `.cw-menu__kbd` in `numeric`. A submenu row ends in `chevron-right` and opens a second `.cw-menu`.

**The consumer provides**
`menus` (each `{id, label, mnemonic?, items}`; items are Menu items, separators and one level of submenus), `aria-label` ("Application menu"), and optionally `accessKeys` (default on), `value`, `defaultValue` and `onValueChange` for the open menu. In the editor the menus are generated: `menuLayout.json` orders the menus and their lines and names each line by command id only, so a label, a shortcut and whether the row is enabled come from the command (the same file builds the macOS menu). A catalog command that declares `menu = "Clip/Split"` and has no line is listed last in its menu. File > Open recent and View > Panels are generated submenus; development builds add Reload and developer tools to View.

**States**
Trigger at rest (`text-secondary`, no fill); hover, keyboard-highlighted or open (`surface-3`, `text-primary`); focus-visible (`focus-ring` inside the trigger). Rows: default, highlighted (`surface-3`), disabled (`text-disabled`, skipped by the arrows; it carries its reason as the row's description, as in `Menu`, and a tooltip shows it on hover), danger (a destructive command such as Delete, last in its menu after a separator), checked (a `check` in the check slot, `menuitemcheckbox`), submenu open (its row stays lit). The access letters are underlined only while the keyboard drives the bar.

**Keyboard & accessibility**
`role="menubar"` with `menuitem` triggers, each with `aria-keyshortcuts` ("Alt+F"). Alt pressed and released alone, or F10, moves the focus to the first menu and back out; Alt+letter opens that menu with its first row focused, and a letter on a focused trigger does the same. Left and Right move between menus, Down, Enter or Space opens one, Escape closes the open menu and a second Escape leaves the bar. Choosing a command first gives the focus back to where it was (a text field, say), then runs it, so Cut, Paste and Undo act there. While a modal dialog hides the page, the access keys do nothing. A shortcut pressed while a menu is open closes it first.

**Command mapping**
Each row runs the command it names: a catalog command by id (`project.save`, `edit.undo`, `clip.split`, `item.delete`, `compound.create`, `track.add`, `timeline.add_marker`, `export.start`) through the same dispatch as its shortcut, an app command (`app.open_settings`, `app.quit`, `app.about`), or a `workspace.*` command (View > Panels toggles a panel; Save layout as…, Reset layout). Labels and shortcuts are the command's, so the menu, the shortcut tooltip and the MCP tool use one name.

**Do**
- Keep one word per menu, in sentence case, in the order of `menuLayout.json`.
- End a row that opens a dialog with an ellipsis ("Export…", "Settings…").
- Disable a row that cannot run now; never hide it.

**Don't**
- Don't add a row without a command behind it; the layout file cannot make one.
- Don't put icons on ordinary command rows; the icon slot is for lists like Open recent.
- Don't use marigold or agent blue for a trigger; hover and open are `surface-3`.
