# ADR-0053: Which of six catalog commands become listed MCP tools

- **Status:** Accepted (product owner, 2026-12-01)
- **Date:** 2026-12-01 (accepted; drafted the same day)
- **Deciders:** Product owner
- **Supersedes:** [ADR-0044](0044-listing-render-contact-sheet.md) for `render_contact_sheet` only (it is now listed). **Amends** the 8,000 and 16,000 token figures of [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md) and [ADR-0040](0040-mcp-at-scale.md) (now 8,600 and 17,000); the 36-tool cap and everything else in them stand. It answers what ADR-0044 left `render_contact_sheet` unlisted "until the standard budget is next decided", and it is the "decided again" that [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md) points 3 and 4 and [ADR-0040](0040-mcp-at-scale.md) questions 3 and 4 leave open
- **Architecture refs:** `docs/01-architecture.md` §14 (tool strategy, tool-list budget, seeing without screenshots)

> Process: [docs/06-dev-process.md](../06-dev-process.md) §9. The orchestrator drafted this ADR; the product owner accepted it on 2026-12-01. The measurements named under Pass criteria confirm the figures when the work package builds it.

## Context

WP-2I.06 (#287) built two scripted-agent flows that drive the editor through the MCP surface only. They found that six commands an agent needs are not listed tools. They are reachable through `cutweave_execute` and `cutweave_query` (found with `cutweave_search_commands`), or, for `render_contact_sheet`, wait under `[[pending]]` in `crates/cutweave-api/mcp_core.toml`:

| Command | Tool name if listed | Today |
|---|---|---|
| `project.new` | `project_new` | catalog, `cutweave_execute` |
| `render.contact_sheet` | `render_contact_sheet` | catalog, `cutweave_query`; `[[pending]]` |
| `audio.normalize` | `audio_normalize` | catalog, `cutweave_execute` |
| `audio.get_levels` | `audio_get_levels` | catalog, `cutweave_query` |
| `item.get` | `item_get` | catalog, `cutweave_query` |
| `keyframe.eval` | `keyframe_eval` | catalog, `cutweave_query` |

The six are not equal in what the scripted run found.

- **`project_new` and `render_contact_sheet` are the two the agent could not find from `tools/list`.** The listed `project_open` opens a project that exists; from the list alone an agent starting from nothing has no way to see how to create one. #287's own text assumes `render_contact_sheet` is a tool: its scope says "validate visually through `render_contact_sheet` byte counts". ADR-0044 declined to list it because 169 tokens were missing.
- **The other four were merely reachable.** `cutweave_query` worked for `audio.get_levels`, `item.get` and `keyframe.eval`, and `cutweave_execute` for `audio.normalize`. Listing them saves the agent the search and the describe call, and no more.

Two caveats on "could not find": neither was unreachable. Every test in the repo creates a project with `cutweave_execute{steps:[{cmd:"project.new"}]}`, and `cutweave_search_commands` finds `project.new` and `render.contact_sheet` by a user's words, so both are reachable in two or three calls; what is missing is discovery by an agent that reads only `tools/list`. And no model has yet been run in the loop (WP-2I.09's evaluation ran on the stub engine, which has no renderer, ADR-0044), so none of the call savings below is measured.

### What ADR-0039 and ADR-0040 allow

ADR-0039 (Accepted): the standard `/mcp` list stays within **8,000 tokens** (`ceil(bytes / 4)` of the compact `tools/list` result) and **36 tools** (counting the 4 generic tools), with validation-only schemas and a description of at most 300 characters with one example. ADR-0040 (Accepted): that budget applies to clients that load every definition at the start; clients that defer definitions (Claude Code, Copilot CLI) are served by `/mcp/described`, which lists the same tools in the same order with parameter descriptions and has its own budget of **16,000 tokens**. The names of the two lists must match (a test compares them). From Phase 3, each feature area gets at most two core tools (ADR-0040 question 3), and the P3 to P5 tools `text_add`, `caption_generate`, `effect_add`, `transition_add`, `composition_create` and `ai_*` are already planned against the same list.

