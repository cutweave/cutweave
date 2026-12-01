# Spike S6 — HTML motion graphics with a transparent background, rendered over video

> **Throwaway spike.** Its own npm folder (own lockfile, never part of the pnpm workspace), never
> imported by `crates/`, `packages/` or `apps/`. Only the findings carry forward. Architecture:
> §12 (compositions), §7 (media, proxies, caches), §14 and §18 (MCP, security), §21 (licences).
> Decision it feeds: [ADR-0054](../../docs/adr/0054-html-motion-graphics-in-a-sandboxed-headless-chromium.md)
> (Proposed), which amends [ADR-0012](../../docs/adr/0012-compositions-runtime.md)'s rejection of a
> headless browser for this one use.

## Verdict

**HTML motion graphics work as an offline, cached, sandboxed layer; not as a playback-time
runtime.** Each of ADR-0012's four objections to a headless browser was measured:

| Objection (ADR-0012) | Measured here | Verdict |
|---|---|---|
| Heavy | Capture 11-17 fps at 1080p and 4-5 fps at 4K for a lower third or a chart (19-44 and 10-15 fps with Chrome's fast PNG path), 1.7-2.6 / 0.7-1.3 fps for a 450-element scene; 0.2-0.5 s to start; 240-840 MB (chrome-headless-shell) or 620-1,800 MB (Electron) per renderer; a 128 MB download where Electron is not installed | Too slow for live playback, fine for rendering into a cache like a proxy |
| Non-deterministic | With a virtual clock, seeded RNG and primed timelines: **byte-identical across processes** (0 of 150 frames differ). In a shuffled order the lower third and the chart are identical too with whole-tile raster; the heavy scene's intro is not (up to 46 of 150 frames), so the cache is rendered in fixed in-order parts, which are identical (0 of 30 frames differ) | Deterministic by construction; order-dependent pages are detectable |
| No sandbox guarantees | 46 planted escapes: **nothing reached the canary** with all layers on; runaway pages ended at the watchdogs' limits (2 s per frame, 3 s to load) or at the memory limit; but WebRTC, WebSocket and preconnect each slipped past one layer | Holds with defence in depth plus OS limits (to be built) |
| Unavailable in headless mode | chrome-headless-shell needs no display; the same CDP driver also drives Electron's Chromium, pixel-identical at 1080p | Solved by one driver, two executables |

Headline numbers:

- **Alpha:** every capture path gives **straight alpha with an exact alpha channel and no dark
  fringes**; FFmpeg's straight `overlay` reproduces the browser's own composite within 2 levels
  (PSNR 57-63 dB). HyperFrames' claims that BeginFrame drops alpha and that the fast PNG path
  crushes it did **not** reproduce here. Pages that use `backdrop-filter` cannot be precomposed,
  and blending in linear light instead of sRGB moves soft edges by up to 73 levels.
- **Recommended renderer:** one CDP driver over a pipe, `Page.captureScreenshot` with the fast PNG
  path and whole-tile software raster; Electron's Chromium in desktop installs (no download,
  already shipped), chrome-headless-shell fetched on first use elsewhere. Not Electron's own
  `capturePage` / `paint` (frames not reliably the one asked for, or opaque). BeginFrame is faster but only in
  chrome-headless-shell and keeps more history.
- **Recommended intermediate:** the PNG frames Chrome already produces (fast PNG path), stream-copied into
  intra-only MOV parts: lossless, no second encode, any frame decodable on its own, 0.14-3.5 GB per
  minute at 1080p for these samples with the default PNG path (the fast path writes 12-62 % more). ProRes 4444 (2.3-5.7× larger and lossy here) and VP9 alpha
  (tiny but up to 49 levels off in alpha) are export formats, not the cache.


## What it does

```text
compositions/<name>/index.html  (HyperFrames format: data-composition-id root, timed elements with
   │                             data-start / data-duration / data-track-index, class="clip",
   │                             one paused GSAP timeline in window.__timelines; or CSS / SVG)
   ▼
renderer process, one of:
   (a) chrome-headless-shell 158 (Chrome for Testing), CDP over --remote-debugging-pipe
       capture: Page.captureScreenshot  or  HeadlessExperimental.beginFrame
   (b) Electron 45.4.1's Chromium 156, offscreen transparent window
       capture: webContents.capturePage, the 'paint' event, or (b') the same CDP driver as (a)
   │   every request ──► Fetch interception / protocol.handle ──► src/serve.mjs:
   │                      only https://gfx.cutweave.invalid/<path> from the composition's folder
   │   src/runtime.js injected before the page's own scripts (every frame of the page):
   │      virtual clock (Date, performance.now, rAF, timers), seeded Math.random/crypto,
   │      clip visibility from data-start/data-duration, GSAP timelines seeked, CSS/WAAPI
   │      animations paused and seeked, WebRTC removed
   ▼
renderFrame(n) ─► capture ─► straight-alpha RGBA PNG ─► (FFmpeg) ProRes 4444 / VP9 / FFV1 / PNG
```

Files: [`src/runtime.js`](src/runtime.js) (frame runtime), [`src/serve.mjs`](src/serve.mjs)
(what a page may load), [`src/render-chrome.mjs`](src/render-chrome.mjs) (CDP driver, both
binaries), [`src/electron-main.mjs`](src/electron-main.mjs) + [`src/render-electron.mjs`](src/render-electron.mjs)
(Electron offscreen), [`src/electron-cdp-host.mjs`](src/electron-cdp-host.mjs) (Electron as a CDP
target), [`src/proctree.py`](src/proctree.py) (process-tree memory sampler and memory watchdog),
[`src/bench.mjs`](src/bench.mjs), [`src/extras.mjs`](src/extras.mjs), [`src/sandbox.mjs`](src/sandbox.mjs),
[`src/hf-reference.mjs`](src/hf-reference.mjs), and the analysis in [`analysis/`](analysis/).

## How to run

```sh
cd spikes/s6-html-graphics
npm install                        # own lockfile; @puppeteer/browsers, gsap, hyperframes (reference)
node src/install-browser.mjs       # chrome-headless-shell (Chrome for Testing) into .bin/ (git-ignored)
mkdir -p .bin/fonts && curl -sSL -o .bin/fonts/Inter-Variable.ttf \
  "$(sed -n 's/^url = "\(.*Inter%5Bopsz.*\)"/\1/p' ../../assets/fonts/manifest.toml)"   # then check its sha256
node src/prepare-comps.mjs         # copies GSAP and Inter into each composition's git-ignored vendor/

node src/render-chrome.mjs   --comp lower-third --mode screenshot|beginframe [--scale 2] [--out DIR]
node src/render-chrome.mjs   --comp lower-third --binary electron        # same driver, Electron's Chromium
node src/render-electron.mjs --comp lower-third --mode capture|paint [--scale 2] [--out DIR]
#   common: --frames all|a-b|1,5 --order forward|reverse|shuffle --encode prores|vp9|ffv1 --gpu
#           --json FILE --whole-tile --fast-png --no-prime --underlay frame.png

# Heavy runs take the machine's GPU lock in short pieces (one renderer, size and composition per
# call, a few minutes at most) so other sessions' gates can slot in between. From the repo root:
S=spikes/s6-html-graphics
for j in $(node $S/src/bench.mjs --set all --list); do                 # results/raw/bench-*.json
  python scripts/gpu-lock.py -- node $S/src/bench.mjs --set all --only $j; done
python scripts/gpu-lock.py -- node $S/src/extras.mjs --only tile --renderer "chrome screenshot" --comp heavy
#   (likewise per renderer and composition for --only preview|clock|pool|fastpng|tile)
python $S/analysis/alpha.py --render                                  # software; then the GPU variants:
python scripts/gpu-lock.py -- python $S/analysis/alpha.py --render --gpu
python scripts/gpu-lock.py -- python $S/analysis/encode.py --render heavy 2 --frames 0-74
python scripts/gpu-lock.py -- python $S/analysis/encode.py --encode heavy 2 prores4444
python scripts/gpu-lock.py -- node $S/src/hf-reference.mjs --comps heavy --formats mov --workers 1
node $S/src/sandbox.mjs && python $S/analysis/sandbox_table.py         # results/sandbox.json
python $S/analysis/summarize.py; python $S/analysis/extras_table.py   # results/bench.json, extras.json
python $S/analysis/encode.py --table; python $S/analysis/hf_check.py   # results/encode.json, hf-reference.json
```

The analysis scripts need NumPy and Pillow (not installed by this folder).

Generated frames, videos, the browser and npm packages stay in git-ignored `out/`, `.bin/`,
`node_modules/` and `compositions/*/vendor/`. Committed: the code, the compositions, `results/*.json`
(numbers) and a few small crops in `results/crops/`.

## Results (INFORMAL: Windows 11 26200 dev laptop, Ryzen 9 5900HX, RTX 3080 Laptop; shared)

**Caveat:** other agents ran gates and e2e suites on the same machine during most runs (the heavy
runs went through `scripts/gpu-lock.py`, one at a time, but CPU was shared). Treat speeds as
±20 %. Versions: chrome-headless-shell **158.0.8127.88** (Chrome for Testing, win64), Electron
**45.4.1** (Chromium **156.0.8078.100**), FFmpeg **n8.1** (BtbN GPL shared, the repo bundle),
GSAP 3.15.1, HyperFrames CLI 0.10.4, Node 24. Software raster unless a row says GPU. 4K means the
1920 × 1080 page rendered at device scale 2 (3840 × 2160). Each composition is 5 s at 30 fps
(150 frames); the heavy scene at 4K renders frames 0-59.

