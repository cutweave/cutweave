# M2 — Phase 2 exit review (WP-2J.08)

> **Status: draft, evidence still coming in.** Started by the integrator on 2026-12-02 and filled in as each item lands. The go/no-go call and the signature are the product owner's (issue #293).
> Verified on **Windows** (this machine: `ref-win-igpu` for budgets, [reference-machines.md](../reference-machines.md)). The macOS and Linux **reference-machine benches are waived**: no such machines exist yet (product owner, 2026-12-02). The crash harness and the scripted agents ran on all three systems on GitHub's hosted runners.

The exit criteria are those of [P2-core-editor.md](../wbs/P2-core-editor.md#exit-criteria-copied-from-roadmap): two dogfood edits by Claude through MCP alone, the timeline, scrub and playback budgets met on the reference machines, and no data loss across 20 forced crashes; WP-2J.08 adds zero open P0 issues.

## Result

| Exit criterion | Result |
|---|---|
| 1. Two dogfood edits by Claude through MCP alone | **pass**: edit A, a 10-minute YouTube video with B-roll ([p2-edit-a.md](../dogfood/p2-edit-a.md), #359), and edit B, a 9:16 short with manual reframe, music and fades ([p2-edit-b.md](../dogfood/p2-edit-b.md), #360; the reframe approved by the product owner on 2026-12-02) |
| 2. Timeline, scrub and playback budgets on the reference machines | **pending**: the Windows run on a quiet machine, after #311. macOS and Linux waived (below) |
| 3. No data loss across 20 forced crashes | **pass** on Windows, macOS and Linux: the harness's self-test caught its planted loss, then 20 of 20 crashes recovered with nothing lost, three runs in a row on each system ([CI run 46899673037](https://github.com/cutweave/cutweave/actions/runs/46899673037), main `19a520a5`) |
| 4. Zero open P0 issues | **pending** until sign-off: the bugs below are being fixed first |

## 1. Dogfood edits

Both edits were made by Claude through the engine's MCP server alone, as the product owner decided on 2026-12-01; each report lists the calls, the checks on the export and what the agent found hard.

The two scripted agents that replay those edits now pass on all three systems on CI (WP-2I.06b, #356): [Windows](https://github.com/cutweave/cutweave/actions/runs/46924393051) (WARP), [macOS](https://github.com/cutweave/cutweave/actions/runs/46930713565) (Metal, accepted for macOS by the product owner on 2026-12-02, #423) and [Linux](https://github.com/cutweave/cutweave/actions/runs/46913941880) (lavapipe), 9 of 9 tests each. The comparison rules are in [the test's README](../../crates/cutweave-cli/tests/agent_e2e/README.md).

## 2. Performance budgets

To be filled from the quiet-machine run (`cutweave-bench` playback, scrub, sync and export, the timeline probes and `perf:ui`), with each figure, its budget and the host jitter beside it.

**How the two #311 rows are measured.** The 1080p60 scene used to place its video layers in pixels where positions are canvas units, so they sat off the canvas and were never composited; it now composites all of them, as the §19 row requires (#311). The 4K scrub budget applies, by §19's own wording, to keyframe intervals up to about 1.4 s with hardware decode; longer GOPs scrub through proxies. The probe's 4K file has 8.3 s GOPs, so the budget row is measured on an in-scope GOP and the 8.3 s figure is reported without a budget. This follows §19 rather than waiving it; the integrator decided it on 2026-12-03 for the product owner's review.

| Budget (§19) | Windows | macOS, Linux |
|---|---|---|
| Timeline: ≥ 55 fps at 5,000 items; open < 2 s; command round trip p95 < 16 ms | pending | waived |
| Scrub: p95 < 80 ms proxy/intra; < 150 ms 4K long-GOP | pending (#311) | waived |
| Playback: 1080p60 with 0 dropped frames over 60 s; A/V offset < 40 ms | pending (#311, #329) | waived |

## 3. Crash harness

`cutweave-bench crash --count 20` kills the engine at the stub-media engine's ten crash points and checks that every acknowledged edit comes back (WP-2J.05). On each system: the self-test passed, then three runs of 20 crashes all recovered with nothing lost, and the clean start after the last save passed. The export and proxy crash points need an FFmpeg build of the harness on real media and are not in the CI run (#424).

## 4. Open issues

Fixed since this review started: #380 (a voiceover take left by a crash is now offered back, main `391538ca`) and #420 (the CLI no longer hangs right after the app quits, so F12's recovery case runs again).

Being fixed before sign-off: #271 (pausing stops a moment late), #329 (one 161 ms A/V outlier in a 30-minute soak) and #311 (the 1080p60 and 4K scrub budgets).

## Waivers

| Item | Owner | Due |
|---|---|---|
| macOS and Linux reference-machine benches (criterion 2) | product owner | M3 exit, or when the machines exist |

## Sign-off

- [ ] Go for M2, product owner, date:
