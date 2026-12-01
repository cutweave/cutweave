# ADR-0054: HTML motion graphics, rendered by a sandboxed headless Chromium into cached transparent layers

- **Status:** Accepted (product owner, 2026-12-01), on Spike S6's numbers. A legal review of fetching or bundling Chrome for Testing binaries (F) must finish before anything ships.
- **Date:** 2026-12-01
- **Deciders:** Product owner (Cutweave maintainers)
- **Supersedes:** none. **Amends** [ADR-0012](0012-compositions-runtime.md) for one use: its rejection of a headless browser (option 2) does not apply to HTML motion graphics. QuickJS compositions stay as decided for built-in templates.
- **Architecture refs:** `docs/01-architecture.md` §12 (compositions), §7 (media, proxies, caches), §8 (render), §14 and §18 (MCP, untrusted text, security), §21 (licences); spike report [spikes/s6-html-graphics/README.md](../../spikes/s6-html-graphics/README.md)

## Context

The product owner wants what HyperFrames and Remotion offer: an agent (or a person) writes motion
graphics as a web page (HTML, CSS, JavaScript; GSAP, SVG, CSS animations) and the editor renders it
with a transparent background as a layer over the video.

[ADR-0012](0012-compositions-runtime.md) chose QuickJS scene functions for compositions and
rejected a headless browser as "heavy, non-deterministic, no sandbox guarantees, and unavailable in
headless engine mode". That choice stands for what it was made for: built-in text animations,
captions and templates drawn by the wgpu pipeline at playback rate. But it cannot run the web pages
agents already write well and that HyperFrames' format (`data-composition-id`, `data-start`,
`data-duration`, `data-track-index`, `class="clip"`, a paused GSAP timeline in `window.__timelines`)
has made common: there is no DOM, no CSS layout, no SVG and no GSAP in QuickJS.

Spike S6 rendered three HyperFrames-format compositions (a GSAP lower third, an SVG + CSS chart,
and a heavy scene of about 450 animated elements with blur, shadows, a backdrop filter and text)
with two renderers, and measured each of ADR-0012's four objections. The full tables are in the
spike report; the figures this decision rests on are below.

| ADR-0012's objection | S6 measured (Windows dev laptop, shared, software raster) |
|---|---|
| **Heavy** | Capture 11-17 fps at 1080p and 4-5 fps at 4K for a lower third or a chart; 1.7-2.6 fps and 0.7-1.3 fps for the heavy scene. End-to-end to a ProRes 4444 file: 81-93 % of that. Cold start 175-460 ms. Peak memory per renderer 240-840 MB (chrome-headless-shell), 620-1,800 MB (Electron). chrome-headless-shell is a 128-132 MB download (298 MB unpacked); Electron is already in the app. |
| **Non-deterministic** | With a virtual clock (`Date`, `performance.now`, `requestAnimationFrame`, timers), seeded `Math.random` and `crypto`, and GSAP timelines primed at load: **byte-identical across processes** (0 of 150 frames differ for every composition with chrome-headless-shell; one frame once with the CDP driver on Electron). In a shuffled order, with whole-tile raster, the lower third and the chart are byte-identical too (0 of 150 frames); the heavy scene's intro still differs on 9-45 of 150 frames (3D-flipped blurred letters, scaling blurred particles: composited layers keep history), so the cache is rendered in fixed parts, in order. Unprimed, a shuffled render changed 149 of 150 heavy frames. |
| **No sandbox guarantees** | 46 planted escapes (network, files, windows, dialogs, devices, persistence, wall clock) and 4 runaway pages, in three renderers: **nothing reached the canary with every layer on**; runaway pages were ended by frame-time, load-time and memory watchdogs. Each single layer leaked: request interception missed WebRTC, WebSocket and preconnect; Chrome's WebRTC flags did not stop STUN in chrome-headless-shell. |
| **Unavailable in headless mode** | chrome-headless-shell runs without a display. The same CDP driver drives Electron's Chromium over `--remote-debugging-pipe` with pixel-identical frames at 1080p, so desktop installs need no second browser. |

Alpha: every capture path gives straight alpha with an exact alpha channel and no dark fringes;
FFmpeg's straight `overlay` reproduces the browser's own composite within 2 levels (PSNR
57-63 dB). HyperFrames' note that BeginFrame drops alpha did not reproduce (BeginFrame frames were
byte-identical to `captureScreenshot` frames). Blending in linear light instead of sRGB changes
soft edges by up to 73 levels; pages that use `backdrop-filter` cannot be precomposed.

## Decision drivers

- Agents already write HTML, CSS and SVG well, and a new scene API has to be taught to them; the
  HyperFrames format is public, documented and ships its own agent skills.
