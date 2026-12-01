Scrollbar is the one scrollbar every scrollable area in Cutweave uses instead of the operating system's: a transparent gutter with a thin round thumb that reads on any surface.

**When to use**
- Everywhere, with no class: the media bin, the inspector, menus, dialogs, the timeline's two axes. The rules are global (`scrollbars.css` in `packages/ui`), so a new scrolling area gets it by itself.
- An area that must not show a scrollbar (a strip with its own way to scroll, like the tab bar) opts out with the standard `scrollbar-width: none`; Chromium then ignores these rules for it.

**Anatomy**
A `scrollbar`-thick gutter (10 px) with a transparent track and corner and no arrow buttons > the thumb (`scrollbar-thumb`, `radius-full`), inset by a transparent `border-thick` on every side so it draws 6 px wide, and never shorter than `hit-min` along its axis. Both are Chromium pseudo-elements (`::-webkit-scrollbar*`); Electron and Storybook both run Chromium.

**The consumer provides**
Nothing but `overflow: auto` (or `scroll`) on the area. A region that scrolls should take focus and have a name (`tabindex="0"` and `aria-label`) when nothing inside it can take focus, so the keyboard can scroll it.

**States**
At rest (`scrollbar-thumb` on whatever surface scrolls; the track stays transparent); hover and dragging (`scrollbar-thumb-hover`); both axes (the corner where they meet stays transparent). It does not fade in and out or animate.

**Keyboard & accessibility**
Scrolling follows the platform: the wheel, the trackpad, dragging the thumb, and the arrow, Page and Home/End keys on a focused area. The thumb is at least `hit-min` long so it can be grabbed. A strip that hides its scrollbar (the tab bar) still scrolls with the wheel and shows chevron buttons over its edges when tabs overflow.

**Command mapping**
None. Scrolling is a view change, never a command; the timeline's position and zoom are view state.

**Do**
- Let every scrolling area use it as is.
- Make a scroll area with nothing focusable inside it a named, focusable region.
- Keep the gutter transparent so the surface reads through.

**Don't**
- Don't style a scrollbar of your own or bring back the system one.
- Don't hide a scrollbar on an area that has no other way to scroll.
- Don't colour the thumb with marigold or a status colour.
