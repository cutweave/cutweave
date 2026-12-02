# Scripted-agent e2e (WP-2I.06, WP-2I.06b)

Two deterministic MCP clients (no model) edit real corpus media through
`cutweave mcp --headless --deterministic-ids 42` (or attached to a GUI engine, [The attach
run](#the-attach-run)), using tools only:

| script | what it does | call budget |
|---|---|---|
| [youtube.rs](youtube.rs) | rough cut of the Sintel trailer, B-roll insert, loudness normalize, 1080p export | 40 |
| [short.rs](short.rs) | new 9:16 sequence, manual reframe with keyframes, music with fades, Shorts export | 30 |

[main.rs](main.rs) holds the tests, [golden.rs](golden.rs) the frame signatures,
[cli.rs](cli.rs) the same edits through `cutweave exec`/`query` (parity),
[transcript.rs](transcript.rs) the generated transcript and [evidence.rs](evidence.rs) what a CI
run uploads.

## Running

```sh
just agent-e2e                                   # FFmpeg bundle + corpus required
CUTWEAVE_GPU=software just agent-e2e             # on the software adapter, as CI runs it
just agent-e2e-attach                            # the attach run against a GUI engine
CUTWEAVE_UPDATE_FIXTURES=1 just agent-e2e        # rewrite fixtures, goldens and docs/examples
```

| variable | effect |
|---|---|
| `CUTWEAVE_AGENT_E2E_REQUIRED=1` | set by the recipe: a missing FFmpeg, corpus file or `ffprobe` fails instead of skipping |
| `CUTWEAVE_GPU` | the adapter (`software`: WARP on Windows, lavapipe on Linux; default: the best one) |
| `CUTWEAVE_GPU_REQUIRED=1` | fail when the engine rendered on the CPU reference renderer (no adapter opened) |
| `CUTWEAVE_AGENT_E2E_OUT=DIR` | write the run's evidence there (relative: from the checkout's root) |
| `CUTWEAVE_AGENT_E2E_TRANSPORT` | `headless` (default) or `attach` ([The attach run](#the-attach-run)) |
| `CUTWEAVE_CORPUS_DIR` | the corpus, else `testdata/corpus` of this checkout or of the main checkout |
| `CUTWEAVE_UPDATE_FIXTURES=1` | regenerate; see [Changing a golden](#changing-a-golden) first |

On three operating systems the suite runs in [three-os.yml](../../../../.github/workflows/three-os.yml),
by hand only: `gh workflow run three-os.yml -f suite=agent -f os=all` (`os` may be `windows`,
`macos` or `linux`). The job uploads `agent-e2e-<os>`: `transcript.md`, `bytes.json`, `run.json`
(calls, budget, byte sizes, adapter, each frame's signature and distance to its golden, the
export's probe, size and fingerprint) and `summary.md`. Never the media.

## What is compared, and how

Each row says what the test compares, how strictly, and whether a value from one machine may be
compared with a value from another.

| what | compared with | how | across machines |
|---|---|---|---|
| tools called, their arguments and order | the transcript in `docs/examples/agent-session-p2.md` | exact, without the waits that found their job still running | yes: ids are seeded, the working folder is replaced by `<work>`, the transcript has no sizes, and the waits that depend on the machine's speed are left out ([Waiting for jobs](#waiting-for-jobs)) |
| number of tool calls | the budget (40 and 30) | at most, **every** call counted | yes, but a slow machine spends more of it ([Waiting for jobs](#waiting-for-jobs)) |
| final `timeline_get` (depth 2), ids replaced by their order | `tests/fixtures/agent_e2e_*_timeline.json` | exact | yes: the document has no floating-point results of rendering or decoding |
| MCP run against the same edits made with the CLI | the CLI's `timeline.get` and `item.get` | exact, ids and MCP's untrusted labels removed | no: both sides come from one run |
| a second run of each script on the same machine | the first run: calls, results, byte sizes, timeline, frame signatures, probe | exact, without the waits that found their job still running | no |
| exported file of that second run | the first run's file | byte for byte | **no, never across machines or adapters** |
| rendered frames (`render_frame`) | `tests/fixtures/agent_e2e_*_golden.json`, one set for every OS and adapter | 8x8 luma grid, at most **12/255** per cell | yes, within the tolerance |
| contact sheet | its cells and size | the B-roll is in the cells at 8 s and 16 s (exact); 10 KB to 400 KB | yes |
| loudness after `audio.normalize` | -14 LUFS | within 0.5 LU | yes |
| export, through `ffprobe` | H.264 and AAC, 1920x1080 or 1080x1920, 30 fps, the timeline's length | exact, the length within one frame (1/30 s) | yes |
| byte records (`bytes.json`: `tools/list`, each result, images) | nothing | recorded only | no: image sizes follow the pixels |
| export size and fingerprint (`run.json`) | nothing | recorded only | no; they show whether two machines happened to agree |
| the adapter that rendered (`run.json`) | with `CUTWEAVE_GPU_REQUIRED=1`: not the CPU reference renderer | present | recorded per run |

### Frames: one golden set for every OS

The golden of a frame is its coarse luma signature: the frame is decoded, split into an 8x8 grid,
and each cell's mean luma (Rec. 601, 0 to 255) is kept. A frame passes when no cell differs from
the golden by more than `TOLERANCE` = 12. The goldens were made on an NVIDIA RTX 3080 Laptop
(Vulkan) and are shared by every OS and adapter, because what can differ between machines moves
a cell by a few levels at most:

- **the adapter**: WARP (Windows CI), lavapipe (Linux CI), Metal (macOS CI) and hardware GPUs
  round the YUV-to-RGB conversion, the scaling filter and the linear-light blend differently.
  Measured on one Windows machine against the goldens, worst cell of the five frames: the RTX
  3080 (Vulkan) 0, WARP (`CUTWEAVE_GPU=software`) 0, and the CPU reference renderer (no adapter
  at all) 1, in 4 of 320 cells. An 8x8 mean over a 256x144 or 108x192 frame averages the
  rounding of a render path away;
- **the corpus**: the generated clips (`testdata/generate/*.sh`) are encoded on each machine by
  its own FFmpeg bundle, and the generators do not pin x264's thread count, on which its output
  depends; so their bytes can differ from machine to machine, by the encoder's rounding of the
  same test pattern (not measured yet: the first three-OS run's `run.json` shows it). The Sintel
  trailer is downloaded, the same bytes everywhere;
- **the JPEG encoder** of `render_frame` is the renderer's own (`cutweave_render::encode`), the
  same code on every OS.

The tolerance is wide enough for those and no wider: a frame with one cell moved by
`PERTURBATION` = 18 levels must fail ([the perturbed-frame check](#the-perturbed-frame-check)).

When a frame fails on one OS, do not change the tolerance and do not regenerate the golden to
make it pass. Read `run.json`: `luma` and `golden_luma` show which cells moved and by how much.
A whole frame shifted by a constant points at the colour pipeline (range, transfer, a missing
linear-light step); a band of cells at a picture edge at the scaling filter or a reframe; a
single cell at the clip's content (the moving element and the timestamp of `testsrc2`). Explain
the difference first. A per-OS golden is the last resort, for a difference that is understood
and harmless; it is added next to the shared one (`agent_e2e_<script>_golden.<os>.json`), with
the reason in the commit and in this section, and the shared golden stays the default.

### Exports: per machine only

Two exports of the same timeline on the same machine and adapter are byte-identical (the
deterministic test). Across adapters they are not, even on one machine: the RTX 3080 and WARP
exported different bytes of the same YouTube edit (27,444,712 and 27,443,487 bytes) while their
frame signatures were identical. Not even the CPU count may change: the same WARP export pinned
to 4 of the 16 CPUs came out 27,122,728 bytes (x264 sizes its threads to the machine). Between
operating systems the FFmpeg bundles are built separately as well. So the exported bytes are
compared only within one run on one machine; across machines the export is held to the `ffprobe`
checks: codecs, size, frame rate and length within one frame. `run.json` records each export's
size and FNV-1a fingerprint, so a match across machines could be seen; no test relies on one.

### The perturbed-frame check

`a_perturbed_frame_fails_the_golden_compare` takes each frame this machine rendered, moves one
signature cell 18 levels (the tolerance plus 6) away from its golden, by blending that cell's
pixels toward white or black, encodes it again with the renderer's JPEG encoder and requires the
golden compare to refuse it. The same frame encoded again unchanged must stay within 2 levels of
itself, so the failure is the perturbation's. It runs on every OS, on that OS's frames.

### Waiting for jobs

A wait lasts at most 60 s per call (the engine's cap on `job_wait` and `job.wait_all`), and the
scripts wait again while the job runs. How many waits a run needs is therefore the machine's
speed, not the script's: on one Windows machine the YouTube export took one wait on the RTX 3080
and three on WARP. The rules:

- The import's analysis is waited for with one `job.wait_all` (ADR-0056), not one `job_wait` per
  job, so a script spends 28 (YouTube edit) and 26 (short) calls when nothing has to be waited
  for twice.
- A wait that returned with its job still running is marked (`still_running`). It **counts toward
  the budget**, which stays 40 and 30, every call included.
- It is **left out of the transcript compare and of the second-run compare**: both are about what
  the script did and what the engine answered, and the number of extra waits differs from one
  run to the next on the same machine.
- `run.json` (`waits_while_running`) and `bytes.json` say how many there were. A budget failure
  whose excess is all such waits is the runner's speed, not a regression in the script.

Measured on a 16-core Windows machine: on the RTX 3080 no wait is repeated and the suite takes
80 s; on WARP, one test at a time as CI runs them (`RUST_TEST_THREADS=1`), the YouTube edit
repeats 2 waits (30 of 40 calls) and the short 1 (27 of 30), and the suite takes about 500 s.
Pinned to 4 CPUs, as a CI runner has, the YouTube edit repeats 3 (31 of 40) and the short 1 (27
of 30). A hosted runner's vCPUs are slower than these, so the short's budget is the tightest
margin of the three-OS run.

### The adapter on each OS

`CUTWEAVE_GPU` picks the adapter (`crates/cutweave-render/src/gpu/mod.rs`): `software` takes
the first adapter wgpu reports as a CPU device, `auto` (the default) the best hardware one.
`CUTWEAVE_GPU_REQUIRED=1` fails a run that rendered on the CPU reference renderer, the engine's
last fallback when no adapter opens.

| OS (CI runner) | `CUTWEAVE_GPU` | renders on |
|---|---|---|
| Windows (`windows-latest`) | `software` | WARP, the Microsoft Basic Render Driver (dx12, `Cpu`); measured here |
| Linux (`ubuntu-24.04`) | `software` | lavapipe (Vulkan, `Cpu`) from `mesa-vulkan-drivers`, installed by the job |
| macOS (`macos-latest`, arm64) | `auto` | Metal on the virtual machine's GPU, if the runner exposes one |

macOS has no software rasterizer wgpu can use (`software` finds no adapter there), so its job
renders with Metal, not in software. Whether the hosted runner exposes a Metal device is not
established: the one recorded probe (`gpu-probe (macos-latest)`, CI run 45071858433) printed
nothing for `system_profiler SPDisplaysDataType`, and the repository has no wgpu adapter list
from that runner. The first three-OS run settles it: `run.json` names the adapter, and with
`CUTWEAVE_GPU_REQUIRED=1` a runner without one fails instead of passing on the CPU renderer
(whose frames would pass the goldens, see above).

## Known limits

- **macOS does not render in software** (#356 asks for software rendering on every OS): it uses
  Metal when the runner has it, see [The adapter on each OS](#the-adapter-on-each-os).
  **Since filed (#423)**
- **The attach run has no desktop app in it.** It attaches to a GUI-mode engine started the way
  the app starts it, not to an engine whose Electron window is open, so the app's own clients
  (the preview, the timeline's live updates) are not running beside the agent.
  **Since filed (#425)**

## The attach run

`just agent-e2e-attach` runs the same scripts over the attach transport: each script starts
`cutweave engine` in GUI mode (its UI credential on stdin, as the desktop app starts it; seeded
ids with `--i-know-this-is-a-test`; `CUTWEAVE_AUDIO=null`), and the agent is `cutweave mcp
--attach` to that engine through its run-file, so it edits the document an editor would show.
Every test runs, against the same fixtures and goldens; the evidence goes to
`target/agent-e2e-attach/` (`run.json` has `"transport": "attach"`), to compare with a CI run's.
It is run by hand only, never on a schedule, and `CUTWEAVE_UPDATE_FIXTURES` refuses it: the
fixtures come from the headless transport.

One difference is expected and allowed: the attached proxy lists two more tools,
`engines_list` and `engine_attach` (35 instead of 33, 33,798 bytes of `tools/list` instead of
33,177), so the attach transcript is compared with the headless one call by call, without the
"`tools/list` offered N tools" count. Measured on the RTX 3080: the same 28 and 26 calls, the
same result bytes call for call, frame distance 0, and the same export bytes as the headless run
on that adapter.

## Changing a golden

`CUTWEAVE_UPDATE_FIXTURES=1` rewrites the goldens with the frames of the machine it runs on.
Regenerate the timeline fixtures and the transcript with it when the MCP output changes, then
check `git diff tests/fixtures/agent_e2e_*_golden.json`: a golden changes only with a reason (the
picture really changed), stated in the commit, never to make another OS pass.
