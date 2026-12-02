# Dogfood edit B: a 9:16 short with manual reframe, by Claude through MCP (WP-2J.11)

> **Status: done; the export passes its checks, and the product owner approved the reframe on 2026-12-02 after watching the export.** WP-2J.11, issue #360. Done by Claude through the engine's MCP server alone, as in edit A ([p2-edit-a.md](p2-edit-a.md), which also describes the relay and the checks).

| | |
|---|---|
| Engine sha | engine code = `079a6106` (identical crates at main `99a99980`) |
| Binary | `cutweave` CLI, dev profile, built with `--features ffmpeg` (the same binary as edit A) |
| Date | 2026-12-01, 21:46 to 23:33 UTC, in a second MCP session beside edit A's |
| Machine | `ref-win-dgpu` ([reference-machines.md](../reference-machines.md)), shared with gate runs |
| Agent | Claude (Opus), `cutweave mcp --headless --profile described` through the relay |
| Export | `edit-b-youtube-shorts.mp4`: 32.875 s, 1080×1920, 24 fps, H.264 High (`h264_nvenc`), AAC stereo 48 kHz, 33 MB |

## Footage and adaptations

| Role | File | Notes |
|---|---|---|
| Picture | `tears_of_steel_1080p.mov` | 1920×800 (2.4:1), 24 fps |
| Music | `Wallpaper.mp3` | 3:40 (220.1 s) |

1. **Source aspect:** the film is 2.4:1, not 16:9. At the sequence's aspect fit (scale 1.0) it is 1080×450 on the 1080×1920 canvas; the reframe uses scale 2.4 (a 2592×1080 picture, 42 % of the frame's width visible) and pushes in to 2.7–3.0 on some shots, with the blurred fill in the bands above and below.
2. **Sound:** music only. The film's sound is left off (`link: false`): the short tells its story in pictures over Wallpaper.
3. **Speed-ramp substitute:** constant speed on two clips (the rocket engines at 0.5×, the walk at 2×) and a freeze frame (WBS).
4. **The music tail:** the criterion reads short-term loudness (LUFS-S, a 3 s window) in the last 0.5 s, so the last ~3.5 s must be near silence. The short ends on a 3.6 s silent freeze frame (pushed in on Thom) after the music's 2.5 s fade-out. Momentary loudness (M, 400 ms) is reported as well.
5. **Loudness:** not a criterion here, but the music clip was normalized to −14 LUFS (`audio.normalize`, per clip: −2.66 dB) for a Shorts upload.

## Protocol checklist

| Step (WBS) | Done | Evidence |
|---|---|---|
| 9:16 sequence from 16:9 footage | yes | `sequence_create {preset: "9:16", format: {frame_rate: 24/1}, main_magnetic: true}` → 1080×1920 at 24 fps |
| Manual reframe: scale and position keyframes following the subject | yes | `keyframe.set` on `transform.scale` and `transform.position` for 6 of the 9 items (a push-in on the engines, a pan from Thom to Celia, a push-in on Celia, a pan following the walk, a pan across the tower, a push-in on the freeze frame); static `item.set_props` reframes for the other 3. Checked and corrected with 7 contact sheets |
| Blurred-background fill | yes | `sequence.set_background {kind: blur, source: main_track, radius: 0.04, dim: 0.3}`; the bands show the blurred picture in every frame of the export |
| Music with fade in and fade out | yes | Wallpaper on A2, 0–29.25 s, `audio.set` fade 1 s in, 2.5 s out, `s_curve`; measured below |
| A few cuts | yes | 8 film clips on V1 (from 8 places in the film), cut on picture, re-sourced twice with `clip.slip` and trimmed with `clip.trim` |
| Speed-ramp substitute: constant speed and a freeze frame | yes | `clip.set_speed` 0.5× (2 s of engines, 4 s on screen) and 2× (8 s walk, 4 s on screen); `clip.freeze_frame` on the last frame, 87 frames (3.625 s) |
| Export, Shorts/TikTok preset | yes | `export.resolve_preset {preset: "youtube-shorts"}` (no warnings), `export_start`: 789 frames in 7 s |
| Transcript and friction log | yes | `transcripts/edit-b.jsonl`; below |

The final timeline, 32.875 s: engines (0.5×) 0–4, the bridge two-shot 4–10, Celia and the robot hand 10–13, Thom 13–16, the walk (2×) 16–20, the clock tower 20–22, a soldier 22–24.5, Thom and the robot on the bridge 24.5–29.25, its freeze frame 29.25–32.875; Wallpaper 0–29.25.

## Acceptance criteria

| Criterion | Result | Evidence |
|---|---|---|
| 1080×1920 | **pass** | ffprobe: 1080×1920, 24/1, H.264 High, BT.709 tags |
| ≤ 60 s | **pass** | 32.875 s (container, video and audio streams), 789 frames |
| Music fades audible: tail < −40 LUFS-S in the last 0.5 s | **pass** | `ebur128` on the export: S ≤ −149 (digital silence) at every reading of the last 0.5 s; M also −149.7. The fade-out: M −12.1 at 27.0 s, −23.4 at 28.2, −43.1 at 29.1, −53.7 at 29.4; the fade-in: M −30.8 at 0.5 s, −13.5 at 1.1. Integrated −14.1 LUFS, true peak −2.2 dBFS |
| Reframe visibly tracks the subject | **pass** | Approved by the product owner on 2026-12-02 after watching the export; stills below |
| No black frames | pass | `blackdetect` finds none |
| No data loss | **pass** | 0 |

