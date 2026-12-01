Icon draws one glyph of Cutweave's icon set, the Lucide icons the app uses plus the editor's own glyphs, on a 24-unit grid with a 1.75 stroke in the colour of the text around it.

**When to use**
- Every icon in the interface: in buttons, menu rows, chips, rows, tiles and clips. Use `<Icon name size>` from `@cutweave/ui`, never an import from `lucide-react` elsewhere.
- A Lucide icon the set lacks is added to `lucide-set.ts` (kebab-case name), so the gallery story stays complete. An editor mark Lucide does not have is drawn in `custom.tsx` on the same grid.
- Not for pictures of content (thumbnails, waveforms), the logo, or anything that needs more than one colour.

**Anatomy**
An `<svg>` on a `0 0 24 24` box: no fill, `currentColor` stroke at 1.75, round caps and joins, `focusable="false"`, `data-icon` and `data-size` attributes. Sizes come from tokens: `sm` = `icon-sm` (14 px, inside clips and chips), `md` = `icon-md` (16 px, panels and menus, the default), `lg` = `icon-lg` (20 px, toolbar and transport). In bundle previews the same is `.cw-icon`, `.cw-icon--sm` and `.cw-icon--lg`.
- **Lucide (ISC), 96 icons:** transport (`play`, `pause`, `skip-back`, `step-forward`, …), editing (`scissors`, `undo-2`, `redo-2`, `copy`, `trash-2`, `crop`, `move`), media (`film`, `image`, `music`, `audio-waveform`, `captions`, `type`, `folder`, `folder-open`), state (`lock`, `eye`, `volume-x`, `circle-alert`, `triangle-alert`, `circle-check`, `wifi-off`), navigation (`chevron-*`, `arrow-*`, `x`, `plus`, `check`), and `sparkles`, `bot` for AI.
- **Custom glyphs, 16:** `razor`, `ripple`, `roll`, `slip`, `slide`, `magnet` (tools and snapping); `keyframe-diamond`, `keyframe-diamond-filled`, `keyframe-diamond-half` (no key, key at the playhead, mixed); `ease-hold`, `ease-linear`, `ease-bezier`, `ease-spring` (interpolation); `mark-in`, `mark-out`; `proposal` (a dashed box with a tick, for agent proposals).

**The consumer provides**
`name` (a Lucide or custom name), optionally `size` (`sm`, `md`, `lg`; default `md`) and `label` (an accessible name, for the rare icon that means something on its own), plus any SVG attribute (`className`, `style`).

**States**
An icon has no states of its own; it takes the colour of its text. In practice: `text-secondary` in rows and menus, `text-primary` on hover, `marigold-text` in a pressed toggle or a set keyframe, `agent-text` for `sparkles`, `success` / `warning` / `danger` only beside a word, `text-disabled` in a disabled control. The filled keyframe glyphs fill with `currentColor`; a set star is filled by its control's CSS.

**Keyboard & accessibility**
Decorative by default: `aria-hidden` and never focusable. With `label` it becomes `role="img"` with that name. An icon-only button is named by the button (`aria-label`) and a tooltip, not by the icon. Icons never carry meaning by colour alone: a status icon comes with a word, a clip type icon with the clip's colour.

**Command mapping**
None. A command shows the same icon wherever it appears (its button, menu row and palette entry), with the same name.

**Do**
- Use `md` in panels and menus, `sm` in clips and chips, `lg` in the toolbar and transport.
- Keep `sparkles` for AI and agent actions only, in `agent-text`.
- Draw a new custom glyph on the 24-unit grid with round caps, in `currentColor` only.

**Don't**
- Don't use emoji or a second icon library.
- Don't give an icon a fixed colour or a fill of its own colour; it inherits.
- Don't scale an icon by any size but the three tokens.