- Preview equals export, and a frame is a pure function of (source, props, frame number).
- An HTML graphic is untrusted code: no network, no files outside its folder, no windows, bounded
  CPU and memory; its text never becomes instructions for an agent (§14, §18).
- The headless engine and the CLI must work without the Electron app (ADR-0002).
- Every action has UI, MCP and CLI parity (ADR-0005); time is flicks (ADR-0004).
- Licences stay GPL-3.0-compatible (ADR-0011); no Remotion code or API (brief D8).

## Considered options

1. **HTML graphics as a new layer kind, rasterised offline by a sandboxed headless Chromium driven
   over the Chrome DevTools Protocol, cached as a transparent intermediate and composited by
   `cutweave-render` like a video layer with alpha** (proposed).
2. **Translate HTML into the QuickJS scene graph.** Rejected: it means reimplementing CSS layout,
   text shaping, SVG, filters and GSAP's DOM writes; every page that works in a browser and not here
   is a bug report.
3. **Live HTML in the editor's own webview, over the preview.** Rejected: not deterministic, not
   frame-exact, not available to the headless engine or export, and preview would no longer equal
   export.
4. **Use HyperFrames' CLI as a subprocess.** Rejected as the product path: it needs Node.js 22, its
   own FFmpeg and Puppeteer, renders whole files rather than frames on demand, and has no frame
   cache, watchdog or untrusted-text contract we control. Kept as a reference (S6 ran it on the
   same files) and as a format to stay compatible with.
5. **Do nothing; offer QuickJS compositions only.** Rejected by the owner's request.

## Decision

**Accepted by the product owner on 2026-12-01:** A yes, HTML graphics are a feature; B Electron's Chromium in desktop installs and chrome-headless-shell fetched on first use elsewhere; C HTML layers blend in sRGB, matching the page; G a Phase 3 epic (3J) after 3B. D and E follow the recommendations below; F (legal review) is open.

S6's pass criteria, all measured
on the Windows development machine: deterministic frames under a virtual clock (across processes
and frame order), straight alpha with no dark fringes, every planted sandbox escape stopped and
logged, a watchdog that ends a runaway page within seconds, and a usable speed at 1080p30 and
4K30.

If accepted, we will:

1. **Add HTML graphics as a layer kind of their own** ("graphic"), next to QuickJS compositions.
   ADR-0012 keeps the built-in templates, text animations and captions on QuickJS, drawn by wgpu
   in real time; a headless browser is allowed for HTML graphics only.
2. **Render with one engine-side driver, two possible executables.** A new engine crate
   (`cutweave-graphics`, no GPU, no UI) speaks the Chrome DevTools Protocol over
   `--remote-debugging-pipe` (no TCP port) to a Chromium:
   - in desktop installs, the app's own Electron executable started in a host mode (S6 measured
     it pixel-identical to chrome-headless-shell with the same driver, at no extra download);
   - in headless, CLI and server installs, chrome-headless-shell from Chrome for Testing at a
     pinned build, fetched on first use with the user's consent and checked by SHA-256 (not
     bundled; see the licence cost below).
   Capture uses `Page.captureScreenshot` with Chrome's fast PNG path (every OS, both executables;
   twice the speed of the default PNG, same pixels in S6). BeginFrame, faster still but only in
   chrome-headless-shell, stays an option once the reference machines confirm it.
3. **Make frames a function of the frame number.** The engine injects a frame runtime before the
   page's scripts: a virtual clock behind `Date`, `performance.now`, `requestAnimationFrame` and
   timers; `Math.random` and `crypto` reseeded per (seed, frame); clip visibility from the
   HyperFrames attributes; GSAP timelines primed once at load and then seeked; CSS and Web
   Animations paused and seeked. Chromium runs with software raster and whole-tile raster. The
   cache is rendered in fixed parts, each from its first frame in order in a fresh page, so its
   bytes do not depend on which worker rendered what. Validation renders a shuffled sample and
   flags pages whose pixels depend on frame order.
4. **Cache, then composite.** Frames come out as straight-alpha 8-bit RGBA PNGs. They are cached
   as they are, stream-copied into intra-only MOV parts (lossless, no second encode), keyed by
   content (snapshot hash, props and their keyframes, size, fps, frame range, renderer build,
   runtime version), and `cutweave-render` draws them as a layer with straight alpha. Preview and
   export read the same cache, so preview equals export.
5. **Sandbox every graphic, whoever wrote it**, with all of S6's layers (request interception from
   a content-addressed snapshot, CSP, a closed network stack, WebRTC removed, popups, dialogs,
   permissions and downloads refused, a fresh profile per process) plus limits from the OS (memory
   and process count per renderer, and no network where the OS can enforce it) and frame-time and
   load-time watchdogs.
