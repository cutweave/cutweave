# Dogfood edit B: a 9:16 short with manual reframe, by Claude through MCP (WP-2J.11)

> **Status: skeleton (prep done, edit not run yet).** WP-2J.11, issue #360. Done by Claude through the engine's MCP server alone, as in edit A ([p2-edit-a.md](p2-edit-a.md), which also describes the relay and the checks).

| | |
|---|---|
| Engine sha | TBD |
| Branch started from | main `079a6106` |
| Date | 2026-12-0x |
| Machine | `ref-win-dgpu` ([reference-machines.md](../reference-machines.md)) |
| Agent | Claude (Opus), `cutweave mcp --headless --profile described` through the relay |
| Export | TBD |

## Footage and adaptations

| Role | File | Notes |
|---|---|---|
| Picture | `tears_of_steel_1080p.mov` | 1920×800 (2.4:1), 24 fps |
| Music | `Wallpaper.mp3` | 3:40 (220.1 s) |

1. **Source aspect:** the film is 2.4:1, not 16:9, so the reframe crops more than a 16:9 source would.
2. **Speed ramp substitute:** constant speed on one clip plus a freeze frame (WBS).
3. **The music tail:** the criterion reads the short-term loudness (LUFS-S, a 3 s window) in the last 0.5 s, so the last ~3.5 s must be near silent; the end is a silent freeze frame after the music fades out. Momentary loudness (M, 400 ms) is reported too.

## Protocol checklist

| Step (WBS) | Done | Evidence |
|---|---|---|
| 9:16 sequence from 16:9 footage | TBD | |
| Manual reframe: scale and position keyframes following the subject | TBD | |
| Blurred-background fill | TBD | |
| Music with fade in and fade out | TBD | |
| A few cuts | TBD | |
| Speed-ramp substitute: constant speed and a freeze frame | TBD | |
| Export, Shorts/TikTok preset | TBD | |
| Transcript and friction log | TBD | |

## Acceptance criteria

| Criterion | Result | Evidence |
|---|---|---|
| 1080×1920 | TBD | |
| ≤ 60 s | TBD | |
| Music fades audible: tail < −40 LUFS-S in the last 0.5 s | TBD | |
| Reframe visibly tracks the subject (owner sign-off) | stills below | |
| No data loss | TBD | |

### Stills for sign-off

TBD: three or four frames of the export (PNG paths under the dogfood folder).

## Time and tool calls

TBD.

## Friction log

| # | Sev | Phase | What happened | Call and result (excerpt) | Workaround |
|---|---|---|---|---|---|

## Draft issues

Not filed; the integrator files them.

## Data-loss incidents

TBD (must be 0).

## Footage credits

- *Tears of Steel*: (CC) Blender Foundation | mango.blender.org, CC BY 3.0.
- "Wallpaper", Kevin MacLeod (incompetech.com), licensed under CC BY 4.0.
