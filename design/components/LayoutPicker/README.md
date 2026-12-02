LayoutPicker is a row of small buttons, one per screen layout, each drawing its layout as a tiny diagram: the frame, its cells, and the first clip's cell in `marigold-text`.

**When to use**
- The Inspector's Layout section, with two to four video clips selected: side by side, top and bottom, picture in picture, three columns, one large and two small, a 2 × 2 grid.
- Any one-click choice between arrangements that is clearer drawn than named.
- Not for a setting that stays selected (SegmentedControl) or for actions without a picture (Button, IconButton).

**Anatomy**
`.cw-layoutpicker` (a wrapping row, `space-1` gaps, `role="group"`) > `button.cw-iconbtn.cw-iconbtn--sm.cw-layoutpicker__btn` (`control-sm` tall, as wide as its diagram plus `space-1` each side, `text-secondary`; hover `surface-3` and `text-primary`) holding `svg.cw-layoutpicker__svg` (`icon-lg` wide, on a 24 × 16 box): `.cw-layoutpicker__frame` (the frame, a `border-thin` `currentColor` outline at `opacity-disabled`), `.cw-layoutpicker__cell` (each cell, `currentColor` at `opacity-disabled`) and `.cw-layoutpicker__cell--first` (the cell the first clip goes into, `marigold-text`). Each button has a tooltip with the layout's name.

**The consumer provides**
`options` (each `{id, label, cells}`: cells as fractions of the frame, in the order clips fill them), `onPick` (the chosen id), `aria-label` for the group ("Choose a layout"), and optionally `disabled`. The editor takes the options for the number of selected clips from the layout table; a layout a pack adds shows the table's own label.

**States**
Default; hover (`surface-3`, `text-primary`); focus-visible (`focus-ring`); disabled (`text-disabled` frame and cells, the first cell too, no hover: the engine is not running or the track is locked). A layout is an action, so no button stays pressed after a pick.

**Keyboard & accessibility**
Every button is in the tab order and named with its layout ("Picture in picture, top right"), which is also its tooltip; Enter or Space applies it. The diagram is decorative (`aria-hidden`). The group is named by `aria-label`.

**Command mapping**
A pick is one `item.apply_layout {items, layout, fill}`, one undo step; the result is ordinary transform and crop values on each clip. Beside the picker, Fill ("Fill cells" / "Fit inside") applies the last layout again with the new fill, and Swap (two clips) swaps them.

**Do**
- Draw the cells in the order clips fill them, so the `marigold-text` cell shows where the first clip lands (the clip on the top track, unless an order is given).
- Name every layout in words for its tooltip and its accessible name.
- Offer only the layouts that fit the number of selected clips.

**Don't**
- Don't keep a layout "selected"; the clips' values are the truth after a pick.
- Don't add text inside the diagram.
- Don't draw a layout bigger than `icon-lg`; this is a compact inspector row.
