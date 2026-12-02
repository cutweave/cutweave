# ADR-0060: Offer the voiceover takes a crash left behind, in the project status

- **Status:** Accepted (owner's standing instruction of 2026-12-01: take the recommended option; recorded 2026-12-02)
- **Date:** 2026-12-02
- **Deciders:** Product owner (issue #380)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §14 (the wire: `project.*` results, `rpc.hello`, `project.opened`), §17 (persistence and crash recovery); WP-2E.04 (voiceover recording)

## Context

A voiceover take is written to `<project>/generated/recordings/<media id>.wav` while it records. The
writer rewrites the WAV header's lengths every 5 s, so a crash leaves a file that plays up to the last
checkpoint, and `cutweave_audio::input::wav::repair` takes the lengths from the file's own size to
keep the rest. Only `audio.record_stop` registers the take as a media asset and places its clip.

So an engine killed while a take records leaves the person's own audio on disk with no asset, and
until now **nothing read the folder**: `RECORDINGS_DIR` was used only by `EngineRecorder::start` to
create the file, `wav::repair` was called only by tests, and neither `ProjectStore::open_with` nor
`Session::open` looks in `generated/`. The take was never found, never repaired and never offered
(verified on main `fcbfde1e`; the engine tests of issue #380 fail there).

WP-2E.04's acceptance criterion says "recovery offers to import it", and the Phase 2 exit says no
data loss across forced crashes. This is the one place where what is lost is something the person
made, not an edit the journal can replay.

Adding a field to the project status changes the wire (§14), hence this ADR.

## Decision drivers

- **No lost work:** a take that is on disk must reach the person without them looking for it.
- **Parity (ADR-0002, ADR-0005):** an agent sees what the editor sees and can do what it does, with
  no new mutation if one already does the job.
- **Never make it worse:** a take is never deleted, renamed or moved, a file that cannot be read is
  left exactly as it was, and a take the project uses is never opened for writing.
- **A client that was not listening still hears of it:** after a supervised restart the editor
  connects after the project opened.

## Considered options

### 1. When the takes are looked for

1. **On project open (recommended, built).** Next to the journal's recovery: in `Session::open` once
   the project is editable, or right after `project.recover` / `project.discard_recovery` when
   unsaved work awaited a decision, because the journal may hold the take's registration (a take
   that stopped, was journaled and then lost with the crash is the restored document's, not an
   orphan; discarding that work makes it one again). Only with the project's lock held, never for a
   read-only project (nothing may be written there, and nothing could be imported), never on the
   audio thread.
2. **On the record button's first use.** Rejected: the take is offered only if the person records
   again, an agent never hears of it, and a person who opens the project to finish the edit never
   does.

### 2. What counts as a take a crash left behind

1. **A take no media asset refers to (recommended, built).** A regular file directly in
   `generated/recordings/` named `<media id>.wav`, the recorder's own naming (anything else there is
   not offered, and its name never reaches the wire; a link is not followed). It is orphaned when no
   asset has its id and none names a file of its name by `path_abs` or `path_rel`: the name is an id
   nothing else has, so a match by name is the same take wherever a save-as or an import copy put
   it. It is repaired with `wav::repair`; a file that cannot be read as a recording is offered as it
   is, without a duration, and left untouched. A take with no whole frame of audio is not offered.
   One open offers at most 100, in file-name order.
2. **A take whose header is stale.** Rejected: a crash right after a checkpoint leaves a consistent
   header, and the first open repairs a stale one, so the second open could not tell.
3. **A take still marked as recording** (a sidecar the recorder removes at stop). Not chosen here:
   it changes the recorder and leaves the takes of earlier builds out; see open point 1.

### 3. How the list reaches clients

1. **A field of the project status (recommended, built).** `ProjectStatus.orphaned_takes:
   [{path, path_rel, duration?, size}]`, left out when empty, so the change is additive and older
   clients read the status as before. The status goes with every `project.*` result, `rpc.hello` and
   `project.opened`, so the editor gets it after a supervised restart and an agent gets it from
   `project.open`, `project.recover` and `project.discard_recovery`. What the open found stays with
   the session, and the status filters it against the live document each time, so an import (or its
   undo) shows at once and opening the project again lists what is still unimported.
2. **An event at open (`project.takes_found`).** Rejected: a client that connects after the open
   misses it (an engine started with a project, a supervised restart), an agent has to subscribe,
   and it is one more catalog entry.
3. **A query command (`audio.list_takes`).** Not needed for the offer; more surface. A later ADR can
   add it if agents attached to an open project need the list without reopening (open point 2).

### 4. What the offer is

1. **A warning notice with Import and Not now (recommended, built).** The editor says "1 voiceover
   take from an interrupted recording was found" and how long the takes are. **Import** is the media
   import every file goes through (`media.import` of the takes' paths, one undo step, its own
   progress and result notices), so the take lands in the media panel like any import. **Not now**,
   or dismissing the notice, leaves the files; the engine lists them again the next time the project
   opens, and the editor does not ask twice about a take while the project stays open (a reconnect,
   or a restarted engine that reopened it). An agent gets the same list and imports with
   `media.import`; no new mutation, so UI/MCP/CLI parity needs nothing else.
2. **A row in the media panel ("Recovered takes").** Rejected for now: a new panel state for a rare
   event, and the notice is where the editor already reports what crash recovery did.

## Decision

**Accepted as recommended:** options 1.1, 2.1, 3.1 and 4.1, as built on the branch of issue #380
(`crates/cutweave-engine/src/takes.rs`, `session/mod.rs`; `packages/editor/src/media/takes.ts`,
`shell/TakesNotice.tsx`). **Decided by:** the product owner's standing instruction of 2026-12-01
(take the recommended option), recorded by the integrator on 2026-12-02. The open points below
took their recommended answers too, each with its issue.

## Consequences

**Positive**

- A take a crash left behind is found, repaired and offered on the next open, by the editor and to
  agents, and the person keeps every whole frame they recorded.
- No new command: the import is the one every file goes through, so undo, the media panel, agents'
  path rules and the analysis jobs all apply unchanged.

**Negative / costs**

- One additive field on the project status: `schema/commands.json`, the generated TypeScript and
  their snapshots change (`cargo xtask gen`).
- A take whose asset the person removed from the bin (`media.remove` keeps files: undo never
  deletes one), or whose recording they undid, is on disk with nothing referring to it, exactly like
  a take a crash left behind, so it is offered on every open until it is imported. Nothing is lost
  by it, but "Not now" keeps asking (open point 1).
- The take's place on the timeline died with the engine (the placement lives in memory until
  `audio.record_stop`), so an imported take is in the bin, not on a track, and is named after its
  file (`med_….wav`) rather than "Voiceover 00:00:02:00" (open point 3).