6. **Keep parity and the untrusted-text rule.** One command family (`graphic.add`,
   `graphic.validate`, `graphic.update_source`, `graphic.set_props`, `graphic.describe`,
   `graphic.render`) for the UI, MCP and the CLI, one listed MCP tool (`graphic_add`) within
   ADR-0040; every string that comes from a page is returned as untrusted (ADR-0028).
7. **Read the HyperFrames format; copy nothing.** Its attributes and its paused-timeline contract
   are read as a format (Apache-2.0, compatible either way); Remotion contributes ideas only (D8).
   GSAP is not bundled or required: an author who uses it brings it in the graphic's folder.

**For the owner to decide** (with a recommendation each; decided 2026-12-01 as recommended for A, B, C and G, see above):

- **A. Accept HTML graphics as a feature at all,** amending ADR-0012 as above. Recommended: yes.
- **B. Where the browser comes from.** Recommended: Electron's Chromium in desktop installs and
  chrome-headless-shell fetched on first use elsewhere, one driver. Alternatives: chrome-headless-
  shell everywhere (simpler, one binary, 128 MB more for desktop users), or bundle it in
  installers (needs the legal review below).
- **C. Blend space of HTML layers.** Recommended: sRGB, to match the page the author and the agent
  saw (and HyperFrames' and Remotion's output); linear light would keep one rule for the engine.
- **D. The cache intermediate.** Recommended: Chrome's PNG frames in intra-only MOV parts
  (lossless, no re-encode; 0.14-3.5 GB per minute at 1080p in S6 with the default PNG path,
  12-62 % more with the fast one). ProRes 4444 was 2.3-5.7×
  larger and lossy; VP9 alpha tiny but up to 49 levels off in alpha. Both stay export formats.
- **E. GSAP.** Recommended: never bundled or required; the authoring kit teaches the Web
  Animations API, CSS and MIT libraries, and reads GSAP only when the author ships it.
- **F. Legal review** of fetching or bundling Chrome for Testing binaries (their `ABOUT` points to
  Google's Terms of Service), before anything ships.
- **G. When.** Recommended: a Phase 3 epic after 3B (it reuses the inspector and plugin pins), not
  before compositions land.

## Consequences

**Positive**

- Agents and people can bring motion graphics written as web pages, in the format they already
  know, and see them over the video in the preview and the export.
- QuickJS compositions keep their place: built-in templates, text animations and captions stay
  resolution-independent and real-time.
- The cache makes an HTML graphic cost a decode at playback, like a proxy.

**Negative / costs**

- **A browser to ship or fetch.** Desktop installs reuse Electron, but the host mode is new code
  in the app and must never open a window or take the single-instance lock. Installs without the
  app download 128-132 MB (298 MB unpacked on Windows) on first use.
- **Chrome for Testing's licence is not plain BSD.** The source is BSD-3-Clause with
  GPL-compatible third-party code, and Electron (MIT plus those notices) is already shipped. But
  the Chrome for Testing binary says "Google Chrome ... All rights reserved ... See the Terms of
  Service" in its `ABOUT` file. Fetching it onto the user's machine (what Puppeteer and HyperFrames
  do) is the proposal; bundling it in our installers needs a legal review, or a Chromium
  `headless_shell` built from source by us.
- **It is slow and heavy next to QuickJS:** 11-19 fps capture at 1080p for a lower third
  (44 with BeginFrame and the fast PNG path) and under 3 fps for the heavy scene, in software;
  240-840 MB per chrome-headless-shell process, up to 1.8 GB per Electron one. That is why it is a
  cached, offline layer and not a playback-time runtime, and why built-in templates stay on
  QuickJS. A cache of 1080p graphics costs 0.14-3.5 GB per minute.
