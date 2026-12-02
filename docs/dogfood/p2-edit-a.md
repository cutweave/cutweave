# Dogfood edit A: a 10-minute YouTube video, by Claude through MCP (WP-2J.10)

> **Status: done; the export passes its checks.** WP-2J.10, issue #359. Claude made the edit through the engine's MCP server alone, as the product owner decided on 2026-12-01 ([P2-core-editor.md](../wbs/P2-core-editor.md#wp-2j10--dogfood-edit-a-by-claude-through-mcp-10-min-youtube-video-with-b-roll)). Edit B is [p2-edit-b.md](p2-edit-b.md).

| | |
|---|---|
| Engine sha | engine code = `079a6106` (identical crates at main `99a99980`) |
| Binary | `cutweave` CLI, dev profile, built with `--features ffmpeg` |
| Date | 2026-12-01, 21:32 to 22:33 UTC |
| Machine | `ref-win-dgpu` ([reference-machines.md](../reference-machines.md)), Windows 11, FFmpeg n8.1 (BtbN GPL shared); other sessions ran gates on it at the same time |
| Agent | Claude (Opus), driving `cutweave mcp --headless --profile described` through a stdio relay |
| Export | `edit-a-youtube-1080p.mp4`: 9:56.25, 1920×1080, 24 fps, H.264 High (`h264_nvenc`), AAC stereo 48 kHz, 619 MB |

## How the edit was driven

- **Server:** `cutweave mcp --headless --profile described --allow-root <dogfood> --cache-dir <dogfood>/cache --log-dir <dogfood>/logs`. The CLI is built with `--features ffmpeg`: the headless engine runs inside the CLI process, and without the feature it has no decoder (`crates/cutweave-cli/Cargo.toml`).
- **Relay:** a small Python script (not committed) keeps one MCP stdio session open, takes one request at a time (a tool name and its JSON arguments), returns the response verbatim and appends both to a JSONL transcript. It holds no editing logic: it does the `initialize` handshake, would answer a server `ping`, and has a bounded wait helper (`job_wait` polls, capped) used only for jobs run under the machine's GPU lock. Every edit was a call Claude chose.
- **Outside MCP, read-only:** `ffprobe`/`ffmpeg` from the repo's bundle checked the export (streams, duration, loudness, black frames, A/V drift). Nothing outside MCP touched the project. Every edit decision was made from the engine's own pictures (`render.contact_sheet`, `render_frame`, `media.filmstrip`) and levels (`audio.waveform`).
- **Transcript:** `dogfood/transcripts/edit-a.jsonl` (not committed): every request and response.

## Footage and adaptations

| Role | File | Notes |
|---|---|---|
| Talking spine and B-roll | `tears_of_steel_1080p.mov` | 1920×800 (2.4:1) H.264 24 fps, MP3 stereo 44.1 kHz, 12:14.17 |
| Music | `Carefree.mp3` | 3:25.14, MP3 stereo 44.1 kHz |
| B-roll (corpus copies) | `sintel_trailer_480p.mp4`, `h264_4k30_longgop_60s.mp4` | 854×480 24 fps; a 3840×2160 30 fps `testsrc2` pattern with a 440 Hz tone, used as a stand-in for a screen recording, without its sound |

Adaptations of the WBS protocol to this footage:

