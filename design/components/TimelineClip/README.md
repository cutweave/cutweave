TimelineClip is a block on a track lane, colored by clip type, that can be selected, trimmed, faded, keyframed or shown as an agent proposal, and that carries small marks for links, compound clips, their length, colour labels, audio status and clips another actor holds.

**When to use**
- Every item on a timeline track: media, audio, graphics, captions, effects.
- Ghost clips that an agent proposes before the user accepts them.
- Not for bin assets (use AssetTile).

**Anatomy**
`.cw-clip` + type modifier (`--media`, `--audio`, `--graphics`, `--captions`, `--effects`) > `__header` (3px `clip-<type>` strip, then a `space-0-5` gap) > `__label` (type: caption, `icon-sm` type icon in `clip-<type>`) > `__body` (`clip-<type>-body`) holding `__wave` (audio stroke in `clip-audio`), `__trim` start/end handles, `__fade` corner handle, `__fx` badge (`clip-effects`) and `__kf` keyframe ticks. 1px `clip-<type>` border, `radius-sm`, height `track-md`.

Marks the canvas draws:
- **Colour label:** a labelled clip's header strip is drawn in its `label-*` colour instead of `clip-<type>`; border and body keep the type's colours (see ColorLabels).
- **Badges in the label band**, before the name, in this order and `space-1` apart. Each shows only when the clip is wide enough for it and still leaves room for the name.
  - `__link`, the linked badge: two pills (`space-2` + `space-0-5` by `space-1-5`, overlapping), outlined 1.5px in `text-secondary`.
  - `__layers`, the compound badge: two stacked `space-2` squares with `radius-xs`, the front one lower left, outlined the same way.
  - `__length`, the length mark: a `space-2` triangle filled with `warning`. It points left when the sequence inside ends before the clip does, and right when it runs past the clip's end. It is filled and in a status colour where the layers badge is outlined and grey, so the two never read as one.

Marks the editor lays over the canvas, as real elements:
- `.cw-timeline__in-use`: a 2px dashed `agent` outline over a clip that another actor's open gesture or proposal holds. Its `.cw-timeline__in-use-badge` is a `control-sm` `agent` circle with an `on-agent` `lock` icon, `space-1` in from the top right.
- `.cw-timeline__length-mark`: a transparent, focusable target over the length triangle that carries its words.
- `.cw-audio__badge`: the status chips of audio clips (Normalized, Limited, Preparing voice effect; see AudioOverlay).

**The consumer provides**
- Clip type, label, start and width (`--x`, `--w`), waveform path for audio, effect and keyframe data, and selection/disabled/proposed flags.
- The clip's linked group, whether it is compound and how its inner length compares, and its colour label.
- Who holds it, from the engine's `tx.*` events.

**States**
- Default; hover and selected reveal trim and fade handles.
- Selected (`aria-selected="true"`): 2px `marigold` outline.
- Proposed (`data-state="proposed"`): dashed `agent` border, `agent-subtle` fill, diagonal hatch. A proposed clip shows no colour label.
- Disabled (`aria-disabled="true"`): 50% opacity.
- Focus-visible uses `focus-ring`.
- Linked: the link badge.
- Compound: the layers badge. Double-click opens the sequence it plays.
- Inner length differs: the length mark. Its words are its tooltip:
  - "The contents are shorter than the clip. Fit to contents to match them."
  - "The contents run past the clip's end. Fit to contents to show all of them."
- In use by another actor:
  - The dashed agent outline and the lock badge, whose tooltip names who ("In use by Claude").
  - Nothing is blocked: the outline lets the pointer through. An edit of a held clip is refused by the engine with a notice that names the same actor.
  - The mark goes the moment the holder commits or cancels.
- Audio status: a chip at the bottom right of an audio clip wider than `space-12` × 4.

**Keyboard & accessibility**
- `role="option"` in a track listbox, `tabindex` roving. Arrows move the selection, Shift extends, `[`/`]` trim, Alt+Left/Right nudge.
- The label is text; the type is also conveyed by an icon, not by colour alone. Proposed clips announce "proposed by agent".
- The in-use badge and the length-mark target are focusable (`role="img"`, `tabindex="0"`) and named by their words, so the tooltip also reaches keyboard users.

**Command mapping**
- Edit: Split -> `clip.split`, trim -> `clip.trim {item, edge, to}`, move -> `item.move`, fade -> `audio.set_fade` (see AudioOverlay).
- Proposed clips are part of an open `proposal` transaction; Accept/Reject on ProposalBar commits or discards them.
- Links: Link clips -> `item.link`, Unlink clips -> `item.unlink`.
- Compound clips:
  - Compound clip -> `compound.create`, Break apart -> `compound.break_apart`.
  - Double-click or "Enter compound clip" -> `compound.enter`.
  - Fit to contents -> `compound.fit`: one `clip.trim` of the clip's end edge to the sequence's length.
- Colour label: Color label ▸ -> `item.set_label_color`.

**Do**
- Keep `text-primary` on every `clip-*-body`.
- Use `agent` only for proposed ghosts and for clips another actor holds, never for real clips at rest.
- Animate nothing while playback runs.
- Give every status mark its words, as its tooltip and accessible name.

**Don't**
- Don't tint the body with marigold; selection is the outline only.
- Don't use effect color for the badge on non-effect text.
- Don't shrink labels below caption size; hide them when the clip is too narrow.
- Don't let the in-use outline take the pointer; only its badge takes hover and focus.
- Don't draw a colour label anywhere on the clip but its header strip.