### The numbers

**Measurement basis.** Every figure below is the compact `tools/list` as the full engine serves it: 32 tools, **including `render_frame`**, as ADR-0039 defines the budget. It is not the standard snapshot `crates/cutweave-api/tests/snapshots/mcp__tools_list_standard.snap`, which has 31 tools without `render_frame` and reads about 7,705 tokens (a 222-token difference). From the generated `docs/reference/mcp-core-tools.md` on main (2026-12-01):

| List | Tools | Tokens | Free |
|---|---|---|---|
| `/mcp` standard (and `/mcp/full`) | 32 of 36 | 7,927 of 8,000 (31,707 bytes) | 73 tokens, 4 tool slots |
| `/mcp/described` | 32 of 36 | 15,368 of 16,000 | 632 tokens |

The described list costs about 1.94 times the standard one for the same tools (15,368 / 7,927). The 73 free tokens are what is left after ADR-0044 measured 127.

What each promotion costs. Only `render_contact_sheet` is measured (ADR-0044: 1,186 bytes, 297 tokens, with 9 parameters and its annotations). The other five are **estimates by analogy** with listed tools of similar parameter count in the `tools/list` snapshot (`clip_trim` 257 tokens, `sequence_create` 284, `job_wait` 130, `item_delete` 112, `keyframe_set` 726); they are to be measured when the list is next built:

| Tool | Parameters | Standard list, tokens | Described list, about 1.94x |
|---|---|---|---|
| `project_new` | 6 (`name`, `format`, `still_duration`, `proxy_policy`, `settings`, `main_magnetic`; two are nested objects) | **665 (measured 2026-12-01; estimated about 350)** | **1,853 (measured)** |
| `render_contact_sheet` | 9 | 297 (measured) | about 580 |
| `audio_normalize` | 10 (two enums) | about 300 | about 580 |
| `keyframe_eval` | 7 (`prop` is a property enum) | about 300 (250 to 400) | about 580 |
| `audio_get_levels` | 4 | about 170 | about 330 |
| `item_get` | 2 | about 110 | about 210 |
| **The six** | | **about 1,530** | **about 2,960** |
| **The strongest two** | | **about 650** | **about 1,260** |

Against 73 free tokens on the standard list and 632 on the described one, the strongest two need about 575 more on the standard list and about 630 more on the described one (15,368 + 1,260 = 16,628). All six need about 1,460 more on the standard list (9,457), about 2,330 more on the described one (18,328), and two more tool slots than exist (38 of 36).

### Evidence from WP-2I.06 for ADR-0039's "look again" clause

ADR-0039 removed every parameter description from the listed input schemas to stay inside 8,000 tokens, and said the question is looked at again after WP-2I.06, the first scripted run. WP-2I.06 has now run, and it is the first real evidence either way. The strongest piece is #352: an agent passed pixels to `transform.position` because "canvas units" (1.0 is one canvas width or height) is written only in `crates/cutweave-model/src/item.rs:53`, put the picture off the canvas, and the only signal was a black frame (plus the `offscreen` entry in `items_hidden`). That is a concrete cost of the validation-only schemas. It is evidence, not proof: the listed description of `item_set_props` is short and the trap is subtle, so a parameter description might not have prevented it either. #354 (properties missing from `timeline_get`), #355 (a key at the item's end) and #348 (two loudness queries) point the same way: agents lost calls to facts the list does not carry. The same run also found that the discovery cost this ADR is about is paid in calls, not only in tokens, and it did not measure a model's use of the tools (WP-2I.09). Parameter docs are a separate question from which tools are listed; this ADR does not reopen them, but the owner should read the two together, since both compete for the same tokens.

## Decision drivers

- An agent that starts from nothing should be able to create a project, and to look at the edit, with the tools it is given at the start.
- The standard list is paid for in every session of a client that loads all definitions; it was fixed at 8,000 tokens by ADR-0039 and ADR-0040, and no tool is to be made less accurate to make room.
- Room for the P3 to P5 core tools is also taken from the same 36 tools and the same tokens.
- A listed tool saves an agent two calls (`cutweave_search_commands`, `cutweave_describe_command`) per command it has not used before; that saving has not been measured with a model.
- The owner should be able to accept some of these and not others.

