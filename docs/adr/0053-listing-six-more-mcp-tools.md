# ADR-0053: Which of six catalog commands become listed MCP tools

- **Status:** Proposed
- **Date:** 2026-12-01
- **Deciders:** Product owner
- **Supersedes:** none. It reopens [ADR-0044](0044-listing-render-contact-sheet.md), which left `render_contact_sheet` unlisted "until the standard budget is next decided", and it is the "decided again" that [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md) points 3 and 4 and [ADR-0040](0040-mcp-at-scale.md) questions 3 and 4 leave open
- **Architecture refs:** `docs/01-architecture.md` §14 (tool strategy, tool-list budget, seeing without screenshots)

> Process: [docs/06-dev-process.md](../06-dev-process.md) §9. The orchestrator drafted this ADR; only the product owner accepts it.
> Decided by: the product owner, one answer per tool (see Decision). The measurements named under Pass criteria confirm the figures after acceptance.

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

- **`project_new` and `render_contact_sheet` are the two that blocked the agent.** The listed `project_open` opens a project that exists; with only listed tools an agent starting from nothing cannot create one. #287's own text assumes `render_contact_sheet` is a tool: its scope says "validate visually through `render_contact_sheet` byte counts". ADR-0044 declined to list it because 169 tokens were missing.
- **The other four were merely reachable.** `cutweave_query` worked for `audio.get_levels`, `item.get` and `keyframe.eval`, and `cutweave_execute` for `audio.normalize`. Listing them saves the agent the search and the describe call, and no more.

Two caveats on "blocked". Every test in the repo creates a project with `cutweave_execute{steps:[{cmd:"project.new"}]}`, and `cutweave_search_commands` finds `project.new` and `render.contact_sheet` by a user's words, so both are reachable in two or three calls; what is missing is discovery by an agent that reads only `tools/list`. And no model has yet been run in the loop (WP-2I.09's evaluation ran on the stub engine, which has no renderer, ADR-0044), so none of the call savings below is measured.

### What ADR-0039 and ADR-0040 allow

ADR-0039 (Accepted): the standard `/mcp` list stays within **8,000 tokens** (`ceil(bytes / 4)` of the compact `tools/list` result) and **36 tools** (counting the 4 generic tools), with validation-only schemas and a description of at most 300 characters with one example. ADR-0040 (Accepted): that budget applies to clients that load every definition at the start; clients that defer definitions (Claude Code, Copilot CLI) are served by `/mcp/described`, which lists the same tools in the same order with parameter descriptions and has its own budget of **16,000 tokens**. The names of the two lists must match (a test compares them). From Phase 3, each feature area gets at most two core tools (ADR-0040 question 3), and the P3 to P5 tools `text_add`, `caption_generate`, `effect_add`, `transition_add`, `composition_create` and `ai_*` are already planned against the same list.

### The numbers

From the generated `docs/reference/mcp-core-tools.md` on main (2026-12-01):

| List | Tools | Tokens | Free |
|---|---|---|---|
| `/mcp` standard (and `/mcp/full`) | 32 of 36 | 7,927 of 8,000 (31,707 bytes) | 73 tokens, 4 tool slots |
| `/mcp/described` | 32 of 36 | 15,368 of 16,000 | 632 tokens |

The described list costs about 1.94 times the standard one for the same tools (15,368 / 7,927). The 73 free tokens are what is left after ADR-0044 measured 127.

What each promotion costs. Only `render_contact_sheet` is measured (ADR-0044: 1,186 bytes, 297 tokens, with 9 parameters and its annotations). The other five are **estimates by analogy** with listed tools of similar parameter count in the `tools/list` snapshot (`clip_trim` 257 tokens, `sequence_create` 284, `job_wait` 130, `item_delete` 112, `keyframe_set` 726); they are to be measured when the list is next built:

| Tool | Parameters | Standard list, tokens | Described list, about 1.94x |
|---|---|---|---|
| `project_new` | 6 (`name`, `format`, `still_duration`, `proxy_policy`, `settings`, `main_magnetic`; two are nested objects) | about 350 (300 to 450) | about 680 |
| `render_contact_sheet` | 9 | 297 (measured) | about 580 |
| `audio_normalize` | 10 (two enums) | about 300 | about 580 |
| `keyframe_eval` | 7 (`prop` is a property enum) | about 300 (250 to 400) | about 580 |
| `audio_get_levels` | 4 | about 170 | about 330 |
| `item_get` | 2 | about 110 | about 210 |
| **The six** | | **about 1,530** | **about 2,960** |
| **The strongest two** | | **about 650** | **about 1,260** |

Against 73 free tokens on the standard list and 632 on the described one, the strongest two need about 575 more on the standard list and about 630 more on the described one (15,368 + 1,260 = 16,628). All six need about 1,460 more on the standard list (9,457), about 2,330 more on the described one (18,328), and two more tool slots than exist (38 of 36).

## Decision drivers

- An agent that starts from nothing should be able to create a project, and to look at the edit, with the tools it is given at the start.
- The standard list is paid for in every session of a client that loads all definitions; it was fixed at 8,000 tokens by ADR-0039 and ADR-0040, and no tool is to be made less accurate to make room.
- Room for the P3 to P5 core tools is also taken from the same 36 tools and the same tokens.
- A listed tool saves an agent two calls (`cutweave_search_commands`, `cutweave_describe_command`) per command it has not used before; that saving has not been measured with a model.
- The owner should be able to accept some of these and not others.

## Considered options

Each tool is a separate question; the funding of whatever is accepted is a further one.

**The tools, strongest case first**

1. **List `project_new`.** Cost about 350 tokens (300 to 450). The only way to start work with listed tools alone; `project_info` says "Start here" and `project_open` needs a folder that exists. The description must be short, since `format` and `settings` are nested: the example can show `{"name":"Trip"}` and leave the rest to `cutweave_describe_command`. Its use is once per project, so the cost per call is the highest of the six; its case is that without it the list has a hole at the first step. This is also where the stray default sequence (see the sibling bug on `project.new`) bites, so listing it is better done after, or together with, that fix.
2. **List `render_contact_sheet`.** Cost 297 tokens, measured. It is how an agent sees a stretch of the edit in one call instead of one `render_frame` per time. ADR-0044 did not list it for want of 169 tokens and said the question returns "with ADR-0041 and the first measurements of WP-2I.06 and WP-2I.09". WP-2I.06's flows use it, so this is that measurement. Its result carries item names, which must be wrapped as untrusted text (it already is).
3. **List `audio_normalize`.** About 300 tokens. Flow (a) of #287 uses it, and an audio fix is a thing a user asks for by name. Its parameters are the largest set of the four and it is a mutating tool, so its schema is the one where "no parameter descriptions" costs the most (`mode`, `target` against `preset`, `ceiling`). It would count as the audio area's second core tool beside `audio_set`.
4. **List `audio_get_levels`.** About 170 tokens. It is the query that tells an agent whether the normalize worked, and the sibling bug on the two loudness queries shows that agents pick the wrong one. Listing both would make the choice visible; listing neither leaves it hidden in the catalog. If `audio_normalize` is not listed, this one has little reason to be.
5. **List `keyframe_eval`.** About 300 tokens. It reads the value of a property at a time, which verifies a reframe or a fade; `timeline_get` does not return properties (sibling enhancement). It is the least used of the six in #287's flows.
6. **List `item_get`.** About 110 tokens, the cheapest. It is the query an agent falls back to for any property `timeline_get` lacks. If `timeline_get` gains a `fields` option (sibling enhancement), the need for `item_get` shrinks and this case weakens.

**How to fund what is accepted**

A. **Raise the standard budget** (and the described one in step, since the names must match). The strongest two: standard to 8,600 (7,927 + 650 = 8,577 estimated), described to 17,000 (16,628 estimated). All six: standard to about 9,500 and described to about 18,500, and the tool cap from 36 to 38 or more.
B. **Unlist `view_get` and `view_set`**, 649 tokens together (78 and 571; ADR-0039 option 2, ADR-0041 and ADR-0044 each considered it and did not choose it). That funds the strongest two with about 70 tokens to spare (7,927 - 649 + 650 = 7,928), and the described list too (15,368 - about 1,260 + about 1,260, assuming the two view tools cost the same 1.94 times there). It does not fund anything more: all six this way is about 8,800 tokens and exactly 36 tools. The cost is real: an agent in the app would then show the user something through `cutweave_execute`, and `view_get` is how it learns what the user is looking at.
C. **Shorten the listings.** The examples cost about 310 tokens in all (ADR-0039) and ADR-0044 found about 95 bytes (24 tokens) of wording that can go without losing a fact. This funds, at best, one of the cheap tools and gives up the one piece of usage documentation in the list.
D. **List some of them on `/mcp/described` only.** ADR-0040 requires the two lists to have the same tools in the same order, and a test holds them to it; that rule would have to change. It would serve exactly the clients that defer definitions and cost the load-everything clients nothing. Not recommended: it makes the two lists different products.
E. **Do nothing.** Keep all six in the catalog and improve discovery instead (the keywords of `audio.get_levels` already exist; the server instructions name the namespaces). Free, but then an agent starting from nothing still needs a search to create a project.

## Decision