### Stills for sign-off

From the export (`ffmpeg -ss <t> -frames:v 1`), in the dogfood folder, not committed:

| Time | What it shows | File |
|---|---|---|
| 5.0 s | The bridge two-shot framed on Thom | `E:\projects\cutweave-demo\dogfood\checks\b-stills\still-0005.00s.png` |
| 9.0 s | The same shot after the pan, framed on Celia | `E:\projects\cutweave-demo\dogfood\checks\b-stills\still-0009.00s.png` |
| 17.5 s | The walk at 2×, framed on Thom as he walks | `E:\projects\cutweave-demo\dogfood\checks\b-stills\still-0017.50s.png` |
| 31.5 s | The end freeze frame, pushed in on Thom with the robot | `E:\projects\cutweave-demo\dogfood\checks\b-stills\still-0031.50s.png` |

The four side by side: `E:\projects\cutweave-demo\dogfood\checks\b-stills\overview.png`.

## Time and tool calls

The session opened during the first machine pause and sat idle through two (43 and 57 minutes); excluding gaps over 5 minutes, the active editing time is about **6 minutes**.

| Phase | Active wall time | Tool calls | Waits (`job_wait`) | Errors | Server time |
|---|---|---|---|---|---|
| setup (project, 9:16 sequence, blur fill, music track) | ~1 min | 4 | 0 | 0 | 0 s |
| import (cached analysis) | 0.4 min | 1 | 4 | 0 | 0 s |
| cuts | 0.3 min | 2 | 0 | 0 | 0 s |
| reframe | 1.9 min | 12 (+1 contact sheet in edit A's session to see the tower shot at 16:9) | 0 | 0 | 2 s |
| speed and freeze frame | 0.5 min | 3 | 0 | 0 | 0 s |
| music | ~0.5 min | 4 | 0 | 0 | 1 s |
| export (preset check, normalize, export) | 0.5 min | 4 | 1 | 0 | 13 s |
| **Total** | **about 6 min (106 min with the pauses)** | **30 (+1)** | **5** | **0** | |

**Tools used:** `cutweave_execute` 13 (catalog commands: `project.save_as`, `project.save`, `sequence.set_background`, `track.add`, `timeline.insert`, `clip.set_speed`, `clip.trim`, `clip.freeze_frame`, `item.delete`, `keyframe.set`, `item.set_props`, `clip.slip`, `audio.set`, `audio.normalize`), `cutweave_query` 10 (`render.contact_sheet`, `export.resolve_preset`), `job_wait` 5, `timeline_get` 2, `sequence_create`, `media_import`, `cutweave_describe_command`, `clip_trim`, `export_start` 1 each.

**Looked for and not found:** where the subject is in a frame (I estimated it from 139-pixel-wide contact-sheet cells and corrected after a check; that is auto reframe, Phase 5, out of scope) and, as in edit A, the shot changes inside a source range.

**What worked well:** the blur fill was right on the first call; keyframes on `transform.position`/`transform.scale` in sequence time, with easing, did what was asked; keys stayed with their items through speed changes, trims (`prune_keyframes`) and the magnetic ripple; the 33 s export took 7 s.

## Friction log

Every entry is against engine code `079a6106`.

| # | Sev | Phase | What happened | Call and result (excerpt) | Workaround |
|---|---|---|---|---|---|
| 1 | P2 | reframe | Three of the eight source ranges I chose from overview sheets held a shot change I could not see (Celia's close-up became Thom's after five frames, the clock tower ran into a robot close-up, the last bridge shot into a close-up of Thom), so the reframe keyed for one shot was wrong for the next. Same cause as edit A's friction 2: no shot list. 6 extra calls. | `render.contact_sheet {from: 31.5s, to: 33.5s, every: f:3}` → the cut at 33:07–33:09 | `clip.slip` and `clip.trim` to one shot per clip |
| 2 | P3 | speed and freeze | Holding a clip's last frame takes two commands: `clip.freeze_frame` at the last frame splits there, so one frame of the clip plays again after the still (`after`), which has to be deleted. It does what its description says. | `clip.freeze_frame {at: "f:750"}` → `after: itm_…6f79` (1 frame) | `item.delete` of `after` in the same batch |
| 3 | P3 | reframe | Placing a subject by fractions of the canvas is guesswork from small pictures: the first keys on the bridge shot put Thom at the frame's edge. A larger picture per cell, or `render_frame` of one item's source without its transform, would help; the arithmetic itself (`x = −(u − 0.5) × scale`) is easy once the unit is known (edit A, friction 1). | `render.contact_sheet` cells of a 9:16 sequence are 139×247 px | Check with a contact sheet after each batch |

No error responses in this session.

## Issues filed

Edit B's only notable friction (1) is edit A's issue 2 ([#403](https://github.com/cutweave/cutweave/issues/403)), "Shot detection and media contact sheets for logging footage" (`enhancement,phase:P2,epic:2I`); its three wrong source ranges are cited there as evidence. Friction 2 and 3 are P3 polish and need no issue unless the integrator wants one.

## Data-loss incidents

**0.** The project was saved after each phase; no crash, no failed transaction.

## Footage credits

- *Tears of Steel*: (CC) Blender Foundation | mango.blender.org, CC BY 3.0.
- "Wallpaper", Kevin MacLeod (incompetech.com), licensed under CC BY 4.0.
