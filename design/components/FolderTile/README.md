FolderTile is a folder in the media bin, drawn as a tile of the same grid as the asset tiles: a folder glyph where the thumbnail would be, the name and how many items it holds.

**When to use**
- Folders of the media bin, in the grid or the list layout, above the assets of the open folder.
- In search results across the whole bin, with the folder's path under its name.
- Not for an asset (AssetTile), a collection (a row of the bin's sidebar) or a place in the path (MediaBreadcrumb).

**Anatomy**
`.cw-foldertile` (`surface-2`, `border-subtle`, `radius-md`, `space-2` padding and gap) > `.cw-foldertile__glyph` (a 16:9 `surface-3` block, `radius-lg`, holding the `folder` icon at `icon-lg` in `text-secondary`) > `.cw-foldertile__body` with `.cw-foldertile__name` (`body-strong`, one line, ellipsis) and `.cw-foldertile__meta` (`caption`, `text-secondary`) holding the optional `.cw-foldertile__path` ("Media / Day 1") and the count in `numeric` ("12 items", "1 item", "Empty"). A visually hidden word ("Folder, ") is read before the name. While renaming, the name is an `InlineRename` field.

**The consumer provides**
`name`, `countLabel` (already worded), `kindLabel` ("Folder"), and optionally `selected`, `active` (the one tile in the tab order), `dropTarget`, `renaming` with `renameLabel` ("Folder name"), `onRename` and `onCancelRename`, `path`, and any attribute of a `div` (the bin adds the click, double-click and drag handlers and the drop zone).

**States**
Default; hover (`surface-3`); selected (`aria-selected="true"`: `marigold-subtle` fill, marigold edge, glyph in `marigold-text`); focus-visible (`focus-ring`, offset by `border-thick`); drop target (something dragged from the bin is over it: dashed marigold edge, `marigold-subtle` fill, the `folder-open` glyph in `marigold-text`); renaming (the name becomes an `InlineRename` field and the tile is a `group`, not an option, while it holds the field); with path (search results).

**Keyboard & accessibility**
An `option` of the bin's listbox, with `aria-selected` and a roving tab stop shared with the asset tiles: the arrows move through folders and assets as one list. Enter or a double-click opens the folder; F2 renames it; Backspace or Alt+Up goes to the parent folder (all from the bin's keymap, so a rebinding applies). The glyph is decorative; the hidden kind word and the name are what a screen reader hears.

**Command mapping**
A drop on the tile moves the dragged tiles into it, as one undo step: `media.move {media, folders, to, on_conflict: "rename"}`. Renaming sends `media.rename_folder {folder, name}`; New folder is `media.create_folder`, Delete folder `media.delete_folder`. Opening a folder is a view change of the bin, not a command.

**Do**
- Keep folder tiles in the same grid, width and rhythm as asset tiles.
- Word the count with its noun ("1 item", "12 items", "Empty").
- Show the path only where folders from several places are mixed (search results).

**Don't**
- Don't give folders colours or icons of their own.
- Don't use marigold except for the selection and the drop state.
- Don't block a drop on a name clash; the engine renames and a toast says so.
