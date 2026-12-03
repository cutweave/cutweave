# ADR-0061: Keep transcripts in the project document and bump the schema to v4

- **Status:** Proposed
- **Date:** 2026-12-03
- **Deciders:** Product owner (to accept); drafted under WP-3D.01 (#443)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §4.2, §11, §14, §17; [ADR-0006](0006-project-format.md), [ADR-0035](0035-still-duration-and-image-sequences-in-the-project.md) (the precedent), [ADR-0058](0058-a-project-document-is-untrusted-input.md)

> Process: [docs/06-dev-process.md](../06-dev-process.md) §9. The work package builds on the leading option; the merge waits for the product owner's acceptance.

## Context

WP-3D.01 adds the `Transcript` (words with times in source-media flicks, speakers, segments and provenance) that speech-to-text (WP-3D.02), captions (WP-3E.01) and editing by text (WP-3F) read. Architecture §4.2 already lists `transcripts: Map<TranscriptId, Transcript>` in the project. A transcript is the user's data: a person corrects a word, renames a speaker, and expects undo to work and the work to survive a save. It is also text a document brings with it, so it is checked on open (ADR-0058) and labelled untrusted over MCP (ADR-0028).

Two things need deciding: where a transcript is stored, and what an older build does with a document that has one.

## Decision drivers

- Every mutation is a command applied through `Tx` and undone with the document (ADR-0005). The journal, checkpoints and history already work on one document.
- An older build must not silently drop or misread data it does not know (ADR-0035): saving over a file would lose the transcripts, and the captions that point at them would dangle.
- Nothing is released, so a version bump costs only a no-op migration and its fixtures.
- A 10,000-word transcript is about 1.5 MB of JSON: a command that edits one word must not rewrite all of it in the journal.

## Considered options

1. **In the document, schema v4 with a migration that rewrites nothing (leading).** `Project.transcripts` is a map keyed by `trn_…` ids, left out of the file while empty. `CURRENT_SCHEMA_VERSION` becomes 4; `v3_to_v4` changes nothing but the number, so a v3 build refuses (opens read-only with the usual newer-version message) a v4 file instead of dropping the map.
2. **In the document with no bump (the optional-field pattern of text items, fonts and plugin pins in v3).** A v3 build opens the file, keeps `transcripts` in `extra` and saves it back unchanged, but cannot show or edit it, and a caption item it does not know how to delete would leave a dangling reference. Rejected for the silent misread ADR-0035 describes.
3. **Sidecar files, `transcripts/<id>.json`.** Keeps the main document small, but the journal, undo history, checkpoints and the diff all work over one document; transcripts would need their own, and a project copied without the folder would lose them. Rejected.
4. **Words as their own persistent map keyed by word id.** Cheap diffs, but a word's place is its time, not its id, and a map hides the order that every reader needs. Rejected: words stay an ordered array; the diff for a transcript compares the array by position and emits ops only for the words that differ.

## Decision

We will take option 1.

- `Project.transcripts: OrdMap<TranscriptId, Transcript>` (id prefix `trn_`), omitted while empty. `Transcript` has `id`, `name?`, `source` (`media{media, stream, range?}` or `synthetic`), `language?`, `words`, `segments`, `speakers`, `provenance`. A word has a transcript-local integer `id` that is never reused in that transcript (`next_word` counts), `text`, `start`, `end` (flicks of the source media), `conf?`, `speaker?`, `kind` (`word`, `punct`, `audio_event`) and `flags`.
- **Invariants**, checked by every command and by `Project::validate` (so on open, ADR-0058): each word has `start ≤ end`; the next word starts at or after the end of the previous one (monotonic, non-overlapping); times are non-negative and inside `source.range` when one is given; word ids are unique and below `next_word`; a word's speaker exists; speaker ids are unique; segments name existing words, in order, without overlap; sizes are bounded (words, speakers, text length).
- A transcript may outlive its source media (the id is a reference, like a collection member in ADR-0036), so `media.remove` is unchanged.
- The migration `v3_to_v4` rewrites nothing; its golden fixtures live in `tests/fixtures/v4/`.

## Consequences

**Positive**

- One document, one undo history, one journal; no new persistence path.
- An older build refuses a document with transcripts instead of dropping them.

**Negative / costs**

- A permanent no-op migration, its fixtures, and a bump of the schema version everywhere a fixture pins it (the invalid-document fixtures, generated patch fixtures).
- A large transcript makes the project file larger; the diff cost is bounded by position-wise comparison of the array.

**Follow-ups**

- WP-3D.02 and WP-3D.05 produce transcripts through `transcript.import`-style commands; WP-3E.01 stores `TranscriptId` and word ids in caption items; WP-3F.02 maps source times to the timeline.

## Links

- Architecture: [§4.2, §11, §17](../01-architecture.md)
- Related: [ADR-0006](0006-project-format.md), [ADR-0028](0028-mcp-result-schemas.md), [ADR-0035](0035-still-duration-and-image-sequences-in-the-project.md), [ADR-0058](0058-a-project-document-is-untrusted-input.md); [WP-3D.01](../wbs/P3-text-captions.md)
