# bench/

Performance budgets (docs/01-architecture.md §19) and the benchmark harness (WP-0I.03).

- `budgets.toml`: one `[[budget]]` row per §19 line (`id`, `metric`, `op`, `value`, `unit`, `machine_scope`); exactly 10, asserted by a test. `[[wp]]` rows are limits a work package sets for a metric of its own, and `[[synthetic]]` holds the budget of the smoke metric; neither is a §19 row. `machine_scope` is `["any"]` or reference-machine ids (WP-0I.02); results from other machines skip that row.
- `result.schema.json`: the result format `{machine, commit, date, toolchain{rustc,ffmpeg,wgpu,electron}, metrics:[{id,value,unit,samples}]}`. Metric ids are budget ids. The Rust suites and the UI suite (below) emit the same shape; `details` is optional and says where the numbers come from (CPU, GPU, memory, how the run was set up). The types and the comparison are `cutweave_bench::result`.

```
cargo xtask bench --suite smoke --out results.json [--synthetic-value N]
cargo xtask bench-check results.json [--baseline previous.json]
just bench            # both, writing bench/results.json (git-ignored)
```

`bench-check` exits non-zero when a metric violates its budget or is more than 10% worse than the `--baseline` run. Set `CUTWEAVE_BENCH_MACHINE` to the reference-machine id when running on one (default `local`).

## Benchmark projects (WP-2J.01)

Generated on each machine from a seed, never committed:

```
cargo xtask gen-bench-project                 # P-400, P-5K and P-short into testdata/bench-projects/
cargo xtask gen-bench-project --check         # generate each twice, compare the hashes, write nothing
cargo xtask gen-bench-project --items 50 --tracks 4 --keyframes 100 --name P-x [--seed 7]
cargo xtask gen-bench-project --with-media    # also make the source files (needs FFmpeg)
```

| Project | What it is |
|---|---|
| `P-400` | 1 hour, 400 items on 8 tracks (100 back to back on the magnetic main track), 800 keyframes, 1080p30 |
| `P-5K` | 5,000 items and 50,000 keyframes on 10 tracks over 2 hours; 2,000 items on the main track |
| `P-short` | 30 s, 1080×1920, 3 video layers, 12 items, 96 keyframes |

Each is built by running the registered commands with seeded ids, so the same spec gives the same document bytes (`sha256` in the output) and the projects stay valid as the model changes. A folder holds the project, `media/` (six sources: four 120 s 1080p test patterns and two tones; empty until `--with-media`) and `bench-fixture.json`: the spec, the hash, the sequence, track, item and media ids, and each item's place. The UI benchmarks (WP-2J.02) and the playback benchmarks (WP-2J.03) open these folders and read that file. `cargo run --release -p cutweave-bench -- gen …` is the same command in a release build (P-5K takes about 10 s instead of a minute).

## Engine suite (WP-2J.01)

```
cargo bench -p cutweave-bench -- --save-baseline p2
. scripts/ffmpeg/env.sh && cargo bench -p cutweave-bench --features ffmpeg -- --save-baseline p2   # idle memory with real media
```

