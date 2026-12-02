# ADR-0028: Described output schemas describe the MCP result

- **Status:** Accepted (product owner, 2026-11-25)
- **Date:** 2026-11-25
- **Deciders:** Cutweave maintainers (drafted by the issue #146 fix)
- **Supersedes:** none (amends the MCP surface of ADR-009, arch §14 and §23)
- **Architecture refs:** `docs/01-architecture.md` §14, §18, §23

## Context

`cutweave_describe_command` returned the registry's output schema, the one the RPC layer's results satisfy. MCP results differ from the RPC output in two documented ways:

- Text that comes from media files is wrapped as `{"untrusted": true, "text": "..."}` (prompt-injection hygiene, §14, §18). The fields are listed in `results::UNTRUSTED_FIELDS`: progress messages and errors of `job_wait`, `job_status`, `job_list` and `job_cancel`, and `media_import` failures.
- `render_frame` returns the picture as an image content block, so `structuredContent` has no `data`.

A client that validates `structuredContent` against the described schema rejected real results, for example every `job_wait` on an analysis job. The M1 exit suite found it (WP-1O.04, "Found by the suite" item 1, issue #146) and the conformance checker worked around it by unwrapping the wrappers before validating.

## Decision drivers

- A described schema must be true of what the tool returns; a client may validate against it.
- The shape rules must live in one place, so the schema and the result cannot drift apart.
- The tools list must stay within the R33 budget (at most 20 tools, about 5k tokens).
- RPC and the CLI keep their results and schemas unchanged.

## Considered options

1. **Describe the MCP shape, generated from the wrapping tables** (chosen). `cutweave_describe_command` returns `output_schema` as MCP returns it, derived from `UNTRUSTED_FIELDS` and the image field table by the same code path that applies them to results.
2. **Serve both schemas** (`output_schema` for RPC, `mcp_output_schema` for MCP). Rejected: two schemas to read, and a client would pick the wrong one.
3. **Drop the wrappers** over MCP. Rejected: they are the untrusted-text defence of §14.
4. **Keep the registry schema and document the differences.** Rejected: it is the bug.

## Decision

`output_schema` in `cutweave_describe_command` is the schema of the MCP result's `structuredContent`:

- Each untrusted field's string schema becomes the wrapper's schema: `{"type":"object","properties":{"untrusted":{"const":true},"text":{"type":"string"}},"required":["untrusted","text"],"additionalProperties":false}`. A nullable field stays nullable (`anyOf` of `null` and the wrapper), and its description is kept.
- `render_frame`'s `data` is removed from `properties` and `required`. The picture is the image content block (or, above 1568 px, a resource link); `mime` and the metadata stay in `structuredContent`.
- Other commands' schemas are unchanged.

The schema is built by `results::mcp_output_schema` from the same rule and table `wrap_untrusted` applies to a result (since 2026-12-01: free-form by default, with `TRUSTED_FIELDS` the exceptions; `UNTRUSTED_FIELDS` until then) and from `IMAGE_FIELDS`, which `render_frame` uses. A change to either changes both the result and its schema. The input schema, the RPC and CLI results and the registry are unchanged. `outputSchema` is still not listed in `tools/list`.

**Decided by:** the conformance suite validates every result against the described schema with no unwrapping (the checker's `unwrap_untrusted` is removed), plus a check that the described `job_wait` error accepts the wrapper and `null` and refuses a plain string. Fallback: revert to the registry schema and the unwrapping checker.

## Consequences

**Positive**

- A client can validate `structuredContent` against the described schema.
- One table drives results and schemas; the conformance suite catches a drift.
- No change to the tools list: 20 tools, about 4908 tokens before and after (Standard profile, full engine); 19 tools, about 4589 tokens on the stub engine.

**Negative / costs**

- `output_schema` from `cutweave_describe_command` no longer equals the RPC one for 5 commands (`media.import`, `job.status`, `job.wait`, `job.list`, `job.cancel`) plus `render.frame`. A client that read the old schema to decode a described `job_wait` as a plain string must read `error.text` and `progress.message.text` (it already had to, since the results were wrapped).
- The parity test still compares MCP with RPC after unwrapping, by design.

**Follow-ups**

- Transcripts and media metadata join `UNTRUSTED_FIELDS` with the commands that return them; their schemas follow without more work.

## Amendment, 2026-12-01: label by default, and two surfaces the wrapper could not reach

- **Status:** Accepted (product owner, 2026-12-01)
- **Scope:** the decision above is unchanged. What changed is *which* strings are wrapped, and two agent-facing places a wrapper cannot go. Found by #347.

### What #347 found

Labelling was applied from `results::UNTRUSTED_FIELDS`, a hand-maintained list of (command, JSON Pointer) rows, so a field was labelled only where someone had remembered to list it: item names were wrapped in a contact sheet and in job messages and plain in `item.get` and `timeline.get`, and so were track and sequence names, marker labels, media paths, font families, plugin text, checkpoint and undo labels, and the `cutweave://project` and timeline resources, which were never labelled at all. 282 of the 344 free-form strings the MCP surface returns needed a label; 17 had one.

### The rule is inverted

`results::UNTRUSTED_FIELDS` is gone. `wrap_untrusted` walks a result against that command's registry output schema and labels **every string the schema types as free-form** — one with no `enum`, `const`, `pattern` or `format` pinning its vocabulary — plus any string the schema does not describe at all (unknown is not known to be the engine's). The exceptions are `results::TRUSTED_FIELDS`, the engine's own plain-string fields (a `changed` report's field names, a MIME type, a timecode, a paging cursor, an `error_code`, the engine's own catalogues). `mcp_output_schema` walks the same rule over the schema from the same table, so result and described schema still cannot drift. A new command, or a new string field on an old one, is labelled with no table edit; a claim that a field is the engine's own needs a row, and a test over the whole registry fails on an unclassified free-form string and on a stale row.

The wrapper itself is unchanged, and it cannot be spoofed: it is JSON structure, so a name that spells `{"untrusted": false, ...}` out, or carries the punctuation of one, is escaped inside `text`.

### 1. A command error's human text (chosen: move the names out of the message)

> "Move names out of messages (Recommended). `message` keeps only the engine's own words; every interpolated file name, path or person-typed string moves into a structured field beside it, labelled like any other untrusted string, so an agent still sees everything it needs to self-correct."

`CmdError::Invalid` gains `quoted: Vec<QuotedText>` — each `{what, text}`, `what` a pinned vocabulary (`path`, `name`) and `text` the value — added with `CmdError::quoting`. It is absent on the wire when empty, so no existing error changes shape. The MCP layer labels every `/error/quoted/*/text`, and also `/error/id` where the id is text rather than an engine id (a checkpoint's name, a command name, a plugin's id: `ResourceKind::id_is_text`); those two variants' messages no longer quote such an id. `message`, `msg`, `detail` and `hint` stay plain strings and now carry only the engine's own words. Where the thing has an engine id (a track, a collection, a folder, a history record), the message names it by that id rather than by its name, which is also more useful to an agent. An `Internal` carries no `quoted`: the three io failures that named a project folder no longer name it.

`scripts/check-error-text.py` (`just lint-error-text`, part of `just check`) is the gate: every `format!` that flows into a `CmdError` must not interpolate a value that names outside text. It reads one statement, a local error helper, or a `-> String` helper of a file that builds errors; it cannot see a value that reaches a message through another binding or another crate's error type, and its docstring says so.

### 2. A resource's protocol metadata (chosen: use the sequence id)

> "Use the sequence ID (Recommended). The protocol `name` and `title` carry the id; the human name appears only inside the resource body, labelled."

`resources::timeline_resource` names a timeline `timeline seq_…` / "Timeline of sequence seq_…". A resource's `name` and `title` are MCP protocol strings with no field a label could go in, so no text from the document goes in them. The sequence's own name reaches an agent through `cutweave://project` and `timeline.get`, labelled.

### The cost, accepted rather than re-litigated

The wrapper adds 26 bytes per labelled string. Measured on the committed M1 timeline fixture (2 tracks, 7 unnamed items): 1,392 → 1,470 bytes, **+5.6%**. On a synthetic 1,000-item `timeline.get depth 2 detail: concise` where every item has a name: 94,873 → 120,951 bytes, **+27.5%** — the worst realistic case. A timeline **resource** page is capped at 4 KB and labelling happens before paging, so a named timeline yields roughly **20–25% more pages**. The shape of the wrapper is what would reduce this, and it is fixed by the decision above.

## Links

- Architecture: `../01-architecture.md` §14, §18
- Issue #146; [M1 exit](../milestones/M1-exit.md) "Found by the suite" item 1
