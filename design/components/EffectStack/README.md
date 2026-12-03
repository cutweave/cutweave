EffectStack edits a list of stacked effects on text: its outlines, its shadows and its glow. Each layer is a compact row that you can expand, hide, reorder and remove; the section's header adds one.

**When to use**
- The Outline, Shadow and Glow sections of the text inspector ([TextInspector](../TextInspector/README.md)). Later, the strokes and shadows of caption styles (WP-3E).
- Not for the background box, which is one object with its own rows. Not for a clip's effects, which are a different list.

**Anatomy**
- **Section header:** the InspectorSection toggle ("Outline"), then an Add IconButton (`plus`, tooltip "Add outline"). An empty section is collapsed to its header; adding a layer opens it.
- **List** `.cw-fx`: rows `space-1` apart, with the front-most layer on top.
- **Row** `.cw-fx__row`: `control-md` tall, `surface-2`, `border-subtle`, `radius-sm`. From left to right:
  - the grip (`grip-vertical`, `text-muted`) to drag the row;
  - the visibility IconButton (`eye`, or `eye-off` while hidden);
  - the summary button: a color chip (`icon-md`, `radius-xs`, over the transparency checker), the summary in `label`, a `triangle-alert` in `warning` when the engine clamps the layer, and a `chevron-down`;
  - Remove (`minus`).
- **Summaries:**
  - Outline: width, corners and position, "6 px · Round · Behind".
  - Shadow: distance and angle, then blur, "4 px at 90° · Blur 8 px".
  - Glow: radius and intensity, "Radius 24 px · 100%".
- **Expanded body** `.cw-fx__body`: the layer's own rows under its card, indented behind a `border-subtle` rule. The controls keep the column's right edge (`field-width` plus one trailing slot), like every inspector row.
  - Outline: Color (ColorPicker well and hex), Width (NumberScrubber, px), Corners (SegmentedControl: Miter, Round, Bevel) and Position (SegmentedControl: Behind, Over).
  - Shadow: Color (its opacity inside the field), Angle (dial and NumberScrubber, °), Distance (px) and Blur (px).
  - Glow: Color, Radius (px) and Intensity (NumberScrubber; 100% is a plain halo, up to 400%).
- **Dragging:** the row lifts (`surface-3`, `shadow-drag`) and a `border-thick` `marigold` line marks where it will land.

**New layers**
- An outline: 6 px, round, black, behind.
- A shadow: 2 px at 90°, blur 8 px, black at 60%, the built-in styles' own shadow.
- The glow: radius 16 px, white, 100%.

**Order**
- The top row is drawn in front. The engine draws its list first to last, so the stack shows the list reversed: the first entry of `strokes` is the bottom row.
- An outline set to Over is always drawn over the fill, and one set to Behind always under it, wherever its row sits. The order decides which outline is in front of which.
- Shadows are drawn under everything except the box. The glow is drawn over the shadows and under the outlines.

**Limits**
- At most 8 outlines and 8 shadows. At 8, Add is disabled with the tooltip "At most 8 outlines". There is one glow: Add hides once it exists.
- An outline width, shadow blur or glow radius beyond the effect reach, 0.163 em of the size (15.7 px on 96 px type), is clamped by the engine without a word (#378). The row says it: a warning icon after the summary, and in the body "Drawn at 15.7 px, the most this size allows."
- **Hiding needs a model change.** Outlines, shadows, the glow and the box have no `visible` flag in the project format yet. The product owner chose to add it (2026-12-03): WP-3A.08 adds the flag with ADR-0065, and the eye ships with WP-3A.07.

**The consumer provides**
- The kind (`outline`, `shadow` or `glow`), the layers or "mixed", and the item's size, from which the row works out the reach.
- `onChange(list)` with the whole list, and `onPreview(list)` while a value is dragged.

**States**
- **Empty:** the header with Add.
- **Rows:** collapsed (chevron turned -90°) or expanded; hidden (eye-off, summary in `text-secondary`, chip at `opacity-disabled`); clamped (warning); dragging (lifted, with the drop line).
- **At the limit:** Add disabled, with its reason.
- **Mixed:** several selected items with different lists. The body says "Different on each text.", and Add replaces every item's list with one new layer.
- **Locked track:** the rows read only; no grip and no buttons.

**Keyboard & accessibility**
- The stack is a list. Each row is a list item named by its summary ("Outline 1, 6 px, round, behind").
- The summary button has `aria-expanded` and controls its body.
- Alt+Up and Alt+Down move the focused row, and a live region says where it went ("Outline 2 moved to the top"). The grip is named "Reorder outline 1"; dragging is never the only way.
- The eye is a button named for what it does, "Hide outline 1" or "Show outline 1", not a pressed toggle, so a hidden layer never turns marigold. Remove is "Remove outline 1"; Delete on a focused row does the same.
- After Add, focus moves to the new row's first control.

**Command mapping**
- Every change sends the whole list: `text.set_style{item, patch:{strokes:[…]}}`, `{shadows:[…]}`, `{glow:{…}}`, or `{glow:null}` to remove the glow. Lists replace.
- Dragging a value in an expanded row: a `gesture` transaction whose updates replace each other, one undo step on release ("Change outline width").
- Add, Remove and a reorder are one undo step each ("Add outline", "Remove shadow", "Reorder outlines").
- **Several items:** one transaction, one `text.set_style` per item.
- **Shadow angle and distance** are stored as `offset`: x = distance × cos(angle), y = distance × sin(angle), with +y down. 0° points right and 90° down, clockwise like a gradient's angle.
- Per-run outlines and shadows are not drawn (#375), so the stack always edits the whole item, even while characters are selected on the canvas.

**Do**
- Keep a collapsed row readable on its own: the summary says what the layer does.
- Say where the engine clamps.
- Open a new layer expanded, so its values are in reach.

**Don't**
- Don't number the layers in the summary; the order is the position in the list.
- Don't let a hidden layer look removed: it keeps its row, dimmed.
- Don't use marigold except for the drop line and focus.
