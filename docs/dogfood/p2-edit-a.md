# Dogfood edit A: a 10-minute YouTube video, by Claude through MCP (WP-2J.10)

> **Status: skeleton (prep done, edit not run yet).** WP-2J.10, issue #359. The edit is done by Claude through the engine's MCP server alone, as the product owner decided on 2026-12-01 ([P2-core-editor.md](../wbs/P2-core-editor.md#wp-2j10--dogfood-edit-a-by-claude-through-mcp-10-min-youtube-video-with-b-roll)). Edit B is [p2-edit-b.md](p2-edit-b.md).

| | |
|---|---|
| Engine sha | TBD (the binaries' commit) |
| Branch started from | main `079a6106` |
| Date | 2026-12-0x |
| Machine | `ref-win-dgpu` ([reference-machines.md](../reference-machines.md)), Windows 11, FFmpeg n8.1 (BtbN GPL shared) |
| Agent | Claude (Opus), driving `cutweave mcp --headless --profile described` through a stdio relay |
| Export | TBD |

## How the edit was driven

- **Server:** `cutweave mcp --headless --profile described --allow-root <dogfood> --cache-dir <dogfood>/cache`, the CLI built with `--features ffmpeg` (see [Deviations](#deviations)).
- **Relay:** a small Python script (not committed) keeps one MCP stdio session open, takes one request at a time (a tool name and its JSON arguments), returns the response verbatim and appends both to a JSONL transcript. It holds no editing logic: it does the `initialize` handshake, answers a server `ping`, and has a bounded wait helper (`job_wait` polls) used only for heavy jobs run under the machine's GPU lock. Every edit decision is a call Claude chose.
- **Allowed outside MCP, read-only:** `ffprobe`/`ffmpeg` from the repo's FFmpeg bundle to check the export (duration, streams, loudness, black frames, A/V drift). Nothing outside MCP touched the project.
- **Transcript:** `dogfood/transcripts/edit-a.jsonl` (not committed; every request and response).

## Footage and adaptations

| Role | File | Notes |
|---|---|---|
| Talking spine and B-roll | `tears_of_steel_1080p.mov` | 1920×800 H.264 24 fps, MP3 stereo 44.1 kHz, 12:14 (734.17 s) |
| Music | `Carefree.mp3` | 3:25 (205.1 s), MP3 stereo 44.1 kHz |
| B-roll (corpus copies) | `sintel_trailer_480p.mp4`, `h264_4k30_longgop_60s.mp4` | 854×480 24 fps; 3840×2160 30 fps test pattern with a 440 Hz tone (a stand-in for a screen recording) |

Adaptations of the WBS protocol to this footage:

1. **Talking head:** there is no single-camera talking-head recording. The film's dialogue scenes are the talking spine on the main track; its establishing and action shots, and the corpus clips, are B-roll on overlay tracks.
2. **Length:** the film runs 12:14 including about 2:30 of end credits; the cut drops the credits and tightens scenes to about 10 minutes.
3. **Music:** Carefree (3:25) is shorter than the cut, so it is placed more than once; it is ducked under dialogue by hand with keyframed volume and fades (no auto-ducking).
4. **Sync check without a clap:** see [A/V drift check](#av-drift-check).
5. **4K export:** TBD (optional).

## Protocol checklist

| Step (WBS) | Done | Evidence |
|---|---|---|
| Import | TBD | |
| Auto proxies | TBD | |
| Rough cut with ripple, roll and trim | TBD | |
| B-roll on overlay tracks | TBD | |
| Music ducked by hand: keyframed volume and fades | TBD | |
| Markers | TBD | |
| Loudness normalization to −14 LUFS | TBD | |
| Export, YouTube 1080p preset | TBD | |
| Export, 4K (optional) | TBD | |
| Every MCP call and result saved as the transcript | TBD | |

## Acceptance criteria

| Criterion | Result | Evidence |
|---|---|---|
| Export duration matches the timeline | TBD | |
| No A/V drift at the end | TBD | |
| Loudness within ±1 LU of −14 LUFS | TBD | |
| No black frames (other than the film's own) | TBD | |
| 0 data-loss incidents | TBD | |
| Report with total editing time and issue list with severities | TBD | |

### A/V drift check

The footage has no sync clap. The check compares the export with the source at two points, one near the start and one near the end, where the main track plays a known source time with nothing on top. At each point:

- **Audio offset:** 2 s of the export's audio around the point, cross-correlated with 3 s of the source's audio around the claimed source time (16 kHz mono).
- **Video offset:** the frame shift that best matches 2 s of export frames (the film's 1920×800 picture area, reduced to 96×40 grey) with 3 s of source frames.
- **A/V drift** at that point is the audio offset minus the video offset. It must stay within one frame (41.7 ms at 24 fps) at the end, and not grow from start to end.

As a second, aural check, a sharp transient (a gunshot or impact with its picture event) near the start and one near the end are compared by ear and by onset time between source and export.

TBD: points, numbers.

## Time and tool calls

TBD: per phase (wall time, tool calls, waits, errors) from the transcript.

Tools used: TBD. Tools looked for and not found: TBD.

## Friction log

Severity: **P0** data loss or crash, **P1** blocks the edit, **P2** a workaround exists, **P3** polish. Every entry names the engine sha.

| # | Sev | Phase | What happened | Call and result (excerpt) | Workaround |
|---|---|---|---|---|---|

## Draft issues

Not filed; the integrator files them.

## Data-loss incidents

TBD (must be 0).

## Deviations

- The CLI is built with `--features ffmpeg`: `cutweave mcp --headless` runs the engine inside the CLI process, and without the feature that engine has no decoder (`crates/cutweave-cli/Cargo.toml`, feature `ffmpeg`).

## Footage credits

- *Tears of Steel*: (CC) Blender Foundation | mango.blender.org, CC BY 3.0.
- *Sintel* trailer: (c) copyright Blender Foundation | durian.blender.org, CC BY 3.0.
- "Carefree", Kevin MacLeod (incompetech.com), licensed under CC BY 4.0.
- `h264_4k30_longgop_60s.mp4`: the repo's self-generated test corpus (FFmpeg `testsrc2`).