1. **Talking head:** there is no single-camera talking-head recording. The film in story order is the spine on the magnetic main track (V1, with its sound on A1); the B-roll goes on overlay tracks over its dialogue scenes: three of the film's establishing shots and the test pattern on V2, and a picture-in-picture of the Sintel trailer on V3.
2. **Length:** the film runs 12:14 with 2:01 of end credits. The cut drops the opening cards and the credits, tightens three action shots, keeps the after-credits scene and adds a 7.5 s Sintel outro with a caption: 9:56.25.
3. **Music:** Carefree (3:25) is shorter than the cut, so it is placed three times (the opening minute, the simulation and control-room scene, and the last 42 s, ending with the song's own ending). It is ducked under dialogue by hand with keyframed clip gain (−6 dB open, −20 dB under dialogue, −12 dB under the after-credits scene) and S-curve fades; no auto-ducking.
4. **Sync check without a clap:** see [A/V drift check](#av-drift-check).
5. **Proxies:** the project's `auto` policy gave a proxy only to the 4K clip ("larger than 1920 pixels"); the 1080p film got none, and none was forced: a headless agent never plays the preview.
6. **4K export:** skipped. The machine was shared with gate runs that paused this work twice; the optional export was the one heavy step dropped.

## Protocol checklist

| Step (WBS) | Done | Evidence |
|---|---|---|
| Import | yes | `media_import` of 4 files: ids at once, 10 analysis jobs (index, thumbnails, waveform) done in 14 s; the waits ran under the GPU lock |
| Auto proxies | yes | `media.proxy_status`: the 4K clip `generating` then `succeeded` (`prores_proxy-960`); the others `none` by policy |
| Rough cut with ripple, roll and trim | yes | One batch of 8 `clip.split`, 4 `timeline.ripple_delete` and a `clip.trim` (head cards, credits, three action shots: 2:21.6 out), then `clip.roll` +3 frames on the first cut, `clip.ripple_trim` −2 s on the story's last shot, `clip_trim` of the film's dark tail, `clip.slip` on B-roll. Cuts checked frame by frame with `render.contact_sheet` |
| B-roll on overlay tracks | yes | V2: 4 clips (city, test pattern, simulation street, refinery), V3: Sintel picture-in-picture (scale 0.3, cropped, top right, opacity keyed in and out); all without sound |
| Music ducked by hand: keyframed volume and fades | yes | 3 Carefree clips on A2, `keyframe.set` `audio_gain` keys (5, 3 and 6 keys), `audio.set` fades 2 s in, 3 s or 2.5 s out, `s_curve`; `audio.waveform` of the first clip shows peaks falling from about −13 to −27 dBFS at the duck |
| Markers | yes | 11 chapter markers (`kind: chapter`), 4 range markers on the B-roll, 2 markers at the drift-check points; `render.contact_sheet {at: "markers"}` shows each |
| Loudness normalization to −14 LUFS | yes | `audio.analyze_loudness` of the mix: −11.98 LUFS, +1.17 dBTP, LRA 20.6 LU; `audio.normalize {mode: master_gain, target: −14}` set master −2.17 dB (`limited`: the −1 dBTP ceiling held it to a predicted −14.15 LUFS) |
| Export, YouTube 1080p preset | yes | `export.resolve_preset` (no warnings), then `export_start {preset: "youtube-1080p"}`: 14,310 frames in 2:43 (about 87 fps), `h264_nvenc` |
| Export, 4K (optional) | no | Skipped (adaptation 6) |
| Every MCP call and result saved as the transcript | yes | `transcripts/edit-a.jsonl` |

The final timeline: V3 one picture-in-picture, V2 four B-roll clips, V1 six clips (five parts of the film and the Sintel outro), a text track with the outro caption, A1 the film's sound in five parts, A2 three music clips, 17 markers.

## Acceptance criteria

| Criterion | Result | Evidence |
|---|---|---|
| Final export plays: duration | **pass** | Timeline 596.25 s; file 596.250 s, video and audio streams both 596.250 s, 14,310 frames at 24/1, BT.709 tags |
| No A/V drift at the end | **pass** | 0.0 ms at the start (20 s), the middle (300 s) and the end (558 s and 580 s); see below |
| Loudness within ±1 LU of −14 LUFS | **pass** | ffmpeg `ebur128` on the export: **−14.2 LUFS** integrated, true peak −1.0 dBFS, LRA 20.8 LU |
| No black frames | **pass** | `blackdetect` (≥ 1 frame, 98 % of pixels black): one stretch, 592.375–592.458 s, two frames inside the Sintel outro; the Sintel source has its own black there (32.083–32.25 s of the trailer), so it is the footage's, not the render's |
| 0 data-loss incidents | **pass** | 0 (see [Data loss](#data-loss-incidents)) |
| Report with total editing time and issue list with severities | **pass** | this page |

### A/V drift check

The footage has no sync clap. The check compares the export with the source at points where V1 plays a known source time with nothing on top (from `timeline_get`: each V1 clip's start and `source_in`). At each point:

- **Audio offset:** 2 s of the export's audio around the point, cross-correlated with 3 s of the source's audio around the claimed source time (16 kHz mono; the mix carries the music too).
- **Video offset:** the frame shift that best matches 2 s of export frames with 3 s of source frames. The export is cropped to the film's picture (1920×800 at y 140), both are reduced to 96×40 grey, and each frame is normalized to zero mean and unit variance so a level difference between the renderer and the source decoder does not pull the match.
- **A/V drift** at a point is the audio offset minus the video offset; it must stay within one frame (41.7 ms) and not grow from start to end.

| Export time | Source time | Audio offset | Correlation | Video offset | Error at shift −1 / 0 / +1 | A/V drift |
|---|---|---|---|---|---|---|
| 20.000 s | 28.917 s | 0.0 ms | 0.964 | 0.0 ms | 0.04 / 0.03 / 0.04 | **0.0 ms** |
| 300.000 s | 312.125 s | 0.0 ms | 1.000 | 0.0 ms | 0.08 / 0.03 / 0.08 | **0.0 ms** |
| 558.000 s | 578.125 s | 0.0 ms | 0.991 | 0.0 ms | 0.13 / 0.03 / 0.13 | **0.0 ms** |
| 580.000 s | 723.625 s | 0.0 ms | 0.942 | 0.0 ms | 0.02 / 0.02 / 0.02 | **0.0 ms** |

The 558 s point straddles a shot change in the source, so its video match is sharp; the 580 s point is a nearly still shot, so its video match is flat (it says nothing about video, and its audio still matches to the sample). The first run, without the per-frame normalization, put the 580 s video one frame early on that flat curve; the normalized run is the one reported.

The suggested transient check (a gunshot with its muzzle flash) was not needed: the cross-correlation measures both streams at every point to a sample and a frame.

## Time and tool calls

From the transcript. Wall time includes Claude's own thinking between calls. **The `broll` row holds a 35-minute pause** (21:46 to 22:21 UTC, the coordinator stopped heavy work for another session's gate; only the outro caption and the drift markers were done in it, and the session sat idle for 33 minutes), so the active editing time, without that idle gap, is about **28 minutes**.

| Phase | Wall time | Tool calls | Waits (`job_wait`) | Errors | Server time |
|---|---|---|---|---|---|
| setup | 0.5 min | 4 | 0 | 0 | 0 s |
| import | 0.3 min | 1 | 10 | 0 | 14 s |
| proxies | 0.3 min | 1 | 1 | 0 | 0 s |
| logging (finding the shots) | 2.8 min | 19 | 0 | 0 | 10 s |
| rough cut | 1.2 min | 12 | 0 | 1 | 1 s |
| B-roll and outro caption | 37.1 min (35.3 of it paused) | 43 | 0 | 0 | 4 s |
| music | 0.5 min | 2 | 0 | 0 | 1 s |
| markers | 0.3 min | 2 | 0 | 0 | 1 s |
| loudness | 9.9 min | 6 | 0 | 1 | 549 s |
| export (with the preset check) | 4.1 min | 2 | 3 | 0 | 163 s |
| verify | 3.8 min | 1 | 0 | 0 | 0 s |
| **Total** | **61.0 min (about 28 active)** | **94** | **14** | **2** | |

The two errors: a contact sheet asked for a frame past the end (friction 5), and a call my relay sent with empty arguments (my quoting, not the engine). Server time is dominated by the two mix measurements (275 s each, friction 4) and the export (163 s).

**Tools used:** `cutweave_query` 38 (contact sheets, `item.get`, `text.get`, `audio.waveform`, `audio.analyze_loudness`, `export.resolve_preset`, `edit.list_checkpoints`, `media.proxy_status`, `media.filmstrip`), `cutweave_execute` 20 (batches of up to 15 steps), `job_wait` 14, `render_frame` 10, `cutweave_describe_command` 8, `item_set_props` 5, `clip_trim` 3, `timeline_insert` 2, `timeline_get` 2, `project_info`, `sequence_create`, `media_import`, `cutweave_search_commands`, `edit_undo`, `export_start` 1 each. Catalog commands reached through `cutweave_execute`: `project.save_as`, `project.save`, `clip.split`, `timeline.ripple_delete`, `clip.roll`, `clip.ripple_trim`, `clip.slip`, `track.add`, `timeline.insert`, `item.set_props`, `keyframe.set`, `audio.set`, `timeline.add_marker`, `text.add`, `audio.normalize`.

**Looked for and not found:** a shot (scene-change) list for a media file; a contact sheet of a media file rather than of a sequence; anything that says where speech is in a track whose score never goes silent (transcription is an AI-gateway feature and out of scope here).

**What worked well:** `$ref` batches made the whole rough cut one transaction and one undo step; `clip.roll`, `clip.ripple_trim`, `clip.slip` and the magnetic main track did exactly what their descriptions say; `render_frame`'s `items_hidden` with a reason found the misplaced picture-in-picture at once; `render.contact_sheet {at: "cuts" | "markers" | [times]}` was the main way to see the edit; the export ran at about 3.6× real time with NVENC.

## Friction log

Severity: **P0** data loss or crash, **P1** blocks the edit, **P2** a workaround exists, **P3** polish. Every entry is against engine code `079a6106`.

| # | Sev | Phase | What happened | Call and result (excerpt) | Workaround |
|---|---|---|---|---|---|
| 1 | P2 | B-roll | `transform.position` "in canvas units" is not defined where an agent reads it: the field description says only that. I gave pixels (632, −338); the picture-in-picture went off the canvas and the result did not say so. The unit is defined on the model struct (`crates/cutweave-model/src/item.rs`: 1.0 = the canvas width and height), not on the field; `text.add` gives an example, `item.set_props` none. 3 wasted calls. | `item.set_props {transform:{position:{x:632,y:-338}}}` → ok; `render_frame` → `items_hidden: [{reason: "offscreen"}]` | Read `rect` from `render_frame` and use fractions (0.33, −0.27) |
| 2 | P2 | logging | No way to find shot boundaries: mapping the 12-minute film and finding frame-exact cut points took 16 contact sheets (4 overviews, 12 around single cuts), and 11 more checked cuts and B-roll edges, which twice found a B-roll clip running into the next shot. `media.filmstrip` is one row (24 tiles at 2048 px are 85 px wide and unreadable), and `render.contact_sheet` only works on a sequence, so the film had to go on the timeline before I could see it. | `media.filmstrip {count: 24, max_size: 2048}` → a 2048×48 strip | Place the media on the timeline; contact sheets at 4 s, 1 s, then single frames |
| 3 | P2 | loudness | `audio.analyze_loudness` of the 9:56 mix and `audio.normalize {mode: master_gain}` each took about 275 s (2.2× real time, dev build) as one blocking call with no progress, and the second measured the same mix again (only markers and a caption had changed). A client with a 60 s tool timeout cannot do this. | `cutweave_query audio.analyze_loudness` → 273,847 ms; `audio.normalize` → 274,904 ms, `measured_lufs` identical | None from the agent side; ran each under the GPU lock |
| 4 | P3 | proxies | `media_import` reports `proxy: "queued"` for the 4K clip but its `job_ids` are analysis jobs only (as `MediaImportOutput.job_ids` documents), so waiting on them does not wait for the proxy. | `media: [... {"proxy": "queued"}]`, no proxy job id | `media.proxy_status` gives the `job_id` |
| 5 | P3 | rough cut | A time past the sequence end is refused without saying the range. | `render.contact_sheet {at: [..., "f:14173"]}` → `invalid value at /at/5: is outside the range` | Read the duration from `timeline_get` |
| 6 | P3 | setup | The server instructions are the same for every profile and say listed tools carry no parameter docs and must be described before use; with `--profile described` they do carry them. | instructions: "listed schemas only validate and carry no parameter docs" | Read the tool definitions instead |
| 7 | P3 | B-roll | `item.set_props` names `keyframe_clear` as if it were a tool; it is `keyframe.clear` through `cutweave_execute`. | description: "`keyframe_clear` makes it static first" | Search for it |
| 8 | P3 | B-roll | `track.add`'s `kind` says text tracks are for "later versions", but `text.add` makes a text track and the caption renders and exports. | `kind: text: "Titles (later versions)."` | Use `text.add` |
| 9 | P3 | export | In the outro caption (built-in `subtitle` style, Inter), the digits of "CC BY 3.0" render visibly smaller than the letters and the parentheses of "(c)" look like another face. Seen in `render_frame` and in the export (`checks/a-stills/still-0592.00s.png`); cause not looked for. | `text.add {text: "More open movies: Sintel\n(c) Blender Foundation, CC BY 3.0", style_name: "subtitle"}` | None needed for the edit |
| 10 | P3 | B-roll | The first `render_frame` after `text.add` reported the new caption `offscreen` and did not draw it, although it was on the canvas; after a position change it rendered, and a second `text.add` later rendered at once. Seen once, not reproduced. | seq 87: `items_hidden: [{item: itm_…cc43, reason: "offscreen"}]` at `y: 0.36`; seq 96 at the same `y`: visible | Touch the item and render again |

My own mistake, not the engine's: one call lost its JSON arguments in my shell quoting through the GPU-lock wrapper; the engine answered `invalid value at /name: expected a query name`, which is right, though "missing `name`" would be clearer.

## Issues filed

Filed by the integrator on 2026-12-02 (numbers after each title).

1. **`transform.position` units are undefined at the field, and an off-canvas placement is silent** ([#402](https://github.com/cutweave/cutweave/issues/402); the units half is [#352](https://github.com/cutweave/cutweave/issues/352)) — `bug,phase:P2,epic:2C`. The described tool schema for `item.set_props` (and `keyframe.set` values) says "in canvas units" without saying 1.0 is the canvas width (x) and height (y); the definition is only on the model struct. An agent that assumes pixels moves the item off the canvas and the command succeeds without a hint; only `render_frame`'s `items_hidden` shows it. Put the unit and an example on the field, and consider a warning in the result when the item ends up fully off the canvas.
2. **Shot detection and media contact sheets for logging footage** ([#403](https://github.com/cutweave/cutweave/issues/403)) — `enhancement,phase:P2,epic:2I`. An agent cutting long footage needs the shot boundaries; in edit A it took 16 contact sheets to find them frame-exactly and 11 more to check, `media.filmstrip` is a single row too small to read, and `render.contact_sheet` needs the media on a sequence first. A `media.detect_shots` query (cut times with a score) and a contact sheet of a media range would make logging a few calls.
3. **Mix loudness measurement blocks for minutes and is not reused** ([#404](https://github.com/cutweave/cutweave/issues/404)) — `enhancement,phase:P2,epic:2E`. `audio.analyze_loudness` and `audio.normalize {mode: master_gain}` on a 10-minute mix each blocked about 275 s (dev build) with no progress, and normalize measured an unchanged mix again. Run the mix measurement as a job (`job_id`, progress) like export, and reuse it while the audio of the mix is unchanged.
4. **Digits and parentheses render in another size or face in a text item** ([#405](https://github.com/cutweave/cutweave/issues/405)) — `bug,phase:P3,epic:3A` (text is epic 3A; the integrator may relabel). "CC BY 3.0" in the built-in `subtitle` style shows "3.0" smaller than the letters and "(c)" with odd parentheses, in preview and export.

## Data-loss incidents

**0.** The project was saved after each phase; no engine crash, no failed transaction, no lost edit. The relay and engine ran the whole session without a restart.

## Footage credits

- *Tears of Steel*: (CC) Blender Foundation | mango.blender.org, CC BY 3.0.
- *Sintel* trailer: (c) copyright Blender Foundation | durian.blender.org, CC BY 3.0.
- "Carefree", Kevin MacLeod (incompetech.com), licensed under CC BY 4.0.
- `h264_4k30_longgop_60s.mp4`: the repo's self-generated test corpus (FFmpeg `testsrc2`).
