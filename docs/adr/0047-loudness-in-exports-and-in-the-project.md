# ADR-0047: Normalizing on export, and whether a loudness reading is saved with the project

- **Status:** Accepted (product owner, 2026-11-29); built under WP-2E.03
- **Date:** 2026-11-29
- **Deciders:** Product owner (WP-2E.03, issue #281)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §7 (export), §5 (project format), §14 (commands); WP-2E.03, WP-2E.08; issues #281, #124

## Context

WP-2E.03 is built and landed except for two things its scope names, both of which change a contract,
so the work stopped at them.

**1. Normalizing on export.** The WBS asks for `export.normalize{target}`: an export that brings the
whole programme to a loudness target. The export commands already exist and already carry a
`warnings` list ([ADR-0042](0042-export-warning-for-a-transparent-background.md)); this would add a
field to `export.start`, `export.enqueue` and `export.resolve_preset`'s preset, which is the MCP
surface and the schema hash.

**2. Where a loudness reading lives.** `audio.analyze_loudness` measures a BS.1770 reading by
decoding the audio, which costs a job. As built, readings are cached in memory, keyed by content
hash, and are gone when the app closes. The WBS asks for a `MediaAsset.analysis` field, which is the
**project format**: a new optional field needs a schema decision, and a reading saved in a project is
a claim about a file that may have changed since.

What exists today: the measurement itself, the four presets (social, podcast, broadcast, streaming
music) as a code table, `audio.normalize` writing a clip or master gain, and the loudness target as
a command argument. WP-2E.08 (#124) will own the target as a preference. A measurement of a
one-minute clip takes a decode pass; the cache makes a repeat answer in under 50 ms.

## Decision drivers

- A person exporting for a platform wants the file to meet that platform's target, and should not
  have to normalize every clip by hand first.
- An agent should be able to ask for a normalized export in one call, not a sequence it has to get
  right.
- Measuring is not free. Paying it again on every app start, for assets that have not changed, is
  waste the person can feel.
- A saved number that no longer matches the file is worse than no number: it would normalize to the
  wrong gain silently.
- The surface grows by additive optional parameters ([ADR-0040](0040-mcp-at-scale.md)), and the
  standard tool list has little room left ([ADR-0044](0044-listing-render-contact-sheet.md)).
- A project-format field is a schema bump and a compatibility promise; the format is at schema v3.

## Considered options

### Normalizing on export

1. **An optional `normalize` on the export commands.** `export.start{…, normalize?}` carrying a
   target (a preset name or a LUFS value). The engine measures the programme, applies one gain to
   the mix and reports the gain it used in `warnings` or the job's result, with the existing
   `limited` behaviour when the true-peak ceiling binds. One call; agents and the CLI get it for
   free. Costs a field in three command schemas and a few listed tokens on the export tools.
2. **A separate command, `export.normalize{target}`,** as the WBS literally writes it: a command
   that measures and writes the gains, which a person or agent then exports normally. No change to
   the export commands, but two steps to get one outcome, and the written gains are an edit to the
   project that must then be undone if they only wanted a normalized file.
3. **Leave it to the clip and master commands.** No contract change at all: `audio.normalize` is
   already there, and an export of a normalized timeline is a normalized export. The person does the
   measuring and normalizing deliberately, which is honest but is not what the WBS asks for, and an
   agent asked for "a podcast-ready file" has to know to do it.

### Where a loudness reading lives

A. **An optional `analysis` field on `MediaAsset`,** with the content hash the reading was taken
   from, so a reading is used only when the hash still matches and is re-measured otherwise. A
   schema bump, and it makes the project file carry derived data — but the measurement survives a
   restart, which is when the cost is felt.
B. **Keep the cache in memory, keyed by content hash** (as built). No format change, no stale-number
   risk, and nothing to migrate. A reading is paid for again after every app start.
C. **Cache it outside the project**, in the app's own cache folder beside the proxies and the frame
   cache, keyed by content hash. No format change and no stale risk, it survives a restart, and it
   is derived data living where the other derived data lives. It does not travel with the project to
   another machine, which for a derived number is arguably correct.

## Decision

**Option 1 for the export, option C for the reading** (product owner, 2026-11-29).

The export commands gain an optional `normalize` target (a preset name or a LUFS value). The engine
measures the programme, applies one gain to the mix and reports the gain it used, keeping the
existing `limited` behaviour when the true-peak ceiling binds. A normalized export is therefore one
call for a person, an agent and the CLI alike, and the gain is always reported rather than silent.

A loudness reading is cached in the app's own cache folder, keyed by the content hash, beside the
proxies and the frame cache — not in the project file. It survives a restart, the project format does
not grow a field, and a reading can never be stale: a changed file has a different hash and is
measured again. It does not travel with the project to another machine, which for a number we can
always recompute is the right trade.

**Where the field sits (as built).** The target is `advanced.audio.normalize` on the export options,
beside the limiter, rather than a top-level `normalize` key on each command. Presets already carry
`advanced`, so one definition serves `export.start`, `export.enqueue` and the presets themselves —
which means a preset can carry its own target, so "Podcast" can mean −16 LUFS without the caller
repeating it. The cost is discoverability: an agent meets it through the field description and
`export.describe_options` rather than a top-level key. Accepted as the better trade; a top-level
alias stays available as a small follow-up if agent use shows it is needed.

**A caveat worth recording:** the true-peak ceiling is held on the mix before encoding, and a lossy
encoder can overshoot it. Measured on an AAC export, about 0.3 dB (a file asked for −1 dBTP measured
−0.7 dBTP). So the ceiling is a guarantee about what we hand the encoder, not about every encoded
file; the CLI test asserts ≤ −0.5 dBTP for that reason.

`MediaAsset.analysis` is therefore **not** added, and the WBS entry's mention of it is superseded by
this decision.

**Decided by:** the product owner, 2026-11-29.

**Pass criteria:** an export asked for a target produces a file a third-party meter reads at that
target ± 0.5 LU with true peak at or below the ceiling, and reports the gain it used; asking for a
target the ceiling will not allow still produces the file and says it was limited; a second
measurement of an unchanged asset answers from the cache without a decode pass, and a changed asset
is re-measured rather than trusted; the export tool schemas stay within their listed budgets.

## Consequences

**Positive**

- "Export this ready for a podcast" becomes one call for a person, an agent and the CLI alike.
- The measurement is paid once per file, not once per session, without the project format carrying a
  number that can go stale.

**Negative**

- Three export command schemas gain a field, and a few of the last free listed tokens go with it.
- A normalized export is no longer a pure function of the timeline: the same project exports at a
  different gain when the target differs, so the gain must be reported, not silent.
- Option C means the reading does not travel with the project. Open it on another machine and the
  first measurement is paid again.