- The open reads the folder and writes the header of each unreferenced take: a read and a few small
  writes per take, bounded by 100. The status costs nothing while there are none, and a pass over
  the media per take while there are.

**Follow-ups**

- User flow F78 (record, the engine is killed, the project reopens, Import).

## Open points for the owner

1. **Takes the person removed are offered again.** (a) Accept it (recommended for now: it is rare,
   harmless and nothing is deleted); (b) have the recorder mark a take as recording (a sidecar
   removed at stop) and offer only marked takes; (c) a "Don't offer again" answer kept in the
   project, which is a format change. **Accepted: (a) for now. Since filed (#416).**
2. **`project.info`** could carry the list as well (filled by the engine, like `allowed_roots`), so
   an agent attached to a project that is already open sees it without calling `project.open`.
   **Since filed (#418).**
3. **The imported take's name.** Rename it "Voiceover (recovered)" after the import (a second undo
   step), or give `media.import` a name for each path. **Since filed (#417).**

## Links

- Architecture: `../01-architecture.md` §14, §17
- WP-2E.04 in [docs/wbs/P2-core-editor.md](../wbs/P2-core-editor.md); issue #380
- Related: [ADR-0006](0006-project-format.md) (project folder), [ADR-0029](0029-opening-a-project-never-drops-unsaved-work.md) (opening a project)
