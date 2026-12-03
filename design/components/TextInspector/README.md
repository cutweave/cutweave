TextInspector is the Inspector for a text item: its words first, then its look from font to background box, then the placement every item shares. WP-3A.07 builds it as the schema-driven inspector with custom controls. Its preview is the full-screen mock of text editing for the product owner's review.

**When to use**
- One or more text items selected, on the timeline or in the Preview. With text items and clips selected together, only the shared sections show (Transform, Compositing, Timing).
- Not for captions (WP-3E) or compositions (their props inspector, WP-3B.05).

**Anatomy**
- **Head** `.cw-tinsp__head`: the `type` icon in `clip-graphics`, the item's name (or the start of its words) in `heading`, and a More IconButton (`ellipsis`) with the item's menu: Edit text, Copy style, Paste style and Reset to Title style (the built-in it started from). Save as preset… joins the menu with WP-3C.05.
- **Scope line** `.cw-tinsp__scope`, only when it is needed (`label`, `text-secondary`):
  - "2 texts selected. Mixed values stay as they are until you change them."
  - "5 characters selected. Font, color and case apply to them; the rest applies to the whole text."
- **Sections:** InspectorSections, in the order below. Every row is a SchemaForm row: the label (`label`, `text-secondary`), the control at `field-width`, then **one trailing slot** (`control-sm`) for the KeyframeToggle of an animatable row or the reset button of a changed one. Every control in the column ends on the same edge. Rows are `control-sm` tall and `space-2` apart.