## Considered options

Each tool is a separate question; the funding of whatever is accepted is a further one.

**The tools, strongest case first**

1. **List `project_new`.** Cost about 350 tokens (300 to 450) — **the estimate this case rested on; measured at 665 on 2026-12-01, which reversed the decision (see the amendment under Decision).** The only way to start work with listed tools alone; `project_info` says "Start here" and `project_open` needs a folder that exists. The description must be short, since `format` and `settings` are nested: the example can show `{"name":"Trip"}` and leave the rest to `cutweave_describe_command`. Its use is once per project, so the cost per call is the highest of the six; its case is that without it the list has a hole at the first step. This is also where the stray default sequence (see the sibling bug on `project.new`) bites, so listing it is better done after, or together with, that fix.
2. **List `render_contact_sheet`.** Cost 297 tokens, measured. It is how an agent sees a stretch of the edit in one call instead of one `render_frame` per time. ADR-0044 did not list it for want of 169 tokens and said the question returns "with ADR-0041 and the first measurements of WP-2I.06 and WP-2I.09". WP-2I.06's flows use it, so this is that measurement. Its result carries item names, which must be wrapped as untrusted text (it already is).
3. **List `audio_normalize`.** About 300 tokens. Flow (a) of #287 uses it, and an audio fix is a thing a user asks for by name. Its parameters are the largest set of the four and it is a mutating tool, so its schema is the one where "no parameter descriptions" costs the most (`mode`, `target` against `preset`, `ceiling`). It would count as the audio area's second core tool beside `audio_set`.
4. **List `audio_get_levels`.** About 170 tokens. It is the query that tells an agent whether the normalize worked, and the sibling bug on the two loudness queries shows that agents pick the wrong one. Listing both would make the choice visible; listing neither leaves it hidden in the catalog. If `audio_normalize` is not listed, this one has little reason to be.
5. **List `keyframe_eval`.** About 300 tokens. It reads the value of a property at a time, which verifies a reframe or a fade; `timeline_get` does not return properties (sibling enhancement). It is the least used of the six in #287's flows.
6. **List `item_get`.** About 110 tokens, the cheapest. It is the query an agent falls back to for any property `timeline_get` lacks. If `timeline_get` gains a `fields` option (sibling enhancement), the need for `item_get` shrinks and this case weakens.

**How to fund what is accepted**

The funding options, with what each spends and what pays for it (standard tokens; the described list is about 1.94 times as much). Token costs of the tools are the estimates in the table above (297 measured for `render_contact_sheet`); free room today is 73 tokens on standard and 632 on described.

| Option | Strongest two (about 650 tokens; 34 of 36 tools) | All six (about 1,530 tokens; 38 tools) | What it costs |
|---|---|---|---|
| **A. Raise the budgets** | Standard 8,000 to 8,600 (7,927 + 650 = about 8,577); described 16,000 to 17,000 (15,368 + 1,260 = about 16,628) | Standard to about 9,500, described to about 18,500, and the 36-tool cap to 38 or more | Every session of a client that loads all definitions pays the rise: 8% for two tools, 19% for six |
| **B. Unlist `view_get` and `view_set`** (78 + 571 = about 648 tokens; ADR-0039 option 2, ADR-0041 and ADR-0044 each declined it) | Fits: 7,927 - 648 + 650 = about 7,929, roughly 70 to spare; the described list likewise (about 1,260 out, about 1,260 in) | Does not fit: about 8,800 tokens, over by about 800, though exactly 36 tools | An in-app agent shows the user things through `cutweave_execute` and loses `view_get` as the way to see what the user is looking at |
| **C. Trim wording and examples** (examples about 310 tokens; ADR-0044 found about 24 tokens of safe wording) | Not enough: pays for one cheap tool at best | Not enough | Gives up the one piece of usage documentation left in the list |
| **D. List on `/mcp/described` only** | No cost to load-everything clients; fits the described list only with its own rise | Same | ADR-0040's same-names-and-order rule and its test must change; the two lists become different products |
| **E. Do nothing** | Free | Free | An agent starting from nothing still needs a search to create a project; discovery is improved by keywords and instructions only |

