# ADR-0055: A snapshot revision is named for what it describes, and loudness has one spelling

- **Status:** Accepted (product owner, 2026-12-01); built with the change under issues #348 and #361
- **Date:** 2026-12-01
- **Deciders:** Product owner (issues #348, #361)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (commands and results), §14; issues #348, #361, #351, #287; [ADR-0047](0047-loudness-in-exports-and-in-the-project.md) (the loudness cache)

## Context

Two result-shape problems reached the product owner on the same day, both found by WP-2I.06 (#287)
while an agent drove the editor over MCP. They are unrelated in subject and identical in kind: a
field whose **name** tells the reader something that is not true, which an agent then acts on.

### A plain `rev` meant two different things

`export.start` reports `rev`. So do `_meta io.cutweave/rev`, `project.info` and `timeline.get`.
The export's figure is the **committed** revision the export was planned from; the others are the
**live** revision. The two diverge whenever a gesture, a proposal or an open transaction holds
uncommitted changes.

An agent that does the natural thing — take the `rev` a reply hands it and pass it as
`expected_rev` on the next command — then gets a `conflict` on a perfectly healthy document, with
nothing to say what it did wrong. Retrying produces the same conflict until the uncommitted change
commits.

This was filed as #351 on the theory that `export.start` returned a placeholder `0`. It does not:
the recorded `"rev": 0` in `docs/milestones/m1-evidence/mcp-session.json` was **correct**, because
the transcript calls `project.save_as` on an untitled project, which cannot save in place, so the
engine writes a new store and reopens it — and a freshly opened document really is at `Rev::ZERO`.
`ExportStartOutput::of` sets `rev: plan.snapshot.rev`, and two existing tests would fail if it
were a constant. #351 was closed as working as specified, and the real defect was filed as #361.

### Two loudness queries, two spellings for one quantity

`audio.get_levels` returned `lufs_integrated` and `true_peak_db`. `audio.analyze_loudness`
returned `integrated_lufs` and `true_peak_dbtp` — the same two quantities under transposed names,
with a different unit suffix on the true peak. An agent that learns one spelling writes the other
and gets a missing key.

The two queries also report **different values**, and that part is correct and deliberate:
`audio.analyze_loudness` strips the master bus before measuring (`seq.mix = None`,
`limiter: false`), which is what keeps `audio.normalize`'s gain absolute and idempotent, while
`audio.get_levels` mixes with the master gain and limiter as an export does. The figures in #348
agree: −9.54 LUFS before the master, plus −4.47 dB of master gain, is the −14.01 LUFS an export
produces. Nothing computed a wrong number; the names were the defect, and the descriptions did not
say which side of the master gain each query reads.

## Decision

**1. A field that carries a snapshot revision is named for the snapshot it describes, not `rev`.**
A plain `rev` on the wire means the **live** revision, everywhere. Accordingly:

| Result | Was | Is |
|---|---|---|
| `export.start`, `export.enqueue` (`ExportStartOutput`) | `rev` | **`exported_rev`** |
| `export.queue` and the queue commands (`ExportQueueJob`) | `rev` | **`exported_rev`** |

The live revision stays where it is, in `_meta io.cutweave/rev`, so an agent composing with
`expected_rev` has exactly one field to reach for and it is never the export's.

**2. Integrated loudness and true peak have one spelling: `integrated_lufs` and
`true_peak_dbtp`.** `audio.get_levels`'s `LevelReading` moves to those names on the master and on
every track. `audio.analyze_loudness` already used them and does not change. `<quantity>_<unit>`
is how the rest of the surface spells these (`loudness_range_lu`, `measured_lufs`, `target_lufs`,
`ceiling_dbtp`, `gain_db`), and `dbtp` is the unit a true peak is in, where `db` was wrong.
`peak_db` and `rms_db` keep their names: they are dBFS and the suffix is right.

**3. Old keys are not accepted on input, and the loudness cache re-measures.**
`ExportStartOutput` and `ExportQueueJob` are output-only, so an input alias would have nothing to
do, and an *output* alias would mean emitting both keys — a shape addition of its own. The one
place a `LevelReading` is deserialized is the ADR-0047 loudness cache, and there rejection is the
behaviour we want: `#[wire]` implies `deny_unknown_fields`, so an entry written by an earlier build
fails to deserialize, `LoudnessStorage::get` answers `None`, and ADR-0047 already specifies that a
missing or damaged entry only means the reading is measured again. No migration code, no cache-key
bump.

The alternative — aliases on the cache type — was rejected because every field of `LevelReading`
is `#[serde(default)]`, so a key that failed to match would silently become `None`, which reads as
**silence**: a wrong stored figure that nothing would flag. Re-measuring cannot produce a wrong
figure under any mistake, and a loudness reading is cheap to recompute.

**4. Both descriptions say which side of the master gain they read**, and each names the other
query, so the difference in values is discoverable rather than surprising.

## The audit

The product owner asked that every other reply carrying a snapshot revision be renamed the same
way or listed here as a deliberate exception. The result: **two renamed, one more recommended, and
the rest are exceptions.**

| Where | Field | Which revision | Verdict |
|---|---|---|---|
| `export.start`, `export.enqueue` | `rev` → `exported_rev` | committed snapshot the export renders | **Renamed** |
| `export.queue` and the queue commands | `rev` → `exported_rev` | the same quantity per queued job | **Renamed** — one name for one quantity |
| `project.save`, `project.save_as` (`ProjectSaveOutput`) | `rev` | the committed revision the project file now holds | **Rename to `saved_rev` recommended; not done here.** `ProjectStatus` already calls this exact quantity `saved_rev` beside its live `rev`, so the two results contradict each other today. This is the one remaining field where the plain name is genuinely misleading, and it needs its own owner decision. |
| `audio.waveform` (`WaveformOutput.rev`) | `rev` | the snapshot the query ran against | **Exception** — the revision the result describes is the revision of the data in it. |
| `render.frame`, `render.contact_sheet` (`FrameImage.rev`, sheet `rev`) | `rev` | the snapshot the query ran against | **Exception**, same reason. See the open check below. |
| `edit.checkpoint`, `edit.list_checkpoints` (`CheckpointInfo.rev`) | `rev` | the revision the checkpoint captured | **Exception** — a field of a checkpoint object, read as "this checkpoint's revision". |
| `edit.history` (`HistoryEntry.rev`, `.prev_rev`) | `rev`, `prev_rev` | the revision a commit created or was built on | **Exception** — qualified by the entry it belongs to, already paired. |
| `project.info`, `project.opened` (`ProjectStatus`) | `rev`, `saved_rev` | live and saved | **Exception** — already distinguishes them explicitly, and is the model the recommendation above follows. |
| recovery (`RecoveryInfo.base_rev`, `.last_rev`) | both | saved base, replay target | **Exception** — already named. |
| `edit.undo/redo/restore`, `history.changed` | `rev`, `committed_rev` | live and committed after the call | **Exception** — the canonical meaning this ADR frees up. |
| Envelopes: RPC `_meta{rev, committed_rev}`, MCP `io.cutweave/rev` and `io.cutweave/committed_rev`, `cutweave_execute`'s top-level `rev`, `rpc.hello`, `doc.patched`, `doc.reset` | `rev` etc. | live and committed | **Exception** — these *define* what plain `rev` means. |
| Export queue on disk (`StoredPlan.rev`, `.committed_rev` in `exports.sqlite`) | `rev` | the committed snapshot a queued export renders | **Exception, deliberate** — a private on-disk format behind `STORED_PLAN_VERSION = 1` with `deny_unknown_fields`. Renaming it would make exports queued by an earlier run unreadable and silently dropped. It is not the wire. |
| Preview shared-memory ring (`cutweave-bridge`) | `rev` | the snapshot a preview frame was rendered from | **Exception** — a binary ring layout versioned by `layout_version`, not a JSON result; its doc comment already says what it is. |
| `/media` HTTP frames (`x-cutweave-rev`) | header | the snapshot the frame shows | **Exception** — an HTTP header whose name carries its purpose. |
| `media.filmstrip` | *none* | — | **Observation** — its result carries no revision at all, though the picture is of a document state. Noted so the list is complete. |

### One open check, recorded rather than claimed

`crates/cutweave-api/src/mcp/frame.rs` states that `render.frame` renders the **committed**
document on the engine's renderer. `FrameImage.rev` is `ctx.rev()`, which `QueryCtx` documents as
"the snapshot's revision, when the engine states it" — the revision of whatever snapshot the query
ran against, which is the correct thing to report either way. What has **not** been confirmed is
which snapshot the engine dispatches a render query with. If it dispatches the committed one, the
field is right and the exception holds as stated. If it dispatches the live one while the renderer
reads the committed document, then the pixels and the reported revision can disagree, and these
two fields deserve `rendered_rev` by the same argument as `exported_rev`. **This needs a look at
the engine's render dispatch before the exception is treated as settled.**

## Consequences

- `rev` now has one meaning on the wire, so an agent can compose it with `expected_rev` without
  reading per-command prose. That was the harm #361 recorded.
- The schema hash changes, so the editor and the engine must be rebuilt together — `rpc.hello`
  compares them, and `crates/cutweave-api/tests/rpc_protocol.rs` and
  `packages/protocol/src/rpc.test.ts` assert on it.
- Any client reading `export.start`'s `rev` or `audio.get_levels`'s two fields by name breaks at
  once rather than silently. No alias softens that, by decision 3. Inside this repository the
  change is narrow: nothing in TypeScript reads `GetLevelsOutput`'s fields by name, and the only
  TypeScript touched is one line of an export-queue test.
- `docs/milestones/m1-evidence/mcp-session.json` still shows `"rev": 0`: it is recorded evidence
  from an M1 run and is deliberately not rewritten. The next conformance run regenerates it with
  `exported_rev`.

### Also renamed, on the owner's reading of "everywhere"

Two further places spelled the same quantities the old way. The product owner's "correct names
everywhere" was read as covering them, so they are renamed in the same change — one spelling in the
tree, rather than three:

- **`audio.waveform` → `audio_levels.integrated_lufs`** (was `lufs_integrated`). Without this,
  `audio.get_levels` would say `integrated_lufs` while `audio.waveform` said `lufs_integrated`,
  which is precisely the "learns one spelling, writes the other" trap #348 was filed for.
- **`playback.meters` → `master{integrated_lufs, true_peak_dbtp}`** (`MasterMeters`). This is the
  30 Hz RPC notification the editor's mixer consumes rather than an agent-facing result, so it
  carries no agent benefit; it is renamed so that no third spelling survives.

### Further accepted renames (#337)

Two fields were both called `damaged`, for two differently scoped facts about crash recovery, which
is the ambiguity this ADR's rule exists to prevent. Both are renamed for what they describe.

**`RecoveryAvailable.damaged` → `chain_incomplete`**, and its two further carriers of the same fact,
`session::RecoveryInfo` and the `project.recovery_available` payload. The scan sets it when the
journal's records do not run unbroken to its end: a torn tail, a corrupt record, a bad magic, a
missing header, or a revision gap. A name for any single cause, such as `journal_torn`, would have
been a smaller version of the same problem, and false for a gap. `chain` is the term the journal
module already uses for that sequence of records.

**That rename found a defect, not just an ambiguity.** The flag is set by `segment.stop.is_some()`,
which **includes `StopReason::Truncated`** — so it is true after **every ordinary crash**, because
the journal always ends mid-write and that last record was never acknowledged. `damaged` was
therefore not merely vague here but **wrong in the common case**, and the recovery dialog told the
person so: *"The journal ends with a damaged entry."* The copy moved with the key.

**`ProjectRecoverOutput.damaged` → `records_lost`.** Replay stopped at a record it could not read or
apply, so that record and everything after it were not restored. A torn tail is excluded, so the
flag is set only when a record the engine had **acknowledged** was lost. `replay_stopped` was
rejected for two reasons: replay also stops at a benign torn tail, where the flag is deliberately
false, so that name would mislead exactly as `damaged` did; and it understates the loss, which is
the one thing a client must act on. The cause remains in the log and in `ReplayReport::stopped`.

Both follow the rule that a bare name belongs to the live, unqualified thing. Neither fact is the
unqualified one, so neither keeps the bare word, and no field called `damaged` is left on either
type.

### A gap this exposed, which is worth more than the rename

The editor reads the meters payload through an **index-signature cast**, not a generated type:
`feed.ts` subscribes with `rpc.onUntyped("playback.meters", …)`, so the payload arrives as
`unknown`, and `meters.ts` casts it to `Record<string, unknown>` and reads each key by name,
turning anything that is not a finite number into `null`. So a renamed or missing key **compiles
cleanly, throws nothing, and reads as silence** — the master's integrated loudness and true peak
would simply show empty in the mixer while the peak meters kept working.

Nothing would have caught a half-finished rename. The editor's own tests and stories **fabricate
the payload themselves** in snake_case, so they pass whichever spelling both sides happen to use.
The root cause is that **`playback.meters` is not in the generated event map**: it is absent from
`packages/protocol/src/generated/events.ts`, and `MasterMeters` and `BusMeters` are absent from
`generated/types.ts`, so neither specta nor the schema hash covers this payload. Every other
RPC payload is pinned by generation; this one is not.

Filed as a follow-up: add `playback.meters` to the generated `EventMap` so the payload type is
generated and `meters.ts` can read a typed object. Until then the only thing that reveals a
mismatch on this boundary is a real engine — the desktop end-to-end run, or looking at the mixer.

### Follow-up this ADR does not decide

- Inside `LevelReading` and `MasterMeters`, the siblings `lufs_momentary`, `lufs_short_term`,
  `lufs_momentary_max`, `lufs_short_term_max` and `AudioLevels.lufs_short_term` still read in the
  opposite word order from `integrated_lufs`. They are different quantities and were not in the
  accepted decision, so the structs read mixed for now; `momentary_max_lufs` and
  `short_term_max_lufs` would finish the job.
- Inside `LevelReading`, the siblings `lufs_momentary_max` and `lufs_short_term_max` now read in
  the opposite word order from `integrated_lufs`. They are different quantities and were out of
  scope; `momentary_max_lufs` / `short_term_max_lufs` would make the struct internally consistent.
  The same question applies to `AudioLevels.lufs_short_term`.
