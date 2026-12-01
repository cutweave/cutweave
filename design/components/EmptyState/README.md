EmptyState fills a panel that has nothing to show yet: an icon, a line saying what will appear here, a line saying how to get it there, and sometimes the first action.

**When to use**
- A panel or view with no content yet: the media bin before an import, a folder or collection with nothing in it, the graph editor with no animated property, a library tab that is not filled yet.
- A search or filter that matches nothing, with the way back.
- The dock when every panel is closed.
- Not for errors (use a `Toast` or a banner) or for loading (use `JobProgress` or the panel's own progress).

**Anatomy**
`.cw-empty` is a centred column, at most `layer-width-sm` wide, padded `space-6` by `space-4`, with `space-2` between its parts:
- `.cw-empty__icon`: an `icon-lg` icon in `text-muted`. In the `agent` tone (AI Studio) it is `agent-text`.
- `.cw-empty__title`: one line in `body-strong`, `text-primary`.
- `.cw-empty__body`: the next step in `body`, `text-secondary`.
- Optional actions under them:
  - In the dock: `.cw-dock-empty__actions`, a row `space-2` apart and `space-3` below the text.
  - In the media bin: `.cw-media__empty-actions`, a wrapping row `space-2` apart and `space-2` below the text, with `sm` buttons.

**The consumer provides**
An icon, the title, the body, the tone (`neutral` by default, `agent` only on an AI surface), and any action buttons as children.

**States**
- Static: it has no hover or focus of its own; its buttons have theirs.
- The copy changes with the reason it is empty, for example:
  - Media bin, nothing imported: "No media yet" / "Drop video, audio or images here, or press Ctrl+I to import."
  - An empty folder: "This folder is empty" / "Drag media here, or import into it."
  - A search with no match: "No media matches "harbor"" / "Check the spelling, or loosen the filters.", with Clear search and Clear filters for whichever applies.
  - The dock with every panel closed: "Every panel is closed" / "Reopen the panels you had, or start again from the default layout.", with Reopen panels (primary) and Reset layout.

**Keyboard & accessibility**
- The title and body are plain paragraphs, read in order. The icon is decorative.
- Actions are ordinary buttons in the tab order.
- The dock's empty state is a context-menu surface (Shift+F10 or the Menu key).

**Command mapping**
- EmptyState itself dispatches nothing. Its actions run their own commands:
  - Reopen panels: `workspace.reopen_panels`. Reset layout: `workspace.reset_layout`.
  - Clear search and Clear filters reset the media bin's own search and filters (view state, not undo steps).

**Do**
- Say what will appear here, then the first step, in the person's words.
- Name a shortcut when it is the quickest way in ("press Ctrl+I to import").
- Give at most one primary action.

**Don't**
- Don't use `display` type inside a panel's empty state; that is for the welcome screen and the empty project.
- Don't use agent blue except on an AI surface.
- Don't apologise or explain the system; say what to do next.
