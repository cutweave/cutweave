# ADR-0046: What happens to the rest of a view patch when one field is refused

- **Status:** Accepted (product owner, 2026-11-29); built under issue #268
- **Date:** 2026-11-29
- **Deciders:** Product owner (issue #268)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (view state), §14 (commands and errors); issues #268, #253, #233

## Context

`view.set` takes a partial patch and merges it: present fields replace the current value, absent
ones are kept. It is all or nothing — `ViewCtx::apply_patch` builds the next state and returns the
first error it meets, so nothing is applied (`crates/cutweave-ops/src/view/state.rs:524`).

Three of its fields name entities: `selection`, `active_sequence` and `source_marks`. Those
references can go stale between the moment the editor reads its own store and the moment the engine
sees the patch, because a view patch and a document edit are two calls. When that happens the whole
patch is lost, including the playhead, zoom and scroll sent with it (#268). The same race is why
`viewSync` carries a retry for one field already: `ACTIVE_SEQUENCE_RETRIES` resends the sequence a
few times on its own, because a sequence created a moment earlier can be refused
(`packages/editor/src/state/viewSync.ts:30`).

The view state itself does not treat a vanished entity as an error. `UiState`'s own contract says
IDs that no longer exist are dropped from the selection, that `active_sequence` never names a
sequence that is gone, and that marks of removed assets are dropped
(`crates/cutweave-ops/src/view/state.rs:159`). So the engine already prunes these three fields when
the document changes under them; only a patch that names them is refused.

A value error is a different thing: a zoom outside its range, a negative playhead, a malformed
panel layout, more than `MAX_SOURCE_MARKS` assets. Those are client bugs, not races, and refusing
the call is the right answer for them.

`view.set` is a listed MCP core tool (`view_set`), so any change to its schema is the MCP surface.
The standard tool list is close to its 8,000-token budget: 111 tokens free in the generated
reference when this was written, 333 in the test registry (the figure of 127 in
[ADR-0044](0044-listing-render-contact-sheet.md) and in `mcp_core.toml`'s comment is that
decision's own measurement and has moved since; the budget test is the live number).

## Decision drivers

- View state is cheap and re-derivable; losing a zoom because a selection went stale is the wrong
  trade. Losing it silently is worse.
- An agent that names a clip that does not exist should hear about it. The editor, restoring bulk
  state it owns, should not be punished for a race it cannot avoid.
- The editor must still be able to tell that the sequence it asked for was not taken, or the
  `ACTIVE_SEQUENCE_RETRIES` path stops working and WP-2B.03 regresses.
- Listed-schema bytes are nearly spent; a change that costs none is worth something.
- Smallest change to the contract. [ADR-0040](0040-mcp-at-scale.md) settled that the surface grows
  by additive optional parameters.

## Considered options

1. **An additive optional parameter: `view.set{patch, on_missing}`**, `"refuse"` (the default, today's
   behaviour) or `"drop"`. Under `"drop"` a reference that does not exist is dropped instead of
   refusing the call: `selection` keeps the IDs that exist, `source_marks` skips entries for media
   that is gone, `active_sequence` is left as it was. Value errors still refuse the whole patch under
   either setting. The result stays `UiState`, so a client sees exactly what was applied and the
   editor learns from the answer that its sequence was not taken (`viewSync` already holds the answer;
   it would set `#sent` from the engine's state rather than from what it sent). The editor sends
   `on_missing: "drop"`; agents and the CLI get today's strictness unless they ask for leniency.
   Costs one field in `view_set`'s listed schema — validation-only under
   [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md), so a few dozen tokens; the
   `mcp_core.toml` budget test decides it exactly. As built it came to 18 tokens on the standard
   list (7,907 of 8,000 with `render_frame`) and 201 on the described list (15,170 of 16,000).
2. **A per-field refusal list in the result.** `view.set` answers `{state, refused: [{field, code,
   message}]}` instead of `UiState`. The most explicit, and it reads the same for every client. It
   changes the output shape of a core tool (and so `view.get`'s and `view.set`'s shapes stop
   matching), costs more listed bytes than option 1, and makes every client parse a wrapper to get at
   the state it wanted.
3. **Always drop stale references; no parameter.** Zero listed bytes, and consistent with `UiState`'s
   own pruning. But an agent's typo in a clip ID becomes silence: `view_set` is the listed tool an
   agent reaches for, and it would answer "fine" to a selection it discarded.
4. **Editor-side only: resend without the offending field.** No contract change. The editor would have
   to parse the error's `at` pointer, strip that field and send again — a round trip per stale field,
   on the path that is already too slow (#253), and every other client keeps the bug.

## Decision

**Option 1.** `view.set` gains an optional `on_missing`, `"refuse"` (the default, and today's
behaviour) or `"drop"`. Under `"drop"` a reference the project does not hold is dropped rather than
refusing the call: `selection` keeps the IDs that exist, `source_marks` skips entries for media that
is gone, and `active_sequence` naming a sequence that is gone leaves the current one. Value errors
refuse the whole patch under either setting. The result stays `UiState`. The editor sends `"drop"`
and reconciles what it believes the engine holds with the state the engine answers with, so a
dropped field is sent again with the next change and the `ACTIVE_SEQUENCE_RETRIES` path keeps
working.

**Decided by:** the product owner, 2026-11-29.

If the listed-schema budget test shows the field does not fit the standard list, the fallback is
option 3 for the three reference fields rather than spending the budget decided in ADR-0041 and
ADR-0044. That fallback is a second decision and is not taken without asking. As built the field
fitted, so the fallback was not needed.

**Pass criteria:** a patch carrying a playhead, a zoom and a selection naming a deleted clip applies
the playhead and the zoom and keeps the surviving part of the selection when `on_missing` is
`"drop"`, and changes nothing when it is absent or `"refuse"`; a zoom out of range refuses the whole
patch either way; `view.set`'s answer reports the state that was applied, so `viewSync` keeps its
`active_sequence` retry without a second call; the standard, full, minimal and described tool lists
stay within their budgets.

One criterion is deliberately left for #253, which is where the leading-edge flush belongs and is
still with the owner: that F61's paste-on-another-track step passes with `viewSync` flushing on the
leading edge of its debounce. This ADR removes the reason that flush broke; it does not make it.

## Consequences

**Positive**

- The editor stops losing view state to a race it cannot avoid, which is what #268 asks for, and the
  leading-edge flush that #253 needs becomes safe to try.
- Agents keep a strict `view_set`: a reference that does not exist is still an error unless leniency
  is asked for.
- No output shape changes; `view.get` and `view.set` keep answering the same thing.

**Negative**

- One more optional parameter on a core tool, and a few of the last free listed tokens.
- Two behaviours behind one command, which the description must make plain in few words.
- `on_missing` only covers references. A client still has to send valid values, and the error for a
  bad one still takes the patch down — correct, but worth saying in the docs so nobody reads
  `"drop"` as "never fails".