Not decided here. **Decided by:** the product owner, with one answer per line.

| Q | Question | Cost, standard list | Recommendation |
|---|---|---|---|
| 1 | List `project_new`? | about 350 tokens | Yes |
| 2 | List `render_contact_sheet`? | 297 tokens | Yes |
| 3 | List `audio_normalize`? | about 300 tokens | Not now |
| 4 | List `audio_get_levels`? | about 170 tokens | Not now |
| 5 | List `keyframe_eval`? | about 300 tokens | Not now |
| 6 | List `item_get`? | about 110 tokens | Not now |
| 7 | How are the accepted ones paid for? | | Option A |

The recommendation, with its reasons:

- **Accept Q1 and Q2.** They are the two that blocked the scripted agent, and Q2's refusal in ADR-0044 was for 169 tokens and was explicitly provisional. Together they cost about 650 tokens, 8% of the standard list, 34 of 36 tools.
- **Fund them with option A, a standard budget of 8,600 tokens** (and 17,000 for the described list). Option B takes away what the in-app agent uses to look at the user's screen, which three earlier ADRs declined to do; 8,600 is a rise of 600 tokens, paid only by clients that load everything, which ADR-0040 already named as the audience the budget is for. If the owner wants the budget held at 8,000, option B is the way, and then the two tools cost nothing more.
- **Leave Q3 to Q6 in the catalog for now.** They were reachable and worked. Adding the four would put the list at about 9,450 tokens and 38 tools, past the cap, and would take the room the P3 to P5 core tools (`text_add` is already waiting on "the next standard-budget change") need. ADR-0040 asked for the first evaluation with a model in the loop before more tokens are spent; if it shows agents stumbling on `audio_normalize` or the loudness pair, Q3 and Q4 are the first to promote, together, since a normalize is verified with a levels query.
- **Do the sibling bug on `project.new`'s stray sequence first or together with Q1,** so the tool that is listed does not make the first thing an agent does a trap.

## Consequences

**Positive**

- If Q1 and Q2 are accepted, an agent can create a project and look at an edit with listed tools alone; no search is needed for the first and the last step of a flow.
- The owner can accept a subset, and each tool's cost is written down next to its case.
- The estimates are labelled, and one of the six is measured.

**Negative / costs**

- Every session of a client that loads all definitions pays the tokens: about 650 for the strongest two, about 1,530 for all six, which is 8% to 19% of today's list.
- The standard budget is raised (option A) or `view_get` and `view_set` stop being listed (option B). Either changes what ADR-0039 and ADR-0044 left standing.
- Four of the tools stay one step from an agent if only Q1 and Q2 are accepted, and the 36-tool cap is not enough for the plan in any case; the cap is decided again when the P3 tools arrive (ADR-0039 point 4).

**Follow-ups**

- If Q1 or Q2 is accepted: for each tool, its command's attribute becomes `mcp = "core"`, a `[[tool]]` entry with description and example goes into `crates/cutweave-api/mcp_core.toml`, `[[pending]]` loses `render_contact_sheet`, `[profiles]` carries the new figures, and the snapshots and `docs/reference/mcp-core-tools.md` are regenerated (`cargo xtask gen`). ADR-0044 is marked superseded for `render_contact_sheet`, and arch §14 and §23 are updated by the integrator.
- Measure the real size of each of the six listings when the list is next built, and replace the estimates in this ADR's table.
- WP-2I.06b (the deferred three-OS and nightly runs) and WP-2I.09 (the evaluation with a model in the loop) are where the call savings would first be measured.

**Pass criteria** (after acceptance): the `tools/list` snapshots and the generated reference match the registry; `[profiles]` carries the accepted figures and CI fails when a list leaves them; the standard and described lists have the same names in the same order; each accepted tool is only its command (same input schema, result and errors); a test calls each accepted tool over MCP on both transports.

## Links

- Architecture: `../01-architecture.md` §14
- Work packages: `../wbs/P2-core-editor.md` (WP-2I.06, WP-2I.02, WP-2I.05); issue #287 (the scripted run); its gap issues #347 to #355 (untrusted text #347, loudness queries #348, stray sequence #349, `timeline_get` properties #353); WP-2I.06b (#356)
- The list and its measured size: `../reference/mcp-core-tools.md`; the table: `../../crates/cutweave-api/mcp_core.toml`
- Related: [ADR-0009](0009-mcp-server.md), [ADR-0039](0039-mcp-tool-list-budget-and-parameter-docs.md), [ADR-0040](0040-mcp-at-scale.md), [ADR-0041](0041-expected-rev-in-the-listed-tool-schemas.md), [ADR-0044](0044-listing-render-contact-sheet.md)
