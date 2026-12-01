RadioGroup picks one value from a short set shown all at once, one radio a line, drawn by the design system instead of the browser's radios.

**When to use**
- 2 to about 5 choices that each need a few words or an icon, where seeing them all helps: how pasted keyframes land, what a marker covers, a colour label (as swatches).
- Use SegmentedControl when the choices are short enough for one line, and Select when the set is long or the row has no room.
- Never the browser's `<input type="radio">` drawn by the platform.

**Anatomy**
- `.cw-radiogroup`: a `radiogroup`, one radio a line, unless the consumer lays it out as a row of swatches.
- Each `.cw-radio` is a `<label>`, `space-2` gap, at least `hit-min` tall. It holds `.cw-radio__control`, an `icon-md` dot (`.cw-radio__dot`, `radius-full`, `surface-2` with a `border-control` edge) with the real input invisibly over it, then the radio's content: its words, and an icon if any.
- The chosen dot fills with `marigold`, with an `on-marigold` centre `space-1-5` across.
- `--bare` radios draw only their content, a swatch for example: the input covers the whole row, and the content shows the choice through `[data-state="checked"]`.

**The consumer provides**
- `value` (`null` while nothing is chosen) and `onValueChange`, called once with a new choice.
- An `aria-label`, or `aria-labelledby` pointing at the heading over the set.
- The `Radio`s, each with a `value` and its content (or an `aria-label` for a bare swatch), and optionally `disabled` with a `title` saying why.

**States**
- Not chosen; hover (`surface-3`); chosen (`marigold`, hover `marigold-hover`).
- Focus-visible: `focus-ring` around the dot.
- Disabled, the whole group or one radio: `text-disabled` words and a `border-subtle` dot.

**Keyboard & accessibility**
The platform's own radios under the drawing, sharing one `name`: Tab enters the group at the chosen radio, the arrows move and choose, and a screen reader hears the group's name and "2 of 3". A click on a radio's words chooses it.

**Command mapping**
None by itself: choosing calls `onValueChange`, and the consumer sends the setting's command or keeps the choice for the dialog's action (Paste, Add marker).

**Do**
- Start each choice with what it does ("Replace keys in the range", "Add to the keys there").
- Pre-choose the safe or usual choice.
- Keep the radios in one column with their dots aligned.

**Don't**
- Don't use radios for choices that can be combined; use Checkbox.
- Don't put a radio set in a menu; a menu choice is a radio menu item.
- Don't colour the words: marigold is the dot (or a swatch's own ring).