| Section | Row | Control | Notes |
|---|---|---|---|
| Text | (words) | TextArea, the whole row wide | The one control wider than `field-width`. Two lines; it grows by its corner. |
| | Style | Select `--sm`: Title, Subtitle, Body | "Custom" once the item has its own copy. Presets join this list later (WP-3C.05). |
| Font | Family | [FontPicker](../FontPicker/README.md) trigger | |
| | Weight | Select: the family's faces by name (Regular, Medium, Semibold, Bold, Extra bold, Black), with "… italic" where the family has one | Stores `weight` and `italic`. |
| | Case | Select: As typed, Uppercase, Lowercase, Capitalize words | |
| Size and spacing | Size | NumberScrubber ("96 px") and KeyframeToggle | Reference pixels ([TextStyles](../TextStyles/README.md)). |
| | Letter spacing | NumberScrubber ("0%", of the size) and KeyframeToggle | Stored in em: 5% is 0.05 em. -100% to 1000%. |
| | Line height | NumberScrubber ("120%") and KeyframeToggle | Stored as a multiple: 120% is 1.2. 10% to 1000%. |
| Alignment | Align | SegmentedControl, icons with tooltips: left, center, right, justify | |
| | Vertical | SegmentedControl, icons with tooltips: top, middle, bottom | Disabled while the box height is automatic, with the reason "Set a box height to align vertically". |
| | Box | Two NumberScrubbers, W and H, in % of the canvas; "Auto" when unset | W is the wrap width. The Preview's side bars set it too. |
| | Auto-fit | Select: Off, Shrink text, Grow box | |
| | Direction | Select: Auto, Left to right, Right to left | |
| Fill | Type | SegmentedControl: Solid, Linear, Radial | |
| | Color (solid) | [ColorPicker](../ColorPicker/README.md) well and hex field | No KeyframeToggle yet: a color has no keyframe property (#381). |
| | Colors (gradient) | Gradient well; opens the stops | |
| | Angle (linear) | Angle dial and NumberScrubber ("90°") | Clockwise from left to right. |
| | Center (radial) | NumberScrubbers X and Y, % of the box | |
| | Radius (radial) | NumberScrubber, % of the box's larger side | |
| Outline | | [EffectStack](../EffectStack/README.md), up to 8 | |
| Shadow | | EffectStack, up to 8 | |
| Glow | | EffectStack, one | |
| Background | Color | ColorPicker well and hex field, opacity inside it | The header adds the box (`plus`) or removes it (`minus`). |
| | Padding | NumberScrubber, px | |
| | Corners | NumberScrubber, px (the corner radius) | |
| | Shape | SegmentedControl: One box, Per line | |
| Transform | Position, Scale, Rotation, Anchor | As for clips | Shared with clips. |
| Compositing | Opacity, Blend mode | As for clips | |
| Timing | Name, Start, Duration | As for clips | Collapsed by default. |
| Track | | As for clips | Collapsed by default. |

- Crop and Flip are not shown for text: the renderer ignores them (#376).
- An empty Outline, Shadow, Glow or Background section is its header with Add; everything else starts expanded. Sections remember being collapsed per workspace, as today.
- The previous and next keyframe arrows of a SchemaForm row do not fit the single trailing slot. On these rows, Alt+Left and Alt+Right reach them, as the shortcut labels already say.

**Selected characters**
- While characters are selected on the canvas ([TextEditOverlay](../TextEditOverlay/README.md)), Family, Weight, a solid Color and Case style those characters, and show their values (mixed when the selection crosses runs).
- Every other row applies to the whole text. Per-run size, letter spacing, outlines and shadows are stored but not drawn (#375), so the inspector does not offer them per run.
- With only a caret and no selection, every row applies to the whole text.

**Add text (the Text tab)**
- The asset browser's Text tab starts with **Add text**: three cards, Title, Subtitle and Body (`.cw-addtext__card`). Each card shows a sample of its built-in style on a dark ground, its name, and its font and size ("Inter · 96 px").
- A click (or Enter) adds that style at the playhead, on the first free text track, lasting Settings > Editing > Duration of new text (5 s). The new item is selected and opens in editing with its words selected, so typing replaces them.
- Drag a card to the timeline to place it at a time and track, or onto the Preview to place it at a point.
- Card states: default, hover (`surface-3`, and a `plus` appears), focus-visible, and disabled with "Open a project to add text".
- Text presets (WP-3C.05) and text animations (WP-3C.02) are added to the same tab later, as groups below Add text. They are not designed here.

**The consumer provides**
- The selected text items (`text.get`), the font list (`font.list`), the playhead time (for keyframe states), the canvas size (for the box in % and for the effect reach), and the canvas selection while editing (`start`, `end`).
- The editor's transaction helpers: a `gesture` for a drag, a `batch` for a typed value, one transaction for several items.

**States**
- One item; several items (mixed values); characters selected (scoped rows); locked track (every control disabled and the note "Track is locked", as for clips).
- A built-in style or the item's own copy (the Style row says "Custom").
- An animated row: the KeyframeToggle's states, and the label in `marigold-text` as in SchemaForm.
- A missing font (FontPicker) and a clamped effect (EffectStack).
- **Mixed values:**

| Control | When the items differ |
|---|---|
| NumberScrubber | "—" in `text-muted`. A drag or a typed value sets every item to the same value. |
| Select, FontPicker | The placeholder "Mixed"; the list ticks nothing. |
| SegmentedControl | No segment checked. |
| ColorPicker well | A dash; the hex field's placeholder is "Mixed". |
| Fill type | No type checked, and the rows under it hidden until you pick one. |
| EffectStack | "Different on each text."; Add replaces every item's list. |
| TextArea | Disabled, with the placeholder "2 texts. Select one to edit its words." |

- Changing a mixed control sets the same value on every selected item, as one undo step.

**Keyboard & accessibility**
- Every control has an accessible name with its row and, where it helps, its subject: "Font size", "Fill color #FFFFFF", "Align center". Icon-only segments have a tooltip with the same name.
- The tab order follows the sections; a collapsed section's controls are skipped.
- A mixed value is announced as "mixed".
- A double-click on a row's label resets that row, as in InspectorSection.

**Command mapping**

| Rows | Command |
|---|---|
| Text | `text.set_content{item, runs}`, on blur or Ctrl+Enter |
| Style | `text.set_style{item, style_name, patch:{}}`: starts again from that built-in |
| Font, Case, Alignment (not Box), Fill, Outline, Shadow, Glow, Background | `text.set_style{item, patch}`: a merge patch; lists replace |
| Family, Weight, a solid Color and Case, with characters selected | `text.set_run_style{item, start, end, patch}` |
| Size, Letter spacing, Line height | `item.set_props` on `text.size`, `text.letter_spacing` and `text.line_height`, like a clip's transform: a keyed row edits the key at the playhead. The KeyframeToggle runs the `keyframe.*` commands. |
| Box | `text.set_box{item, box:{width, height}}`, always with both sides: a side left out becomes automatic |
| Transform, Compositing, Timing, Track | As for clips |

- A drag is one `gesture` transaction, one undo step named for its row ("Change font size"). A typed value is one `batch`. Several items are edited in one transaction, one `text.set_style` per item, because the text commands take one item.
- Keying size, letter spacing or line height of an item with a built-in style gives it its own copy, as `text.set_style` does.

**Do**
- Keep every control of the column at `field-width`, with units inside the field ("96 px", "120%").
- Say what applies to what: the scope line when characters or several items are selected.
- Show the effect reach where the engine clamps.

**Don't**
- Don't show Crop or Flip for text, or per-run controls the engine does not draw.
- Don't add a second trailing control to a row; use the row's menu.
- Don't color a section to say it is in use: an empty section is its header with Add.

**Building it (WP-3A.07)**
- The Storybook story #342 asks for (the built-in styles rendered) needs a build, so WP-3A.07 adds it with the components.
- **Fonts in the renderer.** The FontPicker rows and the Add text samples need each family's face in the renderer, which cannot read font files. A main-process protocol that serves the catalog's font bytes (apps/desktop) is outside WP-3A.07's Area; the integrator splits it out, or WP-3A.07 falls back to the interface font with the family's name.
- **Icons to add to the Lucide set** (`lucide-set.ts`): the four text-alignment icons (left, center, right, justify), the three vertical-justify icons (start, center, end) and `pipette`, under the names the pinned Lucide version uses. The rest (`type`, `eye`, `eye-off`, `grip-vertical`, `plus`, `minus`, `ellipsis`, `lock`, `monitor`, `folder-plus`, `loader-circle`, `triangle-alert`, `arrow-left-right`) exist.
- **Component additions:** NumberScrubber gains an "Auto" placeholder for an unset optional value; SegmentedControl a mixed state (nothing checked) and a full-width layout in a row; Select a missing state with a warning icon.
- **Hiding a layer** needs a `visible` flag in the project format (see EffectStack). The product owner chose to add it (2026-12-03); WP-3A.08 adds it before this is built.
- **Typing session:** gestures cancel after 30 s without updates, so the overlay re-sends its last update while you pause ([TextEditOverlay](../TextEditOverlay/README.md)).
- **User flows (ADR-0018):** add a title from the Text tab, type, change its font, color and outline, undo three times; edit on the canvas with an input method; two texts selected with mixed values.

**Preview**
The preview is the full-screen mock for the owner: the short-form workspace at 1440 × 900 in the dark theme, with a strip above the app to switch between three states (the font picker open while a title is being edited, the gradient editor, and two texts selected). Footage, the title's words and the font faces are stand-ins drawn with tokens, HTML text and locally installed fonts, not the engine's output. Opened directly from the repo, the file loads `design/tokens.css` and `design/components/bundle.css` itself.
