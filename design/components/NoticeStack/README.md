NoticeStack is where the editor's notices appear and how they behave: toasts stack at the top right of the preview, the engine reports itself through a title-bar chip, a restart notice and a blocking dialog, and a read-only banner runs across the top of a region while a state lasts.

**When to use**
- A notice: the outcome of something that happened out of view or was refused ("Clip not moved"), an import or export, or what an agent did. Each one is a `Toast`; this spec covers how the stack around them behaves.
- An engine notice: the engine's connection state, a supervised restart, or edits refused for good.
- A banner: a state of the project or the preview that lasts and changes what the person can do ("Read-only project", "Reduced preview").
- Not for a question that needs an answer (use `Dialog`) or for an agent's proposal (use `ProposalBar`).

**Anatomy**
- **The stack.** `.cw-toast-viewport` is a fixed column of toasts, `space-2` apart, `layer-width-md` wide and `z-toast`.
  - It is a landmark named "Notifications". The column itself takes no pointer events, so its gaps never block what is underneath.
  - The design system's default places it at the bottom right, `space-4` in. The editor adds `.cw-toast-viewport--editor`, which hangs it from the top right of the preview, `space-4` in and never wider than the preview, so it never covers the timeline.
  - With no preview in the window, the stack sits at the window's top right.
- **A notice.** A `Toast`: tone icon, title in `body-strong`, message in `body` `text-secondary`, optional actions, and the dismiss button. The `agent` tone adds an `agent-text` sparkles icon and a `border-thick` `agent` leading edge.
- **The engine chip.** A `StatusChip` with the icon only, in the title bar. Each state has its own icon, and the words are its tooltip and its text for screen readers:
  - "Engine connected": `success`, check.
  - "Connecting": `neutral`, a loader.
  - "Reconnecting": `warning`, a loader.
  - "Engine running with less" (or the reason, such as no graphics card): `warning`, the alert triangle.
  - "Engine stopped": `danger`, the alert circle.
  - "Engine mismatch": `danger`, unlink.
  - "Engine not connected": `neutral`, a plug.
- **The edit blocker.** A modal `Dialog` with a `DialogNote` (`circle-alert`), titled "The engine stopped" or "This editor does not match the engine". It has nothing to dismiss.
- **A banner.** `.cw-banner`: a full-width strip on `surface-2` with a `border-subtle` bottom edge, `space-2` by `space-3` padding.
  - `.cw-banner__text` holds a `body-strong` title and a `body` line, wrapping.
  - At most one `Button` sits at the end ("Save as").

**The consumer provides**
- Notices go through `toastStore.push` with a tone, a title of a few words ("Clip not moved"), a message with the reason and the next step, optional actions, and an optional duration.
- An engine refusal ends its message with the machine code in brackets: "In use by Claude. Try again when they finish. (item_in_gesture)". A refusal because an agent or a plugin holds the clip takes the `agent` tone, like the clip's "In use by" mark; other refusals are `warning`.
- The engine store gives the connection state, the restart notice with what was recovered, and the blocked state.
- A banner is given its title, its line and its one action.

**States**
- **Order and count.**
  - New notices join the bottom of the stack, and at most three show; the oldest goes first.
  - A notice identical to one showing (same tone, title and message) replaces it instead of stacking.
- **How long a notice stays.**
  - `success`, `info` and `agent` notices go by themselves after five seconds; hover or focus pauses them.
  - `warning`, `danger` and running jobs stay until dismissed. A caller can pass its own duration: an agent's refused open waits for the person.
- **Pointer rules.** A notice that goes by itself and carries no action takes no pointer events, so a click lands on what it covers; its dismiss button still works. One with actions, a job to cancel, or one that waits keeps all its clicks.
- **Detached windows.** A notice raised while the person works in a detached panel's window shows in that window's own stack, in the same place. If that window has closed, it shows in the main window.
- **Engine restart.**
  - When everything came back: a `success` notice, "Engine restarted — recovered", with what was restored ("3 unsaved changes restored from film.cutweave."). It stays for three seconds.
  - When nothing was journaled: a `warning` notice, "Engine restarted", that stays until read.
  - A newer restart notice replaces the older one.
- **Edits refused.** The edit blocker covers the editor until the engine is restarted or the versions match.
- **Banners.** A banner stays as long as its state does, and has no dismiss. "Read-only project" lasts while a project from a newer version is open. "Reduced preview" lasts while frames arrive as still images, and says why.
- Notices fade in with `duration-slow` and `easing-enter`, and appear at once under reduced motion.

**Keyboard & accessibility**
- F8 moves the focus into the stack, and Escape dismisses the focused notice.
- `warning` and `danger` notices are announced assertively, the rest politely. Notices carry no extra role, so nothing is read twice.
- Shift+F10 or the Menu key on a notice opens its menu: Copy message, Dismiss, and Dismiss all. Dismiss all is off with the reason "No other notices" when only one shows.
- The engine chip is a context-menu surface too, with Copy diagnostics.
- A banner is `role="status"`; its button is an ordinary button in the tab order.
- Every notice and chip pairs its tone colour with an icon, and the notice adds words.

**Command mapping**
- Notices are not commands; they report them. The engine's refusals, job events and connection events raise them.
- The notice menu: Copy message is `host.copy_text {text}`, Dismiss is `toast.dismiss {id}`, Dismiss all is `toast.dismiss_all`.
- The engine chip's menu: Copy diagnostics is `host.copy_text`.
- The read-only banner's Save as runs `project.save_as`.

**Do**
- Title a notice with what happened in a few words, and put the reason and the next step in the message.
- Keep the stack clear of the timeline; the editor's placement exists for that.
- Use a banner, not a notice, for a state that lasts and changes what can be done.

**Don't**
- Don't let a notice that goes by itself take the clicks meant for what it covers.
- Don't stack copies of one notice: push it again and it replaces the one showing.
- Don't add a dismiss button to a banner; it goes when its state does.
