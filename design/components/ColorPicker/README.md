ColorPicker sets a color that is drawn into the video: a well in an inspector row opens a popover with a color field, hue and opacity bars, a hex field, an eyedropper and your recent colors. For a text fill it also edits a gradient's stops.

**When to use**
- Every color of a text style: the fill (solid, linear or radial), each outline, shadow and glow, and the background box ([TextInspector](../TextInspector/README.md), [EffectStack](../EffectStack/README.md)). Later, any content color: caption styles, shapes, generators.
- Not for a clip's or marker's label color: that is one of eight fixed colors, picked with [ColorLabels](../ColorLabels/README.md).
- Not for interface colors, which are tokens.

**How it relates to ColorLabels**
- ColorLabels organizes the project: eight fixed colors that mean what the person decides, the same in both themes, and never drawn into the video. ColorPicker picks any color that is drawn into the video.
- They share the swatch chip (an `icon-lg` circle with a 2px `surface-2` ring and a 1px `border-default` outline) and how a row of swatches works from the keyboard.
- The label colors are never offered as the picker's swatches, and the picker never sets a label.

**Anatomy**
- **Well** `.cw-colorwell`: a `control-sm` square (`surface-2`, `border-control`, `radius-sm`, `space-0-5` inset) holding the color over a transparency checker.
  - In a row, it sits before a hex TextField and the pair is `field-width` wide (`.cw-colorfield`), so it lines up with the column. A translucent color shows its opacity inside the field, where a unit goes ("60%").
  - A gradient well (`.cw-colorwell--gradient`) is a bar across the whole `field-width`, with no hex field.
- **Popover** `.cw-colorpicker`: `layer-width-sm` wide, `space-3` padding and gap, `surface-2`, `radius-md`, `shadow-popover`. Like the [FontPicker](../FontPicker/README.md), it drops from its row over the inspector, right edges aligned, and flips above the row near the window's bottom, so the Preview stays in view.
  - **Stops** (a gradient fill only): the ramp, `control-sm` tall over a checker, with a handle under it for each stop. A handle is a `space-3` square in its color with a 2px `surface-2` ring; the selected stop has a 2px `marigold` outline. Under the ramp: Location (a NumberScrubber, "50%"), Reverse stops (`arrow-left-right`) and Remove stop (`minus`).
  - **Field:** saturation across, brightness down, 3 × `space-12` tall, `radius-sm`. Its thumb is a ring with a 1px `overlay-guide-shadow` edge, so it reads on any color.
  - **Hue bar** and **opacity bar**: `space-3` tall, `radius-full`, each with a round knob. The opacity bar runs over the checker.
  - **Fields:** the eyedropper (`pipette` IconButton), the hex TextField ("#E8833A", `numeric`) and opacity as a NumberScrubber ("100%").
  - **Recent:** a caption heading, then up to 10 swatch chips, newest first.
- The component draws the field and the hue bar from numbers, on a canvas. No color is written into the stylesheet.

**The consumer provides**
- `value`: a color (`#rrggbb` or `#rrggbbaa`), or for a fill a `Fill` (solid, linear or radial), or "mixed".
- `allowGradient` (the fill only), `onPreview` while dragging, `onCommit` and `onCancel`.
- The recent colors: a preference, per person, across projects.
- The well's accessible name, with its row ("Outline 1 color").

**States**
- **Well:** default; hover (`surface-3`); open (`marigold` edge); focus-visible; mixed (a dash on `surface-2`, and the hex field's placeholder "Mixed"); disabled on a locked track.
- **Translucent colors** show over the checker in the well, the chips, the stops and the opacity bar.
- **Stops:**
  - selected (marigold outline); dragging (the ramp follows);
  - 16 stops: the ramp adds no more, and its tooltip says "At most 16 stops";
  - 2 stops: Remove stop is disabled, with the reason "A gradient needs 2 stops".
- **Eyedropper:** while it picks, the pointer is a crosshair; Escape cancels.

**Keyboard & accessibility**
- The well is a button with `aria-haspopup="dialog"`, named with its row and value ("Fill color #FFFFFF"). The popover is a dialog, and focus starts in the hex field.
- The field is a two-axis slider: the arrow keys move saturation and brightness by 1%, with Shift by 10%. The hue and opacity bars are sliders (Left and Right, Shift for 10).
- **Stops:** each handle is a slider in the tab order (`aria-valuetext` "Stop 2 of 3, 50%, #E06AA0"). Left and Right move it, Delete removes it, and Enter on the ramp adds a stop in the middle.
- The hex field takes 3, 6 or 8 digits, with or without "#". A bad value gets the TextField's invalid state and "Not a color. Try #FF8800 or FF8800CC.".
- Escape closes the popover. Every color is also written as hex, so no choice rests on color alone.

**Command mapping**
- **Dragging** in the field, a bar or a stop: one `gesture` transaction of `text.set_style{item, patch}` updates, committed on release as one undo step ("Change fill", "Change outline color").
- **Typing a hex value or clicking a recent color:** one undoable command, applied at once.
- **Fill patches:** `{fill:{kind:"solid", color}}`, `{fill:{kind:"linear", angle, stops}}` or `{fill:{kind:"radial", center, radius, stops}}`. An outline, shadow, glow or box color goes in its list or object (lists replace).
- **Characters selected on the canvas:** a solid color goes through `text.set_run_style{item, start, end, patch:{fill}}`. A gradient always applies to the whole text, because per-run gradients are not drawn.
- **Eyedropper:** Chromium's EyeDropper picks one pixel of the screen, the Preview frame included, and its sRGB value becomes the color.

**Do**
- Write every color as hex too.
- Keep the picker over the inspector, so the frame stays in view while you drag.
- Keep recents personal and short.

**Don't**
- Don't preset the swatches with marigold, agent blue or the label colors: they mean something in the interface.
- Don't put the gradient type inside the picker. It is the Fill section's Type row, visible without opening anything.
- Don't use the browser's `<input type="color">`.

**Preview**
The field, the hue bar, the swatches and the text colors are drawn with the label tokens and with interface tokens forced to the dark theme, as stand-ins for content colors and for the spectrum the component draws.
