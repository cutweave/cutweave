RatingStars sets a rating in whole stars, one to five: click a star to set it, click the current star again to clear it.

**When to use**
- The rating of the media selected in the bin: the Inspector's media info and the "Rating…" dialog for several assets.
- A personal mark of quality that filters and sorts (the bin can filter by rating).
- Not for a value with units or a range (Slider, NumberScrubber) or a choice between named options (SegmentedControl).

**Anatomy**
`.cw-stars` (a row) > `button.cw-stars__star` per star (`hit-min` square, `radius-sm`, transparent) holding the `star` icon at `icon-md` (`.cw-stars__icon`). An unset star is an outline in `text-muted`; a set star is filled and drawn in `marigold-text`, like a pressed toggle's icon. Each star has a tooltip with its name ("3 stars").

**The consumer provides**
`value` (whole stars, or `null` for unrated or a selection whose ratings differ), `onChange` (the new rating, or `null` when the current star is chosen again), `aria-label` ("Rating"), `starLabel` (names one star and its tooltip: `(3) => "3 stars"`), and optionally `max` (default 5) and `disabled`.

**States**
Unrated (all outlines); rated (stars up to the value filled in `marigold-text`); hover on a star (`surface-3`, `text-primary`); focus-visible (`focus-ring`); disabled (`text-disabled`, no hover: the media info disables it while the engine is not running). A mixed selection shows as unrated.

**Keyboard & accessibility**
`role="radiogroup"` with one `role="radio"` per star, `aria-checked` on the current one. One star is in the tab order (the current one, else the first). Right or Up raises the rating by one, Left or Down lowers it (Left from one star clears it), Home sets one star, End sets five, Delete or Backspace clears. Each star is named in words, so the rating never depends on the fill alone.

**Command mapping**
One `media.set_rating {media, rating}` per change for every selected asset (`rating: null` clears), one undo step. The bin's card menu offers the same through `media.set_rating`.

**Do**
- Name stars with their count and plural: "1 star", "3 stars".
- Let the current star clear the rating, so "no rating" is one click away.
- Keep the row the same size rated or not, so nothing shifts.

**Don't**
- Don't offer half stars; ratings are whole.
- Don't colour stars with status or label colours; a set star is an "on" state.
- Don't use stars for anything an agent decides; a rating is the person's own mark.