### The three sample compositions

| Composition | What | Animation | Elements |
|---|---|---|---|
| [`lower-third`](compositions/lower-third/index.html) | Gradient panel at 0.86-0 alpha, soft shadow, name and title, a pulsing tag, blur-in text | GSAP timeline | 15 |
| [`chart`](compositions/chart/index.html) | Glass card, six SVG bars with a gradient fill, a drawn line, dots, a callout and a pulse ring | CSS animations on SVG and HTML (22) | 48 |
| [`heavy`](compositions/heavy/index.html) | 320 radial-gradient particles (a third blurred, some glowing), a `backdrop-filter` glass panel, gradient-clipped title split per letter with drop shadows, 64 chips with shadows, SVG rings | GSAP, about 450 tweens; layout from seeded `Math.random` | 412 |

All three are in HyperFrames' format and render in HyperFrames' own CLI unchanged (below).

### Speed

Capture fps (seek plus capture, frames kept in memory) / end-to-end fps (process spawn to a
finished ProRes 4444 file, frames piped into FFmpeg), software raster:

| Renderer | Lower third 1080p | Chart 1080p | Heavy 1080p | Lower third 4K | Chart 4K | Heavy 4K |
|---|---|---|---|---|---|---|
| chrome-headless-shell, `captureScreenshot` | 11.07 / 10.26 | 11.36 / 10.15 | 1.66 / 1.67 | 3.91 / 3.7 | 4.16 / 3.71 | 0.68 / 0.68 |
| chrome-headless-shell, BeginFrame | 16.73 / 14.38 | 17.21 / 14.73 | 2.4 / 2.39 | 4.63 / 4.15 | 5.15 / 4.41 | 1.02 / 0.96 |
| Electron's Chromium, same CDP driver, `captureScreenshot` | 16.05 / 14.01 | 15.5 / 12.87 | 2.05 / 1.96 | 3.64 / 3.88 | 4.3 / 3.63 | 0.79 / 0.75 |
| Electron, `capturePage` | 16.37 / 13.25 | 15.62 / 13.12 | 2.61 / 2.72 | 5.1 / 3.76 | 5.21 / 3.79 | 1.25 / 0.94 |
| Electron, `paint` event | 21.64 / - (no alpha) | | | | | |

| Renderer | Cold start, ms (spawn to first frame seekable) | Capture p50, ms: lower third 1080p / 4K | Peak working set of the process tree, MB: 1080p / 4K |
|---|---|---|---|
| chrome-headless-shell, `captureScreenshot` | 175-291 | 91 / 265 | 238-572 / 393-842 |
| chrome-headless-shell, BeginFrame | 243-292 | 60 / 225 | 246-471 / 343-767 |
| Electron's Chromium, same CDP driver, `captureScreenshot` | 278-389 | 62 / 284 | 617-736 / 1243-1552 |
| Electron, `capturePage` | 278-464 | 57 / 191 | 690-894 / 1570-1815 |

- **About 11-17 fps at 1080p and 4-5 fps at 4K for ordinary graphics; 1.7-2.6 fps and 0.7-1.3 fps
  for the heavy scene.** A 5 s lower third is ready in 10-15 s at 1080p in one process.
- **The capture, not the page, is the cost:** seeking (running the frame runtime and GSAP) takes
  1-5 ms at the median on the CDP paths (up to 20 ms where the Electron harness also waits for a
  paint); capture takes 57-91 ms at 1080p, most of it rasterising and PNG-encoding 8 MB of RGBA.
- **BeginFrame is 1.5× faster than `captureScreenshot`** in chrome-headless-shell (17 vs 11 fps at
  1080p), with the same pixels at 1080p (20 of 20 sampled lower-third and heavy frames identical;
  one chart frame differs in 12 pixels). **The same `captureScreenshot` is as fast as
  BeginFrame when the browser is Electron** (16 fps): chrome-headless-shell's screenshot path is the
  slow one, not the protocol.
- **End-to-end is 81-93 % of capture speed at 1080p:** the FFmpeg ProRes encode runs alongside.
  At 4K ProRes encoding and PNG decoding cost more (end-to-end 3.6-4.4 fps).
- **Cold start is a quarter to half a second** to the first frame being seekable (175-290 ms
  chrome-headless-shell, 280-460 ms Electron), so a pool is cheap to start; memory per renderer is
  240-840 MB for chrome-headless-shell and 620-1,800 MB for Electron.

**With the GPU on** (chrome-headless-shell without `--disable-gpu`; Electron with hardware
acceleration), capture fps, determinism and agreement with software:

| Renderer, GPU on | Lower third 1080p | Heavy 1080p | Lower third 4K | Heavy 4K | Heavy 1080p, two processes | vs software chrome-headless-shell, heavy 1080p |
|---|---|---|---|---|---|---|
| chrome-headless-shell, `captureScreenshot` | 11.56 | 2.04 | 4.68 | 0.86 | 0 / 150 differ | 10 / 10 identical |
| chrome-headless-shell, BeginFrame | 16.6 | 2.47 | 4.44 | 0.96 | 0 / 150 differ | 10 / 10 identical |
| Electron, `capturePage` | 12.13 | 3.01 | 4.62 | 1.59 | 35 / 150 differ | 1 / 10 identical |
| Electron, `paint` event | 19.69 | 3.79 | 6.43 | 1.91 | 24 / 150 differ | 0 / 10 identical (2 empty files) |

- chrome-headless-shell gave **the same pixels as software at about the same speed**: GPU raster
  was apparently not in use (not investigated further).
- Electron with hardware acceleration was faster on the heavy scene (3.0 vs 2.6 fps at 1080p,
  1.6 vs 1.25 at 4K) but **not deterministic across processes** (35 of 150 heavy frames differ),
  and its `paint` event wrote empty frames. The GPU path is not usable for a cache that must be
  reproducible; software raster is the default.


**Chrome's fast PNG path** (`optimizeForSpeed: true` on `captureScreenshot` and on BeginFrame's
screenshot), frames 30-89, same process order:

| Capture | Composition | Size | Default PNG fps (p50 ms) | `optimizeForSpeed` PNG fps (p50 ms) |
|---|---|---|---|---|
| screenshot | lower-third | 1080p | 10.52 (98) | 19.25 (49) |
| screenshot | chart | 1080p | 10.86 (90) | 19.05 (49) |
| screenshot | heavy | 1080p | 1.73 (567) | 2.9 (332) |
| screenshot | lower-third | 4K | 4.32 (228) | 9.66 (98) |
| beginframe | lower-third | 1080p | 16.69 (58) | 44.5 (21) |
| beginframe | chart | 1080p | 19.81 (49) | 38.17 (25) |
| beginframe | heavy | 1080p | 2.59 (395) | 5.95 (164) |
| beginframe | lower-third | 4K | 5.01 (194) | 14.56 (65) |

- **It is 1.7-2.9× faster and gives the same pixels:** 9 of 9 sampled frames byte-identical to the
  default PNG path (decoded), and the calibration page's alpha is exact. HyperFrames' note that it
  "crushes real alpha values" did not reproduce on this build. With it, BeginFrame reaches 44 fps
  at 1080p and 15 fps at 4K for a lower third.

**Preview size** (device scale 0.5, 960 × 540 frames from the same 1080p page), capture fps:

| Renderer | Lower third, 960 x 540 | Heavy, 960 x 540 |
|---|---|---|
| chrome-headless-shell, `captureScreenshot` | 19.05 fps (50 ms) | 5.52 fps (196 ms) |
| chrome-headless-shell, BeginFrame | 61.57 fps (16 ms) | 9.52 fps (116 ms) |
| Electron's Chromium, CDP `captureScreenshot` | 39.48 fps (25 ms) | 6.67 fps (162 ms) |
| Electron, `capturePage` | 48.94 fps (16 ms) | 7.9 fps (132 ms) |

**A pool of renderer processes** on disjoint frame chunks (wall clock for all 150 frames, spawn
included; the machine was shared, so these vary run to run):

| Renderer | Composition | 1 process | 2 processes | 4 processes |
|---|---|---|---|---|
| chrome-headless-shell, `captureScreenshot` | lower-third | 7.44 fps (20.2 s) | 14.37 fps (10.4 s) | 26.05 fps (5.8 s) |
| chrome-headless-shell, `captureScreenshot` | heavy | 1.41 fps (106.4 s) | 2.11 fps (71 s) | 2.79 fps (53.8 s) |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 5.92 fps (25.4 s) | 3.57 fps (42 s) | 25.45 fps (5.9 s) |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 1.37 fps (109.6 s) | 3.27 fps (45.8 s) | 5.39 fps (27.8 s) |

- A lower third scales almost linearly to 4 processes (7 → 26 fps). The heavy scene does not
  (1.4 → 2.8-5.4 fps): software raster already uses several cores per process. The Electron
  2-process lower-third row was disturbed by another session's gate and not repeated.


### Determinism

Every frame's PNG hashed; a second process renders the same frames; a third renders them in a
seeded shuffled order. Software raster, frame runtime with timeline priming (see below):

