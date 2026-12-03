# M2 — Phase 2 exit review (WP-2J.08)

> **Status: signed off: GO for M2** (product owner, 2026-12-03). Written by the integrator from 2026-12-02 to 2026-12-03. The go/no-go call and the signature are the product owner's (issue #293).
> Verified on **Windows** (this machine: `ref-win-igpu` for budgets, [reference-machines.md](../reference-machines.md)). The macOS and Linux **reference-machine benches are waived**: no such machines exist yet (product owner, 2026-12-02). The crash harness and the scripted agents ran on all three systems on GitHub's hosted runners.

The exit criteria are those of [P2-core-editor.md](../wbs/P2-core-editor.md#exit-criteria-copied-from-roadmap): two dogfood edits by Claude through MCP alone, the timeline, scrub and playback budgets met on the reference machines, and no data loss across 20 forced crashes; WP-2J.08 adds zero open P0 issues.

## Result

| Exit criterion | Result |
|---|---|
| 1. Two dogfood edits by Claude through MCP alone | **pass**: edit A, a 10-minute YouTube video with B-roll ([p2-edit-a.md](../dogfood/p2-edit-a.md), #359), and edit B, a 9:16 short with manual reframe, music and fades ([p2-edit-b.md](../dogfood/p2-edit-b.md), #360; the reframe approved by the product owner on 2026-12-02) |
| 2. Timeline, scrub and playback budgets on the reference machines | **pass with two waivers**: on Windows, every budget but two passes. 1080p60 playback and 4K long-GOP scrub miss (#311); both waivers were accepted by the product owner on 2026-12-03. macOS and Linux are waived (below) |
| 3. No data loss across 20 forced crashes | **pass** on Windows, macOS and Linux: the harness's self-test caught its planted loss, then 20 of 20 crashes recovered with nothing lost, three runs in a row on each system ([CI run 46899673037](https://github.com/cutweave/cutweave/actions/runs/46899673037), main `19a520a5`) |
| 4. Zero open P0 issues | **pass**: the bugs found during the review are fixed (section 4); #426 is open but not counted as a P0 (see the review list) |

## 1. Dogfood edits

Both edits were made by Claude through the engine's MCP server alone, as the product owner decided on 2026-12-01; each report lists the calls, the checks on the export and what the agent found hard.

The two scripted agents that replay those edits now pass on all three systems on CI (WP-2I.06b, #356): [Windows](https://github.com/cutweave/cutweave/actions/runs/46924393051) (WARP), [macOS](https://github.com/cutweave/cutweave/actions/runs/46930713565) (Metal, accepted for macOS by the product owner on 2026-12-02, #423) and [Linux](https://github.com/cutweave/cutweave/actions/runs/46913941880) (lavapipe), 9 of 9 tests each. The comparison rules are in [the test's README](../../crates/cutweave-cli/tests/agent_e2e/README.md).

## 2. Performance budgets

Measured on 2026-12-03 on a quiet `ref-win-igpu` (AMD Radeon integrated GPU, host jitter 1.04–1.17), main `4eed4e82`, release build with FFmpeg: `cutweave-bench run --with-media`, `playback`, `scrub`, `sync`, `export` and `perf:ui`, each through the GPU lock with nothing else running.

**How the two #311 rows are measured.** The 1080p60 scene used to place its video layers in pixels where positions are canvas units, so they sat off the canvas and were never composited; it now composites all of them, as the §19 row requires (#311). The 4K scrub budget applies, by §19's own wording, to keyframe intervals up to about 1.4 s with hardware decode; longer GOPs scrub through proxies. The probe's 4K file has 8.3 s GOPs, so the budget row is measured on an in-scope GOP and the 8.3 s figure is reported without a budget. This follows §19 rather than waiving it; the integrator decided it on 2026-12-03 for the product owner's review.

| Budget (§19) | Windows | macOS, Linux |
|---|---|---|
| Timeline: ≥ 55 fps at 5,000 items | **pass**: 60 fps panning and zooming, frame p95 16.8 ms | waived |
| Open a 1-hour project < 2 s | **pass**: 0.20 s in the app (27 ms in the engine) | waived |
| Command round trip p95 < 16 ms | **pass**: 12.7 ms in the app (0.9 ms in the engine) | waived |
| Scrub p95 < 80 ms, proxy or intra | **pass**: 21.7 ms | waived |
| Scrub p95 < 150 ms, 4K long-GOP | **miss**: 182 ms on 1 s GOPs (#311; waiver accepted). 730 ms on 8.3 s GOPs, outside the row | waived |
| 1080p60 with 0 dropped frames over 60 s | **miss**: 1,598 dropped in the worst of 3 runs, 1,350 in the median (#311; waiver accepted) | waived |
| A/V offset < 40 ms | **pass**: p95 1.2 ms, worst 10.4 ms, no frame over 40 ms in 3 runs. The 30-minute soak (#329): no drift, p95 1.2 ms; 2 of 106,081 frames over 40 ms (worst 55 ms), both frames that rendered late, the cost #311 tracks | waived |
| Also measured | app start 1.19 s (< 2.5 s), export 2.98× real time (≥ 2×), idle memory 644 MB (< 1.5 GB): all pass | |

**Why 1080p60 misses.** The scene is three 1080p60 video layers, two of them blended, with animated transforms and a caption. On this integrated GPU a frame takes about 25 ms from the start of its render to its delivery, against 16.7 ms. Two rounds of #311 removed the CPU-side waits: decoding now runs ahead on its own threads, and the next frame renders while the thread waits. What remains is GPU work: converting three layers from YUV and compositing them take 8–13 ms. The GPU also shares its power budget with the CPU. Meeting the budget needs that GPU work made cheaper; that round has not started.

**Why 4K scrub misses.** A seek costs a hardware decode from the keyframe, then about 35–55 ms of GPU work converting the whole 4K frame and its mips for a 480×270 picture. Converting only at the drawn size, or converting and building mips in one pass, would cut that; neither has started.

## 3. Crash harness

`cutweave-bench crash --count 20` kills the engine at the stub-media engine's ten crash points and checks that every acknowledged edit comes back (WP-2J.05). On each system: the self-test passed, then three runs of 20 crashes all recovered with nothing lost, and the clean start after the last save passed. The export and proxy crash points need an FFmpeg build of the harness on real media and are not in the CI run (#424).

## 4. Open issues

Fixed since this review started:
- #380: a voiceover take left by a crash is now offered back (main `391538ca`).
- #420: the CLI no longer hangs right after the app quits, so F12's recovery case runs again.
- Recovery and saving: #392, #412, #370 and #374 (main `dd45f578`). #426, found on the way, stays open: edits can be lost only after a failed save of an unchanged project, then a crash, then a damaged journal header.
- Error messages that name their reason: #400 and #371 (main `47ff1002`).
- #271: pausing stops at once (main `a6a3e131`).
- Editor: #366, #409, #419, #362, #315 and #277 (main `77ae14a6`).

Settled by the quiet-machine run:
- #329: the 161 ms A/V outlier. The quiet 30-minute soak has no drift and a worst offset of 55 ms. Every offset over 40 ms is a frame that rendered late, so what is left belongs to #311.
- #311: two rounds landed (main `a6a3e131` and `4eed4e82`). It stays open: the 1080p60 and 4K scrub budgets still miss; the product owner accepted both waivers on 2026-12-03, due at M3 exit.

## Waivers

| Item | Owner | Due |
|---|---|---|
| macOS and Linux reference-machine benches (criterion 2) | product owner | M3 exit, or when the machines exist |
| 1080p60 with 0 dropped frames, on the Windows iGPU (#311) | product owner, accepted 2026-12-03 | M3 exit |
| 4K long-GOP scrub p95 < 150 ms, on the Windows iGPU (#311) | product owner, accepted 2026-12-03 | M3 exit |

## For the product owner's review

Taken under the standing instruction of 2026-12-01 (take the recommended option); each can be reversed.
- **The 4K scrub row** is measured on an in-scope GOP, as §19 words it; the 8.3 s GOP file is reported beside it without a budget (section 2).
- **ADR-0057's #412 addendum** is recorded as Accepted: it is the option the code implements.
- **#362** changed only the values of existing schema hints (unit, scale, step), so no ADR was written. The schema hash changed with them.
- **#426 is not counted as a P0** (criterion 4): it needs a failed save, a crash and a damaged journal header, in that order.

## Sign-off

☑ **GO** ☐ GO with changes ☐ NO-GO: product owner, 2026-12-03.

- Both #311 waivers are accepted (1080p60 playback and 4K long-GOP scrub on the Windows iGPU), due at M3 exit.
- The decisions listed for review above stand as taken.
