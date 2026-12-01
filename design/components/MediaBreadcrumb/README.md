MediaBreadcrumb says where you are as a path of buttons, "Media › Interviews › Day one": each segment goes there, and the last one is the current place.

**When to use**
- Above the media bin's grid while a folder is open: each segment opens that folder and takes dragged tiles.
- Above the timeline while a compound clip is open (`CompoundBreadcrumb`, WP-2B.05): "Main sequence › Intro", where an earlier segment goes back up to that sequence.
- Not for tabs between places of equal rank (Tabs, the sequence tabs) or for a history of where you have been.

**Anatomy**
`nav.cw-breadcrumb` > `ol.cw-breadcrumb__list` (wraps, `space-0-5` gaps) of `li.cw-breadcrumb__item` holding a `button.cw-breadcrumb__segment` (`label`, `text-secondary`, `space-0-5` / `space-1` padding, `radius-sm`, a transparent `border-thin` edge kept for the drop state, one line with an ellipsis), with an `li.cw-breadcrumb__sep` (`chevron-right` at `icon-sm`, `text-muted`) between segments. Above the timeline the breadcrumb sits in its own strip, `.cw-compound-crumb` (`space-1` / `space-3` padding, a `border-subtle` rule under it), under the sequence tabs.

**The consumer provides**
`label` (names the nav: "Media folders", "Compound clip path"), `segments` from the top down (`{id, label}`; the top level of the bin has the id `null`), `onNavigate`, and for drops `dropTarget` (the segment a drag is over) with `onSegmentDragOver`, `onSegmentDragLeave` and `onSegmentDrop`, so the host decides what a drop means.

**States**
Segment default (`text-secondary`); hover (`surface-3`, `text-primary`); current place (the last segment: `text-primary`, `aria-current="page"`, default cursor); focus-visible (`focus-ring`); drop target (dashed marigold edge, `marigold-subtle` fill, `marigold-text`). A bin at its top level shows the one segment "Media". Above the timeline the strip shows only when there is a way back: a sequence opened from its tab has no breadcrumb, and a path the document no longer bears out (an undo took the compound clip away) shows nothing.

**Keyboard & accessibility**
A `nav` landmark named by `label`, with an ordered list. Every segment is a real button in the tab order; Enter or Space goes there. The separators are hidden from assistive technology. The current place is announced with `aria-current="page"`. In the timeline, Esc also goes up one level, like a click on the segment before the last.

**Command mapping**
In the bin, a drop on a segment moves the dragged tiles into that folder: `media.move {media, folders, to, on_conflict: "rename"}`, one undo step; going to a folder is a view change of the bin. Above the timeline, going up is the editor's own view change (the engine keeps no "parent"): it shows the outer sequence and selects the compound clip that was entered. Entering a compound clip is `view.enter_compound`.

**Do**
- Start at the top level ("Media", the outermost sequence) and end at the current place.
- Use the names people gave the folders and sequences, as they appear elsewhere.
- Keep every earlier segment clickable and droppable.

**Don't**
- Don't make the current place look like a link; it is where you already are.
- Don't show a breadcrumb with one useless step above the timeline; it appears only inside a compound clip.
- Don't use marigold except for the drop state.