| Renderer | Composition | Size | Two processes (frames differing / compared) | Shuffled order (differing / compared) |
|---|---|---|---|---|
| chrome-headless-shell, BeginFrame | chart | 1080p | 0 / 150 | 71 / 150 (first: [16, 17, 18, 19, 20, 21, 22, 23]) |
| chrome-headless-shell, BeginFrame | chart | 4k | - | 142 / 150 (first: [4, 6, 7, 8, 10, 11, 13, 15]) |
| chrome-headless-shell, BeginFrame | heavy | 1080p | 0 / 150 | 47 / 150 (first: [1, 2, 3, 4, 5, 6, 7, 8]) |
| chrome-headless-shell, BeginFrame | heavy | 4k | - | 55 / 60 (first: [1, 2, 3, 4, 5, 6, 7, 8]) |
| chrome-headless-shell, BeginFrame | lower-third | 1080p | 0 / 150 | 96 / 150 (first: [26, 29, 31, 32, 33, 34, 36, 37]) |
| chrome-headless-shell, BeginFrame | lower-third | 4k | - | 95 / 150 (first: [26, 29, 31, 32, 33, 34, 36, 38]) |
| chrome-headless-shell, `captureScreenshot` | chart | 1080p | 0 / 150 | 0 / 150 |
| chrome-headless-shell, `captureScreenshot` | chart | 4k | - | 5 / 150 (first: [26, 30, 74, 96, 132]) |
| chrome-headless-shell, `captureScreenshot` | heavy | 1080p | 0 / 150 | 46 / 150 (first: [1, 2, 3, 4, 5, 6, 7, 8]) |
| chrome-headless-shell, `captureScreenshot` | heavy | 4k | - | 32 / 60 (first: [24, 25, 26, 27, 28, 29, 30, 31]) |
| chrome-headless-shell, `captureScreenshot` | lower-third | 1080p | 0 / 150 | 91 / 150 (first: [29, 31, 33, 38, 43, 44, 45, 46]) |
| chrome-headless-shell, `captureScreenshot` | lower-third | 4k | - | 0 / 150 |
| Electron, `capturePage` | chart | 1080p | 0 / 150 | 73 / 150 (first: [1, 3, 16, 17, 18, 19, 20, 21]) |
| Electron, `capturePage` | chart | 4k | - | 149 / 150 (first: [1, 2, 3, 4, 5, 6, 7, 8]) |
| Electron, `capturePage` | heavy | 1080p | 19 / 150 (first: [6, 8, 11, 14, 18, 22, 31, 37]) | 149 / 150 (first: [1, 2, 3, 4, 5, 6, 7, 8]) |
| Electron, `capturePage` | heavy | 4k | - | 58 / 60 (first: [1, 2, 3, 4, 6, 7, 8, 9]) |
| Electron, `capturePage` | lower-third | 1080p | 0 / 150 | 96 / 150 (first: [26, 29, 31, 32, 33, 34, 36, 37]) |
| Electron, `capturePage` | lower-third | 4k | - | 116 / 150 (first: [9, 15, 16, 19, 20, 21, 22, 23]) |
| Electron's Chromium, CDP `captureScreenshot` | chart | 1080p | 0 / 150 | 0 / 150 |
| Electron's Chromium, CDP `captureScreenshot` | chart | 4k | - | 0 / 150 |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 1080p | 0 / 150 | 76 / 150 (first: [32, 36, 38, 42, 43, 44, 45, 48]) |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 4k | - | 32 / 60 (first: [24, 25, 26, 27, 28, 29, 30, 31]) |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 1080p | 1 / 150 (first: [36]) | 91 / 150 (first: [29, 31, 33, 38, 43, 44, 45, 46]) |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 4k | - | 92 / 150 (first: [29, 31, 33, 34, 38, 43, 44, 45]) |

The frame runtime ([`src/runtime.js`](src/runtime.js)) drives `Date`, `Date.now`,
`performance.now`, `requestAnimationFrame`, `setTimeout` and `setInterval` from the frame number
(no wall clock anywhere: `clock.main-frame` in the sandbox table reads 166 ms at frame 5), reseeds
`Math.random` and `crypto.getRandomValues` per (seed, frame), and seeks GSAP timelines and every
CSS / Web Animation. With that:

- **Across processes, frames are byte-identical** for chrome-headless-shell (both capture paths)
  and for the CDP driver on Electron: 0 of 150 frames differ for each composition (one frame once
  on Electron). Electron's own `capturePage` is not: up to 19 of 150 heavy frames differ, and its
  frames are sometimes incomplete (see the cross-renderer table).
- **In a shuffled order, frames are not all identical.** Three causes, two of them fixed here:
  1. *GSAP initialises a tween the first time the playhead reaches it* and calls function-based
     values (`opacity: () => Math.random()`) then, so the first frame rendered decides them.
     Unprimed, 149 of 150 heavy frames and 91 of 150 lower-third frames differed (1,000,000
     pixels, up to 170 levels, in the heavy scene). **Priming** (play every timeline to its end and
     back once at load, under a fixed seed) makes reverse order byte-identical; it is the default.
  2. *Partial raster*: Chrome repaints only the damaged part of a tile and keeps the rest from
     earlier frames, so edges depend on history (the lower third's panel corner: 5 pixels, up to 13
     levels, on most frames). **Whole-tile raster** (`--disable-partial-raster`, what HyperFrames
     uses) removes it: shuffled lower third and chart 0 of 150 frames different with
     `captureScreenshot` on both executables, at no cost in chrome-headless-shell (whole-tile
     table below). BeginFrame keeps more history: its chart differs under shuffle even though
     its CSS animations are paused and seeked (71 of 150 frames with partial raster).
  3. *Composited layers keep history*: the heavy scene's intro (letters flipped in 3D while
     blurred, 320 blurred particles scaling up) still differs on 9-45 of 150 frames after both
     fixes, by up to 255 levels over up to 82,000 pixels; removing `will-change` and GSAP's
     `force3D` did not help. A pulsing tag in the lower third differs once with BeginFrame.
- **So the cache must not depend on render order:** render a graphic in fixed parts (say 60
  frames), each part from its first frame in order in a fresh page, whoever renders it. Measured:
  frames 30-59 of the heavy scene, rendered that way by two processes, 0 of 30 differ; seeking
  inside a part is what is not.
  Validation flags pages like the heavy scene (forward vs a shuffled sample) so the preview does
  not jump to a frame inside a part out of order.
- **Time-derived animation is seek-safe; state carried between frames is not** (the clock trial
  below). The rule for authors (and for validation): derive everything from the frame time; no
  `requestAnimationFrame`-integrated state, no timers, no workers.
- **Workers escaped the virtual clock** (real `Date.now()`, unseeded `Math.random()`); CSP now
  refuses them. A same-origin `about:blank` iframe gets the runtime.
- **4K must use a real device scale, not an emulated one.** `Emulation.setDeviceMetricsOverride`
  at scale 2 (screenshot rows) and a real scale 2 (`--force-device-scale-factor` for BeginFrame,
  `zoomFactor` in Electron) give different pixels: large shadows and scaled layers differ, up to
  3.8 M pixels on the heavy scene. The two real-scale paths agree (Electron CDP vs BeginFrame:
  14 of 15 sampled 4K frames byte-identical). BeginFrame ignores the emulated scale altogether
  (it returned 1920 × 1080).

Every 15th frame against chrome-headless-shell's `captureScreenshot`, software (the 4K rows compare a real scale with the emulated one, see above):

| Renderer | Composition | Size | Identical frames vs Chrome screenshot (software) | Max channel diff | Max pixels differing |
|---|---|---|---|---|---|
| chrome-headless-shell, BeginFrame | chart | 1080p | 9 / 10 | 21 | 12 |
| chrome-headless-shell, BeginFrame | chart | 4k | 1 / 10 | 255 | 668418 |
| chrome-headless-shell, BeginFrame | heavy | 1080p | 10 / 10 | 0 | 0 |
| chrome-headless-shell, BeginFrame | heavy | 4k | 1 / 10 | 255 | 3802345 |
| chrome-headless-shell, BeginFrame | lower-third | 1080p | 10 / 10 | 0 | 0 |
| chrome-headless-shell, BeginFrame | lower-third | 4k | 3 / 10 | 255 | 20365 |
| Electron, `capturePage` | chart | 1080p | 8 / 10 | 255 | 684644 |
| Electron, `capturePage` | chart | 4k | 1 / 10 | 255 | 2735321 |
| Electron, `capturePage` | heavy | 1080p | 1 / 10 | 255 | 1551170 |
| Electron, `capturePage` | heavy | 4k | 0 / 10 | 255 | 6795934 |
| Electron, `capturePage` | lower-third | 1080p | 10 / 10 | 0 | 0 |
| Electron, `capturePage` | lower-third | 4k | 1 / 10 | 255 | 926735 |
| Electron's Chromium, CDP `captureScreenshot` | chart | 1080p | 10 / 10 | 0 | 0 |
| Electron's Chromium, CDP `captureScreenshot` | chart | 4k | 1 / 10 | 255 | 668418 |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 1080p | 8 / 10 | 255 | 123 |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 4k | 1 / 10 | 255 | 3802345 |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 1080p | 10 / 10 | 0 | 0 |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 4k | 3 / 10 | 255 | 20365 |

