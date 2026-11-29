# ADR-0050: A view patch names the project it is for

- **Status:** Accepted (product owner, 2026-11-29); to be built under issue #253
- **Date:** 2026-11-29
- **Deciders:** Product owner (issue #253)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (view state), §14 (commands and errors); issues #253, #233, #268, #276

## Context

The editor mirrors its view state to the engine on a 500 ms trailing debounce. When a project
closes or another opens, whatever is still waiting belongs to the project before, so the editor
drops it and reads the new project's view instead (#233). The cost is the last half second of view
changes: move the playhead and open another project within that window and the move is lost.

The obvious fix — flush on the leading edge, so a change goes at once — was tried and made things
worse, because a patch could then arrive while the document was still settling and be refused
whole (#268). That refusal is fixed now: `on_missing: "drop"` means a stale reference costs its own
field and no more ([ADR-0046](0046-a-refused-field-in-a-view-patch.md)). And the editor no longer
adopts an engine broadcast over its own unsent change (#276).

What remains is the race the debounce was hiding: a patch sent for project A can arrive after
project B has opened, and the engine has no way to tell. It applies A's playhead, zoom and
selection to B. Today only the editor's own drop-and-reload prevents that, which is why the half
second has to be thrown away.

## Decision drivers

- Losing a person's last half second of view state is a real defect, and the workaround for it is
  what makes the race survivable. Both should go together.
- The engine cannot infer which project a patch was meant for. Only the sender knows.
- A late patch must be refused, not partly applied: a playhead from another project is not a stale
  reference to drop, it is a wrong value.
- `view.set` is a listed MCP core tool, so its schema has a token cost, and the surface grows by
  additive optional parameters ([ADR-0040](0040-mcp-at-scale.md)).
- An agent that does not care about the race should not have to learn about it.

## Considered options

1. **An optional `project` on the view commands.** `view.set{patch, on_missing?, project?}`: when
   present, the engine applies the patch only if that project is the one open, and refuses it
   otherwise with a distinct error the client can recognise. The editor names the project in every
   patch and can then flush on the leading edge, since a patch that arrives late is refused by the
   engine rather than applied to the wrong project. Absent, behaviour is exactly as today, so
   agents and the CLI are unaffected. Costs one optional field in the listed schema.
2. **A generation or epoch number** the engine hands out on open and the editor echoes. Smaller on
   the wire than an id, and it also catches a reopen of the same project. But it is a second
   concept to explain, nothing else in the surface uses one, and a client that has not seen the
   latest open cannot construct it.
3. **The engine drops every pending view patch when a project opens or closes.** No schema change:
   the engine clears the race itself at the moment it changes project. It cannot work as stated —
   the patch is in flight, not pending in the engine — so it would really mean a short window after
   an open during which view patches are ignored, which trades a lost half second for a lost
   quarter and guesses at the window.
4. **Keep the trailing debounce.** No change, and #253 stays: the last half second is lost
   whenever a project changes within it. Honest, but it is a defect we know how to fix.

## Decision

**Option 1** (product owner, 2026-11-29): a view patch names the project it is for. `view.set`
takes an optional `project`; when it is present and names a project that is not the one open, the
engine refuses the whole patch with its own error, distinct from an invalid value and from a
missing reference, so a client can tell "too late" from "wrong". When it is absent, nothing
changes. The editor names the project in every patch and moves to a leading-edge flush, so a view
change goes at once and the one in flight across a project change is refused by the engine instead
of silently landing on the wrong project.

**Decided by:** the product owner, 2026-11-29.

**Pass criteria:** a patch naming project A, arriving after B has opened, is refused whole and
changes nothing of B's view — tested at the engine, not only in the editor; a patch with no
`project` behaves exactly as before; with the leading-edge flush, a playhead move followed within
50 ms by opening another project is not lost from the first project's saved view (the #253 case),
and F61's paste-on-another-track step passes, which it did not when the leading edge was tried
before; the standard, full, minimal and described tool lists stay within their budgets; the
refusal's error is distinguishable from `on_missing`'s refusals and from a value error.

## Consequences

**Positive**

- #253 goes: a view change is sent at once and survives a project change, because a late patch is
  refused by the only party that can tell.
- The editor's drop-and-reload on `project.opened` / `project.closed` stops being load-bearing for
  correctness, and becomes what it reads as: housekeeping.

**Negative**

- A second optional parameter on a core tool, and a few more of the last free listed tokens.
- Three refusal shapes on one command now — a bad value, a missing reference under `refuse`, and a
  patch for the wrong project — which the command's documentation has to keep straight.
- The guarantee is only as good as the client's honesty: a client that omits `project` keeps
  today's race, so the editor must name it everywhere, and a test should fail if it stops.