- **Determinism is good, not absolute:** byte-identical across processes and for in-order
  parts; under random seeking a page with 3D-transformed, blurred, scaling layers still differs
  (the heavy scene's intro, up to 45 of 150 frames). Rendering parts in order keeps the cache
  reproducible; preview equals export because both read the cache.
- **Two blend spaces.** A browser blends in sRGB; `cutweave-render` blends in linear light. Blending
  HTML layers in sRGB matches what the author saw; blending them in linear light keeps one rule
  for the engine. Either way the other one is off by up to 73 levels at soft edges.
- **Pages that read their backdrop cannot be precomposed:** `backdrop-filter` and
  `mix-blend-mode` against the page see nothing behind them when rendered on transparency.
- **Sandbox upkeep:** the probe suite must run on every Chromium update; WebRTC, WebSockets and
  preconnect each bypassed one layer in S6.
- **A new project-format entity** (`GraphicDef` with an embedded snapshot) and a new cache kind,
  both of which need their own ADR when built.

**Follow-ups** (proposed work packages; the WBS is not edited until this ADR is accepted)

Proposed as a new Phase 3 epic, **3J HTML graphics**, after 3B (it reuses 3B.05's inspector and
the plugin registry's pins); ids are placeholders until the integrator places them.

- **3J.01 `cutweave-graphics`: CDP driver and renderer pool** (L, opus). A Rust CDP client over
  `--remote-debugging-pipe` (no TCP port), the request resolver serving a content-addressed
  snapshot (path checks, CSP, refusals logged), the frame runtime (virtual clock, seeded RNG,
  timeline priming, WebRTC removed, clip visibility, GSAP/CSS/WAAPI seeking), capture through
  `Page.captureScreenshot` with the fast PNG path, whole-tile raster, fixed in-order parts in a
  fresh page, crash and hang handling. Acceptance: S6's determinism (byte-identical across
  processes and for in-order parts) and S6's sandbox suite as tests.
- **3J.02 Renderer provisioning** (M). The desktop app's host mode (`--graphics-host`, the Electron
  executable it already ships, skipping the single-instance lock, never showing a window) and the
  path handed to the engine at spawn; for installs without the app, chrome-headless-shell from
  Chrome for Testing at a pinned build, fetched on first use or by `cutweave graphics
  install-browser`, SHA-256 checked, licence shown. The renderer build goes into the cache key.
- **3J.03 OS-level limits** (M). Memory and process limits from the OS (a job object with a memory
  cap and kill-on-close on Windows, a cgroup on Linux, the equivalent on macOS), and no network for
  the renderer process where the OS allows it (Linux network namespace, macOS sandbox profile,
  Windows AppContainer or a firewall rule), measured with S6's probes per OS.
- **3J.04 Graphics cache and compositing** (M). Parts of 60 frames (PNG frames stream-copied into
  MOV, or the intermediate the owner picks) under `<cache>/graphics/<key>/` (resumable, LRU, a `graphics` kind in `media.cache_status` and
  `media.clear_cache`); the decode path; a straight-alpha layer in `cutweave-render` with the
  blend space the owner chooses; preview-size rendering outward from the playhead, a "rendering"
  slate, export at full size; golden frames.
- **3J.05 Model and commands** (M; needs its own ADR for the project format). `GraphicDef`
  (embedded snapshot) and `GraphicItem`; `graphic.add`, `graphic.validate`,
  `graphic.update_source`, `graphic.set_props`, `graphic.describe`, `graphic.render`; one listed
  MCP tool (`graphic_add`) within ADR-0040's budget; `cutweave graphic check <dir>`; untrusted
  wrappers on every page-derived string (ADR-0028); undo and parity tests.
- **3J.06 Props and keyframes** (M). Props declared on the root (HyperFrames-compatible
  `data-composition-variables`) → JSON Schema → the schema-driven inspector (3B.05); static props
  injected before load; keyframed props passed per frame for pages that read them.
- **3J.07 Validation** (S). Lint at add time: no root or duration, unknown or unseekable animation
  sources, order dependence (forward vs a shuffled sample), `backdrop-filter` / `mix-blend-mode`
  against the page background, blocked requests, console errors, fonts not in the folder.
- **3J.08 Authoring kit** (S). An Agent Kit skill and docs: the format, the determinism rules (no
  rAF-integrated state, no timers, no workers, assets in the folder), animation libraries that
  can be bundled (WAAPI, CSS, MIT libraries); GSAP only if the author brings it.
- **3J.09 User flow** (S, ADR-0018). Import an HTML graphic, see it over a clip while it renders,
  change a prop, export; added to `docs/user-flows.md` and the e2e suite.
- **3J.10 Measure on the reference machines** (S). Linux (BeginFrame, no display), macOS, the
  GPU path, and long or video-heavy pages, before the budgets are fixed.

## Links

- Spike report: [spikes/s6-html-graphics/README.md](../../spikes/s6-html-graphics/README.md)
- Architecture: [§12](../01-architecture.md), [§7](../01-architecture.md), [§14](../01-architecture.md), [§18](../01-architecture.md), [§21](../01-architecture.md)
- Related: [ADR-0012](0012-compositions-runtime.md) (amended), [ADR-0011](0011-licensing.md), [ADR-0028](0028-mcp-result-schemas.md) (untrusted text), [ADR-0040](0040-mcp-at-scale.md) (tool budget), [ADR-0002](0002-single-binary-headless-engine.md)
- HyperFrames (Apache-2.0): https://github.com/heygen-com/hyperframes, https://hyperframes.heygen.com/
