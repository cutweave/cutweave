ColorLabels are the eight colours a person can give a clip or a marker, picked from a swatch row or a menu of names, and shown as the clip's header strip and the marker's pin.

**When to use**
- A person sorts their own material: takes to keep, b-roll, problems to fix. The colours mean only what that person decides.
- Picking a marker's colour in its Edit… dialog (the swatch row), or a clip's colour from its context menu (Color label ▸).
- Not for interface state of any kind (selection, status, agent work), and not as a clip's type colour.

**Anatomy**
- **The colours:** `label-red`, `label-orange`, `label-lime`, `label-green`, `label-teal`, `label-blue`, `label-purple` and `label-pink`, named Red, Orange, Lime, Green, Teal, Blue, Purple and Pink. The project stores the token's value (`#rrggbb`), the same in both themes, so a stored colour names its label again when a menu or dialog opens.
- **Swatch row** (`.cw-swatches`): a wrapping `radiogroup`, `space-1` apart, labelled by its row label ("Marker color").
  - Each `.cw-swatches__item` is a `label` holding a hidden radio `input` and a `.cw-swatches__chip`.
  - The chip is an `icon-lg` circle in its label colour, with a 2px `surface-2` ring and a 1px `border-default` outline.
  - Checked: the outline becomes 2px `text-primary`. Keyboard focus: 2px `focus-ring`.
- **Menu of names:** Color label ▸ in the clip's context menu, a submenu of radio rows: None, then the eight names. The row of the colour every target clip shares is checked; with mixed colours none is.
- **On a clip:** the canvas draws the label colour over the clip's 3px header strip. The clip's border and body keep its type's colours, and its name stays `text-primary`.
- **On a marker:** the marker's pin in the ruler takes its colour: a `space-2` wide rounded body with a point at the ruler's base line. A range marker's span shows as a `space-1` bar at `opacity-disabled`, and a chapter marker has a stem up the ruler.

**The consumer provides**
- The stored colour of each clip (`color_label`) or marker (`color`).
- The label names from the string catalog.
- The token values, read from the stylesheet of the app's document.

**States**
- **Swatch:** default, hover (pointer cursor), checked, focus-visible.
- **Marker with no colour.** The swatch row shows none checked, and the canvas draws the marker in `text-secondary` (marigold is the playhead, the one "here").
- **Clip menu rows:**
  - Off on a locked track, with the reason "Track is locked".
  - The colour goes to the target clips and their linked partners together.
  - None clears it.
- A proposed (agent) clip shows no label colour: its strip stays agent blue.

**Keyboard & accessibility**
- Each swatch is a radio named for its colour ("Teal"), with the same name as its tooltip. Arrow keys move through the row, as in any radio group.
- The menu says each colour as a word, with a radio check, so the choice never rests on colour alone.
- A label is never the only carrier of meaning on the timeline: the clip keeps its name and type, and the marker its name.

**Command mapping**
- Clip: Color label ▸ runs `item.set_label_color {items, color}` on the clips and their linked partners. Without `color` it clears the label.
- Marker: the Edit… dialog's Save runs `timeline.update_marker {id, label?, color?, duration?}` with only what changed, in one step.

**Do**
- Offer exactly the eight `label-*` tokens, named in words.
- Draw a clip's label on its header strip only, so the type colour still shows on the border and body.
- Keep a label's colour the same in both themes.

**Don't**
- Don't use a label colour for status, selection or anything the interface means.
- Don't offer marigold or agent blue as a label.
- Don't fill a whole clip or a marker's surroundings with a label colour.
