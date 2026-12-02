# Scripted-agent e2e (WP-2I.06, WP-2I.06b)

Two deterministic MCP clients (no model) edit real corpus media through
`cutweave mcp --headless --deterministic-ids 42`, using tools only:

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
CUTWEAVE_UPDATE_FIXTURES=1 just agent-e2e        # rewrite fixtures, goldens and docs/examples
```

| variable | effect |
|---|---|
| `CUTWEAVE_AGENT_E2E_REQUIRED=1` | set by the recipe: a missing FFmpeg, corpus file or `ffprobe` fails instead of skipping |
| `CUTWEAVE_GPU` | the adapter (`software`: WARP on Windows, lavapipe on Linux; default: the best one) |
| `CUTWEAVE_GPU_REQUIRED=1` | fail when the engine rendered on the CPU reference renderer (no adapter opened) |
| `CUTWEAVE_AGENT_E2E_OUT=DIR` | write the run's evidence there (relative: from the checkout's root) |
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
| tools called, their arguments and order | the transcript in `docs/examples/agent-session-p2.md` | exact | yes: ids are seeded, the working folder is replaced by `<work>`, and the transcript has no sizes |
| number of tool calls | the budget (40 and 30) | at most | yes (see [Waiting for jobs](#waiting-for-jobs)) |
| final `timeline_get` (depth 2), ids replaced by their order | `tests/fixtures/agent_e2e_*_timeline.json` | exact | yes: the document has no floating-point results of rendering or decoding |
| MCP run against the same edits made with the CLI | the CLI's `timeline.get` and `item.get` | exact, ids and MCP's untrusted labels removed | no: both sides come from one run |
| a second run of each script on the same machine | the first run: calls, results, byte sizes, timeline, frame signatures, probe | exact | no |
| exported file of that second run | the first run's file | byte for byte | **no, never across machines** |
| rendered frames (`render_frame`) | `tests/fixtures/agent_e2e_*_golden.json`, one set for every OS and adapter | 8x8 luma grid, at most **12/255** per cell | yes, within the tolerance |
| contact sheet | its cells and size | the B-roll is in the cells at 8 s and 16 s (exact); 10 KB to 400 KB | yes |
| loudness after `audio.normalize` | -14 LUFS | within 0.5 LU | yes |
| export, through `ffprobe` | H.264 and AAC, 1920x1080 or 1080x1920, 30 fps, the timeline's length | exact, the length within one frame (1/30 s) | yes |
| byte records (`bytes.json`: `tools/list`, each result, images) | nothing | recorded only | no: image sizes follow the pixels |
| export size and fingerprint (`run.json`) | nothing | recorded only | no; they show whether two machines happened to agree |

### Frames: one golden set for every OS

The golden of a frame is its coarse luma signature: the frame is decoded, split into an 8x8 grid,
and each cell's mean luma (Rec. 601, 0 to 255) is kept. A frame passes when no cell differs from
the golden by more than `TOLERANCE` = 12. The goldens were made on an NVIDIA RTX 3080 Laptop
(Vulkan) and are shared by every OS and adapter, because what can differ between machines moves
a cell by a few levels at most:

- **the adapter**: WARP (Windows CI), lavapipe (Linux CI), Metal (macOS CI) and hardware GPUs
  round the YUV-to-RGB conversion, the scaling filter and the linear-light blend differently.
  Measured on one Windows machine against the goldens: the RTX 3080 (Vulkan) 0, WARP
  (`CUTWEAVE_GPU=software`) MEASURED_WARP, the CPU reference renderer MEASURED_CPU (worst cell, of
  255);
- **the corpus**: the generated clips (`testdata/generate/*.sh`) are encoded on each machine by
  its FFmpeg bundle, and x264's output follows the number of threads, so their bytes differ while
  their pictures stay within a level or two; the Sintel trailer is downloaded, the same bytes
  everywhere;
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

Two exports of the same timeline on the same machine are byte-identical (the deterministic test).
Nothing shows that Windows, macOS and Linux produce the same bytes: the FFmpeg bundles are built
per OS, x264's output depends on its thread count, and the frames come from different adapters.
So the exported bytes are compared only within one machine. Across machines the export is held
to the `ffprobe` checks: codecs, size, frame rate and length within one frame. `run.json`
records each export's size and FNV-1a fingerprint, so a match across machines can be seen; no
test relies on one.

### The perturbed-frame check

`a_perturbed_frame_fails_the_golden_compare` takes each frame this machine rendered, moves one
signature cell 18 levels (the tolerance plus 6) away from its golden, by blending that cell's
pixels toward white or black, encodes it again with the renderer's JPEG encoder and requires the
golden compare to refuse it. The same frame encoded again unchanged must stay within 2 levels of
itself, so the failure is the perturbation's. It runs on every OS, on that OS's frames.

### Waiting for jobs

`job_wait` waits at most 60 s per call (the engine's cap), and the scripts call it again while a
job runs. A machine slow enough that an analysis or an export outlasts 60 s therefore makes more
calls: the transcript and the second-run comparison then differ by a repeated `job_wait`, and the
budgets (35 of 40 and 29 of 30 calls on a fast machine) shrink. On the Windows machine the
whole suite takes about MEASURED_SECONDS s and no wait is repeated. A CI failure that is only an
extra `job_wait` is the runner's speed, not a regression; the `job_waits` count in `run.json`
shows it.

## Changing a golden

`CUTWEAVE_UPDATE_FIXTURES=1` rewrites the goldens with the frames of the machine it runs on.
Regenerate the timeline fixtures and the transcript with it when the MCP output changes, then
check `git diff tests/fixtures/agent_e2e_*_golden.json`: a golden changes only with a reason (the
picture really changed), stated in the commit, never to make another OS pass.
