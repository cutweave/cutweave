# ADR-0061: Transcripts join the project document, in the current schema version

- **Status:** Accepted (product owner, 2026-12-03)
- **Date:** 2026-12-03
- **Deciders:** Product owner (accepted 2026-12-03); drafted under WP-3D.01 (#443)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §4.2, §11, §14, §17; [ADR-0006](0006-project-format.md), [ADR-0058](0058-a-project-document-is-untrusted-input.md); resolution R37 in [05-work-breakdown.md](../05-work-breakdown.md)

> Process: [docs/06-dev-process.md](../06-dev-process.md) §9. The work package builds on this decision; the merge waits for the product owner's acceptance.

## Context

WP-3D.01 adds the `Transcript`: the words of a recording with times in source-media flicks, speakers, segments and provenance. Speech to text (WP-3D.02), captions (WP-3E) and editing by text (WP-3F) read it. It is the user's data (a person corrects a word and expects undo and a save to keep it), and it is text a document brings with it, so it is checked on open (ADR-0058) and labelled untrusted over MCP (ADR-0028). Nothing is released, and R37 says a Phase 3 format change joins the current unreleased schema version.

## Considered options

1. **An additive field of v3 (chosen).** `Project.transcripts`, left out of the file while empty, so every v3 file written before it opens as a project with none and saves unchanged. No migration step.
2. **Schema v4 with a migration that rewrites nothing** (the pattern of [ADR-0035](0035-still-duration-and-image-sequences-in-the-project.md)), so an older build refuses a file with transcripts. Rejected: R37 applies while nothing is released, text items and font assets joined v3 the same way, and no older build exists to protect.
3. **Sidecar files.** Rejected: the journal, undo history, checkpoints and diff all work over one document.

## Decision

Confirmed by the product owner on 2026-12-03: transcripts live in the project document as an additive field of schema v3 (no bump, no migration), are checked on open, and the commands and parameters below are accepted as listed.

We will add `Project.transcripts: OrdMap<TranscriptId, Transcript>` (ids `trn_…`) to schema v3, with no version change and no migration.

- **What it adds.** A `Transcript` has `id`, `source` (`media{media, stream?, range?}` or `synthetic`), `language?`, `words`, `segments`, `speakers`, `provenance{origin(import|record|ai), provider?, model?, format?}` and `custom`. A word has `id` (`wrd_…`), `text`, `start`, `end`, `conf?`, `speaker?`, `kind` (`word`, `punct`, `audio_event`) and `flags` (`estimated`, `edited`, `filler`); a speaker has `id` (`spk_…`), `label` and `colour?`. Word and speaker ids are typed ids unique in the project, so `edit_word{word,text}` needs no transcript, and an id is never reused. `EntityKind` and the `not_found` resource kinds gain `Transcript`, `Word` and `Speaker`.
- **Checks on open (ADR-0058).** `Project::validate`, which the engine runs when a document opens, and every command check the same rules: each word has `start ≤ end`; words are monotonic and do not overlap; times are non-negative and inside `source.range`; word ids are unique in the project; a word's speaker exists; speaker ids are unique in the project and labels in a transcript (ignoring case); segments name existing words in order without overlapping; sizes are bounded (500,000 words, 64 speakers, 200 characters a word). A document that breaks one opens read-only with the violations listed. A transcript may outlive its source media.
- **Commands and queries** (all catalog; parameters beyond the work package's list are marked +): `transcript.import{words | srt, media+, stream+, language+}`; `transcript.edit_word{word, text}`; `transcript.set_speaker{words, speaker}` (an existing speaker of the words' transcript, or `null`; only the import makes speakers, so the panel's "new speaker" needs one more field, decided with WP-3D.06); `transcript.rename_speaker{speaker, label}`; `transcript.delete{transcript+}`; `transcript.list{}`; `transcript.get{id, range, fields, cursor, limit+}`; `transcript.search{q, regex, speaker, context, transcript+, limit+, cursor+}`. Which of `transcript_get` and `transcript_search` become listed MCP tools is decided in WP-3H.01.

## Consequences

- No migration, no new fixture directory; a v3 fixture holds transcripts and the v3 files written before it are tested to open with none.
- A build that predates transcripts would keep them in `extra` and could save a file whose captions point at words it cannot show. Acceptable while nothing is released; a format change after a release is a new version with its own file (§17).
- A large transcript makes the project file larger; the diff of a transcript edit is one op per changed word.

## Links

- [Architecture §4.2, §11, §17](../01-architecture.md); [WP-3D.01](../wbs/P3-text-captions.md)
- [ADR-0006](0006-project-format.md), [ADR-0028](0028-mcp-result-schemas.md), [ADR-0058](0058-a-project-document-is-untrusted-input.md)
