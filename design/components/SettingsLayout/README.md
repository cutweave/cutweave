SettingsLayout is the frame of the Settings dialog: a search field over a vertical list of pages on the left, and the open page (its heading, its "Reset page" when something on it changed, and its rows) on the right.

**When to use**
- File > Settings… (Ctrl+, / ⌘,), in a large `Dialog` with `className="cw-dialog--settings"`. One dialog for every page. Later work packages add pages through the editor's page registry and never draw their own frame.
- Not for a two- or three-field dialog (use `Dialog` with `.cw-row` rows) and not for a panel's own options (use `InspectorSection`).

**Anatomy**
- **The dialog.**
  - Title "Settings" with the description "Changes apply at once and are kept for next time." (`cw-note`).
  - `layer-width-lg` plus `layer-width-sm` wide, and at most 60% of the window tall. The page list scrolls and the open page scrolls; the dialog does not.
  - The footer holds `.cw-settings__status`, a `caption` line in `text-secondary` that a row's action writes to ("Recent projects cleared."), then Done (primary, `lg`).
- **`.cw-settings`**, two columns `space-4` apart:
  - `.cw-settings__side`: the `SearchField`, then `.cw-settings__nav`, a vertical tablist.
  - `.cw-settings__panel`: the open page.
- **The page list.** `nav-width` wide, so the longest page name and the search field fit on one line. A 1px `border-default` divider runs the full height between the list and the page, with `space-4` on each side of it. Groups, each with an optional `overline` heading over `.cw-settings__tab` items (an `icon-md` icon and the page name). The pages today:
  - **Preferences:** General, Appearance, Editing, Timeline, Playback, Media and import, Export, Saving and backups, Keyboard shortcuts, Notifications.
  - **Agents and AI:** Agents and MCP.
  - **This computer:** Cache and storage, Performance and hardware.
  - **Advanced**, alone, with no heading.
  - Extensions and Privacy and updates have no pages yet, so their headings are not shown.
- **The open page.**
  - `.cw-settings__head`: the heading in `title`, and "Reset page" (ghost, `sm`) at the end.
  - An optional `.cw-settings__note` (`caption`, `text-secondary`, `space-3` below).
  - An optional find field of its own (`.cw-settings__filter`), on a long page that asks for one: Keyboard shortcuts ("Find a shortcut").
  - `.cw-settings__rows` with the page's `SettingRow`s. Rows that name a section sit under an `overline` heading (`SettingsResultGroup`): Keyboard shortcuts groups its rows into "Preset and files", "Panels and workspaces" and "Other commands".
- **Searching.**
  - While a search shows results the panel is a named region ("Search results"), no page is selected, and the heading reads "Results for “x”".
  - `SettingsResultGroup`s (an `overline` heading and the rows) group the matching `SettingRow`s by page, with the match in `<mark>` (`marigold-subtle`).
  - With no match, `.cw-settings__nomatch` holds one `body` line, "No settings match “x”", and a Clear search button (`sm`).

**The consumer provides**
- `navLabel`, and the `search` node: a `SearchField` labelled "Search settings", focused on open, with the result count ("4 found").
- `groups` of pages (`id`, `label`, optional `icon`), `activeId` (`null` while searching) and `onSelect`.
- `heading`, optional `actions` (Reset page, only when needed), `resultsLabel`, and the rows as children.
- From the page registry, each page's group, order, icon, title, rows, and optional note, sections and find field.

**States**
- **A page tab:**
  - Default; hover (`surface-3`).
  - Selected: `marigold-subtle` wash and `marigold-text`. Selection is shown by the wash and the colour together, not colour alone.
  - Focus-visible: the shared focus ring.
- **Searching:** no tab is selected.
- **Reset page:** shown only while a setting on the open page differs from its default; it resets just those.
- **Deep link:** `openSettings(page, row)` opens the dialog on that row's page, brings the row into view, puts the focus on its control and highlights it (`data-highlighted`, `marigold-subtle`). Typing a search clears the highlight.
- **A page's find field:** filters only that page. With no match it shows "No shortcut matches “x”".
- **Confirming:** a row whose action needs a yes opens a second `Dialog` with Cancel and the action. The action is `danger` when it cannot be undone.
- Each opening starts afresh: an empty search, and the target's page or the first page.

**Keyboard & accessibility**
- The page list is a vertical `tablist`. Up and Down move between pages and open them, Home and End jump to the first and last, and Tab leaves the list for the page. The page is the `tabpanel` of its tab.
- The search field follows SearchField:
  - Esc clears the text first, and the open page comes back.
  - On an empty field, Esc hands focus to the selected page in the list, and the next Esc closes the dialog. While the field has the focus, Esc never closes the dialog.
- The search field is focused when the dialog opens. A result count is announced politely by the field.
- The footer's status line is a polite live region.

**Command mapping**
- Opening is the `app.open_settings` command (File > Settings…, Ctrl+,). `openSettings(page, row?)` goes to a page and a row.
- Nothing here is an engine command: the rows write preferences through main's store, and project settings have their own dialog.

**Do**
- Group pages as the catalog does (docs/reference/settings.md), and show a page only once one of its rows has shipped.
- Name pages in the person's words ("Saving and backups"), one noun phrase each.
- Keep the page's heading and its "Reset page" in the head, and nothing else.
- Give a long page a note and its own find field rather than splitting it into tabs.

**Don't**
- Don't nest tabs inside a page: one level of pages, with at most `overline` section headings over its rows.
- Don't make the dialog resizable.
- Don't add a second search beside the dialog's own, except a long page's find field, which filters only that page.
- Don't use marigold except for the selected page, the matches, a deep-linked row and the focus edge.