It runs the criterion benches (project open, command round trip in process and over the WebSocket, `doc.patched` fan-out to 1, 8 and 32 subscribers, a ripple at the start of P-5K's main track, `timeline.get`), then measures each budget once more the way the budget is worded and prints every metric with its budget and PASS or FAIL:

| Metric | How it is measured |
|---|---|
| `project_open_1h_ms` | `project.open` of P-400 plus reading its whole timeline, median of 10 |
| `command_roundtrip_p95_ms` | 10,000 mixed commands (property changes, keyframes, moves, mutes, markers) on P-5K over the WebSocket: request, response and the `doc.patched` it causes. They take turns with 10,000 in-process calls (`command_rtt_in_process_*`), so both see the same growing document |
| `command_rtt_start_*`, `command_rtt_at_10k_*`, `command_rtt_at_50k_*` | the same session in three windows of 500 in-process calls, so a round trip that gets slower as the session goes on shows (issue #230): the first calls, the calls after 10,000 commands, and, with `run --long`, the calls after 50,000 (the session then goes on in process; about a minute more). Informational |
| `main_drag_p5k_*`, `main_insert_drag_p5k_*` | drags on P-5K's magnetic main track as the editor sends them (issue #231): a gesture whose updates are `item.move` with `_meta.replace`, over the WebSocket with `doc.patched` subscribed, 60 updates that land 10 clips further each time, out to 300 clips and back, then cancelled. `main_drag`: the clip in the middle of the track is carried along it. `main_insert_drag`: a clip of another video track is dragged onto the middle of the main track, so the 1,000 clips after it make room on every update. `…_rtt_p50_ms` / `…_rtt_p95_ms` is an update's round trip, `…_kb_per_update` what the socket received for it (the response with its edit report, and the `doc.patched`). Informational; measured first, on the project as opened |
| `timeline_get_p400_ms` | `timeline.get` at depth 1 on P-400, p95 of 200 |
| `app_start_engine_ms` | a real engine process (`cutweave-bench engine`, the launch protocol, started in `Gui` mode with the handshake as the app does: GPU and default audio output) from spawn to `project.new` answered, median of 3 (the slowest, usually the first, is `app_start_engine_max_ms`); Electron's share of `app_start_ms` is WP-2J.02's |
| `app_start_engine_device_ms` | the same starts, from the spawn to the first `render.frame` answered: the first thing that waits for the GPU device, which the ready line no longer does (ADR-0051, issue #232). An upper bound on when the device became available — it also contains the 16-pixel frame it renders, a few ms — and on a machine with no adapter it is when the CPU fallback took over. Informational; it keeps the device's 1.8–2.6 s in view now that the start budget no longer contains it |
| `idle_memory_1h_1080p_mb` | resident memory of such an engine process with P-400 open after 60 s idle. Reported under this id only with `--features ffmpeg` and the source files made; otherwise as `idle_memory_no_media_mb`, without a budget |

The rest (`command_rtt_in_process_*`, `doc_patched_fanout_*`, `placement_ripple_p5k_*`, …) is informational. The result goes to `bench-results/{machine}/{date}.json` (git-ignored; `cargo xtask bench-check <file>` judges it again, with `--baseline` against an earlier run) and the round-trip histogram to `{date}.command-rtt.json` next to it. `cargo bench` exits 0 whatever the verdicts: the gate is `bench-check` (WP-2J.04).

`CUTWEAVE_BENCH_PROBES=0` runs criterion only; `CUTWEAVE_BENCH_SMOKE=1` runs everything on a tiny project. `cargo run --release -p cutweave-bench -- run [--smoke] [--with-media] [--long] [--editing]` is the suite without criterion; it exits 1 when a metric is over budget or a probe could not run. `--editing` runs only the editing session on P-5K (the drags, the round trip, the fan-out and the ripple: under a minute, no engine process and no GPU), which is what a change to the command path wants to compare before and after. The engine process opens the GPU, so on a shared machine run it through `python scripts/gpu-lock.py -- …`.

The same probes run at smoke scale as an ordinary test (`crates/cutweave-bench/tests/smoke.rs`, a few seconds, no GPU), so a change that breaks the suite fails `just check-affected`.

## UI suite (WP-2J.02)

```
. scripts/ffmpeg/env.sh                       # optional: real thumbnails and waveforms on the timeline
pnpm --filter @cutweave/desktop perf:ui       # build, generate, measure, print the table, exit 1 over budget
pnpm --filter @cutweave/desktop perf:ui --no-build --slow 20  # must FAIL: the budgets catch a slow editor
```

It drives the built app with the release engine on copies of P-400 and P-5K, the way the user flows do (real clicks, the wheel, a drag; only the OS file picker is stubbed), and measures from outside: `performance` in the page, the DevTools protocol and the diagnostics the app already has. No product code knows about it. The app runs on the hidden desktop (`scripts/hidden-desktop.py`) and under the machine's GPU lock (`scripts/gpu-lock.py`, which also lowers the run's priority; `--no-lock` on a machine that runs nothing else). The code is `apps/desktop/e2e/perf/` (`suite.ts` the probes, `result.ts` the numbers), started by `apps/desktop/scripts/perf-ui.ts`.

| Metric | How it is measured |
|---|---|
| `app_start_ms` | the app process's creation to the frame in which the editor shows "Engine connected" on an untitled project, on a fresh profile. `app_start_warm_ms` is the median of 3 more starts on that profile; `app_first_paint_ms` the window's first contentful paint, when the page reports one |
| `project_open_1h_ui_ms` | P-400: the click on File > Open project… to the second animation frame after the editor's document holds every item (the frame after the timeline drew them), median of 3 opens with P-short opened in between (`…_first_ms`, `…_max_ms`). `project_open_p5k_ui_ms` is one open of P-5K |
| `ui_command_rtt_p95_ms` | P-5K: a clip on a free video track is dragged along its own track (inside the stretch it has to itself, ending short of the right edge, where a drag toward it scrolls the timeline; the lane may be at the top or bottom edge, since a sideways drag there scrolls nothing (#262); the run fails if the clip ends on another track) at a hand's pace (the flows' `handPacedDrag`: a move every 16 ms whether or not the app keeps up) in drags of 5 s until 500 updates came back (six drags at most, so a slow app yields fewer samples; `samples` says how many); each is the app's own round trip (User Timing `cutweave.timeline.rtt`: UI, engine, patch, UI). With it: `ui_command_answer_p50_ms` and `…_p95_ms` (the engine's and the socket's share: from the WebSocket frame that carries an update to the frame that carries its response, as the DevTools protocol reports them; the rest of a round trip is the patch arriving and the editor applying it), `ui_drag_received_kb_per_update` (what the socket received per update: the responses and the events, `doc.patched` above all), `ui_drag_fps` and `ui_drag_frame_p95_ms` (the page's frame intervals during the drags) and `ui_drag_script_ms_per_update`, `ui_drag_layout_ms_per_update` (main-thread script, and style plus layout, per update, from Chromium's counters: the whole window's cost of following a drag, Inspector and bin included) |
| `ui_main_drag_*` | P-5K: a clip of the magnetic main track dragged along it the same way (issue #231), with the timeline zoomed until such a clip is 24 to 60 px wide, so the 240 px of the drag carry it past several clips and every update is a ripple. The same measurements under `ui_main_drag_rtt_*`, `…_answer_*`, `…_received_kb_per_update`, `…_fps`, `…_frame_p95_ms`, `…_frame_max_ms`, `…_script_ms_per_update` and `…_layout_ms_per_update`; the run's output says how many clips the drag reached past. It runs last (it changes the zoom) and has no budget: the architecture names no figure for it |
| `ui_main_insert_drag_*` | P-5K: a clip of another video track pressed in its own lane and carried along the magnetic main track's lane, so every update inserts it between two main-track clips and every clip after it makes room: the original case of issue #231, measured in the app at last (it was measured at the engine's socket only, as `main_insert_drag_p5k_*`). It runs at the zoom `ui_main_drag_*` left, right after it, on the clip the document holds now (not the fixture's), and it is let go where it was pressed, so the document is as before. The same measurements under `ui_main_insert_drag_rtt_*`, `…_answer_*`, `…_received_kb_per_update`, `…_fps`, `…_frame_p95_ms`, `…_frame_max_ms`, `…_script_ms_per_update` and `…_layout_ms_per_update`; the run's output says how many clips make room. Informational: the architecture names no figure for it |
| `timeline_panzoom_5000_fps` | P-5K: 20 s of wheel pan (out and back at up to 3,000 px a second, half of it zoomed out to a few hundred clips on screen) and 10 s of Ctrl+wheel zoom in and out, the events sent at a steady pace; frames divided by time, from an animation-frame loop in the page. `timeline_panzoom_5000_frame_p95_ms` is the p95 frame time; `timeline_pan_*` and `timeline_zoom_*` are the two parts; `ui_idle_fps` is the page's rate with nothing happening, the ceiling of the others |
| `app_memory_1h_mb`, `app_memory_p5k_mb` | working sets of every app process plus the engine, right after the project opened (`engine_memory_*_mb` is the engine's share, `editor_js_heap_p5k_mb` the editor's JavaScript heap) |
| `timeline.*` | the timeline renderer alone on P-5K's model with every keyframe lane open: `packages/timeline/bench` in headless Chromium, no app and no engine. A slow frame in the app with a fast one here is the app's, not the renderer's |

`app_start_ms` and `timeline_panzoom_5000_fps` are §19 rows; `project_open_1h_ui_ms`, `ui_command_rtt_p95_ms` and `timeline_panzoom_5000_frame_p95_ms` have `[[wp]]` rows; the rest is informational. The result goes to `bench-results/{machine}/{date}.ui.json` (next to the engine suite's `{date}.json`; `cargo xtask bench-check <file> [--baseline <file>]` judges it again), with the CPU, GPU, memory, window size, engine binary and media mode in `details`. `--slow N` slows the editor's main thread N times while the timeline is panned and zoomed (Chromium's CPU throttling) and writes `{date}.ui-slowed.json`: the stand-in for a slowed build, which must fail the frame budgets.

Not measured, because nothing outside the app can see it: what one panel (the Inspector, the bin) costs during a drag by itself, and the moment the canvas has drawn (the open time ends on the frame after the document arrived).

Every probe runs once on the tiny P-smoke project, with no thresholds, as `apps/desktop/e2e/flows/perf-smoke.spec.ts` in the user-flow suite (`just e2e-flows`), and the arithmetic is unit-tested (`apps/desktop/e2e/perf/result.test.ts`), so a change that breaks the suite fails the gate.

## Crash harness (WP-2J.05)

```
cargo run -p cutweave-bench -- crash --count 20 --seed 7      # 20 forced crashes, about 20 s
cargo run -p cutweave-bench -- crash --self-test              # the harness must catch a lost edit
cargo run -p cutweave-bench -- crash --points save,torn-tail --count 6 --seed 7
```

It starts a real engine process on a seeded project (a debug build, so that the engine's `CUTWEAVE_TEST_CRASH_AFTER` works) and makes it work as the app and an agent do at once: the editor's commands pipelined over `/rpc` (trims, ripple trims, splits, speed, audio, moves, keyframes, markers, sequences, imports, checkpoints, undo and redo, drags, saves) and an agent's tool calls over `/mcp`. Then it kills the engine, starts it again on the project, lets it recover and checks the result. A second engine, the reference, is never killed and gets exactly the commands the first one acknowledged, in the order of their revisions.

| Point | The engine dies |
|---|---|
| `edit` | with pipelined editor commands and an agent call in flight |
| `commit-abort` | by itself right after its Nth commit, before the reply leaves (`CUTWEAVE_TEST_CRASH_AFTER`) |
| `save` | while `project.save` runs, with edits around it |
| `autosave` | when autosave is due, 2 s after the last edit |
| `drag` | with a gesture open and live updates in it |
| `drag-commit` | with the drag's commit in flight |
| `torn-tail` | after an acknowledged edit; the journal's last record is then cut short, as a torn write |
| `recover` | with edits in flight, and again while `project.recover` replays the journal |
| `import` | while `media.import` registers a file |
| `queue` | after the export queue's pause changed |
| `export`, `proxy` | `--with-media` only: while a queued export is encoded, while a proxy is made |

A run takes every point once in a seeded order, then again. After each crash: the project opens writable (the dead engine's lock is taken over) and recovers; the recovered document is at least at the last acknowledged revision; the commands that were in flight are sent again under their request ids, and the document then equals the reference's (compared by structure, ids aside), so nothing acknowledged is lost and nothing is half applied; the checkpoints and the export queue's pause are the acknowledged ones; the document on disk is a readable project file and a save leaves no temporary file. A run ends with a save, a kill and a start that must find nothing to recover. It prints a table per point and per crash and exits 1 on the first failure, with the command to repeat it. The seed fixes the work, the crash points and the delay before each kill; where a kill lands inside the engine is up to the operating system.

`--with-media` runs the full engine (build with `--features ffmpeg`, FFmpeg bundle, GPU: use `python scripts/gpu-lock.py -- …`) on a project whose source files are made first, and adds the two points that need real jobs. After `export` both queued exports must still be queued in order and finish with their files and no partial file; after `proxy` the proxy's state must be sane and making it again must finish.

One crash at every point, and the self-test, run as ordinary tests (`crates/cutweave-bench/tests/crash.rs`, about 10 s, no GPU), so a change that breaks recovery or the harness fails `just check-affected`. Not covered here: GPU device loss (the engine has no way to inject it), recording (not built yet), power loss, and the Electron side (`apps/desktop/e2e/m1/m1-crash.spec.ts` kills the engine and the app under the UI).

## Agent evaluation (WP-2I.09)

```
ANTHROPIC_API_KEY=... cargo run -p cutweave-bench -- agent-eval     # 57 sessions with a model; costs money
cargo run -p cutweave-bench -- agent-eval --dry-run                  # the first request, nothing sent
cargo run -p cutweave-bench -- agent-eval --replay crates/cutweave-bench/tests/fixtures/agent-eval/split-and-trim.json
```

It gives a model ten editing tasks over MCP on fresh headless engines (stub media, no GPU), records every tool call, checks the final document with a deterministic checker per task and writes a dated result and report to `docs/reference/agent-eval/`. One run compares the standard tool list with the described one, a core tool with the same command through `cutweave_execute`, and one batch with several calls. It needs a key and a model, so it is never part of the gate; without `ANTHROPIC_API_KEY` it prints how to run it and exits 0. Everything else is in [docs/reference/agent-eval.md](../docs/reference/agent-eval.md).

Ten sessions written by hand, one per task, are replayed on real engines with no model and no network as an ordinary test (`crates/cutweave-bench/tests/agent_eval.rs`, about 10 s), so a change that breaks the runner, a checker or a tool the tasks use fails `just check-affected`.

## Playback benchmarks (WP-2J.03)

```
. scripts/ffmpeg/env.sh
cargo build --release -p cutweave-bench --features ffmpeg
export CUTWEAVE_BENCH_MACHINE=ref-win-igpu CUTWEAVE_GPU=integrated      # the reference configuration
python scripts/gpu-lock.py -- target/release/cutweave-bench playback    # 3 runs of 60 s: dropped frames
python scripts/gpu-lock.py -- target/release/cutweave-bench playback --scene nested3   # WP-2B.04 / #299
python scripts/gpu-lock.py -- target/release/cutweave-bench scrub       # 200 random seeks, intra 1080p and 4K long-GOP
python scripts/gpu-lock.py -- target/release/cutweave-bench sync        # flash and click; self-test first
python scripts/gpu-lock.py -- target/release/cutweave-bench sync --soak 30   # nightly: drift over 30 minutes
python scripts/gpu-lock.py -- target/release/cutweave-bench export      # 1080p H.264 speed
python scripts/gpu-lock.py -- target/release/cutweave-bench pause       # diagnostic (#271): what a pause waits for
cutweave-bench <command> --smoke        # tiny synthetic media, software renderer: seconds, meaningless numbers
```

Each command runs the full engine in the benchmark's own process (real decoders, the GPU, the transport and its render loop, the preview ring, the null audio clock) on a fresh engine per run (`--runs`, default 3), builds its project through the registered commands, and writes `bench-results/{machine}/{date}.{command}.json` in the shared result format, so `cargo xtask bench-check` judges it with no change. The source media are made with FFmpeg under `target/tmp/bench-scratch/playback/` and never committed. What each probe measures, over how many runs, and what it leaves out is in the module documentation of `crates/cutweave-bench/src/playback/`; the short version:

| Metric | How it is measured |
|---|---|
| `playback_1080p60_dropped_frames` | 3 layers of 1080p60 with animated transforms (the top two blended Screen and Multiply: stand-ins for two effects until P4 lands) and an animated caption, played from frame 0 for 60 s at full preview size (the auto quality ladder is off, or it would turn a drop into a smaller picture). **A dropped frame** is a step of the sequence's frame grid that the newest delivered frame passed without a frame having been delivered for it; it is counted from what the sink received, polling the transport every fraction of a millisecond, and cross-checked against the transport's own counter (a disagreement is reported and the larger count is used). Frames shown after a later one (`…_reversed_frames`) and a stall at the end of the run (the audio clock more than 2 frames past the newest delivered frame) are counted apart and in the stall case added. The figure is the **worst of the runs**; `…_dropped_median_frames`, `…_first_2s_frames` (start-up), `…_frame_gap_p99_ms` come with it |
| `playback_nested3_1080p30_dropped_frames` | the same count on a compound clip of a compound clip of a compound clip (4 layers in 3 nested canvases) at 1080p30 for 30 s: WP-2B.04's criterion (issue #299) |
| `scrub_proxy_p95_ms`, `scrub_4k_longgop_p95_ms` | from just before `view.seek` is sent to the first frame of that seek reaching the sink (the quarter-size scrub frame, or a cache hit), 200 seeks to distinct random frames each after the last one settled, on a 1080p30 file where every frame is a keyframe (the intra case; the engine's own proxies are not generated) and on a 4K30 file with 30-frame (1 s) GOPs and no proxy, inside §19's bound for the 4K row (keyframe intervals up to about 1.4 s with hardware decode). `scrub_4k_gop250_p95_ms` reports a 4K30 file with 250-frame (8.3 s) GOPs beside it and is not judged: §19 sends such files through proxies. Median over the runs of each run's p95; `…_worst_run_p95_ms`, `…_p50_ms` and `…_refine_p95_ms` (to the full-quality frame) come with it. The path from the sink to a lit pixel is not in it |
| `av_sync_offset_ms` | against the audio clock: the clock's position when a frame reached the sink minus the frame's start, for every frame of a 1× play of a clip with a white flash and a 1 kHz click at the start of every second (the file is decoded back with FFmpeg first and refused unless flash and click are on the same instant within 1 ms: `av_sync_reference_skew_ms`). The p95 of the absolute offset, worst run; `…_median_offset_ms`, `…_flash_median_ms`, `…_max_offset_ms`, `…_observer_gap_p99_ms` (the instrument's polling gap) come with it. Before every run a self-test injects a 60 ms display latency into the real render loop in virtual time and the detector must read it back within 5 ms (`av_sync_selftest_error_ms`); a run whose self-test fails reports nothing. `--soak 30` loops a minute-long clip for 30 minutes and reports `av_sync_drift_frames` (last minute's median offset minus the first's, in frames; `[[wp]]` row, below 1) |
| `export_1080p_h264_realtime_x` | `export.start` with `hw: "auto"` of a 30 s 1080p30 timeline with sound to the job reporting success, speed = timeline seconds / wall seconds, median of the runs. Reported under this id only when the job says a hardware encoder ran; a software export is `export_1080p_h264_sw_realtime_x` and the §19 row is then not measured |

Every command also reports `{probe}_host_jitter_ratio`: a fixed piece of arithmetic is timed 12 times before each run and the slowest over the fastest is that ratio; above 1.5 the output warns that the machine was busy and the figures must be repeated on a quiet one. **On a shared machine these are measurements of the machine as much as of the engine.**

**Where a playback frame's time goes (#311).** Each `playback` run adds a line from the transport's own counters (`PlaybackStats::timing`): how long playback frames took from the start of their render to their delivery (mean and longest), and how late the render thread started them after their deadline. A frame is dropped when the two together pass a frame period. What held this scene near 38 fps until #311 was decoding: the three layers' pictures were decoded one after another while the render thread waited (with hardware decoding about 21 ms a frame on a busy machine, against a 16.7 ms frame; about 6 ms with `CUTWEAVE_HW=off`). Behind it, the render thread's wait for the next frame ended on Windows' 15.6 ms timer tick (about 6.5 ms late on average). Playback decoders now keep six frames decoded ahead on their own threads (`DecodeOpts::read_ahead`), and the last stretch of a wait for a frame deadline is slept on a high-resolution timer.

Until #311 the scene also placed its layers and caption in pixels where positions are canvas units (1.0 = a canvas width), so the three video layers sat hundreds of canvases off screen: they were decoded every frame but culled, never composited, except for a frame or two when a swing crossed the centre. They stay on the canvas now, so the figure includes their compositing and blends. On that corrected scene a frame took about 20 ms on the iGPU, one stage after another (shared machine, jitter 1.04): waiting for the decoded pictures and building the graph about 4 ms, encoding and plane uploads about 3.6 ms, GPU work 8–13 ms (YUV→RGB conversion of the three layers 2.6–5.8 ms, compositing with the blends 4.3–6.1 ms, output 1 ms; no mips, the layers are drawn at 1.0–1.15×), readback copy 1 ms, ring write 0.6 ms. While playback keeps up, the preview now renders the next frame ahead, so the GPU works while the render thread waits; it is the same graph on the same compositor, so the pixels are the same. The iGPU shares its power budget with the CPU: on a busier machine its own work took 19–24 ms a frame, more than a frame period, and no overlap can hide that. In three interleaved pairs of 30 s runs on a busy machine (jitter 1.07–8.1) playback delivered 397–567 frames before the change and 558–862 after (more in each pair), so 1080p60 is still over budget there; #311 stays open for it, and the quiet-machine figure is still to be measured.

**The 4K row and its GOP (#311).** §19 gates the 4K long-GOP scrub at 150 ms only for keyframe intervals up to about 1.4 s (H.264) on hardware decode; longer GOPs scrub through proxies (ADR-0003). Until #311 the probe measured an 8.3 s GOP (250 frames at 30 fps), which ADR-0003 had already measured at 714–752 ms on every decoder, so the row was judged on a file it does not cover. It is now measured on 30-frame (1 s) GOPs, and the 8.3 s file is reported as `scrub_4k_gop250_p95_ms`, not judged (this applies §19; it waives nothing). A seek decodes up to a GOP from its keyframe, so the figure follows the GOP length (release build, shared machine: 736 ms with 250-frame GOPs, 194 ms with 30-frame ones). `scrub --gop N` is a diagnostic: the 4K row's file gets N-frame GOPs and the figure is reported as `scrub_4k_gop{N}_p95_ms`, never under the budget's id.

**A metric over its budget** makes the command exit 1, print `OVER BUDGET: <id> = <value>`, and write `{date}.{command}.issue.md` beside the result: the title and body of the tracking issue to file (budget, figure and samples, machine and commit, the command, what to attach). The benchmark never changes a budget; a miss is taken to the product owner, as engine start was (#232, ADR-0051). Rows scoped to the reference machines are judged only with `CUTWEAVE_BENCH_MACHINE` set to one of them.

Not built yet: the **Electron-attached variant** that reads the shared-memory ring from a real window (Playwright, and the ring reader that only exists in the crate's tests), which would add the sink-to-pixel path to every figure here, and a **loopback** A/V test on a real audio device (the engine runs on the null audio clock here, so the audio clock is what is "audible"). Both need the reference machines.

**Where the worst sync offsets sit (#329).** A maximum alone does not say whether it came from a seek or a loop's restart or from steady playback, so every sync reading also records the transport's epoch and the audio clock's generation (a change of either is a transport event: a play, a loop's restart, a seek), how long the look itself took, and the transport's own counters for that frame (render to delivery, how late its render started, frames dropped). Each run lists its five worst moments, one per second, each with the time since the last transport event and what the readings around it point to: the instrument (a slow look), a transport event (within 2 s of one), a step of the audio clock (it moved further, or less far, than the host clock), a late frame, or steady playback with nothing to blame; and it counts the frames off by more than 40 ms by the same causes. The same is in the result's `details.sync_worst`, and every reading of every run is written to `{date}.sync.trace.csv` beside the result, so a soak's worst moment can be read in context afterwards. The output also gives the observer's longest gap, which its p99 does not bound. A reading whose look spans a transport event is left out of every figure: the observer reads the frame and then the clock, so a loop's restart inside a gap of its paired the last frame of one pass with the clock of the next (a 3-minute soak on a busy machine read −59,967 ms that way before this was found).

**Pause (#271), a diagnostic.** `cutweave-bench pause` plays one 1080p30 clip with sound and pauses it 20 times per run (`--pauses N`) at moments spread over a second, sending `view.pause` into the connection's transport queue as the editor does, and times from that moment: the transport stopped (`pause_engine_stop_*`), the last frame of the pause delivered (`pause_picture_final_p95_ms`: the stop, or the paused frame rendered again at full quality when playback showed a smaller one), silence audible at the latest (`pause_audio_silent_p95_ms`: the second output callback after the stop plus the output's latency), the answer (`pause_reply_p95_ms`), and how far the paused position is past the clock at the moment it was sent (`pause_overshoot_p95_ms`). It plays on the qualities the app starts with (`auto` while playing, `full` when paused); `--quality half` holds playback at half size, which is where a pause has a frame to render again; `--audio device` plays through the system's output device, whose latency is then in the time to silence. No row of `budgets.toml` reads these: the editor's share (the key press to the command on the socket) and the page presenting the frame are not in them.

Self-tests: `cargo test -p cutweave-bench --lib playback` (the drop counter against scripted input, then the real transport in virtual time with a slow stretch: the observer's count, the transport's and the ground truth must agree; the 60 ms detector) and `cargo test -p cutweave-bench --test playback` (every command end to end at smoke scale, no FFmpeg, no GPU requirement).

## The CI gate and the trend page (WP-2J.04)

Workflow `.github/workflows/bench.yml`, tooling `tools/bench-compare/` (Python, standard library only; unit tests on sample JSON in `tools/bench-compare/fixtures/`, run by `just bench-gate-check`, which `just check` includes). Three files select and judge; thresholds stay in `budgets.toml` alone:

- `gate.toml`: which metrics the pull-request gate compares, the tolerance (15%), the noise floor per unit, which suites open a GPU, and what each reference machine's nightly run must have measured.
- `known-misses.toml`: budget misses that are understood and tracked in an issue (today the two of #311).
- `machines.toml`: now also `bench_gpu` (the `CUTWEAVE_GPU` a run on that machine pins) and `bench_device_type` (what the adapter that really opened must report).

**Two judgements, kept apart.**

| | Pull request (`bench-gate`) | Nightly (`nightly`, self-hosted reference machines) |
|---|---|---|
| Where | GitHub-hosted Linux and Windows, `CUTWEAVE_GPU=software`, machine label `ci-hosted` | `ref-*` runners, adapter pinned from `machines.toml` |
| What | engine suite (command round trip, open project, ripple, `timeline.get`) and the timeline renderer in headless Chromium | the playback, scrub, sync (and 30-minute soak), export and UI benchmarks |
| Judged against | the stored baseline of main: a gated metric more than **15% worse** (and past the unit's noise floor) fails. Exactly 15% passes. No baseline (first run, new metric, a baseline from another OS or adapter) passes and says so. A busy machine (`*_host_jitter_ratio` above 1.5) makes a regression inconclusive, not a failure. A metric that disappeared fails | `budgets.toml`, after the machine is proven |
| Budgets | never read | read |
| Output | a comment per runner on the pull request, the job summary, the job's status | annotations whose title names the offending metric (`OVER BUDGET: scrub_4k_longgop_p95_ms = 912 ms (need < 150 ms) on ref-win-igpu`) and a failed check |

**A known miss** is a row of `known-misses.toml` (id, machine, issue, ceiling, review date). While the figure is no worse than the ceiling the nightly reports `KNOWN MISS #311` as a warning and the trend page shows it amber; past the ceiling it fails (`WORSE THAN KNOWN MISS`); once it passes the budget the check says so and asks for the row to be removed. The budget is never changed to fit a miss. The pull-request gate is relative, so a metric that misses its budget passes while it does not get worse.

**A result proves its machine.** `cutweave-bench` playback, scrub, sync and export write `details.gpu` into the result: the adapter the engine actually opened (`media.capabilities`), `CUTWEAVE_GPU` as it was set, whether it rendered on the GPU, `engine.degraded`, every adapter present and the hardware encoders. The nightly refuses to judge a GPU-suite result on a reference machine unless the adapter was pinned, really opened, is not a software renderer, has the machine's device type and is the machine's own adapter (`adapter_forced`); otherwise it fails with `WRONG MACHINE` and judges nothing from that file. The label in `CUTWEAVE_BENCH_MACHINE` is never the only evidence.

**Storage.** The `bench-data` branch holds only data: `history/{series}/{date}-{commit}.{name}.json` (every stored run; a series is the machine, and for hosted runners the runner OS), `baseline/{series}/{name}.json` (main's latest, written on every push to main) and `site/index.html`. `tools/bench-compare/publish.sh` merges into it with a retry on a lost race. Every result is stamped with its run URL and runner OS (`details.ci`).

**The trend page** (`bench_compare.py trend`, artifact `bench-trend` and `site/index.html` on `bench-data`) is one self-contained HTML file. It opens with the answer (how many metrics are over budget or regressed, how many are known misses), then one card per machine: what the adapter was, the metrics that need a decision first, each with its trend, its budget line and its status, the rest collapsed.

**Nothing is downloaded while something is measured.** Setup steps install the packages, Playwright's Chromium, Electron's binary (`node -e "require('electron')"` in `apps/desktop`: Electron 45 fetches it lazily on first use, #345) and the FFmpeg bundle, and build the release binaries; `bench_compare.py preflight` then fails the job if a download is still missing. The nightly job is off until the repository variable `BENCH_REFERENCE_RUNNERS` is `true`.

## Adding a metric

1. Add the budget row (or reuse the §19 id) in `budgets.toml`; keep §19 in sync if a §19 row changes.
2. Emit `{id, value, unit, samples}` from a probe in `crates/cutweave-bench/src/probes.rs` (`run_all`); for p95 budgets report the p95. The unit must match the budget's.
3. Add a comparator test if it uses a new operator or scope rule.