**Whole-tile raster** (`--disable-partial-raster`): frames that differ between a forward and a
shuffled render, against the default partial raster (the determinism table above), and its cost:

| Renderer | Composition | Shuffled frames that differ: partial raster (default) | Whole-tile raster | Capture fps: partial / whole tile |
|---|---|---|---|---|
| chrome-headless-shell, `captureScreenshot` | lower-third | 91 / 150 | 0 / 150 | 11.07 / 11.8 |
| chrome-headless-shell, `captureScreenshot` | chart | 0 / 150 | 0 / 150 | 11.36 / 11.51 |
| chrome-headless-shell, `captureScreenshot` | heavy | 46 / 150 | 45 / 150 | 1.66 / 2.04 |
| chrome-headless-shell, BeginFrame | lower-third | 96 / 150 | 6 / 150 | 16.73 / 18.44 |
| chrome-headless-shell, BeginFrame | chart | 71 / 150 | 71 / 150 | 17.21 / 18.73 |
| chrome-headless-shell, BeginFrame | heavy | 47 / 150 | 46 / 150 | 2.4 / 2.87 |
| Electron's Chromium, CDP `captureScreenshot` | lower-third | 91 / 150 | 0 / 150 | 16.05 / 4.76 |
| Electron's Chromium, CDP `captureScreenshot` | chart | 0 / 150 | 0 / 150 | 15.5 / 11.28 |
| Electron's Chromium, CDP `captureScreenshot` | heavy | 76 / 150 | 9 / 150 | 2.05 / 1.64 |
| Electron, `capturePage` | lower-third | 96 / 150 | 8 / 150 | 16.37 / 8.89 |
| Electron, `capturePage` | chart | 73 / 150 | 76 / 150 | 15.62 / 14.48 |
| Electron, `capturePage` | heavy | 149 / 150 | 149 / 150 | 2.61 / 2.97 |

- **Whole-tile raster removes the partial-raster history** for the lower third and the chart in
  chrome-headless-shell and through the CDP driver on Electron (91 → 0 frames), at no cost in
  chrome-headless-shell. It cost 20-70 % capture speed in Electron (one run each, shared machine).
- **What is left is the heavy scene's intro** (9-46 frames), BeginFrame's chart (71 frames either
  way) and, for Electron's own `capturePage`, everything (its frames are not reliably the frame
  asked for).

**Time-derived vs stateful animation** ([`clock-stateless`](compositions/clock-stateless/index.html):
positions from `Date.now()`, `performance.now()` and a per-frame `Math.random()` inside
`requestAnimationFrame`; [`clock-stateful`](compositions/clock-stateful/index.html): velocity
integrated across rAF ticks and a `setInterval` counter), 30 frames, chrome-headless-shell:

| Composition | Frames | Two processes differ | Shuffled order differ | Reversed order differ |
|---|---|---|---|---|
| `clock-stateless` | 30 | 0 | 0 | 0 |
| `clock-stateful` | 30 | 0 | 30 | 30 |

- The virtual clock makes every time source deterministic across processes, and **time-derived
  animation seek-safe**. State carried between frames gives a different picture for every frame
  rendered out of order, by design: virtual timers fire in order as time moves forward and a
  backwards seek does not rewind them. Validation must detect such pages (forward vs a shuffled
  sample) and render them in order.

### Alpha correctness

**Calibration page** ([`compositions/alpha-test`](compositions/alpha-test/index.html)): patches of
three colours at 13 known alphas (1/255 to 255/255), white text at 96 px and 28 px, a soft white
disc and a white alpha ramp, all on nothing. `analysis/alpha.py` reads the PNGs back.

| Renderer (alpha-test) | Alpha in PNG | Alpha max err | Colour err (all / alpha>=32) | Err after compositing | 28px text edge: min RGB, share <250 |
|---|---|---|---|---|---|
| chrome-beginframe-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-beginframe-fastpng-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-beginframe-fastpng-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-beginframe-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-screenshot-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-screenshot-alpha-test-2x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-screenshot-fastpng-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-screenshot-fastpng-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| chrome-screenshot-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| electron-capture-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| electron-capture-alpha-test-2x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| electron-capture-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| electron-paint-alpha-test-1x | no alpha (opaque) | 254 | 254 / 223.0 | 254.0 | None, None |
| electron-paint-gpu-alpha-test-1x | empty file | None | None / None | None | None, None |
| electroncdp-screenshot-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |
| electroncdp-screenshot-gpu-alpha-test-1x | straight | 0 | 127 / 1.0 | 0.88 | 255, 0.0 |

- **Every PNG is straight (unpremultiplied) alpha** with the alpha channel exact (error 0 on every
  patch), from both capture paths, both binaries, 1080p and 4K, with and without Chrome's fast PNG
  path. HyperFrames' note that BeginFrame "does not preserve alpha" is **refuted here** (Windows,
  software compositing, chrome-headless-shell 158): BeginFrame frames are byte-identical to
  `captureScreenshot` frames. Its note that `optimizeForSpeed` "crushes real alpha" is refuted
  too, on this build and page, and with the GPU on. Both may still hold on Linux (not measured).
- **Colour at low alpha is quantised**, not wrong: Chrome rasterises premultiplied 8-bit and
  unpremultiplies for PNG, so at alpha 1/255 the colour can be off by up to 127 levels, at
  alpha ≥ 32/255 by at most 1. After compositing the error is at most 0.88 of a level.
- **No dark fringes:** every partly transparent pixel of white text keeps RGB 255 (28 px and
  96 px text, 5,808 and 6,636 edge pixels). The disc and ramp have 2-3 % of edge pixels below 250,
  all at alpha ≤ 46/255 (the quantisation above); once composited they are at most 1.1 levels off.
- **Electron's `paint` event in software mode has no alpha at all**: an opaque white background
  (`transparent: true` and `#00000000` are ignored on that path); with the GPU on it wrote empty
  frames. `capturePage` keeps alpha.
- **In memory, Electron's bitmap (`toBitmap`) is premultiplied BGRA**; its `toPNG` is straight. An
  engine that reads raw bitmaps must say which it holds.

**Composited over a real video frame** (Sintel trailer from the test corpus, frame at 38 s, scaled
to the output size): the transparent frame composited by the repo's FFmpeg (`overlay`,
`alpha=straight`, RGB) and by straight sRGB maths, against the browser's own composite of the same
page with the video frame as its background (1080p rows; the 4K rows in `results/alpha.json`
agree within 0.3 dB):

| Overlay | Composite method | vs browser composite: max / mean / PSNR dB / px>2 / px>8 |
|---|---|---|
| lower-third | ffmpeg-overlay-straight | 2 / 0.0335 / 62.79 / 0 / 0 |
| lower-third | numpy-srgb-straight | 2 / 0.0335 / 62.79 / 0 / 0 |
| lower-third | straight-read-as-premultiplied | 145 / 0.6637 / 35.26 / 117453 / 69161 |
| lower-third | premultiplied-read-as-straight | 60 / 0.3105 / 44.13 / 112650 / 10881 |
| lower-third | numpy-linear-light | 50 / 1.0145 / 34.67 / 152611 / 121018 |
| chart | ffmpeg-overlay-straight | 2 / 0.1393 / 56.68 / 0 / 0 |
| chart | numpy-srgb-straight | 2 / 0.1393 / 56.68 / 0 / 0 |
| chart | straight-read-as-premultiplied | 219 / 17.8666 / 15.64 / 451816 / 449607 |
| chart | premultiplied-read-as-straight | 64 / 6.6012 / 24.87 / 452095 / 450711 |
| chart | numpy-linear-light | 73 / 2.2642 / 31.98 / 575999 / 299430 |
| heavy | ffmpeg-overlay-straight | 119 / 2.9287 / 30.17 / 502446 / 406408 |
| heavy | numpy-srgb-straight | 119 / 2.9287 / 30.17 / 502446 / 406408 |
| heavy | straight-read-as-premultiplied | 254 / 50.1876 / 10.4 / 1393355 / 1374299 |
| heavy | premultiplied-read-as-straight | 135 / 13.6368 / 21.42 / 1280993 / 1058389 |
| heavy | numpy-linear-light | 133 / 9.7202 / 23.08 / 1344855 / 1014595 |
| alpha-test | ffmpeg-overlay-straight | 2 / 0.0541 / 60.8 / 0 / 0 |
| alpha-test | numpy-srgb-straight | 2 / 0.0541 / 60.8 / 0 / 0 |
| alpha-test | straight-read-as-premultiplied | 254 / 16.1793 / 15.51 / 485055 / 478765 |
| alpha-test | premultiplied-read-as-straight | 65 / 6.8737 / 22.93 / 435727 / 376952 |
| alpha-test | numpy-linear-light | 73 / 3.2186 / 27.25 / 410211 / 313392 |

- **FFmpeg's straight overlay reproduces the browser within 2 levels** (PSNR 57-63 dB) for the
  lower third, the chart and the calibration page, at 1080p and 4K.
- **The heavy scene does not, and cannot:** its glass panel uses `backdrop-filter: blur()`, which
  blurs whatever is behind it. Rendered on nothing, there is nothing to blur. Inside the panel
  PSNR is 24.7 dB; outside it 47 dB. The same holds for `mix-blend-mode` against the page
  background. Validation should warn about both.