Any subset works the same way: one tool costs its row of the first table, for example `render_contact_sheet` alone is 297 tokens (standard to about 8,300 under A; under B it fits with about 420 to spare), `project_new` alone about 350 (**measured at 665; this arithmetic used the estimate**).

## Decision

Accepted by the product owner on 2026-12-01, as recommended. Confirmed choices: **list `project_new` and `render_contact_sheet`; keep `audio_normalize`, `audio_get_levels`, `item_get` and `keyframe_eval` in the catalog for now; pay for it with option A, raising the standard budget from 8,000 to 8,600 tokens and the described budget from 16,000 to 17,000; the 36-tool cap stays (34 of 36 used).**

**Amended 2026-12-01, after measurement: `project_new` is *not* listed.** When the listings were built for WP-2I.06c (#357), `project_new` measured **665 tokens (2,658 bytes)** against this ADR's estimate of about 350 — its `settings` parameter alone is 1,322 bytes of lean schema, and `format` another 404. Listing both tools would have reached about **8,890 tokens against the 8,600 agreed here, some 290 over**, and about 17,800 against 17,000 on the described list. Shown the measured figures, the product owner answered **"Contact sheet only"**: `render_contact_sheet` is listed, `project_new` stays unlisted and reachable through `cutweave_execute`, the budgets stay at 8,600 and 17,000 (contact sheet alone fits both with room, at about 8,225 and 16,000), and `project_new` is to be revisited with the P3 tool additions. The MCP server instructions gain a one-line hint that a project is created with `cutweave_execute` `project.new`; the instructions are not part of the tool-list budget (`ListSize::of` measures `{"tools": …}` only), though they have their own 4,096-character cap where Claude Code truncates them.

**Why the estimate was wrong, which is the lesson worth keeping:** it was made by analogy on *parameter count*, and that badly understates a command whose parameters are nested objects. `project.new` has six parameters but two of them are whole patch types, and its raw input schema is 7,760 bytes — larger than any tool then listed. Estimating a listing by counting parameters is not safe; the figures in the table below are superseded by measurement wherever the two disagree.

| Q | Question | Cost, standard list | Answer |
|---|---|---|---|
| 1 | List `project_new`? | **665 tokens (measured; estimated about 350)** | **No** — amended 2026-12-01, see above |
| 2 | List `render_contact_sheet`? | 297 tokens | **Yes** |
| 3 | List `audio_normalize`? | about 300 tokens | Not now |
| 4 | List `audio_get_levels`? | about 170 tokens | Not now |
| 5 | List `keyframe_eval`? | about 300 tokens | Not now |
| 6 | List `item_get`? | about 110 tokens | Not now |
| 7 | How are the accepted ones paid for? | | **Option A**: standard 8,600, described 17,000, cap stays 36 |

1. `project.new` and `render.contact_sheet` become core tools (`mcp = "core"`, a `[[tool]]` entry each in `crates/cutweave-api/mcp_core.toml`); `render_contact_sheet` leaves `[[pending]]`.
2. `STANDARD_BUDGET`, the standard and `full` figures of `[profiles]` (and `[budget]`) carry **8,600** tokens; the described figure and `DESCRIBED_BUDGET` carry **17,000**. The minimal profile and the 36-tool cap are unchanged.
3. The other four commands stay catalog commands reached through `cutweave_execute` and `cutweave_query`. They are promoted only by a later decision, with the measurements of WP-2I.09.
4. Fix #349 (the stray default sequence of `project.new`) before or with the listing, so the first thing a new agent does is not a trap.

The reasons, as put to the owner:

- Q1 and Q2 are the two the scripted agent could not find from the list, and ADR-0044's refusal of Q2 was for 169 tokens and explicitly provisional. Together they cost about 650 tokens, 8% of the standard list, 34 of 36 tools.
- Option A over B: B takes away what the in-app agent uses to look at the user's screen, which three earlier ADRs declined to do; 8,600 is a rise of 600 tokens, paid only by clients that load everything, the audience ADR-0040 names for the budget.
- Q3 to Q6 were reachable and worked; the four would put the list at about 9,450 tokens and 38 tools, past the cap.

## Consequences

**Positive**

- If Q1 and Q2 are accepted, an agent can create a project and look at an edit with listed tools alone; no search is needed for the first and the last step of a flow.
- The owner can accept a subset, and each tool's cost is written down next to its case.
- The estimates are labelled, and one of the six is measured.

**Negative / costs**

- Every session of a client that loads all definitions pays the tokens: about 650 for the strongest two, about 1,530 for all six, which is 8% to 19% of today's list.
- The standard budget is raised (option A) or `view_get` and `view_set` stop being listed (option B). Either changes what ADR-0039 and ADR-0044 left standing.
- Four of the tools stay one step from an agent if only Q1 and Q2 are accepted, and the 36-tool cap is not enough for the plan in any case; the cap is decided again when the P3 tools arrive (ADR-0039 point 4).

**What comes next.** ADR-0039 itself states: "Later phases add to this: the plan names `text_add`, `caption_generate`, `effect_add`, `transition_add`, `composition_create` and `ai_*` as core tools for P3 to P5. With them the list passes 36 tools as well as any token figure discussed here." The tool cap and the budgets are therefore revisited when the P3 tools arrive (ADR-0039 point 4, ADR-0040 question 3); this decision leaves 2 of 36 tool slots to start from. This is context for that decision, not a judgement on this one.

**Follow-ups**

- Implementation: the work package filed for this decision (WP-2I.06c). For each tool, its command's attribute becomes `mcp = "core"`, a `[[tool]]` entry with description and example goes into `crates/cutweave-api/mcp_core.toml`, `[[pending]]` loses `render_contact_sheet`, `[profiles]` carries the new figures, and the snapshots and `docs/reference/mcp-core-tools.md` are regenerated (`cargo xtask gen`). ADR-0044 is marked superseded for `render_contact_sheet`, and arch §14 and §23 are updated by the integrator.
- Measure the real size of each of the six listings when the list is next built, and replace the estimates in this ADR's table. **Done for `project_new` on 2026-12-01 (665 tokens, not about 350), which is what changed the decision; the other four estimates stand unmeasured and should be treated as unreliable for the same reason — they were made by parameter count, and `audio_normalize` and `keyframe_eval` also take nested or enum-heavy parameters.**
- Revisit listing `project_new` with the P3 tool additions, as the owner directed on 2026-12-01. Until then a project is created through `cutweave_execute` `project.new`, and the server instructions say so.
- WP-2I.06b (the deferred three-OS and nightly runs) and WP-2I.09 (the evaluation with a model in the loop) are where the call savings would first be measured.

**Pass criteria** (after acceptance): the `tools/list` snapshots and the generated reference match the registry; `[profiles]` carries the accepted figures and CI fails when a list leaves them; the standard and described lists have the same names in the same order; each accepted tool is only its command (same input schema, result and errors); a test calls each accepted tool over MCP on both transports.

## Links

- Architecture: `../01-architecture.md` §14
- Work packages: `../wbs/P2-core-editor.md` (WP-2I.06, WP-2I.02, WP-2I.05); issue #287 (the scripted run); its gap issues #347 to #355 (untrusted text #347, loudness queries #348, stray sequence #349, `timeline_get` properties #353); WP-2I.06b (#356)
- The list and its measured size: `../reference/mcp-core-tools.md`; the table: `../../crates/cutweave-api/mcp_core.toml`
- Related: [ADR-0009](0009-mcp-server.md), [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md), [ADR-0040](0040-mcp-at-scale.md), [ADR-0041](0041-expected-rev-in-the-listed-tool-schemas.md), [ADR-0044](0044-listing-render-contact-sheet.md)
