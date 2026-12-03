TextStyles describes a text item and its look as the engine draws them today (WP-3A.01 to 3A.05): the words, one style for the whole item, and the effects that style stacks. Every text surface reads from it: the Text tab's Add text cards, the [TextInspector](../TextInspector/README.md), the [TextEditOverlay](../TextEditOverlay/README.md) and anything that draws a sample.

**When to use**
- Before designing a control for text: what a value means, its range, and what the engine does with it.
- When a card, thumbnail or sample has to show a text style.
- The three built-in styles are the starting looks of Add text: Title, Subtitle and Body.
- Not the interface's own type, which uses the type tokens only. Not captions (WP-3E), text animations (WP-3C.01 to 3C.04) or presets (WP-3C.05).

**Anatomy: a text item**
- **On the timeline:** a clip on a text track, in the graphics family (`clip-graphics` strip and border, `clip-graphics-body` behind the label) with the `type` icon. Its label is its name, or the start of its words.
- **Words:** runs of characters, with `\n` for a line break, up to 20,000 characters. A run can carry its own overrides:
  - Drawn per run: font, solid color and case.
  - Stored but not drawn yet: size, letter spacing, outlines and shadows (#375).
- **Style:** either a built-in style by name (`title`, `subtitle`, `body`) or the item's own copy. The first change to a built-in-styled item gives it its own copy, which no longer follows the built-in.
- **Box:** the rectangle the words wrap and align in, in canvas units (1.0 is the canvas width across, the canvas height down). Either side can be automatic: as wide, or as high, as the words.
- **Placement:** the transform, opacity and blend mode a clip has. Crop and flip are ignored for text (#376), so text surfaces do not offer them.

**Units and sizes**
- Sizes, widths, offsets, blur and padding are **reference pixels**: pixels of a canvas whose shorter side is 1080. The engine scales them by the shorter side ÷ 1080, so a style takes the same share of the frame at every resolution and in every aspect (#327, decided by the product owner on 2026-12-01).

  | Canvas | Scale | A 96 px title draws at |
  |---|---|---|
  | 1920 × 1080 (16:9) | 1 | 96 px |
  | 1080 × 1920 (9:16) | 1 | 96 px |
  | 1080 × 1080 (1:1) | 1 | 96 px |
  | 1280 × 720 | 0.667 | 64 px |
  | 3840 × 2160 (4K) | 2 | 192 px |

- Size is 1 to 4000 px. Letter spacing is in em, -1 to 10. Line height is a multiple of the size, 0.1 to 10.
- Interfaces show these numbers as they are stored ("96 px" means 96 reference pixels), the same numbers an agent reads and writes over MCP.

**The built-in styles** (`builtin_styles()` in `cutweave-model`)

| | Title | Subtitle | Body |
|---|---|---|---|
| Font | Inter, weight 800 | Inter, weight 600 | Inter, weight 400 |
| Size | 96 px | 56 px | 40 px |
| Line height | 1.2 | 1.2 | 1.3 |
| What it is for | A large bold title | A medium line under a title | Regular running text |

All three share the rest of the default style: a white solid fill, one soft shadow (0, 2 px offset, 8 px blur, black at 60%), no outline, glow or box, letter spacing 0, centered both ways, case as typed, no auto-fit, direction from the first strong character.

**Effects, as built**

The pass draws every glyph layer by layer, in this order: background box, shadows (in list order), glow, outlines behind the fill (in list order), fill, outlines over the fill. A layer finishes every glyph before the next starts, so one letter's shadow never lands on its neighbour's fill. Everything is premultiplied and composited in linear light; preview and export draw the same pixels.

- **Fill.** One of three kinds.
  - Solid: one color, with alpha. The model can animate it, but it has no keyframe property yet, so no command can key it (#381).
  - Linear gradient: an angle in degrees, clockwise from left to right, and 2 to 16 stops.
  - Radial gradient: a center in box units (0.5, 0.5 is the middle), a radius as a fraction of the box's larger side, and 2 to 16 stops.
  - Gradients run over the text box, not each letter, and blend in sRGB as design tools do. Per run, only a solid color is drawn.
- **Outline.** Up to 8, each with a width, a corner style, a color and a position.
  - Corner styles: miter (sharp), round or bevel (cut off).
  - Position: behind the fill (it grows outward only) or over it (it also eats into the letter).
  - Miter corners sharper than a right angle come out cut (a limit of about 1.2), and a faint two-pixel speckle can show in a tight notch such as an "E" with a 14 px miter outline (#382). Round and bevel have neither.
- **Shadow.** Up to 8, each with an offset (+y is down), a blur and a color whose alpha is its strength. The blur is a soft ramp over twice its radius, not a Gaussian.
- **Glow.** At most one: a radius, a color, and an intensity from 0 to 4 (1 is a plain halo). It falls off with the square of the distance from the edge.
- **Background box.** At most one: a color, padding, a corner radius, and either one box behind all lines or one per line (a "pill" behind each).
- **The effect reach (#378).** An outline width, a shadow blur or a glow radius reaches at most 0.163 em from the edge (15.7 px on 96 px type). A wider value is clamped without a word. The box and shadow offsets are not limited.

**Not drawn yet** (each is filed)
- Per-run size, letter spacing, outlines and shadows (#375).
- Crop and flip (#376).
- Color emoji and bitmap glyphs: skipped (#377).
- Text in the CPU reference renderer, used when no GPU opens (#325).
- Variable-font axes other than weight: the glyph atlas keys only `wght`.

**The consumer provides**
A surface that shows a style reads the resolved style (`text.get`, `text.list_styles`) and the item's words. A sample outside the Preview (an Add text card, later a preset card) is drawn on a dark ground in both themes, because the style is made for video.

**States**
A style has no interface states of its own. Its surfaces add them: selected and editing in the Preview ([TextEditOverlay](../TextEditOverlay/README.md)), mixed values in the inspector ([TextInspector](../TextInspector/README.md)), a missing font ([FontPicker](../FontPicker/README.md)).

**Keyboard & accessibility**
- A sample is an image of words: its accessible name is the style's name ("Title style"), not the sample words.
- The words of a text item are real text everywhere the interface shows them (the clip label, the inspector's Text field), so a screen reader reads them.

**Command mapping**
- `text.add{text, style_name?, style?, box?, at?, duration?}` adds an item. `style_name` picks a built-in; `style` patches it.
- `text.set_style{item, patch, style_name?}` changes the look with a merge patch. A list (`strokes`, `shadows`) replaces the whole list; `null` clears `glow` or `background`.
- `text.set_run_style{item, start, end, patch}` styles characters `start` to `end`.
- `text.set_box{item, box}` sets the box; `text.set_content{item, text|runs}` the words.
- `text.list_styles` lists the built-ins; `text.layout{item, time?}` gives glyph, word and line boxes in canvas pixels.

**Do**
- Show sizes in reference pixels, as stored, with the unit ("96 px").
- Warn where the engine clamps (an outline, blur or glow beyond 0.163 em) instead of letting the number lie.
- Draw samples on a dark ground in both themes, with the style's own colors.

**Don't**
- Don't draw text samples with interface tokens or the interface's fonts in the product; a sample uses the style's own font and colors. (This spec's preview does, as a stand-in: it cannot load the fonts.)
- Don't offer a control for something the engine does not draw (per-run size, crop, flip) without saying so.
- Don't use marigold or agent blue as a text color in a sample: those colors mean "here" and "agent" in the interface around it.

**Preview**
The preview draws the built-in styles and each effect with SVG as a close stand-in, not the engine's output: Instrument Sans stands in for Inter when Inter is not installed, and the blur, glow and miter corners are the browser's, not the shader's. Text colors come from interface tokens forced to the dark theme, because content colors are never tokens. The 16:9 and 9:16 frames use the same numbers (title 96, subtitle 56, body 40) on canvases whose shorter side is 1080, which is the #327 rule in action.