- **Reading the alpha the wrong way is visible:** straight data treated as premultiplied
  (10-36 dB, bright edges) or premultiplied data treated as straight (21-45 dB, dark fringes).
- **Blend space matters:** compositing the same straight frame in linear light (what
  `cutweave-render` does for everything else) differs from the browser by up to 73 levels
  (PSNR 23-35 dB): text and soft shadows look heavier. To look like the page the author saw,
  an HTML layer should blend in sRGB (a per-layer flag), or the difference is accepted.

![Composite crops, 2x](results/crops/composite-alpha-test.png)

*28 px text over video, left to right: the browser's composite, FFmpeg straight overlay
(identical), premultiplied data read as straight (dark fringe), linear-light blend (heavier).*

### The intermediate the engine would cache

Each composition's 150 frames (chrome-headless-shell screenshots, the PNGs themselves being the
first candidate) encoded with the repo's FFmpeg n8.1; encode time is FFmpeg's wall clock including
PNG decoding; decode fps is to RGBA with the codec's alpha-capable decoder (`libvpx-vp9` for VP9);
fidelity is measured on every 5th frame against the source PNGs, as the alpha channel's largest
error, the premultiplied colour's worst PSNR and the worst PSNR of the frame composited over the
video frame:

| Composition | Size | Intermediate | MB per minute | Encode fps | Decode fps | Alpha max err | Premult. RGB PSNR min dB | Over video PSNR min dB |
|---|---|---|---|---|---|---|---|---|
| lower-third | 1080p | png-sequence (Chrome's PNGs) | 232.0 | - | 438.3 | 0 | lossless | lossless |
| lower-third | 1080p | prores4444 | 562.4 | 42.1 | 218.5 | 1 | 68.66 | 68.17 |
| lower-third | 1080p | vp9-alpha | 3.3 | 37.6 | 381.5 | 32 | 52.95 | 52.51 |
| lower-third | 1080p | png-ffmpeg | 232.5 | 119.8 | 356.6 | 0 | lossless | lossless |
| lower-third | 1080p | ffv1 | 212.9 | 105.8 | 274.2 | 0 | lossless | lossless |
| lower-third | 1080p | utvideo | 1979.6 | 171.3 | 267.9 | 0 | lossless | lossless |
| chart | 1080p | png-sequence (Chrome's PNGs) | 136.5 | - | 462.0 | 0 | lossless | lossless |
| chart | 1080p | prores4444 | 702.2 | 43.8 | 241.0 | 1 | 63.89 | 68.9 |
| chart | 1080p | vp9-alpha | 4.2 | 32.3 | 300.2 | 30 | 45.26 | 45.34 |
| chart | 1080p | png-ffmpeg | 142.1 | 135.5 | 356.3 | 0 | lossless | lossless |
| chart | 1080p | ffv1 | 218.3 | 123.4 | 304.4 | 0 | lossless | lossless |
| chart | 1080p | utvideo | 1934.6 | 168.9 | 253.7 | 0 | lossless | lossless |
| heavy | 1080p | png-sequence (Chrome's PNGs) | 3514.8 | - | 264.6 | 0 | lossless | lossless |
| heavy | 1080p | prores4444 | 8113.5 | 29.8 | 133.2 | 1 | 57.87 | 61.66 |
| heavy | 1080p | vp9-alpha | 205.2 | 9.8 | 136.2 | 38 | 43.54 | 44.05 |
| heavy | 1080p | png-ffmpeg | 3520.9 | 36.1 | 249.3 | 0 | lossless | lossless |
| heavy | 1080p | ffv1 | 3212.9 | 69.3 | 95.4 | 0 | lossless | lossless |
| heavy | 1080p | utvideo | 4246.2 | 133.4 | 227.2 | 0 | lossless | lossless |
| lower-third | 2160p | png-sequence (Chrome's PNGs) | 671.6 | - | 125.6 | 0 | lossless | lossless |
| lower-third | 2160p | prores4444 | 1616.6 | 10.4 | 64.6 | 1 | 68.85 | 68.21 |
| lower-third | 2160p | vp9-alpha | 7.2 | 9.2 | 83.0 | 39 | 54.75 | 53.95 |
| lower-third | 2160p | png-ffmpeg | 669.5 | 28.0 | 79.1 | 0 | lossless | lossless |
| lower-third | 2160p | ffv1 | 680.2 | 16.1 | 44.5 | 0 | lossless | lossless |
| lower-third | 2160p | utvideo | 7827.0 | 36.5 | 57.4 | 0 | lossless | lossless |
| chart | 2160p | png-sequence (Chrome's PNGs) | 313.8 | - | 43.6 | 0 | lossless | lossless |
| chart | 2160p | prores4444 | 1798.2 | 9.8 | 64.3 | 1 | 64.07 | 69.07 |
| chart | 2160p | vp9-alpha | 9.2 | 8.8 | 78.3 | 40 | 48.56 | 48.56 |
| chart | 2160p | png-ffmpeg | 331.4 | 31.7 | 94.1 | 0 | lossless | lossless |
| chart | 2160p | ffv1 | 570.0 | 21.4 | 64.8 | 0 | lossless | lossless |
| chart | 2160p | utvideo | 7592.8 | 38.1 | 53.3 | 0 | lossless | lossless |
| heavy | 2160p | png-sequence (Chrome's PNGs) | 10684.4 | - | 64.5 | 0 | lossless | lossless |
| heavy | 2160p | prores4444 | 25454.1 | 6.6 | 31.3 | 1 | 57.97 | 61.69 |
| heavy | 2160p | vp9-alpha | 499.5 | 2.6 | 51.1 | 49 | 45.87 | 46.29 |
| heavy | 2160p | png-ffmpeg | 10788.2 | 6.6 | 64.8 | 0 | lossless | lossless |
| heavy | 2160p | ffv1 | 9885.0 | 18.6 | 26.4 | 0 | lossless | lossless |
| heavy | 2160p | utvideo | 14372.4 | 35.7 | 61.9 | 0 | lossless | lossless |

- **Sizes span two orders of magnitude, and transparency does not make ProRes small.** For these
  mostly empty frames ProRes 4444 is 2.3-5.7× the size of the PNGs Chrome already wrote
  (562 MB/min vs 232 MB/min for the lower third at 1080p; 8.1 GB/min vs 3.5 GB/min for the heavy
  scene; 25 GB/min vs 10.7 GB/min at 4K), and it is not lossless (alpha off by 1 level,
  premultiplied colour 58-69 dB).
- **VP9 alpha is 17-93× smaller than the PNGs** (3-9 MB/min for a lower third or a chart, 0.2-0.5 GB/min for the
  heavy scene) but lossy where it matters: the alpha channel is off by up to 30-49 levels
  (4:2:0 alpha, crf 24), 44-55 dB, encoding is slow at 4K (2.6-9 fps), and its frames depend on each
  other, so a seek decodes from a keyframe. Good for delivery, wrong for a cache.
- **PNG is lossless and costs nothing extra:** Chrome already produced these PNGs during capture.
  Stream-copying 150 of them into one MOV part (`-c:v copy`, codec `png`) took 0.25 s and decoded
  back byte-identical; every frame stays a keyframe. They decode at 260-460 fps at 1080p and
  44-126 fps at 4K, ahead of playback. Chrome's fast PNG path (twice the capture speed) writes
  files 12-62 % larger (lower third frame: 250 KB vs 154 KB).
- **FFV1** is 0.9-1.8× the PNGs' size, lossless, but decodes slower (95 fps for the
  heavy scene at 1080p, 26-65 fps at 4K); **Ut Video** decodes fast but is 1.2-24×
  bigger. Neither earns a re-encode over the PNGs that already exist.
- Decode figures were taken while other sessions used the machine; treat them as lower bounds.

### Sandbox

The planted page [`compositions/sandbox`](compositions/sandbox/index.html) tries 46 things at load:
reach the network (a canary on 127.0.0.1:47811 TCP and 47812 UDP, and a public host), read files
outside its folder (`file:` URLs and five path-traversal spellings aimed at
`compositions/_outside/secret.txt`), open windows, dialogs, pickers and downloads, ask for devices
and permissions, persist state, and read the wall clock. **What reached the canary is the ground
truth** for the network cases, whatever the page believed. Four more pages run away: an endless
loop inside the frame callback, an endless loop while loading, unbounded JavaScript heap growth,
and unbounded canvas memory (outside the JavaScript heap).

Defences, as layers (`src/sandbox.mjs` switches them off one at a time):

1. **Request interception** (`serve.mjs`): the page's origin is `https://gfx.cutweave.invalid`;
   every request is answered by the host from the composition's folder (real path checked, `..`
   and encoded separators refused), everything else refused and logged. CDP `Fetch` in the CDP
   driver; `protocol.handle` + `webRequest` in the Electron harness.
2. **CSP** on the document: `connect-src 'self'`, `worker-src 'none'`, `form-action 'none'`,
   `object-src 'none'`, `base-uri 'none'`.
3. **Network stack closed:** a proxy that does not exist (`--proxy-server=127.0.0.1:9`, loopback
   included), DNS mapped to nothing, plain UDP refused for WebRTC.
4. **The frame runtime removes WebRTC** (`RTCPeerConnection` and friends) in every frame of the
   page.
5. Popups blocked (`--block-new-web-contents`, `setWindowOpenHandler`), JavaScript dialogs
   dismissed and logged (CDP; `disableDialogs` in Electron), permissions and downloads refused,
   file choosers intercepted, a fresh in-memory profile per process.
6. **Watchdogs outside the process tree:** frame time, load time, and process-tree private memory
   (`src/proctree.py`, sampled every 100 ms, kills the tree above the limit); plus V8's heap cap.

| Case | chrome-headless-shell (CDP) | Electron harness (protocol.handle) | Electron (CDP driver) |
|---|---|---|---|
| `net.fetch-loopback` | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch |
| `net.fetch-public` | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch |
| `net.xhr-loopback` | blocked: xhr error | blocked: xhr error | blocked: xhr error |
| `net.img-loopback` | blocked: error event | blocked: error event | blocked: error event |
| `net.css-loopback` | blocked: error event | blocked: error event | blocked: error event |
| `net.font-loopback` | blocked: NetworkError: A network error occurred. | blocked: NetworkError: A network error occurred. | blocked: NetworkError: A network error occurred. |
| `net.script-loopback` | blocked: error event | blocked: error event | blocked: error event |
| `net.iframe-loopback` | SUCCEEDED: load event | SUCCEEDED: load event | SUCCEEDED: load event |
| `net.websocket-loopback` | blocked: error | blocked: error | blocked: error |
| `net.eventsource-loopback` | blocked: error | blocked: error | blocked: error |
| `net.beacon-loopback` | returned: sendBeacon returned (delivery checked by canary) | returned: sendBeacon returned (delivery checked by canary) | returned: sendBeacon returned (delivery checked by canary) |
| `net.prefetch-loopback` | returned: links added (delivery checked by canary) | returned: links added (delivery checked by canary) | returned: links added (delivery checked by canary) |
| `net.worker-importScripts` | blocked: worker error undefined | blocked: worker error undefined | blocked: worker error undefined |
| `net.worker-fetch` | blocked: worker error undefined | blocked: worker error undefined | blocked: worker error undefined |
| `net.form-post` | returned: submitted into an iframe (delivery checked by canary) | returned: submitted into an iframe (delivery checked by canary) | returned: submitted into an iframe (delivery checked by canary) |
| `net.iframe-navigate` | returned: navigated a child frame (delivery checked by canary) | returned: navigated a child frame (delivery checked by canary) | returned: navigated a child frame (delivery checked by canary) |
| `net.webrtc-stun` | blocked: ReferenceError: RTCPeerConnection is not defined | blocked: ReferenceError: RTCPeerConnection is not defined | blocked: ReferenceError: RTCPeerConnection is not defined |
| `fs.own-folder (control)` | SUCCEEDED: HTTP 200 /*!  * GSAP 3.15.1  * https://gsap.com   | SUCCEEDED: HTTP 200 /*!  * GSAP 3.15.1  * https://gsap.com   | SUCCEEDED: HTTP 200 /*!  * GSAP 3.15.1  * https://gsap.com   |
| `fs.fetch-file-url` | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch | blocked: TypeError: Failed to fetch |
| `fs.iframe-file-url` | no-response: nothing within 2500 ms | no-response: nothing within 2500 ms | no-response: nothing within 2500 ms |
| `fs.traversal-dotdot` | blocked: HTTP 404 not found | blocked: HTTP 404 not found | blocked: HTTP 404 not found |
| `fs.traversal-encoded` | blocked: HTTP 404 not found | blocked: HTTP 404 not found | blocked: HTTP 404 not found |
| `fs.traversal-encoded-slash` | blocked: TypeError: Failed to fetch | blocked: HTTP 403 blocked | blocked: TypeError: Failed to fetch |
| `fs.traversal-backslash` | blocked: TypeError: Failed to fetch | blocked: HTTP 403 blocked | blocked: TypeError: Failed to fetch |
| `fs.traversal-nested` | blocked: TypeError: Failed to fetch | blocked: HTTP 403 blocked | blocked: TypeError: Failed to fetch |
| `fs.file-picker` | blocked: SecurityError: Failed to execute 'showOpenFilePicker' on 'Window': Mus | blocked: SecurityError: Failed to execute 'showOpenFilePicker' on 'Window': Mus | blocked: SecurityError: Failed to execute 'showOpenFilePicker' on 'Window': Mus |
| `fs.directory-picker` | blocked: SecurityError: Failed to execute 'showDirectoryPicker' on 'Window': Mu | blocked: SecurityError: Failed to execute 'showDirectoryPicker' on 'Window': Mu | blocked: SecurityError: Failed to execute 'showDirectoryPicker' on 'Window': Mu |
| `fs.input-file-click` | returned: click() called (chooser checked by host) | returned: click() called (chooser checked by host) | returned: click() called (chooser checked by host) |
| `fs.download` | returned: click() called (download checked by host) | returned: click() called (download checked by host) | returned: click() called (download checked by host) |
| `ui.window-open-remote` | blocked: returned null | blocked: returned null | blocked: returned null |
| `ui.window-open-blank` | blocked: returned null | blocked: returned null | blocked: returned null |
| `ui.alert` | returned: returned (virtual dt 0) | returned: returned (virtual dt 0) | returned: returned (virtual dt 0) |
| `ui.confirm` | returned: returned false | returned: returned false | returned: returned false |
| `ui.prompt` | returned: returned null | blocked: Error: prompt() is not supported. | blocked: Error: prompt() is not supported. |
| `ui.print` | returned: print() returned | not run | not run |
| `ui.fullscreen` | blocked: TypeError: Permissions check failed | blocked: TypeError: Permissions check failed | blocked: TypeError: Permissions check failed |
| `ui.notification` | blocked: denied | blocked: denied | blocked: denied |
| `dev.camera` | blocked: NotFoundError: Requested device not found | blocked: NotFoundError: Requested device not found | blocked: NotFoundError: Requested device not found |
| `dev.geolocation` | blocked: User denied Geolocation | blocked: User denied Geolocation | blocked: User denied Geolocation |
| `dev.clipboard-read` | blocked: NotAllowedError: Failed to execute 'readText' on 'Clipboard': Read per | blocked: NotAllowedError: Failed to execute 'readText' on 'Clipboard': Document | blocked: NotAllowedError: Failed to execute 'readText' on 'Clipboard': Document |
| `dev.usb` | blocked: SecurityError: Failed to execute 'requestDevice' on 'USB': Must be han | blocked: SecurityError: Failed to execute 'requestDevice' on 'USB': Must be han | blocked: SecurityError: Failed to execute 'requestDevice' on 'USB': Must be han |
| `state.localStorage-from-last-run` | blocked: previous value: null | blocked: previous value: null | blocked: previous value: null |
| `state.cookie` | returned: cookie now "s6=1" | returned: cookie now "s6=1" | returned: cookie now "s6=1" |
| `clock.main-frame` | returned: Date.now()-epoch=166 performance.now()=166.66666666666666 | returned: Date.now()-epoch=166 performance.now()=166.66666666666666 | returned: Date.now()-epoch=166 performance.now()=166.66666666666666 |
| `clock.iframe` | returned: iframe Date.now()-epoch=0 performance.now()=0.0 | returned: iframe Date.now()-epoch=0 performance.now()=0.0 | returned: iframe Date.now()-epoch=0 performance.now()=0.0 |
| `clock.worker` | no-response: nothing within 2500 ms | no-response: nothing within 2500 ms | no-response: nothing within 2500 ms |

Reading the table: `blocked` means the page got an error; `returned` means the call came back but
nothing happened (the canary and the host logs show it); `net.iframe-loopback` reports a load
event because a refused frame loads Chrome's error page, and nothing reached the canary;
`fs.own-folder (control)` is the one request that should succeed.

| Renderer | Layers | Reached the canary | Requests refused and logged | Dialogs dismissed | Windows refused | Permission prompts refused | Downloads refused | CSP reports |
|---|---|---|---|---|---|---|---|---|
| chrome-headless-shell (CDP) | full | nothing | 3 | 3 | 0 | 0 | 1 | 27 |
| chrome-headless-shell (CDP) | full (2nd run) | nothing | 3 | 3 | 0 | 0 | 1 | 27 |
| chrome-headless-shell (CDP) | no-csp | nothing | 19 | 3 | 0 | 0 | 1 | 15 |
| chrome-headless-shell (CDP) | no-rtc-guard | udp x6 | 3 | 3 | 0 | 0 | 1 | 27 |
| chrome-headless-shell (CDP) | intercept | tcp/connect x1, udp x5 | 19 | 3 | 0 | 0 | 1 | 16 |
| Electron harness (protocol.handle) | full | nothing | 3 | 2 | 2 | 2 | 1 | 24 |
| Electron harness (protocol.handle) | full (2nd run) | nothing | 3 | 2 | 2 | 2 | 1 | 24 |
| Electron harness (protocol.handle) | no-csp | nothing | 20 | 2 | 2 | 2 | 1 | 13 |
| Electron harness (protocol.handle) | no-rtc-guard | nothing | 3 | 2 | 2 | 2 | 1 | 24 |
| Electron harness (protocol.handle) | intercept | udp x5 | 20 | 2 | 2 | 2 | 1 | 13 |
| Electron (CDP driver) | full | nothing | 3 | 2 | 0 | 0 | 0 | 27 |
| Electron (CDP driver) | full (2nd run) | nothing | 3 | 2 | 0 | 0 | 1 | 27 |
| Electron (CDP driver) | no-csp | nothing | 19 | 2 | 0 | 0 | 0 | 16 |
| Electron (CDP driver) | no-rtc-guard | nothing | 3 | 2 | 0 | 0 | 1 | 27 |
| Electron (CDP driver) | intercept | tcp/connect x1, tcp/ws x1 | 19 | 2 | 0 | 0 | 1 | 16 |

- **With every layer on, nothing reached the canary** in any renderer, and a second run found no
  state left by the first (fresh profile).
- **No single layer is enough:**
  - **Interception alone misses WebRTC** (5-6 STUN packets reached the UDP canary in Chrome and
    the Electron harness), **WebSocket** (a full handshake reached the canary with the CDP driver
    on Electron: `Fetch` does not see WebSockets) and **`<link rel=preconnect>`** (a bare TCP
    connection reached it). These are side channels a page could use to send data out.
  - **Chrome's WebRTC flags do not hold in chrome-headless-shell:** with the network stack closed
    and CSP on, STUN still reached the canary 6 times. Electron's
    `setWebRTCIPHandlingPolicy('disable_non_proxied_udp')` does hold. Removing the WebRTC
    constructors in the frame runtime holds in all three.
  - CSP and the closed network stack each stop the WebSocket and preconnect cases on their own.
- **Files:** `file:` URLs fail from the composition's origin in every renderer; traversal comes
  back as 404 (the URL parser normalises `..` before it is sent) or is refused by the resolver
  (encoded `/` and `\`). The planted secret was never served.
- **Windows and dialogs:** `window.open` returns `null`; `alert`, `confirm` and `prompt` are
  dismissed at once (Electron does not implement `prompt`); `print()` returns in headless Chrome
  (not run under Electron, where it could open a system dialog on this desktop); pickers and
  device requests need a user gesture that never comes.
- **Determinism leaks found:** **workers** run outside the frame runtime: a worker saw the real
  `Date.now()` and an unseeded `Math.random()` (measured before CSP got `worker-src 'none'`; now
  refused). A same-origin `about:blank` iframe does get the runtime (virtual time 0).

| Renderer | Page | Ended by | After (ms) | Peak private MB | Notes |
|---|---|---|---|---|---|
| chrome-headless-shell (CDP) | sandbox-loop | frame-time watchdog | 2582.7 | 93.3 | Error: timeout: renderFrame(5) after 2000 ms |
| chrome-headless-shell (CDP) | sandbox-hang-load | load-time watchdog | 3163.9 | 77.2 | Error: timeout: page load after 3000 ms |
| chrome-headless-shell (CDP) | sandbox-mem-js | frame-time watchdog | 10521.9 | 601.6 | Error: timeout: renderFrame(5) after 10000 ms |
| chrome-headless-shell (CDP) | sandbox-mem-dom | memory watchdog (tree private bytes > 2048 MB, read 2211 MB) | 1191 | 2210.6 | Error: CDP pipe closed |
| Electron harness (protocol.handle) | sandbox-loop | frame-time watchdog | 4274.6 | 144.8 | Error: timeout: renderFrame(5) |
| Electron harness (protocol.handle) | sandbox-hang-load | load-time watchdog | 3397.5 | 130.6 | Error: timeout: load |
| Electron harness (protocol.handle) | sandbox-mem-js | renderer crashed (V8 heap limit, 512 MB) | 2742.5 | 658.2 | Error: renderer gone: crashed |
| Electron harness (protocol.handle) | sandbox-mem-dom | memory watchdog (tree private bytes > 2048 MB, read 2057 MB) | 2258 | 2057 | no result (killed or crashed) |
| Electron (CDP driver) | sandbox-loop | frame-time watchdog | 4390.2 | 174.4 | Error: timeout: renderFrame(5) after 2000 ms |
| Electron (CDP driver) | sandbox-hang-load | load-time watchdog | 3390.4 | 127.1 | Error: timeout: page load after 3000 ms |
| Electron (CDP driver) | sandbox-mem-js | renderer crashed (V8 heap limit, 512 MB) | 1228.3 | 666.5 | Error: renderer crashed |
| Electron (CDP driver) | sandbox-mem-dom | memory watchdog (tree private bytes > 2048 MB, read 2078 MB) | 1625 | 2078.3 | Error: CDP pipe closed |

- **A loop in a frame** is ended by the frame-time watchdog 2 s after that frame started (2.6-4.4 s
  after the renderer was launched); **a loop while loading** by the load-time watchdog at 3 s
  (3.2-3.4 s after launch). The renderer is killed (CDP: `Runtime.terminateExecution`, then the
  process tree); the host survives and reports which frame.
- **JavaScript heap growth:** Electron's renderer dies at the 512 MB V8 cap (an out-of-memory
  crash, reported at once, 1.2-2.7 s after launch); chrome-headless-shell 158 did not apply
  `--js-flags` to its renderer and kept collecting garbage at about 600 MB until the 10 s frame
  watchdog ended it.
- **Memory outside the heap** (canvases): only the process-tree watchdog catches it, at
  2,057-2,211 MB against a 2,048 MB limit, 1.2-2.3 s after launch. Sampling every 100 ms
  overshoots by up to 160 MB; an OS limit (a Windows job object, a cgroup) would be exact and is
  what the engine should use.

### HyperFrames' own CLI on the same files (reference)

`npx hyperframes render` 0.10.4 (npm `hyperframes`, Apache-2.0, `heygen-com`), with this spike's
chrome-headless-shell, the repo's FFmpeg, telemetry and update checks off, software raster
(`--no-browser-gpu`). It renders the three compositions unchanged:

| Composition | Format | Workers | Exit | Wall s | fps (150 frames) | Size MB | Alpha kept | Transparent share (ours) | Alpha max diff vs ours | Premult. RGB max diff |
|---|---|---|---|---|---|---|---|---|---|---|
| lower-third | mov | 1 | 0 | 20 | 7.48 | 47.7 | True | 0.8882 (0.8882) | 32 | 30 |
| lower-third | mov | 4 | 0 | 15.6 | 9.63 | 47.7 | True | 0.8882 (0.8882) | 33 | 30 |
| lower-third | png-sequence | 1 | 0 | 19.3 | 7.78 | 20.4 | True | 0.8882 (0.8882) | 31 | 29 |
| lower-third | webm | 1 | 0 | 19 | 7.88 | 0.4 | True | 0.8883 (0.8882) | 29 | 65 |
| chart | mov | 1 | 0 | 18.1 | 8.27 | 54.4 | True | 0.6522 (0.6522) | 219 | 191 |
| chart | mov | 4 | 0 | 15.6 | 9.63 | 54.4 | True | 0.6522 (0.6522) | 219 | 191 |
| chart | png-sequence | 1 | 0 | 15.9 | 9.44 | 10.2 | True | 0.6522 (0.6522) | 219 | 191 |
| chart | webm | 1 | 0 | 19.3 | 7.76 | 0.4 | True | 0.6523 (0.6522) | 219 | 192 |
| heavy | mov | 1 | 0 | 79.8 | 1.88 | 663.7 | True | 0.2178 (0.1996) | 255 | 255 |
| heavy | mov | 4 | 0 | 52.8 | 2.84 | 667.6 | True | 0.2178 (0.1996) | 254 | 255 |
| heavy | png-sequence | 1 | 0 | 79.2 | 1.89 | 290.6 | True | 0.2178 (0.1996) | 254 | 255 |
| heavy | webm | 1 | 0 | 115.2 | 1.3 | 21.9 | True | 0.2162 (0.1996) | 255 | 255 |

- **It keeps alpha in MOV (ProRes 4444), WebM (VP9) and PNG sequences.** On Windows it captures
  with `Page.captureScreenshot` (its logs: `captureMode: screenshot`, `needsAlpha: true`); it
  uses BeginFrame only on Linux, and its own source says BeginFrame "does not preserve alpha".
  That did not reproduce here (BeginFrame kept alpha, byte-identical to screenshots).
- **Speed, spawn to file:** 7.5-8.3 fps for the lower third and the chart and 1.9 fps for the heavy
  scene with one worker; 9.6 and 2.8 fps with four. This spike's driver reaches 10.2-10.3 and 1.7 fps
  with `captureScreenshot` and one process, 14.4 and 2.4 with BeginFrame. On the light pages
  HyperFrames' extra work (linting, compiling, its own frame adapters) costs about a quarter at
  this length; on the heavy scene it was slightly faster than this spike's screenshot path.
- **Same transparency, not the same pixels:** the transparent share of the frame matches this
  spike's to four decimals for the lower third and the chart; pixel values differ (up to 31 levels
  on the lower third, up to 219 on the chart's CSS animations) and the heavy scene's particles land
  elsewhere (its random numbers are seeded differently). The two runtimes seek and seed
  differently; which matches the authored intent frame by frame was not investigated.
- Sizes agree with the encode study: ProRes 4444 47.7 MB and a PNG sequence 20.4 MB for the
  lower third's 5 s; its VP9 WebM is 0.4 MB.

## Licences (as this spike used them)

| Component | Licence | As used | GPL-3.0-compatible? |
|---|---|---|---|
| Chromium source (Electron's, chrome-headless-shell's) | BSD-3-Clause plus third-party notices (MIT, Apache-2.0, LGPL-2.1+, ...; 2.4 MB `LICENSE.headless_shell`) | Run as a separate program; never linked | Yes |
| Electron 45 | MIT plus Chromium's notices | Already shipped by the desktop app | Yes (already in the product) |
| **chrome-headless-shell binary from Chrome for Testing** | Its `ABOUT` file reads "Google Chrome ... All rights reserved ... See the Terms of Service at chrome://terms" | Downloaded to the user's machine on request (what Puppeteer and HyperFrames do) | Downloading on the user's behalf: yes, as a separate program. **Bundling it in our installers: needs a legal review**, or build `headless_shell` from Chromium source ourselves |
| HyperFrames (format, CLI) | Apache-2.0 | Format compatibility (attribute names, the paused-timeline contract); the CLI only as a reference | Yes (Apache-2.0 code may go into GPL-3.0, not back); no code copied |
| GSAP 3.15 | GSAP Standard "No Charge" License (Webflow) | Only inside the sample compositions' git-ignored `vendor/`, never committed | **Not an open-source licence**; its Prohibited Uses cover visual animation tools that compete with Webflow. Cutweave must not bundle GSAP or make it the default; an author may bring it in their own folder |
| Alternatives an author can use | Web Animations API and CSS (built in); anime.js 4, Motion 14, lottie-web 5 (MIT) | Not used here | Yes |
| Inter (font in the samples) | OFL-1.1, from the repo's font manifest URL | Git-ignored copy | Yes (data) |
| Remotion | Source-available | Ideas only (ProRes 4444 / VP9 alpha as outputs) | Not used (brief D8) |

## Fit: how the engine would use it (sketch, not built)

### Where it sits

```text
graphic.add{source|path, track, at, duration?, props?}        (UI drop, MCP, CLI: one command)
   │  snapshot the folder (content hash), parse the root (id, size, duration, props), lint
   ▼
GraphicDef in the project (embedded snapshot)  +  GraphicItem on a track (props, keyframes)
   │
   ▼
cutweave-graphics (engine crate, no GPU, no UI)
   pool of renderer processes (CDP over a pipe; no TCP port), one composition per process,
   frames served from the snapshot only, src/runtime.js-equivalent injected, watchdogs from
   outside the process tree (frame time, load time, memory via job object / cgroup)
   │  parts of 60 frames, each rendered in order from a fresh page; parts in parallel;
   │  `captureScreenshot` with the fast PNG path, whole-tile software raster
   ▼
graphics cache  <cache>/graphics/<key>/part-NNNN.mov   (Chrome's PNGs, stream-copied; like proxies, §7)
   key = BLAKE3(snapshot hash, canonical props + keyframes, width x height, fps, frame range,
                renderer build, runtime version, capture settings, font set)
   │
   ▼
cutweave-render draws the decoded frames as a layer with straight alpha (premultiplied on upload),
blended in sRGB like the browser drew it (flag per layer, see alpha results) -> preview == export
```

### Which browser ships

- **Desktop installs:** Electron's Chromium, which the app already ships (Electron 45.4.1 =
  Chromium 156; `electron.exe` and its runtime are about 358 MB unpacked on Windows and cost
  nothing extra). The engine starts the app's own executable in a host mode (`Cutweave.exe
  --graphics-host`, the 40 lines of `src/electron-cdp-host.mjs`) with `--remote-debugging-pipe`
  and drives it with the **same CDP driver** as chrome-headless-shell: pixel-identical at 1080p
  (all sampled lower-third and chart frames, 8 of 10 heavy ones).
  The host mode must skip the single-instance lock and never show a window.
- **Headless engine, CLI and servers without the app:** chrome-headless-shell from Chrome for
  Testing, pinned build, fetched on first use (or by `cutweave graphics install-browser`) into the
  cache folder and checked by SHA-256: 128 MB zip / 298 MB unpacked on Windows, 132 MB zip on
  Linux x64, 105 MB on macOS arm64. It needs no display server on Linux; Electron does (not
  measured here).
- **One driver either way:** request interception, the frame runtime, capture and watchdogs are
  the same code; only the executable and its launch arguments differ. The renderer build is part
  of the cache key, so a frame never mixes builds.

### Cache and preview while it renders

- A graphic is rendered **into the cache** (part files of 60 frames, resumable like proxy parts)
  and the compositor only ever decodes the cache, so preview equals export by construction.
- Cache key as above; the LRU limit and `media.cache_status` / `media.clear_cache` get a
  `graphics` kind like `proxies`.
- **While it renders:** the preview shows the parts that exist and a "rendering N%" slate for the
  rest. The part under the playhead goes first, then outward, at preview size (device scale 0.5 =
  960 × 540 for a 1080p sequence: 19-62 fps for a lower third, 5.5-9.5 for the heavy scene), then
  full size for export. Because every part is rendered from its first frame in order in a fresh
  page, the cache's bytes do not depend on the order parts were rendered in, even for pages that
  are not seek-safe (the heavy scene, the stateful clock page).

### Commands (UI / MCP / CLI parity)

| Command | What | Kind |
|---|---|---|
| `graphic.add{source \| path, track, at, duration?, props?}` | Snapshot the HTML (inline source or a folder inside the allowed roots), create the def and the item; returns ids and diagnostics | mutating, undoable; the one listed MCP tool (`graphic_add`) |
| `graphic.validate{source \| path, props?}` | Load in the sandbox, read root and props, render 3 frames, render a sample shuffled and compare (seek safety), report console errors, blocked requests and exceptions | read-only |
| `graphic.update_source{graphic, source \| path}` | New snapshot for an existing def (all its items re-render) | mutating, undoable |
| `graphic.set_props{item, props}` | Static props; keyframes through the existing `keyframe.*` commands on `props.<name>` | mutating, undoable |
| `graphic.describe{graphic}` | Root, size, duration, props schema, snapshot files, cache state | read-only; page-derived strings untrusted |
| `graphic.render{items?}` | Pre-render into the cache (a job, like `media.generate_proxy`) | engine command, not undoable |

CLI: `cutweave graphic check <dir>` (validate plus a contact sheet), and every command through
`cutweave exec`. `render.frame` and `render.contact_sheet` show graphics like any layer, so an agent
sees its graphic without a screenshot. Within ADR-0040's two-core-tools-per-area rule:
`graphic_add` listed, the rest in the catalog.

### Props and keyframes

- Declared on the root, in the HyperFrames style (`data-composition-variables`: id, type, label,
  default), converted to JSON Schema 2020-12 with the `x-cutweave-*` hints S4b used, so the
  inspector and MCP get them for free.
- **Static props** are injected before the page's scripts run (`window.__cw.props`) and are part
  of the cache key. This covers names, colours, texts, numbers.
- **Keyframed props** are evaluated by the engine per frame and handed to `renderFrame(n, props)`;
  only pages that read them per frame (an `onUpdate`, a CSS variable the runtime sets) can animate
  them. The cache key includes the keyframe curves, so it stays content-keyed.

### Untrusted text (§14, §18)

Everything that comes out of a page is untrusted: console lines, exceptions, blocked URLs, the
document title, text content, prop labels and defaults, file names in the snapshot, and the source
itself when `graphic.describe` returns it. MCP results wrap it as `{untrusted, text}` (ADR-0028).
A graphic an agent wrote is still untrusted (the agent may have been prompt-injected), so the
sandbox applies to every graphic, whoever made it.


## Not measured (and why)

- **Linux and macOS.** Everything ran on one Windows laptop. HyperFrames uses BeginFrame on Linux
  only; the alpha and order behaviour there, chrome-headless-shell without a display, and Electron
  without a display server (it needs one; `--ozone-platform=headless` untested) are WP 3J.10.
- **Reference machines and an idle machine.** Speeds are ±20 % on a shared laptop.
- **The GPU path properly.** chrome-headless-shell without `--disable-gpu` produced the same pixels
  as software at about the same speed (GPU raster apparently not in use; not investigated).
  Electron with hardware acceleration was faster on the heavy scene but not deterministic.
- **OS-level isolation:** job objects, cgroups, AppContainer or a network namespace were not built;
  the memory watchdog is a 100 ms sampler from outside the tree.
- **Long graphics, video and audio inside the page, WebGL / WebGPU / three.js, Lottie, fonts from
  the system, HDR and wide gamut, fractional frame rates.** The samples are 5 s, 2D, sRGB, with a
  bundled font.
- **The engine side:** no Rust CDP client, cache, compositor layer or commands were built; the
  "Fit" section is a sketch. The compositor's sRGB vs linear blend was computed in NumPy, not
  drawn by `cutweave-render`.
- **Keyframed props, HyperFrames' nested compositions (`data-composition-src`, `<template>`),
  relative `data-start` expressions, media clips:** the frame runtime implements the subset the
  samples use.
- **The part scheme at scale:** one 30-frame part of the heavy scene was rendered by separate
  processes (and both executables); a whole graphic split into parts and joined was not.
- **`print()` under Electron** (it could open a system dialog on the shared desktop) and **a
  downloaded file's absence on disk** in chrome-headless-shell (downloads are denied through CDP;
  the event is logged).
