# ADR-0056: Two additions for an agent driving the editor: `job.wait_all` and `timeline.get{include}`

- **Status:** Accepted (product owner, 2026-12-01); built under issues #353 and #354
- **Date:** 2026-12-01
- **Deciders:** Product owner (issues #353, #354)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (commands and results), §14 (the MCP surface and its budgets); issues #353, #354, #287; [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md) and [ADR-0040](0040-mcp-at-scale.md) (the list budgets), [ADR-0053](0053-listing-six-more-mcp-tools.md) (the current figures), [ADR-0028](0028-mcp-result-schemas.md) (described output schemas)

## Context

WP-2I.06 (#287) drove the editor over MCP and produced a set of friction reports. Two of them are
not naming or wording problems but genuinely missing surface, and both cost an agent **round
trips** rather than merely bytes. That distinction decides both of them, so it is worth stating
once:

**The tool list is paid once per session; a result is paid on every call.** A listing addition of
a few dozen tokens that removes a call per operation pays for itself almost immediately, while a
result addition that fires on every read is expensive even when its schema looks small. A related
fact, newly established and recorded in §14: **an MCP result is sent twice** — `success()` puts the
structured JSON in a text content block *and* in `structuredContent* — so a reply costs about
double its JSON. Every figure below is given in those terms.

### Waiting for an import takes one call per job

`media.import` returns a flat list of opaque job ids. The real engine queues **one job per
analysis stage that applies to the file** — `index`, `thumbnails` (which requires `index`) and
`waveform` — so a video with sound yields three, a silent video two, an audio file one, a still
picture none and a duplicate none. The count is not predictable from the request.

`job.wait` waits for one id, and `cutweave_execute` **refuses a batch containing more than one
engine step**, so N waits cannot be batched. For flow (a) of #287 with three A/V files that is one
import plus up to nine waits, against an efficiency guard of thirty calls.

(#353 reported "two job ids per file". That figure came from the MCP **test harness**, which
registers two fake stages, `Index` and `Notes`; the assertion reads `assert_eq!(jobs.len(), 2,
"index + notes")`. The engine's real stage set is the three above. A fix that assumed two would
have been wrong.)

### Verifying an edit takes one call per item

`timeline.get` returns item ids, names, kinds, spans, media and flags, but **not** transform,
opacity, crop, flip, blend mode, audio gain, pan, fades, or any keyframes — at no depth and in
neither detail level. An agent that has just reframed three clips must call `item.get` three times
to see whether it worked.

(#354 also listed `name` as missing. It is **not**: `timeline.get` returns it. The report was
caused by a docstring on `ItemSummary::name` and `TimelineItem::name` claiming "otherwise its
media's name is shown", which is false — `item_summary` returns `Clip::name` unchanged, so an
unnamed clip has no `name` key at all. The docstring is corrected under #354 and pinned by a test.
A doc comment that lies manufactures bug reports.)

## Decision

### 1. `job.wait_all`, a catalog command

A read-only engine command beside `job.wait`, **`mcp = "catalog"`** — reachable in one
`cutweave_query` call, found by `cutweave_search_commands`, named in `media_import`'s description,
and costing **zero listing tokens**. That last point is why it is a catalog command: the standard
list has no room for another listed tool, and it needs none.

- `job_ids: Vec<JobId>`, required, 1..=1024, no repeats (one import of 256 paths can legitimately
  produce 768 ids; duplicates are `Invalid` at `/job_ids/<i>`, as `media.import`'s paths are).
- `timeout_ms: Option<u32>`, **one deadline for the whole call**, default 30,000, capped 60,000.
  Not per id: 256 ids at 60 s each could block for hours. `0` returns current states without
  waiting.
- `detail: Option<"concise" | "full">`, default `concise`: only the jobs that are not `succeeded`,
  in request order. The happy path is then a handful of bytes instead of about a kilobyte, which
  given that results are sent twice is the difference that matters.
- Result: `{jobs: [JobInfo], total, succeeded, failed, cancelled, pending, all_done}`.

**Semantics, stated in the description because they are the whole point:** it *waits for the jobs
you name, and only those*. It returns when every named job is terminal (`succeeded`, `failed`,
`cancelled`) or the deadline passes.

**Waiting on "every job", or on `active == 0`, is deliberately not offered.** New jobs can be
queued while the call waits — by the GUI, by another connection, or by a proxy build that the
import itself started — so "all" is not a set the caller can name. A true barrier would need a
queue sequence number in `JobManager` and would still surprise an agent whose proxy build was
queued a millisecond later.

- **A failed job never aborts the wait.** It is counted in `failed` and its `JobInfo` carries the
  error. This cannot hang: a stage whose prerequisite failed is itself set to `Failed`, so every
  named job reaches a terminal state.
- **Timeout** returns with `pending > 0` and the states so far; the caller calls again with the
  ids still pending. Every requested id is accounted for by the counts, so there is no
  partial-failure ambiguity.
- **An unknown or forgotten id is a strict `NotFound`** naming the id, before any waiting,
  consistent with `job.wait`. The alternative — reporting unknown ids in the result so one
  forgotten id does not void a wait on five live ones — was considered and rejected: an agent
  waits immediately after the call that minted the ids, so an unknown id means a real mistake and
  should say so.
- `UNTRUSTED_FIELDS` gains `("job.wait_all", "/jobs/*/error")` and
  `("job.wait_all", "/jobs/*/progress/message")`, exactly as `job.list` has, because analysis
  errors carry text from media files.

Payoff: flow (a) goes from 1 + 6–9 calls to 1 + 1. Implementation is about forty lines over the
existing blocking dispatch, with no change to `cutweave-jobs`.

### 2. `include` on `timeline.get`

An optional `include: Option<Vec<ItemInclude>>` with values `visual` and `audio`, mirroring the
house pattern already used by `media.list{include}`.

**Exactly which properties each section carries**, since "visual" and "audio" are otherwise open to
reading: `visual` is `transform` (position, scale, rotation, anchor), `opacity`, `crop` (four
edges), `flip` and `blend_mode`; `audio` is `gain`, `pan`, `fade_in` and `fade_out`. **Not
included, by decision:** a clip's source position and speed, `preserve_pitch`, `voice_effect`, and
`VisualProps::extra` (fields written by a newer version this one does not understand). Those stay
behind `item.get`, named in the query's own doc comment. The line is the arithmetic above: these
are the properties whose cost was measured and whose absence forces the extra calls this addition
exists to remove. `include` is a **typed projection, not a passthrough** — which is also why
`extra` is excluded on principle rather than on cost.

- **Depth 2 only**; at a lower depth it is `Invalid` at `/include`, like the existing `range`,
  `limit` and `cursor` guards.
- **Absent by default, and the default result is byte-for-byte what it is today.** No existing
  caller sees any change. This is not a softening of the decision — it is the reason the addition
  is safe to make at all.
- **Only properties that are not at their model default appear.** A sub-object with no non-default
  member is omitted, so an unedited item costs nothing. `detail: "concise"` already applies this
  principle to tracks and items in this same result, so it is not a new idea in the contract.
- **A keyed property always appears** (a keyed property is never "default") and arrives as
  `{"keyframes": […]}`, the same shape `item.get` already serves, so keys need no further
  parameter.
- **At most 200 included keys per call**, `Invalid` at `/include` over it. This is not optional:
  `MAX_KEYFRAMES` is 100,000 **per property**, so an uncapped `include` could return megabytes
  from one call. 200 keys is about 14 KB, and covers 20 items × 2 properties × 5 keys.

Cost and saving, for a 20-item two-track timeline at depth 2 (MCP figures, i.e. doubled):

| | cost |
|---|---|
| Listing cost of the parameter | **about 42 tokens, once per session** |
| Three statically reframed items | +126 tokens on a read already being made |
| Three keyed pan/zoom items (2 keys each) | +269 tokens |
| Verifying three items **today** | 3 extra calls, about 900 tokens, 3 round trips |
| Rejected: `visual`+`audio` on every item always | **+3,960 tokens on every depth-2 read**, 2.6× baseline |

It breaks even on the first verification of a session. The output-shape additions cost nothing on
any list budget, since `tools/list` carries input schemas only.

**`item.get{items}` as a batch read was offered and declined** ("not now"): it costs no listing
tokens, but it returns whole items (about 830 tokens for three against 252) and still costs a
round trip after the `timeline.get` that supplied the ids.

**Sequencing:** `include` lands **after** WP-2I.06c (#357), so the budget test measures both
together. With #357 reduced to listing `render_contact_sheet` alone there is room for the 42
tokens; it would not have fitted under the two-tool version of #357.

## Consequences

- An agent can import and verify without a call per job or a call per item, which is what #287's
  thirty-call guard is about.
- `job.wait_all` is the first command whose value is explicitly that it is **not** a listed tool.
  Catalog exposure is a real design option, not a consolation prize, and should be considered
  first whenever a new command is for agents rather than for the editor.
- `include` needs new output types (`VisualValues`, `TransformValues`, `CropValues`,
  `FlipValues`, `AudioValues`) with every field optional. The existing `TransformPatch`,
  `CropPatch` and `FlipPatch` have the right shape but hold `Vec2`/`f64` rather than
  `Animatable<_>`, so they **cannot** be reused: a keyed property must serialize as
  `{"keyframes": […]}`. `serde_json::Value` is not an option either, because ADR-0028 requires a
  described output schema generated from the type.
- `timeline.get`'s `fields` parameter already accepts `name`, meaning the **sequence** name.
  Spelling the new selector `fields` with `item.get`'s section names — as #354 suggested — would
  have redefined an accepted argument. A test now pins that.
- Neither addition changes any existing result, so no client breaks.

### Rejected alternatives, briefly

- `job_ids` on the listed `job_wait`: +25–35 listing tokens and two result shapes from one
  command, breaking every caller's expectation that the result *is* a `JobInfo`.
- `media_import{wait: true}`: ties waiting to import alone, and turns a mutating command into a
  blocker for minutes with nothing useful returned on timeout.
- A parent job id: needs an aggregate job kind in `cutweave-jobs` (state, progress, cancel
  propagation, journal) and still cannot span two calls.
- A new core tool for item properties (`item_props_get`): 250–600 listing tokens, against 42.
- `detail: "verbose"` instead of `include`: about 13 listing tokens rather than 42, but no way to
  ask for audio without visual, no way to combine concise items with the properties just edited,
  and it inverts `detail`'s remove-only axis. A legitimate cheaper choice, not taken.
- Summarizing keyed properties as counts: cheaper, but verifying a reframe needs key times and
  values, so it sends the agent back to `item.get` and removes none of the calls.
- Raising `MAX_GET_DEPTH` to 3: `depth` means structural nesting, and properties are not a nesting
  level; it also gives no way to pick visual over audio.
