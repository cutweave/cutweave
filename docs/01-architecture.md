# Cutweave — System Architecture

> Status: **v1 baseline, 2026-11-22.** This doc is the source of truth for structure and contracts.
> Items marked **[Spike n]** are hypotheses until the named spike passes (see [04-roadmap.md](04-roadmap.md)).
> The research behind each choice is in [`research/`](research/). Versions are pinned in [02-tech-stack.md](02-tech-stack.md).

---

## 1. System overview

Cutweave is **one headless engine with many clients**. The desktop UI is not special: it uses the same command API as the MCP server, the CLI and plugins.

```mermaid
flowchart LR
  subgraph Clients
    UI["Desktop UI<br/>(Electron + React)"]
    MCP["AI agents<br/>(MCP: stdio / HTTP)"]
    CLI["cutweave CLI<br/>(JSON in/out)"]
    PLG["Plugins<br/>(WASM / JS / WGSL)"]
  end

  subgraph Engine["cutweave engine (Rust, one process)"]
    API["API layer<br/>JSON-RPC · MCP · HTTP media · SHM preview"]
    BUS["Command bus<br/>registry · validation · transactions · undo"]
    DOC["Project document<br/>(single writer, immutable snapshots)"]
    RENDER["Render pipeline<br/>timeline eval → scene → wgpu"]
    AUDIO["Audio engine<br/>mixer · master clock · cpal"]
    MEDIA["Media layer<br/>FFmpeg decode/encode · caches · proxies"]
    JOBS["Job manager<br/>export · analysis · AI · proxies"]
    AI["AI gateway<br/>capabilities · catalog · providers"]
    PH["Plugin host<br/>wasmtime · QuickJS · WGSL · packs"]
  end

  UI -- "WebSocket JSON-RPC + events" --> API
  UI -. "shared-memory frames" .- API
  MCP --> API
  CLI --> API
  PLG --> PH
  API --> BUS --> DOC
  DOC --> RENDER & AUDIO
  RENDER --> MEDIA
  JOBS --> MEDIA & AI & RENDER
  PH --> BUS & RENDER & AI
  AI -- "HTTPS (BYO keys)" --> CLOUD[("Cloud models<br/>fal · Replicate · OpenRouter · Higgsfield<br/>Anthropic · Google · ElevenLabs · …")]
```

**Core guarantees**

| Guarantee | Mechanism |
|---|---|
| Anything the UI can do, an agent can do | Every mutation is a registered `Command`; UI, MCP and CLI all dispatch through the same bus (§5) |
| Agents never need screenshots | State is queryable as structured data; frames, filmstrips and waveforms are returned as images (§6, §14) |
| Every edit is undoable and replayable | Commands emit invertible patches; journaled to disk (§5, §17) |
| Preview matches export | One deterministic render pipeline with a quality ladder (§8) |
| Built-ins use the same interfaces as plugins | Built-in effects, transitions, providers and compositions ship as first-party plugins (§15) |

---

## 2. Process model

```mermaid
flowchart TB
  subgraph Electron["Cutweave.app (Electron)"]
    MAIN["Main process (TS)<br/>windows · menus · updater · spawns engine"]
    PRE["Preload (TS + napi-rs addon)<br/>SHM frame reader · token handoff"]
    REN["Renderer (React)<br/>editor UI · WebGPU preview canvas"]
    PLUGUI["Plugin UI iframes<br/>(sandboxed)"]
  end
  ENG["cutweave engine (Rust)<br/>child process"]
  WRK["render/export workers<br/>(same binary, optional)"]

  MAIN -- "spawn + supervise" --> ENG
  REN -- "ws://127.0.0.1:port/rpc (token)" --> ENG
  PRE -- "mmap ring buffer" --- ENG
  REN --- PRE
  REN -- "postMessage" --- PLUGUI
  ENG -- "spawn" --> WRK
```

- **One binary, many modes.** `cutweave` is a single Rust executable:
  - `cutweave engine` runs the daemon the GUI uses.
  - `cutweave mcp --attach` is an MCP stdio proxy to a running engine: the GUI engine whose window had the focus last, unless `--project` or `--pid` names another (several engines: ADR-0021; the proxy adds `engines_list` and `engine_attach`).
  - `cutweave mcp --headless` is an MCP server on an in-process engine.
  - `cutweave exec` / `cutweave query` send JSON commands.
  - `cutweave render` performs headless export.
  - `cutweave worker` is an internal parallel-export worker.
- **Engine in its own process.** A GPU, decoder or plugin crash in the engine never takes down the UI. The main process restarts it, and the engine recovers from the journal (§17). The UI then resyncs from a fresh snapshot.
- **ADR-001: why Electron, not Tauri or GPUI.** **[Spike 1]**
  - Electron gives identical Chromium, with WebGPU, WebCodecs and SharedArrayBuffer, on Windows, macOS and Linux.
  - Tauri's Linux webview (WebKitGTK) lacks WebGPU and performs poorly. Its native-surface-under-webview pattern is unsolved on Wayland and has z-order and resize issues on every OS.
  - GPUI (pre-1.0) would force a Rust-only UI. It kills the iframe plugin-UI story and is much harder for contributors and AI coding agents.
  - Cost: about 120 MB of install size and memory, which is acceptable for a video editor that already ships FFmpeg and GPU runtimes.
  - The engine is UI-agnostic by contract, so a shell swap only costs the UI.
  - Spike 1 tests the Electron preview path and compares GPUI if it fails.
- **Preload & sandbox.** Electron cannot load native modules in a *sandboxed* preload.
  - The **main editor window** uses a non-sandboxed preload with `contextIsolation`, no `nodeIntegration`, a narrow `contextBridge` API, local `app://` content only and a strict CSP.
  - All other windows and plugin iframes are sandboxed and get no preload, except the popout windows an editor window opens for detached panels: they share its process, unsandboxed, with no preload of their own (ADR-0031).
  - The alternative is the addon in a utility process that sends frames over `MessagePort`. Spike 1 measures both, and ADR-001 records the choice.
- **Desktop shell: title bar and menus per OS (WP-1M.09).** The editor's top bar is the window's title bar. The OS still draws the window controls, so Snap Layouts, Aero snap and the controls' accessibility keep working; the app never draws its own caption buttons.
  - **Windows and Linux:** `titleBarStyle: "hidden"` with a window-controls overlay whose color and symbol color come from the design tokens of the theme the editor shows (`window:setTheme`), as tall as the top bar (`toolbar` token). There is no native menu bar (`Menu.setApplicationMenu(null)`). The editor draws File, Edit, View and Help (`MenuBar` in `packages/ui`), handles their shortcuts, and opens them with Alt, F10 and Alt+letter. Actions only main can take go through allowlisted, zod-validated IPC: `app:quit`, `app:about`, `window:toggleFullScreen`, `window:setTheme`, `edit:run` (cut, copy, paste, select all), and the development-only `window:reload` and `window:toggleDevTools`.
  - **macOS:** `titleBarStyle: "hiddenInset"` keeps the traffic lights over the top bar, and the native app menu stays at the top of the screen; its accelerators reach the editor as `menu:command`. The in-app menu bar is not shown.
  - **Every OS:** the top bar's empty areas drag the window and a double-click maximizes it; its controls opt out (`-webkit-app-region: no-drag`). The Window Controls Overlay API (`env(titlebar-area-*)`) tells the layout where the OS controls are, so nothing sits under them. The project name and unsaved state stay in `document.title` for the taskbar and Alt+Tab.

---

## 3. Repository layout

```
cutweave/
├─ Cargo.toml                 # Rust workspace
├─ package.json, pnpm-workspace.yaml
├─ crates/
│  ├─ cutweave-model/            # project document types, flicks time, IDs, schema + migrations (wasm-safe)
│  ├─ cutweave-commands/         # Command/Query traits, registry, tx + patches, undo, derive macros
│  ├─ cutweave-commands-derive/  # #[command] / #[query] proc-macros
│  ├─ cutweave-ops/              # all built-in command & query implementations (timeline, clip, text, …)
│  ├─ cutweave-media/            # MediaBackend trait + FFmpeg impl: probe, index, decode, encode, mux, HW accel
│  ├─ cutweave-cache/            # frame cache, thumbnail/filmstrip, waveform pyramids, proxy manager, sqlite index
│  ├─ cutweave-render/           # timeline eval → scene graph → render graph → wgpu passes; color mgmt (wasm-safe core)
│  ├─ cutweave-text/             # shaping (cosmic-text/swash), glyph atlas/MSDF, rich text layout, text animators
│  ├─ cutweave-audio/            # mixer graph, effects, resample, time-stretch, loudness, cpal output, clock
│  ├─ cutweave-playback/         # transport, A/V sync, prefetch, scrub scheduler, SHM frame publisher
│  ├─ cutweave-jobs/             # persistent job queue (sqlite), progress, cancel, GPU budget
│  ├─ cutweave-ai/               # AI gateway: capabilities, manifests, catalog, adapters, keys, cost, provenance
│  ├─ cutweave-compose/          # programmable compositions: oxc transpile, QuickJS runtime, scene API
│  ├─ cutweave-plugins/          # plugin manager, manifest, permissions, wasmtime host, WGSL effect loader, packs
│  ├─ cutweave-interchange/      # OTIO, SRT/VTT/ASS, FCPXML/EDL, (stretch) CapCut draft import
│  ├─ cutweave-api/              # JSON-RPC over WS, MCP (rmcp), HTTP media endpoints, auth, SHM ring
│  ├─ cutweave-engine/           # composition root: wires everything, session lifecycle
│  ├─ cutweave-cli/              # `cutweave` binary (engine | mcp | exec | query | render | worker | plugin)
│  ├─ cutweave-bench/            # seeded benchmark projects (P-400, P-5K, P-short) and the engine benchmark suite (§19)
│  └─ cutweave-bridge/           # napi-rs addon for Electron preload (SHM reader, perf counters)
├─ apps/
│  └─ desktop/                # Electron main + preload, packaging (electron-builder)
├─ packages/
│  ├─ protocol/               # GENERATED TS types + typed RPC client (from Rust schemas)
│  ├─ editor/                 # React editor app (panels, inspector, preview, stores)
│  ├─ timeline/               # Canvas2D virtualized timeline renderer + interaction state machine
│  ├─ ui/                     # design system (shadcn/Radix/Tailwind tokens), schema-driven form renderer
│  ├─ plugin-sdk/             # MIT: TS SDK for UI panels + composition authoring (@cutweave/sdk)
│  └─ compose-runtime/        # MIT: scene API used inside QuickJS (interpolate, spring, nodes, text fx)
├─ wit/                       # MIT: WIT packages for WASM plugins (cutweave:effect, cutweave:provider, cutweave:importer…)
├─ plugins/                   # first-party plugins (effects, transitions, providers, caption styles, packs)
├─ catalog/                   # AI model catalog sources (built + signed in CI)
├─ agent-kit/                 # skills/ (SKILL.md), packs/ (presets, prompt packs), evals/ (task suites)
├─ schema/                    # GENERATED commands.json / queries.json (snapshot-gated)
├─ testdata/                  # media corpus manifest (fetched, not committed), golden frames (LFS)
├─ bench/                     # budgets config and result format (§19); benchmark projects are generated into testdata/bench-projects/
├─ spikes/                    # Phase 0 throwaway prototypes (never depended on)
├─ xtask/                     # cargo xtask: codegen, golden, corpus, release helpers
├─ scripts/                   # ffmpeg-fetch, wbs-to-issues, notices, etc.
├─ justfile
└─ docs/
```

**Dependency rule:** `model` ← `commands` ← `ops`; `render`/`audio`/`media` never depend on `api` or UI. `cutweave-model`, `cutweave-commands`, `cutweave-render` core and `cutweave-text` must compile to `wasm32-unknown-unknown` (CI-checked). This keeps the future browser build open (§22).

---

## 4. Domain model (`cutweave-model`)

### 4.1 Time

- **Unit: flicks** (1/705,600,000 s) as `i64`. Every common frame rate (23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 120) and audio rate (44.1k, 48k, 96k) divides it exactly. That gives frame-exact integer math with no float drift. *(ADR-004)*
- Each sequence has a `FrameRate` (rational). The helpers `frame_to_time`, `time_to_frame(floor/nearest)` and `snap_to_frame` are the only allowed conversions.
- **Wire format:** `Time` serializes as a JSON **integer** (flicks) and maps to TS `number`. It is validated as a safe integer (|t| < 2⁵³ flicks ≈ 147 days, far beyond any timeline). Inputs also accept timecode strings (`"00:01:02:03"`, `"62.5s"`, `"f:1500"`), which are normalized on parse. Frame-based forms (`HH:MM:SS:FF`, `f:N`) resolve against the frame rate of the sequence that owns the command's target, at validation time. Commands with no sequence context accept only flicks or seconds (`"62.5s"`). *(Decided after Spike S5.)* The specta export uses a type override for the `Time` newtype.
- Media source times stay in the **stream timebase** until mapped. VFR sources are mapped through the media index (§7), never by assuming a constant fps.

### 4.2 Entities (all IDs are UUIDv7 strings with type prefixes: `med_…`, `seq_…`, `trk_…`, `itm_…`, `grp_…`, `mrk_…`, `fld_…`)

```text
Project
 ├─ meta { name, created, schema_version, app_version }
 ├─ settings { default_format, color, autosave, proxy_policy }
 ├─ media: Map<MediaId, MediaAsset>         # imported or generated files (by reference)
 ├─ folders: Map<FolderId, MediaFolder>     # the media bin's folder tree (ADR-0020, schema v2)
 ├─ sequences: Map<SequenceId, Sequence>    # many per project (e.g. long-form + N shorts)
 ├─ transcripts: Map<TranscriptId, Transcript>
 ├─ compositions: Map<CompositionId, CompositionDef>   # code templates stored in project
 ├─ assets: { fonts, luts, packs (plugin refs) }
 └─ markers, tags, custom (plugin-namespaced data)

MediaAsset { id, kind(video|audio|image|image-sequence|sequence-ref), name?: display name, folder?: FolderId,
             path_abs, path_rel, content_hash,
             image_sequence?: { pattern, first, count, fps, missing[] },   # a numbered run of pictures as one
                                                                         # asset that plays like video; the paths
                                                                         # name its first file (ADR-0035, schema v3)
             probe{streams, duration, fps, vfr, rotation, color{primaries,transfer,matrix,range}, audio{rate,channels}},
             proxy?: ProxyRef, analysis{scenes?, beats?, loudness?, waveform_ref}, provenance?: Provenance }

MediaFolder { id (fld_…), name, parent?: FolderId, custom }   # one home per asset; ≤ 32 levels,
                                                               # sibling names unique ignoring case

Sequence { id, name, format{width,height,frame_rate,sample_rate,color_space,background,
                              background_fill?: blur{source,radius,dim} | image{media,fit} | transparent},
           # the fill is drawn over the `background` color, behind all tracks (WP-2B.02); left
           # out of the file while absent
           tracks: Vec<TrackId> (top→bottom; stored as `tracks` by ID plus `track_order`),
           markers: Map<MarkerId, Marker>, in_out?: {start, end} }
           # the main track is the track with `magnetic: true` (at most one, a video track; schema v2)

Marker { id (mrk_…), t, duration?, label, color, kind(user|beat|chapter) }   # sequence time; item markers: item-relative

Track { id, kind(video|audio|text|caption|adjustment), items (sorted by start), name,
        muted, hidden, locked, solo, gain, magnetic: bool, height?: px (UI hint, saved) }

Item (enum, common: id, track, start, duration, enabled, linked_group?, attached_to?: ItemId, markers, name, color_label)
 ├─ Clip { media, source_in, speed: Speed(Constant|Curve), reverse, freeze?, audio{gain,pan,fade_in,fade_out,eq…},
 │         visual: VisualProps, effects: Vec<EffectInstance>, masks: Vec<Mask> }
 ├─ Text { content: RichText, style: TextStyleRef|inline, box, animation{in,out,loop}: AnimRef, visual }
 ├─ Caption { transcript, word_range | text, style: CaptionStyleRef, layout }   # one block of caption track
 ├─ CompositionInstance { composition (id@ver or plugin ref), props: Map<String, Animatable<Value>>, visual }
 ├─ Generator { generator (plugin ref), params }     # solid, gradient, shapes, particles…
 └─ Adjustment { effects }                            # applies to everything below on the track stack

Transition { id, track, a: ItemId, b: ItemId, kind (plugin ref), duration, alignment(center|start|end), params }

VisualProps { transform{position, scale, rotation, anchor}, crop{left, top, right, bottom}, opacity,
               flip{horizontal, vertical}, blend_mode, background_fill? }
             — every field is Animatable<T> except blend_mode (a static enum; keyframes spec §7)

Animatable<T> = Static(T) | Keyframes(Vec<Keyframe<T>{ t (item-relative flicks), value,
                interp(hold|linear|bezier{x1,y1,x2,y2}|spring{stiffness,damping,mass,bounce}) }>)
                — wire: bare T or {"keyframes": [...]}; rules in docs/spec/keyframes.md (ADR-0024, Accepted)

EffectInstance { id, effect: PluginRef("cutweave.fx.gaussian-blur@1"), enabled, params: Map<ParamId, Animatable<Value>> }

Transcript { id, source{media, stream} | synthetic, language, words: Vec<Word{text, start, end, conf, speaker?}>,
             segments, provenance }

Provenance { origin(import|record|ai), provider?, model?, prompt?, seed?, params?, cost?, created, c2pa? }
```

### 4.3 Model rules

- **No overlaps within a track, ever.** "Overlay" / picture-in-picture content lives on additional video tracks. Like CapCut, dropping an item where it would overlap **auto-creates a new track** above. The invariant is property-tested.
- **Overlap policy on insert (decided in WP-1B.05):** `timeline.insert` rejects an overlap by default, which is explicit and safe for agents. Callers opt into CapCut behaviour with `overlap: "new_track"` (the UI's drag-and-drop passes it), which auto-creates a track above.
- **Edit semantics (decided in WP-1B.06):**
  - Every time param snaps to the nearest frame of the item's sequence (ties go later); the result reports the time used.
    `timeline.insert` snaps `at` and `duration` (at least one frame) the same way; `source_in` is a media position and is not snapped.
  - `clip.split`: the left half keeps the item ID and the right half gets a new one. Linked partners that contain the split time split too, and the right halves share a *new* `linked_group`.
  - Linked groups move, trim, split and delete together. `unlink: true` on `item.move` and `clip.trim` edits only that item and removes it from its group. A group never keeps a single member: when an edit (`unlink: true`, `track.remove`) leaves one item alone in its group, that item is unlinked in the same transaction. If that item sits on a locked track the edit fails with `Locked` instead (it never leaves a lone member behind).
  - `item.move` takes `start` and accepts `overlap: "new_track"` like `timeline.insert`. Edits never ripple, and trims never push a neighbour.
  - An edit touching any locked track (partners' tracks included) fails with `Locked` and applies nothing.
- **Phase 2 edit semantics** are specified in [docs/spec/timeline-edit-semantics.md](spec/timeline-edit-semantics.md) (WP-2A.01): the magnetic main track, placement modes (`insert`, `overwrite`, `new_track`, `reject`), ripple scope, attachments, the trim family, `EditReport`, snapping and selection, with executable fixtures (`cargo xtask check-fixtures`). Its contract changes are in [ADR-0023](adr/0023-timeline-edit-semantics.md) (**Proposed**); until that is accepted, the P1 rules above hold.
- **Keyframes (specified in WP-2C.01; [ADR-0024](adr/0024-keyframes.md), Accepted):** the full rules are in [docs/spec/keyframes.md](spec/keyframes.md).
  - Keys are addressed by `(item, prop, t)`, with `t` in item-relative flicks.
  - Each key's interpolation shapes the segment to the next key.
  - Edits never change a rendered frame. A split keeps each half's keys plus one key on each side. A head trim shifts keys so they stay on the timeline. Trims keep keys outside the item unless `prune_keyframes` is set. Slips, moves, ripples, speed changes and duplicates leave keys alone.
- **Speed, reverse and freeze frames (decided in WP-2D.01; timeline spec INV-47):**
  - `Clip.speed` is an exact fraction `{num, den}` from 1/10 to 100 in lowest terms (terms ≤ 100,000), never a float; `Clip.reverse: bool`; `Clip.freeze: {at_source}?`. Schema v2 fill-in step; absent fields read as normal speed, forwards, not frozen. Curves (`Speed(Curve)`) stay P4.
  - **One mapping:** `cutweave_model::source_time(clip, t)` (`SourceMap::at`) is the only timeline-to-media mapping; render, the mixer, export and the timeline's filmstrips follow it. Forwards `source_in + round(o × s)`; reversed `source_out − 1 flick − round(o × s)`; a freeze frame its `at_source`. The picture is the frame on screen at that media time (no blending until P4).
  - **Commands** (MCP catalog): `clip.set_speed{item|items, speed, keep: in_point|duration, ripple, keyframes: keep|scale}`, `clip.reverse`, `clip.reset_speed`, `clip.freeze_frame{item, at, duration=3s}`. On the main track a speed change ripples; on a free track the clip keeps its start, and growing into the next item is `Invalid` unless `ripple: true` (the spec's errors, §3.8, rather than `Conflict`). Linked partners take the same speed.
  - **Audio** plays sped clips by resampling (the pitch follows the speed) and reversed clips sample for sample backwards, until WP-2D.02's pitch-preserving stretch; freeze frames are silent.
- **Compound clips** are nested sequences referenced as media (`MediaAsset.kind = sequence-ref`). They render recursively and may not reference themselves; cycle detection is enforced.
- **Normalized, ID-addressed.** Nothing refers to anything by index. Agents and the UI address by ID, which is stable across sessions.
- **CapCut magnetic main track** is a track flag: `magnetic: true` gives ripple-by-default semantics. Linked items ("attached to main clip") move with their parent via `linked_group`. (The P2 spec proposes a separate one-way `attached_to` relation for these, spec §1.4, ADR-0023.)
- **Plugin data** goes only into namespaced `custom` maps, so it can never corrupt core fields.
- **Schema versioning:** `schema_version` plus ordered migrations (`vN → vN+1`) with golden fixture tests. Projects from newer app versions open read-only with a warning. A document is untrusted input (ADR-0058): after migration, `ProjectStore::open_with` validates it, and one that breaks a model invariant also opens read-only, for every caller, with its violations on `ProjectStatus.violations` (#391). Contract changes inside one unreleased version share its migration (§17, "One v2").
- **Model v2 (WP-2A.02, [ADR-0023](adr/0023-timeline-edit-semantics.md), spec §1.5, §2):** `Project::validate` enforces INV-6 (at most one magnetic track per sequence, a video track), INV-7 (the magnetic track is gap-free from 0), INV-8 (linked groups have at least two members with identical `start` and `duration`) and INV-9 (attachments: one level deep, same sequence, another track, the child starts inside the parent, linked partners follow the same parent). Markers and `in_out` are metadata: no edit moves them, and sequence markers and the in/out range never move with a ripple (INV-34). `track.set_magnetic` is the only command that sets the flag; until WP-2A.03 ripples, the P1 edits `item.move`, `item.delete`, `clip.trim` and `timeline.insert` answer `Unsupported` on a magnetic track instead of leaving a gap.
- **Media folders (WP-2F.07, [ADR-0020](adr/0020-media-folders.md)):** `Project::validate` checks that every folder's parent and every asset's `folder` exist, that parents form no cycle, that nothing is nested deeper than 32 levels, that folder names are 1 to 255 characters without `/` or control characters and unique among siblings ignoring case (`FolderCycle`, `FolderTooDeep`, `InvalidFolderName`, `DuplicateFolderName`), and that asset display names are 1 to 255 characters without control characters. The `media` commands `create_folder`, `rename_folder`, `rename`, `move` and `delete_folder` are each one undo step; `delete_folder` never changes a timeline or a file on disk (`remove` keeps the used assets in the deleted folder's parent). `media.list` filters by `folder` (one level, or `recursive`; `recursive: false` without a folder lists the top level) and matches `text` against the display name; `media.list_folders` returns the tree.
- **Tags, ratings, notes and collections (WP-2F.06a, [ADR-0036](adr/0036-media-tags-ratings-notes-and-collections.md)):** optional fields, left out of the file while empty, so the schema version did not change. `Project::validate` checks that an asset's tags are 1 to 64 characters without commas or control characters, at most 64, sorted ignoring case and accents without repeats, that its rating is 1 to 5 and its note at most 2,000 characters (`InvalidMedia`); that collection names are 1 to 255 characters without control characters and unique ignoring case, that a manual collection lists no asset twice and at most 10,000, that a smart collection's filter is usable and names no collection, and that there are at most 1,000 collections (`InvalidCollection`, `DuplicateCollectionName`). A manual collection's member need **not** exist: queries skip it and the next edit of that collection drops it; `media.remove` and `media.delete_folder` take removed assets off every manual collection in the same undo step. `MediaFilter` lives in `cutweave-model` (a smart collection stores one). The `media` commands `add_tags`, `remove_tags`, `rename_tag`, `set_rating`, `set_note`, `create_collection`, `rename_collection`, `delete_collection`, `add_to_collection`, `remove_from_collection` and `set_collection_filter` are each one undo step; `media.list` filters by `tags`, `min_rating` and `collection` and matches `text` against tags and notes too; `media.list_tags` and `media.list_collections` read them back.

---

### 4.4 Model v1 implementation decisions (WP-1A, 2026-11-22)

- **`TimeInput` vs `Time`:** `TimeInput` (command params) resolves timecode and `f:N` strings in the owning sequence's context. `Time` (stored values) accepts only flicks or `"62.5s"`.
- **IDs:** IDs are `<prefix>_<32 hex>` (UUIDv7). Linked groups use `grp_`. Generators sit behind `IdGen`: `Uuid7Gen` in production, `SeededGen` (SplitMix64 plus a counter timestamp) for `--deterministic-ids`.
- **Deterministic IDs, decided in WP-1B.08:** one entity stream per engine (`SeededGen(seed)`, counter in the timestamp field) plus separate streams for request ids (`seed ^ REQUESTS`) and job ids (`seed ^ JOBS`). The streams continue across project swaps in one engine and, through the journal, across crash recovery. **Reopen rule:** a new engine that opens a saved project resumes the entity stream *past the highest counter that the document's own IDs show for this seed* (`Project::seeded_id_high_water`), so it never mints an ID the document holds; IDs from other seeds or real UUIDv7s are ignored. The scan depends only on the document, so the run stays reproducible. Deterministic mode also freezes the engine clock at the Unix epoch, which stamps `meta.created` (`1970-01-01T00:00:00Z`) and every request timestamp, so identical scripts save byte-identical `.cutweave` files (harness: `cutweave_engine::determinism`). Gui engines refuse the mode unless `--i-know-this-is-a-test` is passed.
- **Track storage:** sequences store `tracks` keyed by ID plus an explicit `track_order`. Items carry no `track` back-reference; it is derived.
- **Strict documents:** every document field is required except `Option`s, and new fields arrive only through migrations. Unknown fields are kept in a flattened `extra` map, so newer files round-trip read-only.
- **Transform units:** normalized to the canvas and the item. WP-1F.02 must confirm this against the compositor.
- **Frame rates:** sequence frame rates must be exact in flicks and between 1 and 1000 fps.

## 5. Command bus & state (`cutweave-commands`, `cutweave-ops`)

### 5.1 Commands, queries, events

```rust
/// Defined once; generates JSON Schema, TS types, MCP tool/catalog entry, CLI help and docs.
#[command(
    name = "clip.split",
    summary = "Split an item at a timeline time",
    undoable,
    mcp = "core",                    // core | catalog | hidden
    annotations(destructive = false, idempotent = false)
)]
pub struct SplitItem {
    pub item: ItemId,
    pub at: Time,                    // flicks, or "00:01:02:03" / "62.5s" accepted by parser
}

impl Command for SplitItem {
    type Output = SplitOutput;       // { left: ItemId, right: ItemId }
    fn apply(&self, tx: &mut Tx) -> Result<Self::Output, CmdError> { /* mutate via tx API */ }
}
```

- **Commands** mutate. Naming is `namespace.verb_object`. The namespaces are `project`, `media`, `sequence`, `track`, `timeline`, `item` (generic ops on any item kind: delete, move, set_props, duplicate, link), `clip` (media-clip specifics), `compound` (compound clips: nested sequences as media, WP-2B.04), `text`, `caption`, `transcript`, `effect`, `transition`, `keyframe`, `mask`, `color`, `audio`, `composition`, `template`, `font` (bundled, system and project fonts: list, get, import), `asset` (packs, stickers, LUTs, library items), `analysis` (scene/beat/loudness/silence detection results), `job` (job status, wait, cancel, list), `tracking` (motion tracking; distinct from timeline `track`), `ai`, `render`, `export`, `plugin`, `edit` (undo/redo/history), `view` (UI-only state such as playhead, zoom and selection). New namespaces require an ADR.
- **Queries** are read-only (e.g. `timeline.get`, `item.get`, `media.list`, `transcript.search`, `render.frame`). They support `depth`, `fields`, `limit` and `cursor` so responses stay small. `media.list` also takes a `filter` (name text, kinds, length, used, problems) and a `sort`; the editor's bin runs the same predicate on its document mirror, and one fixture generated from the engine keeps the two equal (WP-1M.12).
- **Events** are streamed to subscribers: `doc.patched{rev, actor, ops}`, `playback.state`, `job.progress`, `media.indexed`, `media.import_progress`, `plugin.changed`, `catalog.updated`.
- **Envelope & idempotency:**
  - Every command call carries a client-generated `request_id` (UUIDv7) and an optional `expected_rev`.
  - The engine journals `request_id` with each applied transaction and deduplicates repeats within a 10-minute window: a repeat returns the original result. After an engine restart, clients resend unacknowledged requests safely.
- **`view` namespace** covers playhead, zoom, selection, panel state and preview quality. It is **not undoable and not journaled**; it persists separately in `.cutweave/ui-state.json`. A `view.set` patch may name the project it is for (`project`, the document path `project.status` reports): one that names a project which is not open is refused whole with `Conflict{reason: wrong_project}`, distinct from a value error and from `on_missing`'s `NotFound`, so a client can tell "too late" from "wrong" ([ADR-0050](adr/0050-a-view-patch-names-the-project-it-is-for.md)). The editor names it in every patch and mirrors a view change at once rather than on a trailing debounce.
- **Deterministic test mode:** `--deterministic-ids <seed>` replaces UUIDv7 generation with a seeded sequence. Parity tests (CLI = MCP = RPC) and golden tests can then byte-compare saved project documents.
- **Error semantics (decided in WP-1B.01):**
  - `Locked{kind,id,by,tx}` means the target is *user-locked* (a locked track; only tracks carry a lock).
  - Contention with another actor's open gesture is `Conflict{reason:"item_in_gesture", holder, retry_after_ms}` (§5.2).
  - Patch ops follow RFC 6902 (`replace` carries `value`). `move` into a path's own descendant is rejected so every op stays invertible.
- **Registration is explicit:** each crate that defines commands exposes `register(&mut Registry)`, and the engine composition root calls them all. No link-time registration magic, so this works identically on native and wasm32 and nothing is silently dropped by the linker. *(Decided after Spike S5.)*
- **Validation** happens before apply: JSON Schema, then semantic checks (IDs exist, ranges, locks). Errors are typed (`NotFound`, `Locked`, `Conflict{current_rev}`, `Invalid{path,msg}`, `Unsupported`). Each error carries a human message plus a machine code; agents rely on both.

### 5.2 Transactions, undo, concurrency

- **Single-writer document actor.** All commands execute serially on the doc actor. Readers (render thread, queries, audio) get **immutable snapshots** (persistent structures via `imbl`; `Arc` swap per revision), so there are no locks on the hot path.
- `Tx` records **forward and inverse patch ops** as it mutates. Undo applies the inverse ops; redo reapplies the forward ops. Property tests assert `undo(apply(doc)) == doc` for every command.
- **Transactions group commands** into one undo step:
  - Clients may wrap a batch in `edit.begin_tx / edit.commit_tx`.
  - `cutweave_execute` (MCP) is a transaction by default.
  - **Ephemeral transactions** cover continuous gestures (dragging, scrubbing a slider). They update the doc live but collapse into one undo entry on commit, or roll back on cancel.
- **Gestures vs. concurrent actors.** All commands are serialized on the doc actor, so history is always linear.
  - An open ephemeral transaction holds a **soft lock on the items it touches**. Another actor's command that touches one of those items fails fast with `Conflict{reason:"item_in_gesture", holder, retry_after_ms}`.
  - Commands on other items proceed normally. Undoing a gesture inverts only its own ops, which stays valid because the ops are on disjoint items.
  - **Transaction kinds and ownership:**
    - A transaction is owned by the connection that opened it, and a dropped connection rolls it back.
    - `gesture` transactions auto-cancel after 30 s without updates.
    - `proposal` transactions (copilot, §14b) have no idle timeout and are cancellable.
  - **Saves and autosaves persist only the last *committed* revision**, never in-flight ephemeral edits. A minimal soft-lock ships in P1; P2 adds retry semantics and UI feedback.
- **Actors & optimistic concurrency.** Every tx is tagged with an actor (`user`, `agent:<label>`, `plugin:<id>`, `system`). The actor is **derived server-side from the credential** (§6), never asserted by the client. Clients may pass `expected_rev` in the envelope of any mutating call (JSON-RPC `_meta.expected_rev`, `cutweave exec --expected-rev`, the `expected_rev` argument of `cutweave_execute` and of every mutating MCP core tool); a stale rev fails with `Conflict{current_rev, expected_rev, changed_since}` and changes nothing. `changed_since` lists the items touched between the two revisions, from what the engine remembers of the last 200 changes, or is `unknown` (WP-2I.04). History is per actor, so an agent (or the copilot) can undo only its own changes with `edit.undo{actor}`. The editor's Undo and Redo act on anyone's latest change (`edit.undo{actor:"*"}`), and its labels name the step and who made it (ADR-0019).
- **Revisions (decided in WP-1B.03):**
  - `rev` bumps on every live change, including ephemeral edits; `committed_rev` tracks committed state. `rev == committed_rev` implies the live document is the committed one, but not conversely: a rollback bumps `rev` too, so after a cancel the live document equals the committed one while `rev` stays ahead until the next commit.
  - Implicit (single) commands run against the committed document. One that overlaps an open transaction's items fails with `Conflict{item_in_gesture}`.
  - The doc actor is a dedicated OS thread, not a tokio task; readers use arc-swap and never lock.
  - After crash recovery in deterministic-ID mode, the seeded ID generator state must be restored from the journal (WP-1C.02).
- **Undo rule (decided in WP-1B.04):**
  - An undo is a *new* transaction that applies the inverse patch to the current document, so it carries past later edits to unrelated fields.
  - It is refused with `Conflict{history_target_modified}`, naming the later changes and their actors, when any targeted field changed since, or when the result would violate a model invariant.
  - `edit.undo{actor}` / `edit.redo{actor}` take `*` for "anyone's latest". A commit is refused when later commits invalidated the transaction.
- **Soft-lock (decided in WP-1B.09):**
  - `gesture` and `proposal` transactions lock every item they touch, including items they create and changes above them (for example removing the item's track). `batch` transactions lock nothing, but their commit waits.
  - Another actor's change to a locked item fails with `Conflict{item_in_gesture, retry_after_ms}`. The hint is the time left until the gesture's idle deadline, at least 250 ms; proposals give none. The holder's own actor is not blocked.
  - `edit.locks` lists open transactions with their locked items and deadlines. Events: `tx.opened`, `tx.locked`, `tx.closed`.
  - A closed connection ID can never open transactions again, so the API server (WP-1I.02) must not reuse connection IDs.
- **P2 gesture updates (ADR-0023, spec §5):** each update of a gesture carries `_meta.replace: true` and replaces the previous one atomically, so a gesture commits the effect of its last command; its soft-lock set is the union of the items each update's `EditReport` names, and `Conflict{item_in_gesture}` gains `holder` (WP-2A.12).
- **Soft-lock extension (decided in WP-2A.12, ADR-0023):**
  - The touched set is computed from each update's patch, which is exactly what its `EditReport` names: ripple-shifted items, linked members and following attached children are locked because the commands that move them write them; a partial (`unlink: true`) edit leaves the members it does not write unlocked. Items inside a whole track or sequence an op adds, removes or replaces are locked too.
  - The error names the actor holding the item (`holder`); `retry_after_ms` is the holder's remaining idle budget (none for proposals). MCP adds a hint naming both; the editor never retries on its own, marks held clips "in use by <actor>" and shows the refusal in an agent-blue toast with the code.
  - The doc actor cancels a gesture idle for 30 s on its own timer (injectable clock) and emits `gesture.cancelled{reason:"idle_timeout"}` after the rollback's `doc.patched` and `tx.closed`.
  - The lock check is a read-only scan of the holders' item sets: about 3 µs per command on a 5,000-item document with every item locked (`benches/soft_lock.rs`, budget 20 µs).
- **Checkpoints:** `edit.checkpoint{name}` and `edit.restore{checkpoint}` (cheap, thanks to persistent snapshots) let agents try something and roll back.
- **Checkpoints (decided in WP-2I.03):**
  - `edit.checkpoint{name?, note?}` keeps an O(1) snapshot of the committed document; at most 50 are kept, 20 of them named, least recently used (made or restored) first out. Reusing a name moves it. Ids (`cp_<n>`) are never reused, also across restarts. `edit.list_checkpoints` lists them and `edit.delete_checkpoint` deletes one. Nothing is created automatically except one per `cutweave_execute{checkpoint: true}` call (§14).
  - `edit.restore{checkpoint, force?}` commits the diff to the checkpointed document as one new undoable transaction by the caller (history stays linear). Without `force` it refuses to revert other actors' changes or changes the history no longer holds, and reports `reverted[{actor, txs}]` and `reverted_unknown`. Other connections' open transactions are rebased; a restore that would overwrite one, or touch an item in another actor's gesture, is refused with `Conflict`.
  - **Persistence:** every change of the checkpoints is journaled as a marker before it is acknowledged (§17). Checkpoints survive a crash, any number of saves and reopening the project. After a restart the history holds only the transactions since the last save, so restoring an older checkpoint needs `force`. A checkpoint the journal cannot rebuild is gone (`NotFound`).
- **Future collaboration:** patch ops are designed to map onto a CRDT (Loro) later; no CRDT in v1 *(ADR-005)*.

### 5.3 Generated artifacts (build step, CI-enforced)

The registry produces the following, each committed and checked against snapshot tests (diff = review required):

- `schema/commands.json` and `schema/queries.json`: the full JSON Schema catalog
- `packages/protocol/src/generated/*.ts`: TS types and a typed RPC client (via `specta`)
- The MCP catalog (§14) and CLI subcommand help
- `docs/reference/commands.md`
- `docs/reference/mcp-core-tools.md` (WP-2I.01): the core MCP tools, from `crates/cutweave-api/mcp_core.toml` and the registry

**Decided in WP-1N.01:** `cargo xtask gen` writes `schema/{commands,queries,events,mcp-tools,patch-fixtures}.json`, `schema/schema-hash.txt` (`SCHEMA_HASH` = sha256 of `commands.json`, also a generated constant in `cutweave-commands`), `docs/reference/commands.md` and `docs/reference/cli.md` (the `cutweave` command line, from the clap definition of `cutweave-cli`, WP-1K.01). `cargo xtask gen --check` (part of `just check`) fails with a unified diff when a committed file is stale. `events.json` joins document events (`EVENT_CATALOG`) and engine events (project, job, media), each tagged with its `source`. MCP tool names are the command name with `.` replaced by `_`.

---

## 6. API surfaces (`cutweave-api`)

All surfaces live on **one local server per engine** (axum on `127.0.0.1`, random port). Each engine instance writes `~/.cutweave/run/<pid>.json` (port, agent token, pid, project; never the UI credential), user-only permissions, and removes it on exit.

| Surface | Path / transport | Clients | Notes |
|---|---|---|---|
| JSON-RPC 2.0 | `ws://127.0.0.1:P/rpc` | Desktop UI, scripts | Commands, queries, event subscriptions; MessagePack upgrade later if needed |
| MCP | `http://127.0.0.1:P/mcp` (Streamable HTTP) and stdio via `cutweave mcp` | AI agents | rmcp; §14 |
| Media HTTP | `GET /media/{id}/thumb?t=&w=`, `/filmstrip`, `/waveform?lod=`, `/media/frame?seq=&t=&w=&h=&fmt=jpeg`, `POST /media/sign` | UI `<img>`/canvas, agents | Cacheable, content-hashed ETags; [http-media.md](reference/http-media.md) |
| Preview SHM | named shared memory ring buffer | Desktop UI (preload addon) | §10 |
| CLI | `cutweave exec '<json>'`, `cutweave query …`, `cutweave render …` | Humans, CI, scripts | Attaches to the running engine or spawns headless |

**Auth & credential classes** *(ADR-016)*:
- **UI credential:** a per-launch 256-bit token handed to Electron main over the engine's spawn handshake pipe. It is **never written to disk** and reaches the renderer via preload.
  - It maps to actor `user`.
  - It is the only credential allowed the **UI-only scopes**: `ai.set_key`, minting spend/destructive approvals (§13), changing filesystem allowlists and budgets, and granting plugin permissions.
- **Agent credentials:** tokens in the run-file, used by MCP and CLI clients. They map to `agent:<label>` and can never use UI-only scopes, so a process that can read the run-file still cannot approve its own spending.
- **Plugin credentials** are issued in-process per plugin: actor `plugin:<id>`, limited to the permissions the plugin declares.
- **Network hygiene:** Host and Origin headers are checked (DNS-rebinding defense). The server binds to localhost only, and remote access is out of scope for v1.
- **Stable port:** Electron main picks the port at app launch and passes `--port` on every engine (re)start, so the renderer's CSP stays valid. If the bind fails, main picks a new port and reloads the renderer.
- **Engine root and launch protocol (decided in WP-1I.04):** the protocol is specified in [launch-protocol.md](reference/launch-protocol.md).
  - `Engine::start(EngineConfig)` wires the doc actor, project store, journal, autosave, job manager and API server; media, render, audio and playback attach later through the `Subsystems` trait (WP-1I.05).
  - Surfaces mount on an in-process dispatch API: `EngineHandle::connect(&Credential)` gives each client connection its own never-reused connection ID, and dropping it rolls back that connection's open transaction. Events reach clients through one `EngineEvent` fan-out.
  - In `Gui` mode the UI credential is the first stdin line; the engine prints a ready line (no tokens) or a JSON error line and exits with 0 clean, 1 internal, 2 usage, 10 project locked, 11 GPU init, 12 port bind, 13 handshake.
  - The ready line means serving; optional slow work (a GPU still opening, the capabilities probe) continues after it. With `--progress` the engine prints `starting` lines until then, and Electron main judges a start by them: silent for 10 s or still starting after 60 s is hung (ADR-0025; issue #143).
  - **Path policy:** the UI credential is unrestricted. Every other credential can only open, save or import under the `--allow-root` folders, the start project's folder and the open project's folder (symlinks resolved, `..` refused); otherwise the call fails with `Invalid`.
- **Media HTTP (decided in WP-1I.03):** specified in [http-media.md](reference/http-media.md).
  - **Auth:** a bearer token (UI or agent), or for `GET`/`HEAD` a URL signed by `POST /media/sign`: HMAC-SHA256 over the path and query up to an `exp`, with a per-launch 256-bit key held only in the engine. A signature opens exactly one resource and expires (an hour by default); `<img src>` uses it, so tokens never appear in URLs. A bad or expired signature is 401.
  - **Caching:** content-hash ETags computed from the request alone, so `If-None-Match` gets a 304 before any decode or cache read; `immutable` only when the URL names the content (`hash=`), `no-cache` otherwise (a relink may change what a media id shows); frames are `no-store`.
  - **Work:** at most 4 requests produce at once, on the blocking pool; a client that disconnects cancels its decode (`CancelToken`). `/media/frame` is `render.frame`'s bytes (software decode, no frame cache).
- **JSON-RPC wire (decided in WP-1I.02):** specified in [rpc.md](reference/rpc.md).
  - Methods are registry names plus `rpc.hello`, `rpc.subscribe`, `rpc.unsubscribe` and `project.snapshot`; events arrive as notifications named after the event. The WebSocket carries the token as subprotocol `cutweave.token.<t>`.
  - Results carry `_meta{rev, committed_rev, request_id?, tx_id?}`; errors are `{code, message, data}` with `data` = the `CmdError` wire form and fixed numeric codes (-32001 not_found, -32002 locked, -32003 conflict, -32004 forbidden, -32005 unsupported, plus the JSON-RPC standard codes).
  - Mutating calls need `_meta.request_id` (except `view.*`); a connection's mutations run in arrival order and reads may overtake them. Per-connection event queues are bounded: overflow closes the socket with 4001 `resync_required`, and clients resync by subscribing, then calling `project.snapshot`.

---

## 7. Media pipeline (`cutweave-media`, `cutweave-cache`)

- **Backend:** FFmpeg through `ffmpeg-next`, behind a `MediaBackend` trait *(ADR-003)*. FFmpeg ships as a pinned shared build. Because Cutweave is GPL-3.0, the full GPL build (x264/x265, etc.) may be bundled. See §21 for patent notes.
- **Import:** `media.import` probes synchronously (with a timeout) and returns `media_ids` immediately, and agents wait on background work with `job_wait`. Background jobs then build the **frame index** (pts → keyframe/GOP map), compute a content hash for relinking, extract a waveform pyramid and generate thumbnails. Optional analysis jobs cover scene cuts, beats, loudness and transcription.
- **Jobs and analysis (decided in WP-1D.07):**
  - `cutweave-jobs` runs one job per (asset, analysis stage), ordered by stage dependencies, under per-class budgets (decode-class = cores/2, export = 1). Finished jobs go to a bounded in-memory history; the `cache.sqlite` history arrives with 1D.05.
  - `job.status`, `job.list`, `job.wait` (≤ 60 s) and `job.cancel` are engine commands, not document queries. `job.cancel` is not journaled (`#[command(engine, journaled = false)]`).
  - **Analysis status is not document state.** A failing stage is a failed job plus a `media.analysis_failed{media_id, stage, job_id, error}` event; analysis never writes to the project, so undoing an import is never blocked by it. Analysis re-runs after a restart, served from the caches.
  - `media.import` is partial: unreadable or timed-out files go to `failed[]` with a code. In agent and headless mode paths must sit inside the allowed roots.
- **Decode:**
  - A decoder pool runs per media.
  - **Frame-exact seek** works by keyframe seek plus decode-forward, using the index.
  - A GOP cache handles scrubbing.
  - Hardware decode uses D3D11VA/NVDEC on Windows, VideoToolbox on macOS and VA-API on Linux.
- **GPU upload:** v1 uploads NV12/P010 planes from the CPU to wgpu and converts colorspace in a shader. **Zero-copy interop** (DX12 shared handles, IOSurface/Metal, dmabuf→Vulkan) is a later optimization behind a feature flag. **[Spike 3]**
- **Proxies:** auto-proxy policy for long-GOP or over-1080p media (configurable). Proxies are intra-frame (ProRes Proxy / DNxHR LB, or MJPEG fallback) at ≤ 960 px on the long side and live in the global cache. Preview uses proxies; export always uses the originals (decided in WP-2F.01, below).
- **Caches (global, content-addressed, size-capped LRU, in the OS cache dir):** decoded frame cache (RAM), GPU texture cache (VRAM budget), thumbnails/filmstrips (disk), waveform pyramids (disk) and proxies (disk). The index lives in `cache.sqlite`.
- **Index, hash and cache (decided in WP-1D.02).** `MediaBackend::index_media` builds the frame index from a packet scan, so `FakeBackend` serves indexes too. `FrameIndex` and the content hash live in `cutweave-media`; `cutweave-cache` depends on media and re-exports them (decoding for thumbnails needs that direction). The content hash is BLAKE3 over the first and last MiB plus the size (`blake3-fast:<hex>`; `blake3-full:<hex>` hashes everything), and keys every cache entry. `cache.sqlite` evolves through append-only migrations (`PRAGMA user_version`). An index is stored as a versioned, delta-coded packet blob with a BLAKE3 checksum; frames and GOPs are rebuilt on load, and a damaged or older blob is a cache miss.
- **Encode/export:**
  - Containers: MP4, MOV, MKV, WebM, GIF, audio-only (WAV/MP3/AAC/FLAC/Opus), PNG/JPEG sequence.
  - Codecs: H.264, HEVC and AV1, each with a hardware encoder (NVENC/AMF/QSV/VideoToolbox/VA-API) or a software one (x264/x265/SVT-AV1), plus ProRes.
  - Presets cover TikTok/Reels/Shorts, YouTube 1080p/4K, archive and GIF. Platform presets (YouTube, Shorts, Instagram Reels, Stories and feed, TikTok, X) record the platform's published limits with their source and check date, and name the safe area the preview shows (WP-2G.01, product owner request 2026-11-24).
- **Decoding (decided in WP-1D.03).**
  - **Pool:** one `DecoderPool` per media item, four live decoders by default with LRU eviction. Each pooled decoder runs on its own thread, so a `CancelToken` stops a pending seek in well under 10 ms; a frame-threaded FFmpeg flush can't be interrupted.
  - **Threads:** seek and scrub decoders use one thread; `DecodeMode::Sequential` uses frame threads for playback and export.
  - **Seeking:** follows ADR-0003 (index seek rule, NONREF skip, drain before flush).
  - **Output:** frames come in coded orientation (rotation comes from the probe) as NV12, P010 or planar YUV (`Yuv420p10`, `Yuv422p`, `Yuv422p10` added). Layouts without a match are converted to the nearest one.
  - **Damage:** a frame that stood in for an undecodable one carries `damaged = true`.
  - **Measured on the CPU path:** 4K long-GOP random seek p95 is about 0.5 s; hardware decode or proxies cover the 150 ms budget.
- **Hardware decoding (decided in WP-1D.04).**
  - **Policy:** `DecodeOpts.hw` defaults to `Auto`, so every decoder of an eligible stream uses a verified hardware decoder: long-GOP H.264 (8-bit 4:2:0) and HEVC (8/10-bit 4:2:0), at least 144 px each way. Intra codecs, proxies and other codecs stay on the CPU. `CUTWEAVE_HW=off` turns it off for the process; `FfmpegBackend::with_hw_decoders` (same syntax) turns it off or names devices.
  - **Devices:** Windows NVDEC, then D3D11VA on an NVIDIA, AMD or Intel GPU; macOS VideoToolbox; Linux NVDEC, then VA-API. GPUs are picked by vendor, never by adapter index. A device serves a codec only after a once-per-process probe decodes a test stream on it bit-exactly like software; `Capabilities::hw_decode` lists those. Devices are opened once and shared by every decoder.
  - **Path (a):** libavcodec's own decoders with a hwaccel, on one thread, with the WP-1D.03 seek logic unchanged. Only the returned frame is copied to memory, as NV12 or P010. Software decoding gives `Yuv420p` / `Yuv420p10` for the same stream, so frames of one file can arrive in either layout.
  - **Fallback:** if the device or hwaccel does not initialise, a decode call fails, frames come out in software or the copy fails, the decoder reopens in software and reruns the request. It logs a warning and sets `VideoDecoder::hw_failed`. From then on the media's `DecoderPool` opens its decoders in software (`DecoderPool::hw_failed`).
  - **Non-IDR H.264 keyframes (ADR-0003, S3 finding H10):** AMD's D3D11VA decoder returns wrong pixels late in a GOP when decoding starts at a non-IDR I-frame. On every device but NVIDIA's, a seek that lands on such a keyframe goes over to software. Streams whose keyframes are IDR pictures stay in hardware.
  - **Measured (`seek_bench`, Windows dev machine shared with other jobs, RTX 3080 Laptop and Radeon iGPU, two runs):** cold 4K seek p95 with a 1 s GOP is 102-129 ms on all three decoders (NVDEC, D3D11VA on each GPU), against 195 ms on the CPU. With the corpus's 8 s GOPs it is 518-768 ms in hardware and 489-982 ms on the CPU, so such files need proxies (ADR-0003). 1080p HEVC 10-bit with a 5 s GOP: 46-182 ms in hardware (one NVDEC outlier at 325 ms), 309-321 ms on the CPU.
  - **Zero-copy** (path b) is not built; the `zero-copy` cargo feature only reserves the name.
- **Engine wiring (decided in WP-1I.05).**
  - **Decode modes:** the preview decodes with hardware (`Auto`) through the RAM frame cache. Exports and `render.frame` pin `HwMode::Off`, so an export is the same on every machine and the frame an agent sees equals the exported one.
  - **Layouts:** frames in layouts the compositor cannot read (`Yuv420p10`, `Yuv422p`, `Yuv422p10`) are converted to P010 or `Yuv420p` with swscale before upload.
  - **Analysis at import:** index, then thumbnails (video only), and the waveform (media with sound; no audio is not an error), into `cache.sqlite`, the thumbnail cache and the waveform cache. Pools and cached frames of deleted or relinked media are dropped.
  - **Capabilities** are probed once on a worker thread at start (0.5-2 s) and answered by `media.capabilities`.
- **Export (decided in WP-1E.03).**
  - **Command:** `export.start` starts an `Export` job. It is undoable = false and journaled = false; a core MCP tool that is marked destructive.
  - **Snapshot:** the job renders the **committed** document snapshot from when it started; later edits don't affect it.
  - **Frames:** each frame is rendered on headless wgpu to the same sRGB RGBA8 target as `render.frame`, and is bit-identical to it before encoding.
  - **Audio:** the offline mixdown is fixed at 48 kHz stereo. A timeline with no audio still gets a silent track.
  - **Preset:** `h264-mp4-1080p` fits the sequence into 1920×1080, or 1080×1920 for portrait, without upscaling. Quality maps to x264 CRF 28 / 23 / 20.
  - **Missing media** is drawn as missing (an absent layer, silent audio) and counted in the final message; it doesn't fail the export.
  - **Files:** one export per output path at a time. Replacing an existing file needs `overwrite: true`. Cancel stops within a second and leaves no file.
  - **Colour:** the pixels are sRGB-encoded while the file is tagged BT.709; ADR-0032 decides that exports will encode the BT.709 curve instead (its implementation is a follow-up work package).
- **Export queue (decided in WP-2G.03a; storage ADR-0030).**
  - **Queue:** exports run from an ordered queue (`cutweave_jobs::ExportQueue`) on the job manager, `JobConfig.export_slots` at a time (default 1), first in line first. Each export is a job of kind `export` from the moment it is queued, so `job.status`, `job.wait`, `job.cancel` and `job.progress` see it. It is held until its turn and then released into the export budget. Its states are the job states: `queued → running → succeeded | failed | cancelled`, and a retry takes `failed | cancelled` back to `queued`.
  - **Commands:** `export.start` (adds and resumes a paused queue; MCP core), `export.enqueue` (adds; waits while the queue is paused), `export.cancel`, `export.pause_queue{paused}`, `export.reorder{id, before?}`, `export.retry` (same job id, same snapshot, same place), `export.remove`, and the read-only `export.queue`. All are engine commands, not undoable and not journaled; all except `export.start` are in the MCP catalog. Unfinished jobs never share an output file (`Invalid` at `/path`).
  - **Storage:** `<project>/.cutweave/exports.sqlite` keeps the jobs, their order, the pause and each job's resolved plan with its committed document. An untitled document's queue is in memory and moves into the project it is saved as (or the next one opened). Opening another project suspends the old project's exports: a running one stops and starts again when that project is reopened. A stopped or killed engine leaves its queue to the next one the same way. A job that was running starts again from frame 0, and the partial file of the dead process is removed first.
  - **Progress:** `job.progress` carries `frame`, `frames`, `fps`, `eta_ms` and `bytes` next to `fraction` and `message`, at 1 % steps or every 250 ms. The closing report keeps the counters. A failed export carries `error_code` beside `error` (ADR-0038: `disk_full`, `output_exists`, `output_unwritable`, `media_offline`, `encoder_failed`, `render_failed`, `engine_unavailable`, else `failed`), on the job and on its `export.queue` row, kept in `exports.sqlite`.
  - **Preview first:** editing never waits on an export: an export renders a snapshot on its own threads. While the preview is serving pictures (within the last 1.5 s), the export waits 20 ms before each frame it renders on the GPU (`ExportPacer`, the proxies' `Activity`), so playback and scrubbing get the GPU first and the export slows down. Measured in-process: editing round trips p95 stay under 16 ms during an export (`export_queue.rs`); WP-2J.01's harness is the gate.
- **Hardware encoders (decided in WP-1E.02 and WP-1E.03b).**
  - **Policy:** `EncodeSpec.hw` is `Auto`, `Off` or `Force(name)`; `export.start{hw}` maps `"auto"`, `"off"` and `{"force": "<implementation>"}` onto it. A forced name must be one of `Capabilities::hw_encode` (`Invalid` at `/hw/force` otherwise) and never falls back.
  - **Order under `Auto`:** NVENC, AMF, QSV on Windows; VideoToolbox on macOS; NVENC, QSV, VA-API on Linux. The first encoder that opens wins. The probe runs once per process and is cached.
  - **Fallback:** an encoder that fails to open falls back to x264 at once. One that fails mid-stream makes the export start again in software from frame 0 (`encode_with_fallback`): progress drops to 0 once and the status says so. The final message names the encoder used. Cancelling is never retried.
  - **Quality:** the presets give a rate-control value (`Crf` 28 / 23 / 20 for low / medium / high), which `cutweave-media` maps onto each encoder's scale (NVENC `cq`, AMF `qp`, …). The mapping and measured PSNR are in [export-quality.md](reference/export-quality.md).
  - **Pipeline:** decoding, GPU rendering and encoding run on three threads joined by bounded queues (`PIPELINE_DEPTH` frames ahead). Determinism tests pin `hw: "off"` and one encoder thread.
- **Thumbnails, filmstrips and the frame cache (decided in WP-1D.05).**
  - **Frame cache:** `FrameCache` holds decoded frames in RAM, keyed by `(content hash, stream, pts)`. Its budget is the smaller of 1 GiB and a quarter of RAM, with LRU eviction. Thumbnail generation does not go through it, so thumbnail decodes never evict scrub frames.
  - **Disk cache:** thumbnails and filmstrips are JPEG files in the OS cache directory (`<cache>/cutweave/media-cache`), never in the project. Each file is a row of `disk_entries` in `cache.sqlite` (migration 2), capped at 2 GiB by default with LRU eviction. Deleting the folder loses nothing: a row whose file is missing is a miss.
  - **Requests:** a thumbnail is `(media, t, width)`; a filmstrip is a sprite of `count` tiles of `tile_w`, wrapping at 8192 px, with a manifest giving tile `i` at column `i % columns`, row `i / columns`. Neither upscales. ETags are pure functions of the request, so the HTTP layer answers `If-None-Match` with 304 without decoding or touching the cache. The HTTP layer floors `t` to the frame grid.
  - **Prefetch:** after import, an `Analysis` job (`thumbnails`) fills the cache under the decode budget; cancelling it stops the decode in flight.
  - **Orientation:** thumbnails and filmstrip tiles are turned by the probe's display rotation, like the preview (#207). The rotation is in the key of a turned picture only, so unrotated media keep their entries.
  - **Not yet:** colour conversion is not applied to thumbnails. JPEG only (no WebP).
- **Waveforms (decided in WP-1D.06).** Min/max peak pyramids (256 × 4^N samples per bin, `i16` peaks, a mono mix track plus optional per-channel tracks) are computed once per `(content hash, audio stream)` by decoding the audio. They are stored as **files** (`.cwwf`, with a checksum) in the OS cache directory, not in SQLite, with LRU eviction per cache directory. The format is in [waveform-format.md](reference/waveform-format.md). The endpoint reads a level and range as peak data or renders a PNG. Media without audio has no waveform (`NoStream`).
- **Cache and hardware settings (decided in WP-1D.08).**
  - **Folder:** `--cache-dir` (`CUTWEAVE_CACHE_DIR`) names the folder that holds `cache.sqlite`, `media-cache/` and `waveforms/`; the default is `<OS cache folder>/cutweave`. The desktop app passes its machine preference at spawn, so a new folder applies at the next start and the old one is left for the person to delete.
  - **Kinds:** the disk caches the person manages are `thumbnails` (thumbnails and filmstrips together, 2 GiB by default) and `waveforms` (512 MiB). Frame indexes (at most 256 MiB, LRU) are internal and are not listed.
  - **Commands:** `media.cache_status` (read-only, in the MCP catalog) reports the folder, each kind's `bytes`, `limit_bytes` and `entries`, the hardware decoding policy and the RAM frame cache's budget. `media.set_cache_config{limits?, frame_cache_bytes?}`, `media.clear_cache{kinds}` and `media.set_decode_policy{hw}` are engine commands in the UI-only scope (ADR-0016): not undoable, not journaled, never marking the project dirty, and `forbidden` for an agent credential. The editor sends the machine preferences after every handshake and on change, like `project.set_autosave`.
  - **Limits and clearing:** a lower limit evicts least-recently-used entries at once (thumbnails through the `disk_entries` accounting, waveforms by file time). `media.clear_cache` deletes only cache files and rows, never a project or `generated/` media; every cache rebuilds on demand. `frame_cache_bytes: 0` means Auto, the smaller of 1 GiB and a quarter of RAM (the Windows RAM probe still falls back to 1 GiB, #127).
  - **Hardware decoding Off:** decoders opened from then on are software ones (the preview's and the thumbnail generator's; exports and `render.frame` already are). Idle decoders are closed, and an open pool reopens a software decoder at its next seek, because a pool only reuses decoders opened with the same options.
  - **GPU and encoders:** `media.capabilities` also names the adapter in use (`gpu`: name, backend, device type, software), absent while the device is opening and when the CPU renders.
- **Proxies (decided in WP-2F.01).**
  - **What:** ProRes 422 Proxy when the backend has an encoder for it (`prores_ks` in the bundle), else DNxHR LB, else MJPEG, in MOV with the original's sound as 16-bit PCM; at most 960 px on the long side (never larger than the original), even sides; the original's color tags as they are. Profile key `prores_proxy-960`.
  - **Frames:** proxy frame `n` is original frame `n`: the proxy has the original's frame count at a constant rate, and the original's frame index is stored with it (the `pts_map`), so variable-frame-rate sources are conformed and frame-exact edits map through the index. A frame the decoder drops is filled with the previous one.
  - **Generation:** a `proxy` job (`JobKind::Proxy`: two at a time, at most one starts while an export runs) decodes sequentially with hardware where verified, scales in the decoder's swscale pass (`DecodeOpts::target_size`) and encodes parts of 600 frames, each complete under its name or not at all; parts are joined by packet copy (`MediaBackend::concat`) and indexed. A cancelled, failed or killed generation keeps its finished parts and the next one resumes after them. Decoders use at most half the cores and encoders a quarter.
  - **Cache:** `<cache>/proxies/<hash>/<profile>/` with a `proxies` row in `cache.sqlite` (migration 3) keyed by content hash and profile: `building` → `ready` → `evicted` (or `failed`). Ready proxies form an LRU capped at 50 GiB (`media.set_cache_config{limits.proxies}`); a new proxy or a lower limit evicts the least recently used, the preview's use marks one used. `media.cache_status` lists the `proxies` kind; `media.clear_cache{kinds:["proxies"]}` evicts them all. Evicted and failed proxies are made again only on request, so a cache too small never thrashes.
  - **When:** `media.import` queues the proxies the policy wants after each asset's `index` job and reports `proxy: none | queued | ready` per file. Attaching a document (engine start, `project.open`) queues wanted proxies never made or interrupted. `media.generate_proxy{media[]}`, `media.delete_proxy{media[]}` and the read-only `media.proxy_status{media?}` are engine commands (not undoable, not journaled) in the MCP catalog; agents may use all three.
  - **Policy:** `auto` makes proxies of long-GOP H.264 or HEVC larger than 1920 px, faster than 60 fps, or HEVC 10-bit; `all` of every video; `off` of none. Every project follows `auto` until the follow-up to WP-2F.01 stores the policy and a per-asset mode in the project (ADR-0027, Accepted).
  - **Selection (decided in WP-2F.02).** One place decides which file a reader opens: `cutweave_media::MediaResolver::open(media, purpose)`, with `purpose = Preview(quality) | Export | Thumbnail | Analysis`. Export (and agent frames: `render.frame`, `/media/frame`), thumbnails and analysis always read the original; the resolver does not even look a proxy up for them, so a project with proxies exports the same file as without (a file-open spy test and a frame-hash comparison hold it to that). The preview reads an asset's ready proxy when three things hold: the preview uses proxies (below), the asset's proxy mode is not `off`, and the proxy holds the pixels the layer is drawn at. **The resolution rule:** each preview layer carries the longest side, in output pixels, its whole picture is drawn at (aspect-fit times its scale, at the rung's output size, never more than the original has; `FrameRequest::drawn_long_edge`), and a proxy serves it when that is at most the proxy's long side. So playback, scrub and paused frames of a docked preview come from the proxy, and a full-resolution preview that needs more than the proxy has (a large or detached preview, a zoomed-in clip) shows the original. Playback read backwards takes the proxy at any size (WP-2D.01b). The frame shown at a source time comes from the stored index; layout uses the original's probed size.
  - **The toggle.** `view.set_preview_quality{use_proxies}` (a `view` command on the transport, UI-only like the other preferences of this computer, on by default) turns the preview's proxies on or off; the editor keeps it as the preference `playback.proxies`, sends it after each handshake and when the transport bar's toggle changes. A change re-renders the frame on screen and applies to the next playback frame without a seek. `playback.state` carries `use_proxies` and `proxy` (whether a picture of the newest delivered frame was decoded from a proxy), which the transport bar shows as "Proxy" or "Original".
  - **Hot swap and fallback.** The preview holds the proxy it resolved until the store's generation counter moves or the asset's proxy mode changes (one atomic load per frame), so a proxy finished while the file is open is used from the next frame, and the original's decoders stay open for the frames that need them. A missing, evicted or failing proxy falls back to the original. **No hitch in playback:** going from a proxy to the original costs a seek into the original (up to a whole GOP), going the other way one intra-frame decode. So a clip that is playing stays on the proxy it reads when the answer turns to the original (the toggle was switched off, the quality ladder climbed to a size the proxy does not cover) and shows the original at the next seek, pause or step; a change to the proxy applies to the next frame (`MediaResolver::streaming`).
  - **Offline originals.** Media whose original is not on this computer shows the "media offline" slate, never its proxy: the lookup finds no proxy for it, and a paused frame, a seek or a scrub looks at the disk before serving a proxy (playback does not: a file that goes away while it plays is found gone at the next pause or seek).
- **Reverse playback (decided in WP-2D.01b).**
  - **Read-back (the GOP cache):** the preview reads a media item backwards when a request is at most 1 s of source before the previous one (a reversed clip, reverse JKL, stepping or dragging back). Then a long-GOP original is decoded forward in windows (`cutweave_media::ReadBack`): from the GOP's keyframe to the frame asked for, or only its last 192 MiB of pictures when the GOP is longer (64 frames of 1080p 4:2:0, 16 of 4K). The frames are converted for the compositor once and served from the window until it is used up; a hit takes no lock and allocates nothing (the engine's `preview_alloc` test). The preview reads back only when the step back is at most a quarter of a window, so a jump back still decodes the one frame. Frames the RAM frame cache holds come from there. Two media items keep a window at once (least recently used goes), and a window unused for 90 renders is let go. Read-back frames are bit-identical to an uncached decode (FFmpeg suite: a pixel-coded counter clip, open-GOP H.264 and HEVC 10-bit).
  - **Proxies:** playback frames read backwards come from the asset's ready proxy whatever size they are drawn at, while the preview uses proxies (WP-2F.02's toggle).
  - **Automatic proxy and warning:** when a clip plays a file backwards whose keyframes are further apart than a window holds at its size (from the stored frame index; H.264 and HEVC count as long-GOP until indexed), the engine queues the file's proxy whatever the policy. This happens once per file per session, and never again after the proxy was evicted or failed (`media.generate_proxy` makes it). It warns while the proxy builds: a log line and the subsystem event `media.reverse_slow{media_id, reason, job_id}`, and `media.proxy_status` reports the proxy `wanted` with that reason. The document watcher checks after every edit, and attaching a document checks its clips.
  - **Measured (frame source per frame: decode and conversion, no composite; Windows dev machine shared with other jobs, RTX 3080 Laptop):** reverse playback of the 1080p60 corpus clip (H.264, 2 s GOPs, 480 frames) with its proxy: p50 4.6 ms, p95 5.3 ms (gated at 150 ms). Without a proxy, through the read-back: p50 and p95 0 ms, with a window fill of up to 345 ms every 64 frames (a hitch about once a second at 60 fps). A seek per frame (before WP-2D.01b): p50 48 ms, p95 85 ms. Decoding the next window ahead on a worker would remove the hitch (follow-up with #127).
- **Corpus:** a test-media manifest (VFR phone footage, HEVC 10-bit HDR, ProRes, rotated, odd sample rates, broken files) is fetched in CI to gate decode correctness.

---

## 8. Render pipeline (`cutweave-render`, `cutweave-text`)

```mermaid
flowchart LR
  SNAP[Doc snapshot @rev] --> EVAL["Timeline evaluation at t<br/>(active items, keyframes, transitions, speed maps)"]
  EVAL --> SCENE["Scene graph<br/>layers · transforms · masks · effects · text · compositions"]
  SCENE --> RG["Render graph (DAG of passes)<br/>cull · order · allocate · cache keys"]
  RG --> GPU["wgpu execution<br/>decode upload · effects (WGSL) · blend · text · transitions"]
  GPU --> OUT{Target}
  OUT --> PREV[Preview: downscale → SHM ring]
  OUT --> ENC[Export: → encoder]
  OUT --> IMG[Agent frame: → JPEG/PNG]
```

- **Deterministic per frame (the Remotion idea).** `render(snapshot, sequence, t, quality) → frame` is a pure function. Randomness is seeded from item IDs, and there are no wall-clock dependencies. This enables:
  - Caching rendered frames by `(subgraph hash, t)`.
  - **Parallel chunked export** across `cutweave worker` processes.
  - Reproducible bug reports and golden-frame tests.
- **Animated values** are evaluated at the item-relative time by the pure keyframe evaluator ([docs/spec/keyframes.md](spec/keyframes.md) §6; ADR-0024, Accepted). It works in f64, is exact at keys and never yields NaN or infinity. Hold and linear are bit-exact on every platform; bezier, spring and colour agree within 1e-9 across native and wasm. Property clamps (opacity, crop, gain, pan) apply after interpolation, and conversion to f32 happens only at the GPU boundary.
- **Color:**
  - Composite in **linear light, `Rgba16Float`** working space (scene-linear Rec.709 primaries in v1).
  - Input transforms come from probe tags (matrix, range, transfer, primaries), and output transforms are per export: exports encode the BT.709 curve their files are tagged with (ADR-0032).
  - HDR (PQ/HLG) sources are tone-mapped to SDR in v1. HDR output is v2.
  - LUTs (.cube) are applied in the specified space.
- **Color defaults (decided in WP-1F.02):** untagged SD sources are treated as BT.601; HLG uses the BT.2100 OOTF, then the same BT.2390 EETF as PQ for SDR. Preview output is sRGB with straight alpha. Minified layers sample mipmaps. Crop masks without moving the picture.
- **Blend modes:**
  - The core set ships in P2: normal, multiply, screen, overlay, darken, lighten, add (linear dodge) and soft light.
  - The extended set arrives in P4 as L1 plugins: color dodge/burn, hard/vivid/linear/pin light, difference, exclusion, hue, saturation, color and luminosity.
  - All blending is done in linear light.
- **Compositing (decided in WP-2C.04):**
  - **Layer order:** coded frame → display rotation tag → crop (the upright picture) → flip (about the item's centre, crop included) → scale, rotation about the anchor, position. Values are evaluated in item time and clamped by the keyframe registry, and become `f32` only in the shader uniforms.
  - **Blend formulas:** the W3C separable formula on premultiplied linear colour, `co = cs·(1 − ab) + cb·(1 − as) + as·ab·B(Cb, Cs)`. Coverage × opacity scales the source first. `B` takes straight colours clamped to [0, 1] (normal excepted), and add is `min(Cb + Cs, 1)`. The formulas per mode are on `cutweave_render::BlendMode`. Only normal layers occlude what is below them.
  - **Execution:** normal bilinear layers use fixed-function "over". The other modes, and bicubic layers, composite in the shader from a copy of the canvas under the layer's rectangle and replace those pixels. That costs one extra pass and a rectangle copy per such layer.
  - **Precision:** the decode and mip passes, and the shader composites, round to the nearest half float before storing, because some adapters' conversions truncate (WARP). With that, every mode matches the f64 reference within 1e-3 in linear light.
  - **Filtering:** exact-weight bilinear, trilinear between mips when minifying, is the default for preview, agent frames and export alike, so preview equals export. Bicubic (Catmull-Rom, clamped to no negative light) is a `GraphOptions` filter for an export that asks for it.
- **No hidden state in effects.** Effects cannot keep persistent feedback buffers across frames, because that would break determinism. Temporal effects (echo, trails, motion blur, datamosh-style) declare **`history` taps** (input frames t−1…t−N, N ≤ 8). The render graph provides these from the frame cache, so the output stays a pure function of the inputs.
- **Golden references are stored per GPU adapter class** (software WARP/lavapipe for CI, plus reference machines), with a perceptual tolerance.
- **GPU device (decided in WP-1I.05; revised by [ADR-0051](adr/0051-ready-before-the-gpu-device.md)).** The engine opens the wgpu device on its own thread at start (`CUTWEAVE_GPU` picks the adapter); a one-shot engine (`cutweave exec`, `query`, `render`) opens it only when a `render.frame`, export or frame import first needs it, and skips the codec probe, so its shutdown never waits on a driver (#420). **No engine waits for it**: opening it costs 1.8–2.6 s on every backend and adapter measured (issue #232), and the ready line is reported without it. `render.frame` and exports wait up to 60 s for a device that is still opening; the preview shows black frames until it comes. A device that cannot be opened, or is lost later, falls back to the software adapter, then to the CPU reference renderer, and the engine sends `engine.degraded{subsystem, reason}` from the running engine — it does not exit. One compositor serves `render.frame` and export; a second serves the preview.
- **Effects & transitions** are WGSL effect packages (§15 L1). The built-ins are first-party packages. Effects declare passes, inputs and params, and the render graph fuses compatible passes.
- **Masks:** shape masks (rect, ellipse, polygon, bezier) with feather and invert, plus **matte masks** from AI segmentation (alpha video produced by a job) and chroma key.
- **Text (`cutweave-text`):**
  - Shaping with `cosmic-text`/`swash` (bidi, CJK, emoji, variable fonts).
  - **Layout as built (WP-3A.03):** `cutweave_text::layout::layout(&FontDb, &RichText, &LayoutStyle, LayoutBox, scale)` returns positioned glyphs with their line, word and run, the lines, the words and the bounds. `swash` shapes (complex scripts, ZWJ emoji clusters, arbitrary variable-font axes) and gives the metrics, `unicode-bidi` the UAX #9 levels, `icu_segmenter` the UAX #14 break opportunities (strict, dictionary models, so no floating-point step) and UAX #29 word boundaries; cosmic-text itself is not linked (see the work package's notes). Shaping happens **once in font units**, so the auto-fit search only re-places, and it settles in at most 12 passes on a size that was measured to fit. Every length is quantised to 1/64 px as it leaves the font, so the layout is the same on every platform for the same font bytes. The query `text.layout` hands the editor the glyph, line and word boxes its caret and selection sit on.
  - Glyph rendering via an **MSDF atlas** for crisp, scalable, animatable text, with fill, outline, shadow, glow, gradient and per-glyph transforms.
  - A Vello path for very large or complex glyphs. **[Spike 4]**
  - Text animations are compositions (§12) applied per glyph, word or line.
- **Quality ladder (preview):** full, ½ or ¼ resolution, plus proxy vs original (which of the two a layer reads is §7's resolution rule: the proxy when it holds the pixels the layer is drawn at). The preview adapts automatically to hold frame rate during playback, then refines to full quality when paused. Export is always full quality.
- **GPU robustness:** the engine recovers from device-lost by recreating the device and rebuilding caches. The render thread has a watchdog, and per-effect timing auto-disables an effect that exceeds its budget repeatedly.

---

## 9. Audio engine (`cutweave-audio`)

- **Graph:** clip sources (decoded, resampled with `rubato`, time-stretched with `signalsmith-stretch` for speed changes and pitch preservation) feed per-item FX, then per-track bus (gain, pan, FX, meters), then the master (limiter and loudness meter via `ebur128`), then output (`cpal`).
- The **real-time thread** is lock-free and allocation-free. Decoding and stretching run ahead on worker threads into ring buffers.
- **Master clock:** during playback, the audio device clock is the master, and video presentation follows it (§10).
- **Clip automation (WP-2E.01):** per-clip keyframed volume and pan, and fades (`linear|log|equal_power|s_curve`), are applied on the lane (worker) side of the same code the offline mixdown runs, so preview and export are identical. The envelope is evaluated at control points every 64 frames of the clip and ramped linearly between them, so a hold keyframe or a fade edge never steps and the result does not depend on block sizes. Pan law: a mono source is constant-power (centre −3 dB per channel), a stereo source is balanced (centre unity); confirmed by the product owner on 2026-11-26. Fades are measured after trimming and scaled down together if the clip becomes shorter than both.
- **Features:** fades, keyframed volume, ducking (sidechain driven by the voice track or transcript VAD), loudness normalization to target LUFS (−14 social / −16 podcast / custom), and voiceover recording. Beat markers come from an analysis job.
- Audio FX are a plugin category: built-in DSP in Rust (EQ, compressor, reverb, denoise via provider/local model) in v1, CLAP hosting in v2 and VST3 in v3.

- **Mixer graph (decided in WP-1G.01):** clip sources → stereo downmix → resample to the device rate (`rubato`) → one lane per track (clips summed with their gain on worker threads) → track bus (gain, ramped) → master (gain, soft limiter at 0 dBFS). Each lane streams through an SPSC ring holding ≥ 500 ms; the real-time `render` never allocates, locks or makes syscalls, and replaced plans are freed by a worker. Clips cover `[time_to_samples(start), time_to_samples(end))` rounded to the nearest sample. Edits hand off sample-exactly `edit_latency` (100 ms) after the playhead; a seek re-primes every lane. The offline `mixdown` runs the same lane and bus code, so export equals playback bit for bit. Sources implement `PcmSource`; the FFmpeg `AudioDecoder` adapts to it (WP-1D.03). Real-time allocation tests use a counting allocator behind the `testing` feature (the `assert_no_alloc` crate's licence is not allowed).

- **Output and master clock (decided in WP-1G.02):** cpal 0.18 output (WASAPI and CoreAudio; Linux uses the null output until ALSA is set up in CI) or a null output (`CUTWEAVE_AUDIO=null`). A supervisor thread restarts the stream on stream errors, default-device changes and stalls; the clock never goes backwards (a restart skips forward by at most the device latency). `AudioClock` is anchored per callback and published through a seqlock, monotonic within a generation; a seek starts a new generation. The clock follows the device crystal, so it drifts against the system timer by the device's ppm error (≈ +11 ppm on the reference headset); A/V sync follows the audio clock. Pause plays silence; master and per-bus peak meters update at 30 Hz. Master volume uses `view.set {master_gain}`.

- **Engine wiring (decided in WP-1I.05):** a Gui engine plays through the default output (`CUTWEAVE_AUDIO` overrides it); a headless engine always plays on the null clock. When the device fails, playback continues on the null clock and the engine sends `engine.degraded{subsystem: "audio"}`. The master gain follows `view.set`.

- **Buses, limiter and meters (decided in WP-2E.02):**
  - **Track buses** (`BusGraph`): gain, pan (a balance, the track's `pan`), mute and exclusive solo-in-place: when any audio track is soloed, the unsoloed audio tracks are silent; video is not affected; mute wins over solo, and a muted solo still counts as a solo. Playback feeds the mixer every audio track (the buses apply mute and solo, not `evaluate_audio`), so a mute, solo or gain change ramps in over 10 ms at the next callback without re-rendering a lane. Exports mix the audible tracks with the same buses.
  - **Master:** the sequence's master gain (WP-2E.02b, below), a true-peak look-ahead limiter (default −1 dBTP, 5 ms look-ahead, 100 ms release; the 48-tap 4× interpolator `ebur128` measures true peak with), then the monitoring volume (`view.set{master_gain}`, after the limiter so it never changes how the mix is limited). The limiter's latency (245 frames at 48 kHz) is compensated: the lanes run that far ahead of the output after a pre-roll at every seek, so output sample `n` is still timeline sample `n` and playback still equals the mixdown bit for bit. It replaces the 0 dBFS soft clipper. Exports switch it with `advanced.audio.limiter` (default: as the sequence's master is set, on). A +6 dBFS sine comes out at −1.000 dBTP.
  - **Meters:** every 33 ms while playing, `playback.meters{t, master{peak_db[2], rms_db[2], true_peak_dbtp, lufs_momentary, lufs_short_term, integrated_lufs, gr_db}, buses[{track, peak_db[2], rms_db[2], gr_db}]}`: post-fader bus levels (`gr_db`: the track's ducker reduction); LUFS by `ebur128` in histogram mode on the real-time thread (allocation-free; integrated since the last seek); dB values `null` when silent, RMS on the AES17 scale (a sine reads its peak level).
  - **`audio.get_levels{sequence?, in?, out?, limiter?}`** (read-only engine command, MCP catalog): mixes the range as an export would and returns the master's and every track's peak, true peak, RMS and integrated LUFS, plus the master's loudest momentary and short-term loudness and loudness range.
  - **The mix in the document (decided in WP-2E.02b, #203, [ADR-0034](adr/0034-track-pan-gain-automation-and-master-bus-in-the-project.md)):** `Track.pan` (`-1..=1`, left out of the file while centred), `Track.gain` as an animatable value (a bare number, or keys over **sequence** time) and `Sequence.mix{master_gain_db, limiter{enabled, ceiling_dbtp}}` per sequence (absent: 0 dB, on at −1 dBTP; the commands store `None` for the defaults), all optional and part of the current unreleased schema version, v3 (§17). `BusGraph::of_sequence` reads them for playback, exports, `audio.get_levels` and waveforms alike: a static track gain is the bus gain; a keyframed one is applied by the lane with control points every 64 samples of the sequence (no zipper noise; it is the lane's content, so changing its keys re-renders that lane `edit_latency` ahead); the master gain comes before the limiter and is exported. Every mixer plan carries the master: while playing, its gain ramps and the limiter crossfades on or off over the 10 ms ramp and follows a new ceiling through its attack and release; the first plan and a seek set them at once. The limiter's gain computer runs while it is off and its latency does not depend on `enabled`, so switching it never moves the timeline. `advanced.audio.limiter` (an export) and `limiter` (`audio.get_levels`) switch it for one run; the ceiling and the master gain stay the sequence's. Commands (undoable, MCP catalog): `track.set{gain, pan}` (a static gain, dropping any keys; the pan is a `track.set` field like mute and solo, so a mixer strip changes them in one undo step), `track.set_gain{track, db, at?}` (the fader: sets a static gain, keys a keyframed one at `at`, like `audio.set_volume`), the `keyframe.*` commands with `track` instead of `item` (`prop: audio_gain`, sequence time; a locked track's gain still changes) and `audio.set_master{sequence?, gain?, limiter?{enabled?, ceiling?}}`. `keyframe.set` is a core tool, so its listed schema gained the optional `track`. WP-2E.03 writes the master gain through `cutweave_ops::audio::update_mix`.

---

## 10. Playback & preview delivery (`cutweave-playback`, `cutweave-bridge`)

**[Spike 1]** This is the riskiest path, so it is prototyped first.

1. The engine renders preview frames at **preview-canvas pixel size** (not sequence size) into a GPU texture. It converts on the GPU to NV12 or RGBA8 and reads back asynchronously into a **shared-memory ring buffer**:
   - 4–6 slots.
   - The header holds an atomic write index, plus per-slot `pts`, `w`, `h`, `format`, `rev` and `seq`.
   - The **audio clock** position is written continuously.
2. A tiny **napi-rs addon** (`cutweave-bridge`) maps the ring. It runs in the main window's non-sandboxed preload, or in a utility process that forwards frames over `MessagePort`; Spike 1 decides (§2). It exposes slots as `ArrayBuffer` views, so the copy into JS is zero-copy.
3. The renderer uploads to WebGPU (`queue.writeTexture`, or `VideoFrame` → `importExternalTexture`) and draws in `requestAnimationFrame`, presenting the newest frame whose `pts ≤ audio clock`.
4. **Overlays** (transform handles, crop box, safe areas, text editing caret, guides) are DOM/Canvas layers on top of the preview canvas, all in the same page, so there are no z-order problems.
5. **Scrubbing** uses a latest-wins scheduler: stale requests are cancelled, proxies and the GOP cache are tried first, and a low-res frame is sent before the full-res refine.

**Transport (decided in WP-1H.01).** The transport lives in `cutweave-playback` behind its non-default `transport` cargo feature, so the Electron addon builds playback without the audio, render and command crates.
- **Clocks.** At 1× forward, video follows the audio clock (`clock.read()`, never `OutputState`). In P1 the other JKL rates (±2×, ±4×, all reverse rates) are video-only on the host clock with audio paused, because the mixer has no varispeed yet. 2× and 4× show every 2nd or 4th frame.
- **Frame target.** The render loop renders the frame due when the render will finish: the floor of the predicted playhead, with the lead capped at 100 ms. It drops the frames in between and never pauses or re-seeks audio to wait for video.
- **Pause.** A pause stops on the audio clock's position. When playback ran behind the clock (late or dropped frames), that frame lies ahead of the one on screen: it is rendered first as a playback frame, at the size on screen and from the decoders playback was streaming, then refined as the full-quality still, so the picture catches up with the sound at once rather than after a still decoded from the keyframe (issue #271).
- **Exact latest-wins.** Every control request starts a new epoch, which cancels in-flight renders through their `CancelToken`. A frame commits only while its epoch is current, and the render side never waits; the control side waits out one in-progress commit. Once a request returns, no frame from an older request can be delivered.
- **Scrubbing** goes cache → quarter-resolution frame flagged `LOWRES` → full frame after 100 ms without a newer seek.
- **Wire.** `playback.state` is sent at most 30 times a second; the editor applies the newest of the events that arrived before its next task, and a command's answer at once, so a page that renders more slowly than that never queues them up behind the answer of a pause (issue #271). The `view.play`, `view.play_from_start`, `view.pause`, `view.seek`, `view.set_rate`, `view.step`, `view.set_source` (source preview, below) and `view.set_preview_size` engine commands drive the transport; `view.play_from_start` rewinds to the start of what plays and plays in one step (the editor's Shift+Space, issue #272), so the playhead is never seen at the start while playback is still stopped; `view.set_preview_size` is hidden from MCP. `view.set_preview_quality{use_proxies}` (WP-2F.02, §7 "Proxies") turns the preview's proxies on or off: UI-only and hidden from MCP, since it is a preference of this computer; `playback.state` reports `use_proxies` and `proxy`. The same command carries the person's preview quality (WP-2H.10): `playing` (`auto`, the quality ladder, or `full`, `half`, `quarter` held whatever the frame times) and `paused` (`full`, or `auto` to stay at the playing size). `view.set_loop{on}` (WP-2H.10), UI-only and hidden from MCP like it, makes forward playback start again from 0 at the end. `playback.state` reports `playing_quality`, `paused_quality` and `looping`; the engine keeps the choices for the playback of the next project.
- **Order (ADR-0049, issue #275).** These commands are a family of their own, and the engine applies one client's in the order that client sent them: clients keep sending fire-and-forget, and a seek followed at once by a play always plays from the sought position. Each connection has a queue of its own holding nothing but this family, so a transport command never waits behind a document edit, and two clients are neither ordered against each other nor able to starve one another. The playback subsystem names the family by its engine-command context (`Subsystems::transport_context`), so a transport command added later is in it with nothing else to change. The cost is the intended one: a seek that touches a cold decoder holds that client's next transport command behind it, so a play sent straight after takes as long as the two together.
- **Threads.** Our code on the render thread takes no locks and makes no per-frame heap allocation. Its frames come through the `FrameSource` seam. Counting-allocator tests enforce the rule twice: the transport's test over synthetic frames, and the engine's `preview_alloc` test over the real `FrameSource` (two clips on the software adapter, for playback, replay, a repeated still and scrubbing, of the sequence and of a source, and for switches between them). Heap use is counted per scope (`cutweave_render::alloc_scope`):
  - **Our code:** none per steady-state frame (see the engine wiring below).
  - **wgpu** (the command encoder and passes, queue writes, submission, the map callback and the device poll): bounded at 1,000 heap operations per frame. On WARP a two-layer playback frame makes about 500, and a frame whose textures are cached about 170.
  - **The media layer:** a source picture the preview does not hold yet is decoded, or fetched from the RAM frame cache, on the render thread. That locks and allocates, about 50 heap operations per two-layer playback frame. A still or paused frame needs none. During playback each media's decoder keeps six frames decoded ahead on its own thread (`DecodeOpts::read_ahead`, issue #311), so the decoders of several layers work at once; the render thread takes a frame from there under a short lock. A lock-free hand-off is follow-up work (#127).
  - **Exceptions:** the first frame after an edit re-indexes the sequence, and the first frame of a new source (or after its asset changed) indexes the source. Offline media and render errors allocate their messages, and the CPU fallback renderer allocates.
- **Engine wiring (decided in WP-1I.05).**
  - **One transport per document:** each open document gets its own `PlaybackEngine` fed by the real renderer. A Gui engine publishes into the preview ring; a headless engine uses a null sink.
  - **The ring:** it carries **RGBA8 only** in P1 (NV12 later). It is announced in `rpc.hello`'s `shm` (see [rpc.md](reference/rpc.md)) and by name in the run-file's `shm`.
  - **The playhead:** pause, seek and step keep the view playhead in step, and opening a project seeks to its saved playhead. Every edit refreshes the timing and re-feeds the mixer.
  - **The render path reuses everything across frames:**
    - The active sequence is indexed once per document revision (`TimelineIndex`), into a scene and render graph that are kept between frames (`build_into`, `BuildScratch`).
    - The compositor makes texture views, bind groups and uniform buffers once per pooled texture or pass slot. Its decoded-frame cache evicts textures of the size it needs first, so playback cycles through the same textures.
    - The readback is copied straight from the mapped buffer into the ring slot (`Compositor::execute_with`).
    - The preview keeps the last picture of each media item, so a still or paused frame takes no lock.
  - **The bridge** subtracts its presentation latency only while the clock plays, so a stopped preview shows the playhead's own frame.

**Source preview (decided in WP-1H.04; ADR-0022).** The document's transport plays one target at a time: the active sequence, or one media asset outside any sequence (a source). The editor shows it as the Preview's Source view and in the Inspector (WP-1M.15).
- **Switching.** `view.set_source{media}` makes the asset the target and `view.set_source{}` returns to the sequence; both answer with the playback state. It is a `view` command: not undoable, not journaled, MCP catalog only. Playback stops on the new target's own playhead. The sequence's playhead does not move while a source plays (nor does the view playhead), and each source's playhead is kept for the session. A switch is a transport request like any other, so once it returns no frame of the old target reaches the ring.
- **Time.** `view.play`, `view.play_from_start`, `view.pause`, `view.seek`, `view.step` and `view.set_rate` act on the target in its own time and grid: the asset's frame rate, or 30 fps for audio-only assets.
- **The source** is a transient one-clip timeline (`source_timeline`) in a project of its own: the asset's picture on a video track and its sound on an audio track, from 0 to the probed length. Each frame's `RenderRequest` names its target. `PreviewSource` indexes the source like the sequence, once per switch or change of the asset; it keeps both indexes, so switching back costs nothing. Its canvas is the output size, so the picture is fitted with the asset's aspect. Still images, compound clips and media without a known length are refused (`invalid`).
- **Sound.** The mixer plays the target's sound (`AudioFeed`). The transport retargets it through `AudioControl::set_target`, paused, under its control lock; the next play's seek then primes it.
- **Events.** `playback.state` carries `source: {media, duration, fps} | null` and `t` in the target's time.
- **Ending.** Removing the asset ends the source: the document watcher compares the asset at every edit and the transport returns, stopped, to the sequence's playhead. A project swap (`doc.reset`) attaches a new transport, which plays the sequence. Other edits do not interrupt a source: the sequence's new extent waits for its return.
- **In the editor (WP-1M.15).** One picture hosts the source at a time (`sourceViewStore.host`): the Preview's Source view (the bin's play always starts there) or the Inspector's own picture. The engine has one frame ring and the page one presenter, so while the Inspector hosts the source the Preview stops presenting and keeps the timeline frame it shows, and the Inspector draws `/media/{id}/thumb` frames at the source's playhead. The transport's seek and go-to-end use the source's own time, length and rate and leave the view playhead alone. On the JPEG fallback path the Source view draws the same still frames. The engine letterboxes the source into the preview's size, which the Source view does not change.

The upgrade path, behind a feature flag once proven, is zero-copy GPU texture sharing into Chromium via Electron's shared-texture import. **Fallback** is JPEG frames over `/media/frame`: for remote or non-Electron clients, and locally when WebGPU is unavailable or fails, when no ring is announced, or when `CUTWEAVE_PREVIEW=jpeg` forces it (CI without a GPU). The client polls at ≤ 15 fps and shows a reduced-mode banner (WP-1M.04).

---

## 11. Text, captions & transcripts

- **Transcript-first captions.** Stt (cloud or local) produces a `Transcript` with word timings. The caption track is a *view* over transcript word ranges, chunked by rules: max chars/line, max lines, min/max duration, and break on punctuation or pauses.
- **Caption styles** are packages (L0 data + optional L1.5 composition): fonts, colors, outline, shadow, background box, position, and **active-word highlight / karaoke / pop / bounce** animations. Shipping a large first-party style gallery is a v1 priority, since this is CapCut's moat.
- **Captions follow their source.** Caption items are linked (`linked_group`) to the clip whose audio produced the transcript. Moving, trimming, ripple-deleting or changing the speed of that clip re-times or removes the affected caption words, as in CapCut. Unlinking is an explicit command.
- **Text-based editing:** delete or reorder words in the transcript view, and the engine emits `timeline.ripple_delete_ranges` / `timeline.reorder_ranges`. These commands are owned by P3 (3F) if P2 has not already shipped them. **Silence and filler-word removal** use the same path.
- **Interchange:** SRT/VTT/ASS import and export. Burn-in at export, or a sidecar file.
- **Translation:** a translate capability produces a new transcript (or bilingual captions), keeping timings.

---

## 12. Programmable compositions (`cutweave-compose`) — Remotion-inspired, original implementation

Motion graphics, animated text, lower-thirds, title cards and templates can be authored in **TypeScript/JSX**:

```tsx
import { defineComposition, p, interpolate, spring, Text, Rect, Group } from "@cutweave/compose";

export default defineComposition({
  id: "acme.lower-third",
  props: p.object({ name: p.string(), title: p.string(), accent: p.color().default("#7c5cff") }),
  duration: 4,
  render: ({ frame, fps, props, size }) => {
    const x = spring({ frame, fps, from: -400, to: 80 });
    const o = interpolate(frame, [100, 120], [1, 0], { clamp: true });
    return (
      <Group opacity={o} x={x} y={size.h - 220}>
        <Rect w={520} h={110} radius={18} fill={props.accent} />
        <Text x={24} y={18} font="Inter 700" size={42}>{props.name}</Text>
        <Text x={24} y={66} font="Inter 400" size={26} opacity={0.85}>{props.title}</Text>
      </Group>
    );
  },
});
```

- **Pipeline:**
  - Source is transpiled in-engine with **oxc** (TS/JSX → JS) and run in **QuickJS** (`rquickjs`) in a sandbox: no I/O, no clock, seeded RNG, memory and time limits.
  - `render(frame)` returns a **scene-graph description** that `cutweave-render` draws with wgpu. There is no headless browser and no DOM.
- The props schema (built with `p`, a small zod-like builder) is converted to JSON Schema, which then:
  - Auto-generates the inspector UI.
  - Becomes MCP-visible parameters.
  - Makes props keyframeable.
- Built-in text animations, caption styles and many templates are themselves compositions (dogfooding).
- **Agent synergy:** an agent can write a composition through MCP (`composition.create{source}`), receive compile errors as structured diagnostics, preview it with `render.frame` and place it on the timeline. This is the main path for "make me a custom animated intro" without screenshots.
- **License hygiene:** Remotion is source-available, not OSI. We copy **no code and no API surface verbatim**; we reuse only the general ideas, which are common to Motion Canvas (MIT) and others.

---

## 13. AI gateway (`cutweave-ai`)

**Cloud-first and model-agnostic, Higgsfield-style.** Local models are just another provider.

```mermaid
flowchart LR
  FEAT["AI features (commands)<br/>auto-captions · bg removal · reframe · TTS · dub<br/>AI Studio generate · shorts · copilot"] --> GW
  GW["Gateway<br/>capability router · cost estimate · budgets · cache"] --> JM["Job manager<br/>(sqlite, poll/backoff, cancel, resume)"]
  JM --> AD{{"Provider adapters"}}
  AD --> AGG["Aggregators<br/>fal · Replicate · OpenRouter · Higgsfield"]
  AD --> DIR["Direct<br/>Anthropic · OpenAI-compatible · Google Gemini · ElevenLabs · Runway · Deepgram/AssemblyAI"]
  AD --> LOC["Local provider plugin<br/>whisper.cpp · ONNX Runtime · sherpa-onnx"]
  CAT[("Signed model catalog<br/>manifests (JSON Schema)")] --> GW
  KEYS[("OS keychain")] --> AD
```

- **Capabilities** form a closed enum, versioned with the host API:
  - Language and understanding: `Llm`, `VideoUnderstand`.
  - Speech and voice: `Stt`, `Tts`, `VoiceClone`, `VoiceConvert`, `Dub`, `LipSync`, `Translate`.
  - Image generation: `TextToImage`, `ImageEdit`.
  - Video generation: `TextToVideo`, `ImageToVideo`, `VideoToVideo`.
  - Music and sound: `Music`, `Sfx`.
  - Enhancement: `Upscale`, `Interpolate`, `Matting`, `SegmentTrack`, `AudioEnhance`, `StemSplit`.
  - Library: `StockSearch` (free/stock media APIs; licenses go into provenance).

  Each capability has a **normalized I/O type**. For example, every Stt result becomes a word-timed `Transcript`, and every generation returns `Asset[] + Provenance`.
- **Provider interface:** `submit → JobHandle`, `poll`, `cancel`, `estimate_cost`, plus `stream` for LLM, realtime TTS and STT. Adapters come in two kinds:
  - **Declarative HTTP manifests:** request templates plus a response mapping, authored as plugins with no code. Most aggregator models fit here.
  - **WASM component adapters** (`wit/cutweave-provider`) for complex APIs. **The host performs the HTTP and injects keys**; adapters never see secrets.
- **Model catalog:**
  - Each model manifest holds a params JSON Schema, limits (duration, resolution, aspect), pricing formula, status/deprecation/`replaced_by`, license/watermark flags and UI hints.
  - **CI-built, ed25519-signed, remote-updatable** with rollback protection, merged with live discovery from aggregators (fal/Replicate/OpenRouter schemas) and user-added model slugs.
  - The manifest drives the AI Studio forms, MCP tool params and cost estimates, so new models appear without an app release.
- **Jobs:**
  - Persisted in SQLite, so they survive restarts.
  - Polling with backoff (desktop has no webhooks), cancel, and retry only when the operation is safe.
  - **Results are downloaded immediately** (provider URLs expire) into the project's `generated/` folder and the media bin, with a **provenance sidecar** (model, prompt, seed, params, cost).
  - An input-hash cache avoids paying twice. Per-project and monthly **budget caps** apply, with a confirmation above a threshold.
- **Keys** live in the OS keychain (`keyring`) and never enter plugin memory or any read API.
  - **Entry is write-only:** the settings dialog sends the key once via `ai.set_key{provider, key}`. The engine stores it and returns only a fingerprint (last 4 characters), and the renderer discards it.
  - Adapters reference keys by **handle**. When a provider needs request signing (JWT/HMAC/SigV4), the host signs through `sign(alg, key_handle, payload)`, so raw secrets are never exposed.
- **Spending authority (three tiers, enforced by the engine's policy engine, not by the model):**
  1. **Auto:** the action costs less than the user-configured *per-action* and *per-session agent budget* (default $0, so off until the user sets it). Runs immediately.
  2. **Agent-confirmed:** a dry run returns `cost_estimate` plus `confirm_token`. This only proves the agent saw the price; it **cannot** exceed the remaining agent budget.
  3. **Human-approved:** anything above budget, or any action marked `requires_human` (e.g. publishing, deleting originals), returns `approval_required{approval_id}`. Only the desktop UI (a human) can mint the approval, and the agent polls `approval_status`. Headless mode can only use tiers 1–2 with an explicit `--budget` flag.
- **Dynamic model params vs. static schemas:**
  - `ai.generate` has a **static envelope schema** (`{capability, model, params: object, inputs}`), and the parity tests check that envelope.
  - `params` is validated at runtime against the selected model's catalog JSON Schema. `cutweave_describe_command("ai.generate", {model})` and the `ai_models` tool return the resolved per-model schema to agents.
  - A separate CI test validates every catalog manifest's schema.
- **Headless key storage:** where no OS keychain exists (headless Linux, CI), keys come from environment variables (`CUTWEAVE_KEY_<PROVIDER>`). An `age`-encrypted key file unlocked by passphrase is an opt-in alternative.
- **First-party adapters** are compiled-in Rust and declarative HTTP manifests in P5. Users may load *local* third-party declarative manifests in P5 after a trust prompt; they are data-only, restricted to their declared hosts, with keys injected by the host. Signed distribution through the plugin index comes in P6. **Third-party WASM provider adapters** arrive with the plugin platform (P6) on the same WIT world.
- **C2PA:** content credentials are preserved on import and optionally written on export (`c2pa-rs`).
- **AI features are ordinary commands** (`caption.generate`, `ai.remove_background`, `ai.reframe`, `ai.generate_video`, `ai.dub`, `ai.shorts_from_sequence`…), so they are automatically available to MCP, the CLI and the copilot.
- **In-app Copilot (later phase):** a chat panel backed by any `Llm` provider, using the **same tool catalog as MCP** in-process. It covers natural-language editing (similar to CapCut's EditPilot), with per-actor undo and confirmation for destructive or paid actions.
- **License traps** from research are enforced by catalog metadata and `cargo-deny`. Excluded by default: RMBG-2.0, F5-TTS, XTTS, NLLB, Ultralytics YOLO (AGPL), insightface weights. See [research/04-local-ai.md](research/04-local-ai.md).

---

## 14. MCP server (in `cutweave-api`)

- **Transports:**
  - Streamable HTTP on the engine's localhost server.
  - `cutweave mcp --attach` (stdio proxy into the running GUI, so the user watches the agent edit live; with several engines it takes the focused window's, or the one `--project` names, and switches with `engine_attach`; ADR-0021).
  - `cutweave mcp --headless --project X` (no GUI; CI and servers).
  - Built on the official Rust SDK **`rmcp`** (pinned).
  - **Both spec revisions** are supported: 2025-11-25 (stateful) and 2026-07-28 (stateless).
  - Change notifications use the negotiated revision's mechanism (`resources/subscribe` or `subscriptions/listen`). Spike 5 verifies both.
- **Tool strategy, hybrid** *(ADR-009)*:
  - **~30 core tools** are always listed, with rich annotations (`readOnly`, `destructive`, `idempotent`). Examples: `project_open`, `project_info`, `media_import`, `media_list`, `timeline_get`, `timeline_insert`, `clip_split`, `clip_trim`, `clip_move`, `item_delete`, `item_set_props`, `text_add`, `caption_generate`, `caption_style`, `effect_add`, `transition_add`, `keyframe_set`, `audio_set`, `render_frame`, `render_contact_sheet`, `export_start`, `job_status`, `job_wait`, `edit_undo`, `edit_checkpoint`, `ai_generate`, `ai_models`, `composition_create`.
  - **The P2 core set (as built, WP-2I.01):** the 28 tools of `crates/cutweave-api/mcp_core.toml`, listed in [docs/reference/mcp-core-tools.md](reference/mcp-core-tools.md). That table is the checked-in gate of the list: it names each core tool, its command, a description for an agent with one example call (at most 300 characters together) and the budget. A test fails when the table and the registry's `mcp = "core"` entries differ, when an example is not valid under the command's schema, or when the list leaves the budget. `item_move` is the listed move tool (the `clip_move` above was an example; there is no such command). The visual commands of WP-2I.02 exist and are **catalog commands**, reached through `cutweave_query`: `media.filmstrip` and `audio.waveform` by [ADR-0039](adr/0039-mcp-tool-list-budget-and-parameter-docs.md), and `render.contact_sheet` because listed it costs 297 tokens and 127 are free ([ADR-0044](adr/0044-listing-render-contact-sheet.md), accepted); text, caption, effect, transition, composition and AI tools with their commands in P3 to P5.
  - **4 generic tools** cover the long tail:
    - `cutweave_search_commands(query, limit?, detail?)` and `cutweave_describe_command(name | names[])` return the JSON Schema.
    - `cutweave_execute(steps[], dry_run?, expected_rev?, checkpoint?)` runs a transactional batch with `$ref` between steps. `checkpoint: true` saves one checkpoint before it and returns its id (WP-2I.03). Every mutating core tool takes `expected_rev` as an argument too (the envelope's, not the command's: the handler removes it before the command validates its params). The described list shows it on each of them; the standard, full and minimal lists do not, because 22 copies do not fit the standard budget ([ADR-0041](adr/0041-expected-rev-in-the-listed-tool-schemas.md), accepted), and `cutweave_execute` is the listed way there (WP-2I.04).
    - `cutweave_query(name, args)`.

    Every registered command, including plugin commands, is reachable this way.
  - **Ready for clients that defer tool definitions (WP-2I.07):** some clients (Claude Code's tool search) show a model only the server instructions and tool names at the start and load a definition when the model searches for it. Three things serve them, and change no schema and no list:
    - Five tools carry `_meta` `"anthropic/alwaysLoad": true` (`always_load` in `mcp_core.toml`): `project_info`, `timeline_get`, `cutweave_search_commands`, `cutweave_describe_command` and `cutweave_execute`, what an agent needs before it can search. Clients that do not know the key ignore it.
    - The server `instructions` are a map of the catalog in at most 4,096 characters (where Claude Code cuts them): each command namespace and what it is for (the list from the registry, one line each from `mcp_core.toml`), describe a command before its first use, batch through `cutweave_execute`, how to read a result's revision, undo and checkpoints. They are built once per endpoint and are the same for every connection.
    - `cutweave_search_commands` also matches the `[keywords]` of `mcp_core.toml`: the words a user would say ("cut" for `clip.split`, "faster" for `clip.set_speed`). No command is renamed for search; a test holds 30 phrases to their commands.
  - **Discovery and reads that stay small (WP-2I.08; [ADR-0040](adr/0040-mcp-at-scale.md), question 5):** four optional parameters, each with the earlier behaviour as its default, so a call without them returns the bytes it returned before (snapshots taken before the change hold this).
    - `cutweave_search_commands` takes `detail`: `summary` (default) is name, summary, kind and how to call it; `names` returns the names only; `schema` adds each hit's `input_schema`, for at most 5 hits (`total` still counts every match).
    - `cutweave_describe_command` takes `names` (1 to 8) instead of `name` and returns `{commands: [...]}`, each entry exactly what `name` returns; one unknown name fails the call.
    - `timeline.get` and `media.list` take `detail: "concise" | "full"` on the query itself, so RPC, the CLI and MCP have it alike. Concise leaves out what a caller can ask for again. `timeline.get`: a track's `muted`, `hidden`, `locked`, `solo`, `magnetic`, `height` and `gain` at their defaults (`false`, `null`, `0`); an item's `media`, `linked_group` and `color_label` always, `kind` when it is `clip` and `enabled` when it is `true`. `media.list`: an asset's `path`, `has_video` and `has_audio` always; `folder`, `duration`, `tags` and `rating` when `null` or empty. Ids, names, start, duration, counts, the sequence's own fields, the paging fields and the result's revision stay. The output schemas describe both forms ([ADR-0028](adr/0028-mcp-result-schemas.md)): a field concise may leave out is not required. On P-400 a concise depth-2 read is under half the bytes of the full one (a test holds it).
  - **Tool profiles are chosen per endpoint** (`/mcp`, `/mcp/minimal`, `/mcp/full`, `/mcp/described`) or by the `--profile` flag, **never per connection**, because the stateless spec requires list results that don't vary by connection.
  - **Tool-list budget** (single source, CI-enforced): minimal ≤ 12 tools / ≤ 3k tokens; standard ≤ 36 tools / ≤ 8,600 tokens; full = standard plus the search-based long tail, with no extra listed tools; described ≤ 36 tools / ≤ 17,000 tokens. [ADR-0053](adr/0053-listing-six-more-mcp-tools.md) (accepted 2026-12-01) raised the standard figure from 8,000 and the described one from 16,000 to list `render_contact_sheet`; the 36-tool cap is unchanged, and `project_new`, measured at 665 tokens, stays a catalog command reached with `cutweave_execute project.new`, which the server instructions name. The single source is the `[profiles]` table of `crates/cutweave-api/mcp_core.toml` (WP-2I.05): the endpoints, `cutweave mcp --profile`, the tests and the generated reference read the figures from it, and a list that leaves its budget fails the tests. From Phase 3 a feature area adds at most two core tools, shaped by intent; its other commands stay in the catalog ([ADR-0040](adr/0040-mcp-at-scale.md), accepted).
  - **Two kinds of client ([ADR-0040](adr/0040-mcp-at-scale.md); WP-2I.07):** a client that loads every tool definition at the start pays for the whole list in every session, and the standard budget is for it. A client that defers definitions (Claude Code, Copilot CLI) pays only for what the model loads, so `/mcp/described` serves it the standard profile's tools, in the same order and with the same names, descriptions, annotations and hints, with **every parameter description** in the input schemas. What still goes there is the command's long doc at the schema root, titles and UI hints; a subschema several parameters repeat (the time input, an id) is defined once with its description. Its budget (`[profiles] described` in `mcp_core.toml`) is enforced like the standard one, and a test holds the two lists to the same names, order and accepted values. The server does not detect the client and no list differs per connection: which endpoint a client uses is its setup's choice.
  - **The tool list changes only when the commands do (WP-2I.05; [ADR-0040](adr/0040-mcp-at-scale.md)):** `notifications/tools/list_changed` is sent when a plugin is loaded or unloaded, never to give a session another toolset. A 2025-11-25 session gets it once it is initialized (the server declares `tools.listChanged`); a 2026-07-28 client asks for `toolsListChanged` in `subscriptions/listen`. A client that re-reads the list gets the list of its endpoint again, the same for every connection and in the same order. Plugin loading arrives in Phase 6; until then the emitter (`Notifier::tools_changed` in `cutweave-api`) has no caller in the engine.
  - **View tools:** `view_get` / `view_set` (playhead, selection, in/out, zoom) are in the catalog, so agents can show the user what they mean. They are non-undoable. Since WP-2I.01 both are listed tools of the standard profile; the other `view.*` commands are reached through `cutweave_execute`.
- **Resources:**
  - `cutweave://project`, `cutweave://sequence/{id}/timeline` (paginated, summarized first), `cutweave://transcript/{id}`, `cutweave://catalog/models`.
  - Subscriptions provide change notifications.
- **`render.frame` / `render.contact_sheet` (decided in WP-1F.03):**
  - They live in `cutweave-render`, and the engine binds the GPU backend per query via `query::enter(backend)`.
  - Results are `{mime, data(base64), metadata}`.
  - We use our own baseline JPEG encoder, because common crates carry IJG terms our license policy rejects.
  - Contact-sheet labels use a built-in 5×7 bitmap font until the MSDF text engine lands in P3.
  - Warm 1080p → 768 px JPEG takes about 8 ms on GPU.
- **Seeing without screenshots:**
  - `render_frame` and `render_contact_sheet` (listed tools; the sheet since ADR-0053) and, through `cutweave_query`, `media.filmstrip` and `audio.waveform` (WP-2I.02) return **image content** plus structured metadata: a frame or a grid of frames as JPEG (default ≤ 768 px, `max_size`, at most 2048 px for a sheet or a strip) with the time and the items visible; a filmstrip of a media file as JPEG with the time of each tile; a waveform as PNG (default 768 × 192 px, at most 2048 × 1024) with `audio_levels`: the loudest peak, the peaks of up to 64 slices, the silent stretches (at least 0.3 s at or below −60 dBFS) and, on request, the loudness and its short-term course.
  - Large outputs come back as resource links: a frame above 1568 px as `cutweave://frame/...`; a filmstrip, a media file's waveform or a contact sheet above 1568 px as a link to its `/media/...` route (ETag: content hash and a hash of the parameters; for a sheet, `/media/sheet` with the times of its cells and a hash of the JPEG), over HTTP. A part of a clip and the waveform of a clip or a mix have no route and are returned inline, under the 1 MB result cap.
  - Text in the metadata that a person typed or that comes from a file (the names of the items in a contact sheet's cells) is labelled `untrusted`.
- **Long work:** export, AI and analysis run as jobs. The MCP tasks extension is used when the client supports it; otherwise `job_id` plus `job_status` polling and progress notifications.
- **Safety:**
  - A filesystem allowlist applies (project folder plus user-approved roots).
  - Destructive, irreversible or **paid** actions follow the three-tier authority model (§13). Dry-run `confirm_token`s never authorize spending beyond the user-set agent budget, and human-only approvals are minted only by the UI.
  - Transcript and metadata text returned to agents is marked as untrusted content (prompt-injection hygiene).
- **Parity guarantee:** a CI test enumerates the command registry and asserts that every non-`view` command is reachable via MCP, with a listed input schema that accepts exactly the same values as the RPC one. (Decided in WP-1J.01: listed schemas drop documentation such as titles and nullable wrappers to fit the tool-list budget; since WP-2I.01 they drop every parameter description too, because the P2 core set does not fit the standard budget with them, and the listed description carries one example instead ([ADR-0039](adr/0039-mcp-tool-list-budget-and-parameter-docs.md), accepted: the schemas stay validation-only; the budget it fixed at 8k is now 8,600, ADR-0053); `cutweave_describe_command` returns the full input schema and the output schema of the MCP result: untrusted strings as their wrapper, no `render_frame` picture; ADR-0028, Proposed.)
- **Hardening learned in Spike S5** *(feeds ADR-009)*:
  - `outputSchema` is about 45% of `tools/list`, so it's listed only on `/mcp/full` (in P1 not even there; `/mcp/full` equals the standard profile). Other profiles return structured content without advertising its schema.
  - **A result is sent twice, so judge result sizes at double the JSON.** `success()` puts the structured JSON in a text content block *and* in `structuredContent`, so a reply costs about **2× `ceil(bytes / 4)`**, not once. The tool-list budgets above are paid once per session; a result is paid on every call, which is why a cheap listing addition can be worth many times its tokens (ADR-0056) and why returning properties unconditionally on a common read is expensive even when the schema addition looks small.
  - Origin/Host validation must be enabled explicitly in rmcp; it is off by default.
  - 2026-07-28 over HTTP requires the `MCP-Protocol-Version` header.
  - **UI-only scopes are enforced in the engine's command dispatcher**, not in the MCP layer, so `cutweave_execute` batches can't bypass them.
  - **Secrets never reach the journal or the dedup cache:** command params marked `#[secret]` (e.g. `ai.set_key.key`) are redacted before journaling and replaced by a keychain handle.
  - rmcp acknowledges `subscriptions/listen` before the handler runs; the engine replays changes since the subscriber's last revision to close that gap.
- **Stateless-spec compatibility:**
  - The MCP spec (2026-07-28) is stateless: no handshake and no session ID. Cutweave keeps all state in the engine instead: **one MCP endpoint = one engine = one open project**, plus an optional `project` argument on headless multi-project servers.
  - Nothing depends on sampling (deprecated) or on elicitation/MCP Apps (patchy support). Each has a tool-result fallback, such as a dry-run `confirm_token` instead of elicitation.

---

## 14b. Agent harness & Cutweave Agent Kit

Cutweave is also a **harness for video-creation agents**. MCP gives agents hands and eyes. The **Agent Kit** is what makes them *good* at video: shipped, versioned and tested like code. Research: [research/08-agent-harness.md](research/08-agent-harness.md).

| Component | What ships | Where |
|---|---|---|
| **Skills pack** | ~14 spec-valid Agent Skills (`SKILL.md` + references/scripts): `cutweave-basics`, `transcript-editing`, `shorts-from-longform`, `captions-and-styling`, `b-roll-insertion`, `script-to-storyboard`, `generate-shots`, `dubbing-and-translation`, `audio-polish`, `color-and-look-matching`, `reframe-and-aspect`, `brand-kit-apply`, `review-and-critique`, `export-and-delivery`; plus `cutweave-cli` (driving the editor from a shell, WP-2I.10, already built) | `agent-kit/skills/` |
| **MCP prompts** | Slash-style workflows: `make-short`, `caption-pass`, `rough-cut`, `tighten`, `add-broll`, `script-to-video`, `dub`, `audio-polish`, `color-match`, `review-cut`, `brand-apply`, `export-for`, `explain-project` | Served by the MCP server |
| **Preset & prompt packs** | L0 data packs with a **model-agnostic intent layer** (shot, subject, camera move, style, mood) plus **per-model adapters** that render it into each model's prompt syntax and params (Higgsfield-style presets). Also a camera-motion vocabulary, platform specs, caption styles and storyboard templates | `agent-kit/packs/` (also installable as plugins) |
| **Client installers** | `cutweave agent-kit install --client claude|codex|gemini|cursor|vscode` writes the MCP config and installs the skills. A Claude Code plugin bundles both. Skills are also exposed as MCP resources for clients without skill support | `cutweave-cli` |
| **Eval harness** | ~15 task suites with **state-based assertions first** (query the doc) and a **pinned vision-rubric judge** second. Examples: remove silences/fillers, styled captions, 3 shorts from long-form, 9:16 reframe, B-roll on keywords, duck + LUFS, dub to Spanish, brand kit, multi-platform export. Plus **safety tasks**: transcript prompt-injection, over-budget generation, ambiguous destructive request | `agent-kit/evals/`, nightly CI |

**Built-in Copilot (in-app harness):**

- **Loop:** an agent loop in Rust over the gateway's `Llm` capability (Claude, OpenAI-compatible, Gemini or a local model), with per-model capability flags (vision, tool parallelism, context size). It uses the **same tool registry as MCP**, so there is no second API.
- **Prompt layout (cache-friendly):** the system prompt is a stable prefix: rules, then safety/budget policy, then the skill index. After it come brand kit and memory, and volatile project state goes last. Skills load on demand.
- **Memory:** user preferences, **brand kit** as typed data (fonts, colors, logo, caption style, intro/outro, tone), a per-project `notes.md`, and session compaction.
- **Policy engine outside the model:** classifies each action as read, reversible, destructive, **paid** or external. Paid, destructive and external actions require UI-issued confirmation tokens and respect budget caps. Transcripts and metadata are wrapped as untrusted data.
- **Every agent turn runs in a transaction with a checkpoint.** Edits can be shown as a **pending proposal** before they are applied.
  - **Proposal mode needs no branching:** the agent turn runs inside an *ephemeral transaction* (soft-locking the items it touches, §5.2). The UI renders the diff (timeline ghosts, before/after frames).
  - **Accept** commits it as one undo step tagged `agent:<id>`; **reject** rolls back. The UI streams plan steps, a cost ticker and thumbnails, and offers cancel and one-click "undo agent turn".
- **Verify loop:**
  - State assertions come first, then contact-sheet vision only when state can't answer, with at most 2 self-revision rounds.
  - Video-native questions route to a `VideoUnderstand` provider (e.g. Gemini) through `media.describe`.

---

## 15. Plugin system (`cutweave-plugins`, `wit/`, `packages/plugin-sdk`)

| Layer | What | Mechanism | Sandbox | v1? |
|---|---|---|---|---|
| **L0 Data packs** | LUTs, fonts, stickers, SFX/music, caption styles, text presets, templates, macros (JSON command lists), export presets | Files + manifest | Data only (validated) | ✅ |
| **L1 GPU effects** | Effects, transitions, blend modes, generators | WGSL + `effect.toml` (params, passes, inputs) | naga validation, GPU time budget, auto-disable | ✅ |
| **L1.5 Compositions** | Text animations, motion graphics, code templates | TS/JSX → QuickJS (§12) | No I/O, deterministic, CPU/mem limits | ✅ (v1.5 for 3rd party) |
| **L2 WASM components** | AI provider adapters, importers/exporters (containers, subtitles, EDL), publishers (YouTube/TikTok upload), command handlers, audio FX | wasmtime + WIT (WASI 0.2/0.3) | Capability permissions: net allowlist, scoped FS, no keys | ✅ (providers/importers), others v1.5 |
| **L3 UI extensions** | Panels, inspectors, dialogs | Each plugin panel in its **own OS-sandboxed `WebContentsView`** (separate renderer process), laid out by the editor, plus contribution points and a postMessage-style SDK. *Not* iframes in the editor window: that window runs unsandboxed for the native preview bridge (ADR-001) until GPU shared textures land | OS sandbox, CSP, no Node, RPC through host with permissions | v1.5 (auto-inspectors v1) |
| **L4 Native out-of-process** | CLAP/VST3 audio, OFX, codecs | Separate process + IPC | Process isolation | v2+ |

- **Manifest** (`cutweave-plugin.toml`): id, version, `host_api` (semver range of WIT packages), contributes (effects, commands, panels, capabilities, packs), permissions and signing info.
- **Manifest v0 (decided in WP-3B.01):** `schema = 1` with id, name, version, licence, `host_api` (this build provides host API `0.1.0`) and `[[contributes.*]]` for effects, compositions, caption styles, text presets, packs, clip animations and filters, each naming its own file; specified in [plugin-manifest.md](reference/plugin-manifest.md). `cutweave-plugins` discovers the bundled and the user's plugin folders, validates every file with file:line diagnostics, resolves `PluginRef`s (`cutweave.fx.gaussian-blur@1`) to contributions or placeholders, and reads the project's pins (`Project::plugins`, optional in schema v3). `plugin.list` and `plugin.describe` are catalog queries; events `plugin.changed` and `plugin.missing`. Phase 6 extends this crate with the WASM host, permissions and distribution.
- **Contributions auto-surface everywhere.** A plugin command is registered in the same registry, so it appears in the UI command palette, menus (if declared), CLI and MCP with no extra work.
- **Distribution:**
  - A git-based index (like Zed/Homebrew) with signed releases, in-app browse/install/update, and pinned versions recorded in the project.
  - Projects referencing missing plugins open with placeholders and offer install.
- **Licensing *(ADR-011, decided)*:**
  - The host is GPL-3.0.
  - `wit/`, `packages/plugin-sdk` and `packages/compose-runtime` are **MIT/Apache-2.0**.
  - A **written plugin exception** permits plugins of any license that use only the published interfaces.
  - Contributions require a **DCO** sign-off.

---

## 16. UI architecture (`packages/editor`, `packages/timeline`, `apps/desktop`)

- **Stack:** React 19 + TypeScript + Vite; Zustand stores; Radix primitives + Tailwind v4 driven by **Cutweave design tokens** (dark-first); `dockview` for dockable panels; `cmdk` command palette; i18n from day one.
- **Design system** ([07-design-system.md](07-design-system.md)):
  - `design/tokens.json` is the single source. `cargo xtask tokens` generates CSS variables per `data-theme`, the Tailwind `@theme`, TS constants and a `cutweave-tokens` Rust crate (engine overlays, default caption style).
  - `packages/ui` implements the components specified in the design-system artifact.
  - No literal colors or sizes in UI code (lint-enforced). Plugin iframes receive the same tokens.
- **State sync:**
  - `docStore` is a normalized read-only projection of the engine doc, updated by `doc.patched` events.
  - `viewStore` holds selection, zoom, panel layout and tool modes.
  - `playbackStore` holds the playhead, play state and preview quality.
  - The UI never mutates `docStore` directly; it sends commands. Gestures use ephemeral transactions (§5.2), so the preview stays live while dragging.
  - **A patch never changes the mirror in place.** `applyPatch` (`packages/protocol/src/patch.ts`) returns a new document that shares every subtree the patch did not touch, and gives a new object for every one it did. Work derived from a part of the document is therefore kept against that part's identity — `packages/editor/src/state/docIndex.ts` keys per-track caches on the `Track` object, which is what makes a drag update on a 5,000-clip project cost the one track that changed (issues #230, #231, #264). Applying patches by changing the mirror in place would make those caches stale without any test failing, so it is an invariant, not an implementation detail.
  - **Shared math via wasm.** The wasm-safe crates (`model` time conversions, keyframe/easing evaluation, snapping; `render`'s layer placement, §4.4) are compiled to a small wasm module that ships inside `packages/protocol`. The timeline draws keyframe curves and snaps locally with exactly the engine's math, with no per-frame RPC, and the preview overlay places its handles with `geometry::Placement` itself (issue #180) instead of a TypeScript port of it, which could drift from the rendered frame without any test failing.
- **Timeline (`packages/timeline`):**
  - A **virtualized Canvas2D renderer**: only visible items are drawn.
  - Thumbnails, filmstrips and waveforms come from the HTTP media endpoints as cached bitmaps.
  - An explicit **interaction state machine** handles select, move, trim, ripple, roll, slip, slide, razor, keyframe drag, marquee and snapping.
  - Hit-testing uses a spatial index.
  - Upgrade to WebGL (PixiJS) only if benchmarks demand it.
- **Layout (CapCut-familiar):**
  - Left: an asset browser with tabs (Media, Audio, Text, Stickers, Effects, Transitions, Filters, Templates, Captions, AI Studio).
  - Center: preview with an aspect switcher.
  - Right: a context inspector (schema-driven).
  - Bottom: the timeline.
  - The layout is fully dockable; saved workspaces are "Short-form" and "Long-form". Panels can be closed and reopened from View > Panels (WP-2H.01); optional panels include the History panel (WP-2H.11).
  - A panel can move into an OS window of its own and back (dockview popout groups in the editor's renderer, ADR-0031, WP-2H.14). Its window, bounds and panels are part of the workspace's saved layout, and `shell/windows.ts` registers every window so per-window behaviour (theme, keys, menus) reaches it.
  - The preview shows the timeline or, as its Source view, one media asset (§10, WP-1M.15); the bin's cards hover-scrub and the Inspector previews a selected asset (WP-1M.14).
- **Schema-driven inspector:** one renderer turns any JSON Schema with UI hints (slider, color, angle, font, curve, enum, asset-ref, keyframeable) into controls. It is used by core props, effects, compositions, AI model forms and plugins alike.
- **Keyboard-first:** every command can be bound, and the defaults match common NLEs (J/K/L, I/O, B, A, Q/W ripple trims) plus CapCut's shortcuts. Shortcut presets can be switched.
- **Accessibility:** Radix primitives, focus management, screen-reader labels on all controls, reduced-motion respect, and high-contrast tokens.

---
- **Settings (planned in WP-1M.11).** Settings have three homes. *App preferences* are the person's choices for every project (theme, startup, saving, editing defaults, shortcuts, agents' folders, AI routing); *this computer's settings* belong to the installation (cache folder and limits, hardware, audio devices). Both live in `preferences.json` in the app's user-data folder, owned by Electron main, which validates every write against one versioned schema shared with the editor and broadcasts changes; export and import carry app preferences only. *Project settings* live in the document (`project.settings`) and change only through undoable commands, so agents read and change them like any edit. Defaults for new projects are preferences that `project.new` copies into the document; after that the project's value rules. A preference that changes engine behaviour is applied by the app to its own engine, at spawn as a flag or after each handshake through an engine command in a UI-only scope (ADR-0016); headless engines take flags, environment variables and project settings instead. Agents read the effective values (`project.info`, `media.cache_status`) but never change preferences. No secret is stored in preferences: keys go to the OS keychain through write-only `ai.set_key` (§13). The catalog of every setting is [settings.md](reference/settings.md).

## 17. Persistence & project format

Project settings live in the document; app preferences and this computer's settings live outside it (§16, "Settings").

```
MyVideo/                    ← project folder (user-chosen location)
├─ MyVideo.cutweave            ← project document (JSON, schema_version) — the file users open
├─ generated/               ← media created by Cutweave (AI outputs, TTS, recordings, renders-in-place)
├─ compositions/            ← code templates owned by this project (also embedded in doc)
└─ .cutweave/
   ├─ journal/              ← append-only command log since last save (crash recovery)
   ├─ backups/              ← rotating snapshots (last N autosaves)
   ├─ exports.sqlite        ← the export queue with each job's document snapshot (ADR-0030, Proposed)
   └─ lock                  ← single-writer lock (pid, host)
```

- **Atomic saves:** write a temp file, fsync, rename. Autosave runs on idle and every 30 s when the document is dirty. The journal is replayed on crash recovery, and the recovery UI offers *restore / discard*.
- **Session lifecycle (decided in WP-1I.04):** `NoProject` (an untitled in-memory document) → `Open` → `Closing`. `project.open`, `project.save`, `project.save_as`, `project.close{save?}`, `project.recover` and `project.discard_recovery` are engine commands, neither undoable nor journaled. Opening, closing, save-as from untitled and the recovery decision swap the doc actor, cancel jobs (exports are suspended or move along instead, §7 "Export queue") and send `doc.reset`. `project.close` saves by default when autosave is on; `Engine::shutdown` never saves. Opening or closing never drops unsaved work unasked (ADR-0029): when the close would leave changes unsaved (an untitled document with changes, or autosave off), `project.open` and `project.close` fail with `Conflict{reason: unsaved_changes}` unless the caller passes `discard_unsaved: true` or `save: false`; `project.opening` starts every open and `project.opened` or `project.open_failed` ends it, and the app blocks edits while it shows the open.
- **Autosave settings (decided in WP-1M.10):**
  - **Precedence:** the app's preference for its own engine, otherwise the project's `settings.autosave`, otherwise the defaults (on, 30 s, 10 backups). The editor keeps the preference app-wide (like the theme: File > Settings… > Saving) and sends it after every handshake and whenever it changes with `project.set_autosave{enabled, interval_s, keep_backups}`. The engine keeps it for every project it opens until it stops, so a project's own setting only applies to engines nobody sent it to (headless, agents, the CLI).
  - **The command** is a session engine command: not undoable, not journaled, never marks the project dirty, and not written to the project. It takes effect at once, also for a project that is already dirty. The 2 s idle save stays.
- **Journal (decided in WP-1C.02):**
  - Segments are `.cutweave/journal/<base-rev>.jnl`. Each record is length + JSON + CRC-32. The header names the saved document it continues (rev and SHA-256), then the requests carried over the save, then one record per committed transaction: redacted steps, patch, and the deterministic ID-generator state.
  - Every record reaches the OS before the ack, so a killed engine loses no acknowledged op. A background thread fsyncs within 50 ms, which bounds the power-loss window to about 50 ms.
  - Recovery drops a torn last record, restores undo history and the 10-minute dedup window, and resumes ID generation. `#[secret]` params are redacted again at the sink.
  - **The recovery offer is a dry run of the restore (ADR-0057 amendment, #396):** on open, the engine replays the journal onto the opened document without the invariant checks and offers what that replay produced, so `records`, `last_rev` and `last_ts` are what a restore brings back and `records_lost` says before Restore that some records will not apply. The dialog warns on `records_lost`, not on `chain_incomplete`. Unsaved work whose first record cannot be read (the segment's header, or its first transaction) is offered too, with nothing to restore and `records_lost` set, so a journal the engine cannot read is never set aside in silence (ADR-0057 #398 addendum, Proposed).
  - **Checkpoints (format 2, WP-2I.03):** a `checkpoint` record follows the transaction it captured: the checkpoint made (metadata only), the ids removed, the highest id issued and the request (for dedup). Recovery rebuilds a checkpoint as the replayed document at its revision. A save carries the checkpoints made before it into the new segment as patches from the saved document, so they survive saves and reopening. Records of unknown types are skipped.
  - `project.recover` / `project.discard_recovery` are `ProjectStore` methods; the engine root (WP-1I.04) registers them as commands.
- **Voiceover takes a crash left behind ([ADR-0060](adr/0060-offer-the-voiceover-takes-a-crash-left-behind.md); issue #380):** a take is written to `generated/recordings/<media id>.wav` while it records and registered only by `audio.record_stop`. Once an open project is editable (at once, or after the recovery decision when one waits; never read-only), the engine looks for the takes there that no media asset refers to (by id, or by file name), repairs their headers (`wav::repair`; a file it cannot read is left as it was) and lists them in `ProjectStatus.orphaned_takes` (`path`, `path_rel`, `duration?`, `size`), filtered against the live document. The editor offers them (Import is `media.import`; Not now asks again on the next open); agents import them the same way. A take is never deleted.
- **One v2 (decided with WP-2A.02, 2026-11-25).** The timeline epic (WP-2A.02, ADR-0023) and the media folders (WP-2F.07, ADR-0020) both change the project format, and nothing is released between them, so they **share one `v1 → v2` migration**: `crates/cutweave-model/src/migrate/v1_to_v2.rs` runs an ordered list of steps (`STEPS`, each a function over the raw JSON). WP-2A.02 contributes four steps: the timeline fields (`Sequence.markers`, `Sequence.in_out`, `Track.height`, `Item.attached_to`, `Item.markers`), flooring clip durations to whole frames, dissolving misaligned or single-member linked groups, and keeping one magnetic track. WP-2F.07 **appends** its step (`Project.folders`, `MediaAsset.folder`, `MediaAsset.name`) to `STEPS`, extends the v2 golden fixtures (`tests/fixtures/v2/`, blessed with `CUTWEAVE_BLESS_FIXTURES=1`) and the frozen v1 fixtures that must migrate to them, and does not bump `CURRENT_SCHEMA_VERSION` again. Since then ADR-0035 made v3 (image sequences, `migrate/v2_to_v3.rs`), also unreleased: WP-2E.02b's track pan, keyframed track gain and `Sequence.mix` (ADR-0034) are part of v3 without another bump, being optional fields, and a static gain keeps its bare-number form, so they add no step. The same holds for WP-3A.01's text items, WP-3D.01's optional `transcripts` (ADR-0061) and WP-3A.02's optional `assets.fonts` (R37: project font files keyed by content hash, left out of the file while empty). A format change after a release, or by a WP that merges once v2 has shipped, is a v3 with its own file. The v1 fixtures never change; `tests/fixtures/v1/legacy-needs-fixes.cutweave` pins what the repair steps do (insta snapshot).
- Media is referenced by absolute path, relative path and content hash. Relinking searches the moved folder and matches by hash. **Collect & archive** copies all media into the folder for portability.
- The global caches (proxies, thumbnails, waveforms, frame index) live outside the project and can be rebuilt.
- **Interchange:** OTIO JSON import/export (own implementation), SRT/VTT/ASS, FCPXML/EDL (v2), CapCut draft import (stretch goal; best-effort).

---

## 18. Security & privacy

- **No account and no telemetry by default.** Crash reports are opt-in and scrubbed. Update checks can be disabled.
- **Secrets:** API keys live in the OS keychain only. The engine performs all provider HTTP; the renderer, plugins and MCP clients never receive keys.
- **Local API:** localhost-only, token-authenticated, Host/Origin checked, with filesystem allowlists. Tokens never appear in URLs; `<img>` loads media through short-lived signed URLs scoped to one resource (§6).
- **Plugins:** signed index, explicit permission prompts (network domains, file scopes, paid AI use), and process or sandbox isolation per layer.
- **Electron hardening:**
  - `contextIsolation` everywhere, no `nodeIntegration`, strict CSP (connect only to the engine origin; the editor and its popouts also allow `'wasm-unsafe-eval'` for the bundled math module, ADR-0033), validated IPC.
  - Every window is sandboxed except the main editor window's preload, which hosts the native frame-bridge addon (§2), and the detached-panel popouts it opens, which share its process with no preload (ADR-0031).
  - Every permission request is denied except pointer lock on the app's own origin, which the Inspector's number scrubbers need so a value drag keeps going once the cursor reaches the screen edge. Camera, microphone, geolocation, notifications and the rest are refused outright, as is pointer lock from any other origin — the dev server included, once the build is packaged.
- **Prompt-injection hygiene for agents:** media metadata, transcripts and plugin-provided text are labelled untrusted in MCP results. Paid or destructive actions need confirmation.
- **Supply chain:** `cargo-deny` (licenses, advisories), `pnpm audit`, lockfiles, reproducible CI builds, SBOM per release, signed artifacts.

---

## 19. Performance budgets (CI-benchmarked on reference machines)

| Metric | Budget |
|---|---|
| App start to an editable empty project | < 2.5 s |
| Engine spawn to ready line (Gui, full engine) | The process load, the project, the caches, the audio output's first callback and the preview ring; the GPU device is **not** on this path (ADR-0051, issue #232) and other slow work goes on after ready ([launch protocol](reference/launch-protocol.md), issue #143). `app_start_engine_device_ms` records separately when a device becomes available (1.8–2.6 s, measured). The supervisor judges a start by liveness (`starting` lines), not by this number |
| Open a 1-hour, 400-item project | < 2 s to interactive |
| Command round-trip (UI → engine → patch → UI) | p95 < 16 ms |
| Scrub latency (proxy or intra codec) | p95 < 80 ms |
| Scrub latency (4K long-GOP, no proxy) | p95 < 150 ms with hardware decode for keyframe intervals up to ~1.4 s H.264 / ~4 s HEVC (ADR-0003, WP-0E.02). Longer GOPs, and machines without a pixel-exact hardware decoder, scrub through proxies; the CPU-only number is measured, not gated |
| Reverse playback (1080p long-GOP H.264) | p95 < 150 ms per frame with its proxy (WP-2D.01b, measured 5 ms). Without one the read-back serves it at p95 0 ms with a window fill of about 350 ms every 64 frames; measured, not gated (§7) |
| Playback 1080p60: 3 video layers + 2 effects + animated captions on an iGPU (M1 / Intel Xe) | 0 dropped frames over 60 s |
| Timeline pan/zoom with 5,000 items | ≥ 55 fps |
| A/V sync offset | < 40 ms, drift < 1 frame / 30 min |
| Export 1080p H.264 (simple timeline, HW encode) | ≥ 2× realtime. Measured (WP-1E.03b, debug engine, loaded machine): 20 s of 1080p30 in 6.6 s with NVENC (3.0×) and 7.0 s with AMF (2.9×); the encoders alone reach 6× (NVENC) and 5.7–7.6× (AMF) realtime (WP-1E.02). The blocking GPU readback limits the pipeline at about 75–90 fps |
| Idle memory with a 1-hour 1080p project | < 1.5 GB |

---

## 20. Testing strategy

- **Rust:**
  - Unit tests.
  - **Property tests** (`proptest`) on every command: undo/redo identity, serialize round-trip, invariants (no overlaps on non-overlay tracks, magnetic-track gaplessness).
  - `insta` snapshots for schemas, the MCP catalog and generated TS.
  - Fuzzing (`cargo-fuzz`) for project load, importers and subtitle parsers.
  - `criterion` benchmarks.
  - **Registry-driven property harness (WP-1B.07):** `cutweave_ops::testing` generates valid and invalid params for every registered non-view entry and checks undo/redo identity, failure atomicity, round-trips, invariants and event replay. A new command without a strategy in `testing/strategies.rs` fails the suite.
- **Golden frames:** test projects are rendered headless through `cutweave render` (software adapters in CI: WARP on Windows, lavapipe on Linux) and compared to **per-adapter** reference frames.
  - **Tolerances (single source):**
    - Preview (full quality) vs pre-encode export frames on the same adapter: **bit-identical**.
    - Regression vs a stored reference: **SSIM ≥ 0.995 and PSNR ≥ 40 dB**.
    - Spike quality vs an FFmpeg reference: **PSNR > 45 dB**.
  - macOS goldens run on the self-hosted reference Mac if hosted runners lack a usable Metal device.
  - **Built in WP-1O.01** ([testdata/golden/README.md](../testdata/golden/README.md)): six projects built from synthetic sources by real commands, 18 frames (eight and 24 since WP-2C.04 added a flipped phone clip and a keyframed screen-mode layer), `cargo xtask golden` (`just golden`). Each frame is also rendered a second time and through the export readback, bit-identically. A reference change needs an entry in `testdata/golden/UPDATES.md` with the set's content digest (and the `golden-update` label in CI). M1 has Windows sets only (WARP for CI, plus the reference laptop's GPUs); lavapipe and Metal sets follow when those machines exist (R34).
- **Media corpus tests:** frame-exact seek against ffprobe truth, VFR mapping, color tags.
- **A/V sync soak:** a nightly 30-minute playback check for drift and underruns.
- **Client parity:** the same command script is run via CLI, MCP and RPC, and the resulting docs must be byte-identical.
- **MCP:**
  - Conformance via MCP Inspector, run against stdio and HTTP.
  - **Scripted-agent e2e** (deterministic client scripts).
  - A nightly **LLM-in-the-loop eval suite** of tasks such as "remove silences, add captions, export 9:16" with assertions on final state.
- **UI:** Vitest (stores, timeline state machine), **Playwright + Electron** e2e for the core flows, and visual regression for key panels.
- **CI matrix:** Windows 11 x64, macOS arm64, Ubuntu 24.04 (X11 and Wayland). Every PR runs lint, test, the wasm32 compile check for wasm-safe crates, `cargo-deny` and the schema snapshot diff.

---

## 21. Packaging, distribution & licensing compliance

- **Packaging:** `electron-builder` produces:
  - **Windows:** an NSIS installer plus an MSI, Authenticode-signed.
  - **macOS:** a DMG, signed and notarized, universal or arm64.
  - **Linux:** AppImage, deb, rpm and **Flatpak** (Flathub).
- **Build baselines:** Linux artifacts (engine and FFmpeg) are built in an **Ubuntu 22.04 container (glibc 2.35)** to honor ADR-014. A nightly job smoke-tests the app on the minimum OS versions.
- **Updates:** signed auto-updates with staged rollout. The engine binary and the FFmpeg shared libraries ship inside the app bundle.
- **FFmpeg:**
  - The pinned build is produced in CI. A GPL build with x264/x265 is allowed since the app is GPL-3.0.
  - Every release publishes its exact FFmpeg source and configure flags (GPL compliance).
- **Codec patents (H.264/HEVC/AAC):**
  - Prefer OS and hardware codecs where available.
  - Document the jurisdictional posture.
  - Flatpak uses the codecs extension.
  - Seek a legal review before 1.0.
- **Dependency & model license policy** (enforced by `cargo-deny`, the JS license check and catalog metadata):
  - **Allowed in the GPL-3.0 host:** MIT, BSD, Apache-2.0, ISC, Zlib, MPL-2.0, LGPL-2.1+/3.0, GPL-2.0-*or-later*, GPL-3.0, WTFPL (the `ffmpeg-next` bindings, ADR-0003), CC0/CC-BY (data/models).
  - **Not allowed:** GPL-2.0-*only* (incompatible with GPL-3.0); AGPL (policy: network clause); non-commercial or research-only (CC-BY-NC, custom "model licenses" with use restrictions); unlicensed weights.
  - Components under GPL are **not** traps for the host. The traps listed in research/04 apply only to NC, AGPL and unclear licenses, and to anything meant for the MIT/Apache SDK packages.
- **Third-party notices** are generated at build time (`cargo-about` + a JS license collector). Model weights are downloaded on demand with their license shown, never bundled silently.

---

## 22. Future-proofing (explicitly *not* v1)

| Future | Enabled by |
|---|---|
| **Browser editor** | UI is already web; wasm-safe `model/commands/render/text` crates; MediaBackend over WebCodecs + mediabunny; WGSL shared. A "lite" scope is likely. |
| **Real-time collaboration** | Patch ops map onto Loro CRDT; actor-tagged history already exists |
| **Mobile** | Engine is UI-agnostic; possible later via a native shell or React Native and the same engine |
| **Cloud/distributed render** | Deterministic frames + `cutweave worker` + headless CLI |
| **HDR output, multicam, node-based compositing** | Linear-light float pipeline, render graph DAG |

---

## 23. Decision log (ADRs to be written up in `docs/adr/` during Phase 0)

| ADR | Decision | Status |
|---|---|---|
| 001 | Desktop shell: **Electron + React**; engine as a separate Rust process; preview via SHM → preload addon (Phase 1), moving to GPU shared textures (fully sandboxed). Plan B: GPUI. | **Accepted** (product owner, 2026-11-29) |
| 002 | Single `cutweave` binary, headless-first engine, all clients on one command bus | Accepted |
| 003 | Media: FFmpeg via `ffmpeg-next` behind `MediaBackend`; CPU upload first, zero-copy later | Proposed: **Spike 3** |
| 004 | Time unit: flicks (`i64`) | Accepted |
| 005 | State: single-writer doc actor, `imbl` snapshots, invertible patches; CRDT later | Accepted |
| 006 | Project format: folder + JSON doc + journal + backups | Accepted |
| 007 | Text: swash shaping (cosmic-text not linked, ADR-0048) + own MSDF atlas renderer (Vello rejected for v1) | **Accepted** (product owner, 2026-11-29) |
| 008 | AI: capability-typed gateway, signed manifest catalog, declarative HTTP and WASM adapters, cloud-first | Accepted |
| 009 | MCP: rmcp; hybrid catalog (core tools + search/describe/execute/query); attach + headless | **Accepted** (product owner, 2026-11-29) |
| 010 | Plugins: layered L0–L4; wasmtime + WIT; QuickJS compositions; WGSL effects | Accepted |
| 011 | License: GPL-3.0 core, MIT/Apache SDK/WIT/compose-runtime, plugin exception, DCO | **Accepted** (user, 2026-11-22) |
| 012 | Compositions: TS/JSX → oxc → QuickJS → scene graph (no headless browser) | **Accepted** (product owner, 2026-11-29) |
| 013 | UI: React 19 + Zustand + Canvas2D timeline + dockview + schema-driven inspector | Accepted |
| 014 | Minimum OS: Windows 10 22H2+ / 11, macOS 13+, Ubuntu 22.04+ / Fedora 40+ (X11 and Wayland). Adjust to Electron/wgpu/FFmpeg floor | **Accepted** (product owner, 2026-11-28) |
| 015 | Wire protocol: `request_id` idempotency, flicks as JSON integers, deterministic-ID test mode (§4.1, §5.1) | Accepted |
| 016 | Credential classes: UI (never on disk) / agent (run-file) / plugin; actor derived from credential; UI-only scopes (§6) | Accepted |
| 017 | Transaction kinds (`gesture`, `proposal`), connection-owned transactions, committed-only saves (§5.2) | Accepted |
| 018 | User-flow e2e suite (real app, real input, real dialogs) as the regression gate | **Accepted** (product owner, 2026-11-24) |
| 019 | The editor's Undo and Redo cover every actor's changes (`edit.undo{actor:"*"}`) (§5.2) | **Accepted** (product owner, 2026-11-24) |
| 020 | Media folders: a folder tree in the project document, one folder per asset, schema v2 | **Accepted** (product owner, 2026-11-25) |
| 021 | Agents choose among several engines by project; default is the focused window's engine (§2, §14) | **Accepted** (product owner, 2026-11-24) |
| 022 | Source preview: the preview plays a media item outside any sequence (`view.set_source`) (§10) | **Accepted** (product owner, 2026-11-24) |
| 023 | Timeline edit semantics for P2: magnetic main track, placement modes, attachments, `EditReport`, replacing gesture updates (§4.3, §5.2; [spec](spec/timeline-edit-semantics.md)) | **Accepted** (product owner, 2026-11-25) |
| 024 | Keyframes: item-relative flicks, per-segment easing, exact split and trim rules, `keyframe.*` commands (§4.2, §4.3, §8; [spec](spec/keyframes.md)) | **Accepted** (product owner, 2026-11-25) |
| 025 | Engine readiness: the ready line means serving, `--progress` `starting` lines, the supervisor judges a start by liveness (§2, §8, §19; [launch protocol](reference/launch-protocol.md)) | **Accepted** (product owner, 2026-11-26) |
| 026 | Context menus: in-app on every platform, built from commands per named surface, plugins contribute to the same surfaces (§10; [research](research/09-context-menus.md)) | **Accepted** (product owner, 2026-11-25) |
| 027 | Proxy policy in the project (`settings.proxy_policy`) and a proxy mode per asset, as optional fields without a schema bump (§4.2, §7) | **Accepted** (product owner, 2026-11-26) |
| 028 | MCP result schemas: `cutweave_describe_command` serves the output schema of the MCP result (untrusted-text wrappers, no `render_frame` picture), generated from the wrapping rules (§14) | **Accepted** (product owner, 2026-11-25) |
| 029 | Opening or closing a project never drops unsaved work unasked (`project.open{discard_unsaved}`, `project.close{save:false}`, `Conflict{reason: unsaved_changes}`); `project.opening` / `project.open_failed` frame every open and the app shows it (§5.1, §14, §17) | **Accepted** (product owner, 2026-11-25) |
| 030 | The export queue lives in the project folder (`.cutweave/exports.sqlite`): queued exports and their snapshots survive a restart; untitled queues move into the saved project; a project switch suspends the old one's exports (§7, §17) | **Accepted** (product owner, 2026-11-26) |
| 031 | Detached panels: dockview popout windows in the editor's renderer process, unsandboxed with no preload, saved with the workspace layout (§2, §16, §18; [research](research/10-detached-panels.md)) | **Accepted** (product owner, 2026-11-26) |
| 032 | Exports encode the BT.709 transfer curve they are tagged with; `render.frame` gets a matching transfer parameter (§7, §8) | **Accepted** (product owner, 2026-11-26) |
| 033 | The editor's CSP allows `'wasm-unsafe-eval'` for the bundled math module (§10, §18) | **Accepted** (product owner, 2026-11-26) |
| 034 | Track pan, a keyframed track gain and the master bus settings (master gain, limiter) in the project as optional fields; `track.set_gain`, `audio.set_master` (§4.2, §9, §17) | **Accepted** (product owner, 2026-11-28) |
| 035 | The still duration is a project setting (`ProjectSettings.still_duration`, a still inserted without a duration gets it; existing clips never change); image sequences are a media kind, with a schema version bump; slideshow import and `media.import_frame` are commands (§4.2, §4.3, §5.1, §7, §17) | **Accepted** (product owner, 2026-11-26) |
| 036 | Tags, ratings and notes on media and collections (manual and smart) in the project as optional fields, no schema bump; `MediaFilter` gains tags, rating and collection (no `imported_within_days`); WP-2F.06 splits into 2F.06a/b/c (§4.2, §5.1) | **Accepted** (product owner, 2026-11-27) |
| 037 | New sequences made in the app start with a magnetic main track: an optional `main_magnetic` on `project.new` and `sequence.create` (absent: off), fed by the Timeline preference `timeline.magnetic_main` (default on) (§5.1, §16) | **Accepted** (product owner, 2026-11-27) |
| 038 | A failed job carries an optional machine `error_code` beside its message, on `JobInfo` and `ExportQueueJob`; a short list of export codes, stored with the queued job and shown on the queue row (§7, §14) | **Accepted** (product owner, 2026-11-27) |
| 039 | The standard MCP tool list keeps its 8,000-token budget with validation-only listed schemas: no parameter descriptions in `tools/list`, one example per tool, the docs through `cutweave_describe_command`. WP-2I.02 lists `render_contact_sheet` if it fits; the 36-tool cap is decided again at P3 (§14). The 8,000-token figure is amended to 8,600 by ADR-0053 | **Accepted** (product owner, 2026-11-27) |
| 040 | MCP at scale: two audiences (the 8k / 36-tool standard list for clients that load every definition; a `described` endpoint with parameter docs, ≤ 16k tokens, for clients that defer them); from Phase 3 at most two core tools per feature area, by intent; an on-demand agent evaluation (WP-2I.09) before the next budget change; additive optional detail levels and concise reads (WP-2I.08) (§14). The 8k and 16k figures are amended to 8,600 and 17,000 by ADR-0053 | **Accepted** (product owner, 2026-11-27) |
| 041 | Where `expected_rev` is listed on the MCP tools: on every mutating core tool of `/mcp/described`; the standard, full and minimal lists accept it without listing it (22 copies do not fit 8,000 tokens) and list it on `cutweave_execute`; decided again with the next standard-budget change (§14) | **Accepted** (product owner, 2026-11-28) |
| 042 | The export commands' `warnings` gain the code `TransparentBackground`: the engine sets it when a sequence with a transparent background goes to a file without an alpha channel (today everything but ProRes with a `yuva…` pixel format); the export runs, and the Export dialog, agents and the CLI read the same warning (§7, §14) | **Accepted** (product owner, 2026-11-28) |
| 043 | A commit or cancel sent again after an engine restart: the journal keeps a marker without a revision (format 3) for a cancel and for a commit of a transaction that changed nothing, so the repeat gets its original result, and for the transaction ids handed out, so none is issued again after a restart; `tx` stays optional on `edit.commit_tx` and `edit.cancel_tx`, and a client that may repeat a close names the transaction (§5.1, §5.2, §17) | **Accepted** (product owner, 2026-11-28) |
| 044 | Whether `render_contact_sheet` is a listed MCP tool: not until the standard budget is next decided. Listed it costs 297 tokens and 127 are free; it is a catalog command reached through `cutweave_query` (§14). Superseded for `render_contact_sheet` by ADR-0053, which lists it with the budget at 8,600 | **Accepted** (product owner, 2026-11-28) |
| 045 | A ripple keeps one patch op and one report entry per shifted clip; a compact `shift` op is not built for now, because after #231 and #230 a ripple on P-5K is interactive without a format change. The question returns when timelines of 10,000 clips and more are a goal | **Accepted** (product owner, 2026-11-28): not now |
| 046 | What happens to the rest of a `view.set` patch when one field names an entity that is gone (#268): an optional `on_missing`, `refuse` (the default) or `drop`. Under `drop` a stale selection, sequence or mark reference is dropped and the rest of the patch applies; a bad value still refuses the whole patch. The result stays `UiState`, and the editor sends `drop` (§5.1, §14) | **Accepted** (product owner, 2026-11-29) |
| 047 | Normalizing on export (an optional `normalize` target in the export options, reporting the gain it used) and where a loudness reading lives: the app's cache folder by content hash, not a `MediaAsset.analysis` field in the project format (§7, §14) | **Accepted** (product owner, 2026-11-29) |
| 048 | Text shaping and line breaking use swash, unicode-bidi and icu_segmenter directly; cosmic-text is not linked (it can only set the weight axis, cannot load fonts held as files, and has no dictionary line breaking) | **Accepted** (product owner, 2026-11-29) |
| 049 | The engine applies each client's transport commands in the order that client sent them, per client and only for the transport family (§9, §14) | **Accepted** (product owner, 2026-11-29) |
| 050 | A view patch names the project it is for: an optional `project` on `view.set`, refused when that project is not open, so the editor can send a view change at once (§5.1, §14) | **Accepted** (product owner, 2026-11-29) |
| 051 | The engine reports ready before the GPU device is open and opens it in the background; a GPU that cannot open is reported from a running engine instead of failing the launch (§14) | **Accepted** (product owner, 2026-11-29) |
| 052 | An `Invalid` error carries an optional reason code from a small closed list per family, on the wire as `"<family>.<code>"`, so clients stop matching English prose; the compound family comes first (§5.1, §14) | **Accepted** (product owner, 2026-11-30) |
| 053 | Which catalog commands become listed MCP tools: amended after measurement, **`render_contact_sheet` alone is listed** (supersedes ADR-0044 for the sheet) and `project_new` is not, because it measured 665 tokens against an estimate of about 350; `audio_normalize`, `audio_get_levels`, `item_get` and `keyframe_eval` are not, for now; the standard budget is raised to 8,600 tokens and the described one to 17,000, the 36-tool cap stays (amends the figures of ADR-0039 and ADR-0040) | **Accepted, amended** (product owner, 2026-12-01) |
| 054 | HTML motion graphics: a sandboxed headless Chromium (Electron's in desktop installs, chrome-headless-shell fetched on first use elsewhere) driven over CDP renders HyperFrames-format pages into a cached transparent layer; amends ADR-012 for this use only (§7, §12, §14, §18, §21) | **Accepted** (product owner, 2026-12-01) |
| 055 | A field carrying a snapshot revision is named for the snapshot it describes, so a plain `rev` means the live revision everywhere: `export.start` and the export queue report `exported_rev`. Integrated loudness and true peak have one spelling, `integrated_lufs` and `true_peak_dbtp`, and the loudness cache re-measures rather than migrating (§5.1, §14) | **Accepted** (product owner, 2026-12-01) |
| 056 | Two additions for an agent driving the editor, both bought for round trips rather than bytes: `job.wait_all` as a catalog command (no listing tokens) waiting on named ids only; and an optional `include: [visual, audio]` on `timeline.get` at depth 2, absent by default, non-default properties only, capped at 200 keys. Records that an MCP result is sent twice, so result sizes count double (§14) | **Accepted** (product owner, 2026-12-01) |
| 057 | An invariant break is an engine bug, not journal damage: replay restores such a record and every record after it instead of dropping the user's later work, reports it in the replay report, the log and an additive `project.recover` count, and `damaged` keeps meaning only that the journal could not be read (§7). Amended for #396: the recovery offer is a dry run of the restore, so its counts are what a restore brings back, and it carries `records_lost`. Addendum for #398: a journal whose first record cannot be read is an offer with nothing to restore. Addendum for #412: beside a chain that reads, an unreadable segment a later save started is a loss | **Accepted** (product owner, 2026-12-01; #396 amendment 2026-12-02 by the owner's standing instruction); #398 addendum 2026-12-02 and #412 addendum 2026-12-03 by the owner's standing instruction |
| 058 | A project document is untrusted input: a project opened from disk gets the same checks an import gets (today nothing validates it — `Project::validate` has no non-test caller), and collect copies only files inside the project or the user's allowed folders, listing anything else for the user's OK and asking again every time (§4.2). A document with violations opens read-only for every caller, and a font's `path_abs` is checked like media | **Accepted** (product owner, 2026-12-01) |
| 060 | The voiceover takes a crash left in a project that no media asset refers to are found and repaired when it opens (once it is editable) and listed in an additive `ProjectStatus.orphaned_takes`; the editor offers them with Import (`media.import`) and Not now, and agents import them the same way (§14, §17) | **Accepted** (owner's standing instruction of 2026-12-01, recorded 2026-12-02) |
| 061 | Transcripts live in the project document (`Project.transcripts`, ids `trn_…`) as an additive field of the current unreleased schema v3 (R37), with no version bump; monotonic non-overlapping words are enforced by every command and at open. A v4 bump with a no-op migration was rejected | **Accepted** (product owner, 2026-12-03) |
| 065 | Each outline, shadow and glow and the background box of a text style gets an optional `visible` flag (default `true`) as an additive field of the unreleased schema v3 (R37), set through `text.set_style`; the render pass skips a hidden layer (§4.2, §17) | **Accepted** (product owner, 2026-12-03) |

## 24. Open questions (tracked; none block Phase 0)

1. Which LLM provider should be the default for the copilot and highlight detection when the user has configured several? Proposal: user-chosen, with a "cheap/fast" and a "smart" slot.
2. Do we host an optional community **template/plugin gallery** website at v1, or only the git index?
3. CapCut draft import: is it legally and technically viable (format may be encrypted)? Investigate in Phase 6.
4. Minimum supported OS versions. **Decided:** [ADR-0014](adr/0014-min-os.md) (accepted 2026-11-28): Windows 10 22H2+ (while the pinned Electron supports it) and 11, macOS 13+, Ubuntu 22.04+ and Fedora 40+.
