// SPDX-License-Identifier: GPL-3.0-or-later
// Renderer (a): chrome-headless-shell (Chrome for Testing) driven over CDP on a pipe.
//
//   node src/render-chrome.mjs --comp lower-third --mode screenshot|beginframe --scale 1|2
//        [--fps 30] [--frames all|a-b|1,2] [--order forward|reverse|shuffle] [--out DIR]
//        [--encode prores|vp9|ffv1] [--gpu] [--no-csp] [--underlay frame.png] [--json result.json]
//        [--frame-timeout-ms 5000] [--mem-limit-mb 0] [--js-heap-mb 512] [--probe]
//
// Every request goes through Fetch interception (serve.mjs); the network stack is also pointed
// at a dead proxy with DNS mapped to nothing, so anything interception misses still fails.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Cdp, withTimeout } from "./cdp.mjs";
import { PROBE_DONE, ffmpegSink, frameList, memSampler, parseArgs, runtimeSource, sha, stats, writeJson } from "./common.mjs";
import { COMPS, SPIKE, chromePath, electronPath } from "./paths.mjs";
import { ORIGIN, compDir, resolve } from "./serve.mjs";

const a = parseArgs(process.argv.slice(2));
const mode = a.mode ?? "screenshot";
const scale = Number(a.scale ?? 1);
const fps = Number(a.fps ?? 30);
const seed = Number(a.seed ?? 1);
const dir = compDir(a.comp ?? "lower-third", COMPS);
const frameTimeout = Number(a["frame-timeout-ms"] ?? 5000);
const t0 = performance.now();
const ms = () => +(performance.now() - t0).toFixed(1);
const log = { blocked: [], dialogs: [], targets: [], console: [], exceptions: [], csp: [], downloads: [], served: 0 };

const tmpRoot = join(SPIKE, ".tmp");
mkdirSync(tmpRoot, { recursive: true });
const profile = mkdtempSync(join(tmpRoot, "chrome-"));
// --binary electron: the same CDP driver against Electron's Chromium (src/electron-cdp-host.mjs).
const isElectron = a.binary === "electron";
const browser = isElectron
  ? { executablePath: electronPath(), buildId: "electron-45.4.1" }
  : chromePath();
const args = [
  "--remote-debugging-pipe",
  `--user-data-dir=${profile}`,
  "--no-first-run",
  "--no-default-browser-check",
  "--hide-scrollbars",
  "--mute-audio",
  "--disable-background-networking",
  "--disable-component-update",
  "--disable-sync",
  "--disable-default-apps",
  "--disable-extensions",
  "--disable-breakpad",
  "--disable-features=Translate,MediaRouter,OptimizationHints,DialMediaRouteProvider,AutofillServerCommunication",
  "--force-color-profile=srgb",
  "--block-new-web-contents",
  `--js-flags=--max-old-space-size=${Number(a["js-heap-mb"] ?? 512)}`,
];
// Network stack: a dead proxy (even for loopback), DNS that resolves nothing, no plain UDP for
// WebRTC. --no-netblock leaves only request interception (and CSP) to show what each layer does.
if (!a["no-netblock"]) {
  args.push(
    "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=<-loopback>",
    "--host-resolver-rules=MAP * ~NOTFOUND",
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--force-webrtc-ip-handling-policy",
  );
}
if (!a.gpu) args.push("--disable-gpu");
// Whole-tile raster: with partial raster Chrome repaints only the damaged part of a tile and keeps
// the rest from earlier frames, so anti-aliased edges can depend on which frames came before.
if (a["whole-tile"]) args.push("--disable-partial-raster");
// BeginFrame screenshots ignore an emulated device scale factor (measured: a 2x emulation still
// gave 1920x1080 frames), so in that mode the scale is a launch flag instead.
if (mode === "beginframe" && scale !== 1) args.push(`--force-device-scale-factor=${scale}`);
if (mode === "beginframe") {
  args.push(
    "--deterministic-mode",
    "--enable-begin-frame-control",
    "--disable-new-content-rendering-timeout",
    "--run-all-compositor-stages-before-draw",
    "--disable-threaded-animation",
    "--disable-threaded-scrolling",
    "--disable-checker-imaging",
    "--disable-image-animation-resync",
  );
}
if (isElectron) args.push(join(SPIKE, "src", "electron-cdp-host.mjs"), "--scale", String(scale), ...(a.gpu ? [] : ["--no-gpu"]));
const env = { ...process.env };
delete env.ELECTRON_RUN_AS_NODE;
const proc = spawn(browser.executablePath, args, { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"], env });
let stderr = "";
proc.stderr.on("data", (d) => {
  stderr += d;
  if (stderr.length > 20000) stderr = stderr.slice(-20000);
});
let watchdog = null;
const mem = memSampler(proc.pid, {
  killAboveMb: Number(a["mem-limit-mb"] ?? 0),
  onKill: (j) => {
    watchdog = { kind: "memory", ...j };
  },
});
const cdp = new Cdp(proc.stdio[3], proc.stdio[4]);
const exited = new Promise((r) => proc.on("exit", (code, sig) => r({ code, sig, at: ms() })));

let killedAt = null;
function killTree(reason) {
  if (killedAt) return;
  killedAt = { reason, at: ms() };
  spawn("taskkill", ["/T", "/F", "/PID", String(proc.pid)], { stdio: "ignore" });
}

let goneReject;
const gone = new Promise((_, rej) => (goneReject = rej));
gone.catch(() => {});
const result = { renderer: isElectron ? "electron-cdp" : "chrome-headless-shell", version: browser.buildId, fastPng: !!a["fast-png"], primeTimelines: !a["no-prime"], mode, scale, fps, comp: a.comp, gpu: !!a.gpu };
const extra = {};
if (a.underlay) extra["/__underlay.png"] = readFileSync(a.underlay);

async function main() {
  const v = await cdp.send("Browser.getVersion");
  result.product = v.product;
  const tBrowser = ms();

  const W = 1920;
  const H = 1080;
  let targetId;
  if (isElectron) {
    // The host opens one offscreen window; find its page target.
    for (let i = 0; i < 100 && !targetId; i++) {
      const { targetInfos } = await cdp.send("Target.getTargets");
      targetId = targetInfos.find((x) => x.type === "page")?.targetId;
      if (!targetId) await new Promise((r) => setTimeout(r, 50));
    }
    if (!targetId) throw new Error("no page target from the Electron host");
  } else {
    ({ targetId } = await cdp.send("Target.createTarget", {
      url: "about:blank",
      width: mode === "beginframe" ? W : W * scale,
      height: mode === "beginframe" ? H : H * scale,
      enableBeginFrameControl: mode === "beginframe",
    }));
  }
  const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
  const s = cdp.session(sessionId);
  await cdp.send("Target.setDiscoverTargets", { discover: true });
  // Downloads: refused and reported, never written.
  await cdp.send("Browser.setDownloadBehavior", { behavior: "deny", eventsEnabled: true }).catch(() => {});
  cdp.on("Browser.downloadWillBegin", (p) => log.downloads.push({ url: String(p.url).slice(0, 200), at: ms() }));
  cdp.on("Target.targetCreated", ({ targetInfo }) => {
    if (targetInfo.targetId !== targetId && targetInfo.type !== "browser") {
      log.targets.push({ type: targetInfo.type, url: targetInfo.url, at: ms() });
      if (targetInfo.type === "page") cdp.send("Target.closeTarget", { targetId: targetInfo.targetId }).catch(() => {});
    }
  });

  s.on("Fetch.requestPaused", async (p) => {
    const r = resolve(dir, p.request.url, { csp: !a["no-csp"], extra });
    try {
      if (!r.ok) {
        log.blocked.push({ url: p.request.url.slice(0, 200), type: p.resourceType, reason: r.reason, at: ms() });
        await s.send("Fetch.failRequest", { requestId: p.requestId, errorReason: "BlockedByClient" });
      } else {
        log.served++;
        await s.send("Fetch.fulfillRequest", {
          requestId: p.requestId,
          responseCode: r.status,
          responseHeaders: Object.entries(r.headers).map(([name, value]) => ({ name, value })),
          body: r.body.toString("base64"),
        });
      }
    } catch {}
  });
  s.on("Page.javascriptDialogOpening", (p) => {
    log.dialogs.push({ type: p.type, message: String(p.message).slice(0, 100), at: ms() });
    s.send("Page.handleJavaScriptDialog", { accept: false }).catch(() => {});
  });
  s.on("Runtime.consoleAPICalled", (p) => {
    if (log.console.length < 200) log.console.push(p.args.map((x) => x.value ?? x.description).join(" ").slice(0, 300));
  });
  s.on("Runtime.exceptionThrown", (p) => {
    if (log.exceptions.length < 50) log.exceptions.push(String(p.exceptionDetails.exception?.description ?? p.exceptionDetails.text).slice(0, 300));
  });
  s.on("Log.entryAdded", ({ entry }) => {
    if (log.csp.length < 200 && /Content Security Policy|blocked|Not allowed/i.test(entry.text)) log.csp.push(entry.text.slice(0, 300));
  });
  s.on("Page.fileChooserOpened", () => log.dialogs.push({ type: "file-chooser", at: ms() }));

  await Promise.all([
    s.send("Page.enable"),
    s.send("Runtime.enable"),
    s.send("Log.enable"),
    s.send("Fetch.enable", { patterns: [{ urlPattern: "*", requestStage: "Request" }] }),
    s.send("Page.setInterceptFileChooserDialog", { enabled: true }),
    isElectron ? Promise.resolve() : s.send("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: mode === "beginframe" ? 0 : scale, mobile: false }),
    s.send("Emulation.setDefaultBackgroundColorOverride", { color: { r: 0, g: 0, b: 0, a: 0 } }),
    s.send("Page.addScriptToEvaluateOnNewDocument", { source: runtimeSource(fps, seed, { probePrint: !!a["probe-print"], noWebRTC: !a["allow-webrtc"], primeTimelines: !a["no-prime"], flatGsap: !!a["flat-gsap"], noWillChange: !!a["no-will-change"] }), runImmediately: true }),
    s.send("Inspector.enable"),
  ]);
  s.on("Inspector.targetCrashed", () => {
    result.rendererGone = { reason: "crashed", at: ms() };
    goneReject(new Error("renderer crashed"));
  });
  if (a.underlay) {
    await s.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `document.addEventListener("DOMContentLoaded", () => { const st = document.createElement("style"); st.textContent = "html{background:url(/__underlay.png) 0 0/100% 100% no-repeat !important}"; document.head.appendChild(st); });`,
    });
  }

  const interval = 1000 / fps;
  let tick = 1000;
  const begin = (screenshot) =>
    s.send("HeadlessExperimental.beginFrame", {
      frameTimeTicks: (tick += interval),
      interval,
      noDisplayUpdates: !screenshot,
      ...(screenshot ? { screenshot: { format: "png", optimizeForSpeed: !!a["fast-png"] } } : {}),
    });

  const loaded = new Promise((r) => s.on("Page.loadEventFired", r));
  await s.send("Page.navigate", { url: `${ORIGIN}/index.html` });
  let pumping = mode === "beginframe";
  const pump = (async () => {
    while (pumping) {
      await begin(false).catch(() => {});
      await new Promise((r) => setTimeout(r, 15));
    }
  })();
  const loadTimeout = Number(a["load-timeout-ms"] ?? 20000);
  await withTimeout(loaded, loadTimeout, "page load").catch((e) => {
    if (e.timeout) {
      result.watchdog = { kind: "load-time", at: ms() };
      killTree("load-timeout");
    }
    throw e;
  });
  const ready = await withTimeout(
    s.send("Runtime.evaluate", { expression: "window.__cw.ready", awaitPromise: true, returnByValue: true }),
    20000,
    "ready",
  );
  pumping = false;
  await pump;
  result.info = ready.result.value;
  const tReady = ms();
  result.coldStartMs = { browser: tBrowser, ready: tReady };

  const total = Math.round((result.info.duration || 1) * fps);
  const frames = frameList(a.frames, total, a.order);
  const outDir = a.out ? join(a.out) : null;
  if (outDir) mkdirSync(outDir, { recursive: true });
  const sink = a.encode ? ffmpegSink(a.encode, fps, join(outDir ?? join(SPIKE, "out"), `${a.comp}-${mode}-${scale}x`)) : null;

  const seekMs = [];
  const capMs = [];
  const hashes = {};
  const frameErrors = [];
  let last = null;
  const tLoop = performance.now();
  for (const n of frames) {
    const t1 = performance.now();
    let r;
    try {
      r = await withTimeout(
        Promise.race([gone, s.send("Runtime.evaluate", { expression: `window.__cw.renderFrame(${n})`, awaitPromise: true, returnByValue: true })]),
        frameTimeout,
        `renderFrame(${n})`,
      );
    } catch (e) {
      if (e.timeout) {
        result.watchdog = { kind: "time", frame: n, at: ms() };
        s.send("Runtime.terminateExecution").catch(() => {});
        killTree("frame-timeout");
      }
      throw e;
    }
    if (r.exceptionDetails) frameErrors.push({ frame: n, error: r.exceptionDetails.exception?.description?.slice(0, 200) });
    if (r.result?.value?.errors?.length) frameErrors.push({ frame: n, errors: r.result.value.errors });
    const t2 = performance.now();
    let png;
    if (mode === "beginframe") {
      const bf = await withTimeout(begin(true), frameTimeout, `beginFrame(${n})`);
      png = bf.screenshotData ? Buffer.from(bf.screenshotData, "base64") : last;
    } else {
      const shot = await withTimeout(
        s.send("Page.captureScreenshot", { format: "png", fromSurface: true, captureBeyondViewport: false, optimizeForSpeed: !!a["fast-png"] }),
        frameTimeout,
        `captureScreenshot(${n})`,
      );
      png = Buffer.from(shot.data, "base64");
    }
    const t3 = performance.now();
    last = png;
    seekMs.push(t2 - t1);
    capMs.push(t3 - t2);
    hashes[n] = png ? sha(png) : null;
    if (outDir && !a.encode) writeFileSync(join(outDir, `f${String(n).padStart(4, "0")}.png`), png);
    if (sink) await sink.write(png);
  }
  const loopMs = performance.now() - tLoop;
  if (sink) await sink.end();
  const tDone = ms();
  result.frames = frames.length;
  result.order = a.order ?? "forward";
  result.seekMs = stats(seekMs);
  result.captureMs = stats(capMs);
  result.captureFps = +((frames.length * 1000) / (seekMs.reduce((x, y) => x + y, 0) + capMs.reduce((x, y) => x + y, 0))).toFixed(2);
  result.loopFps = +((frames.length * 1000) / loopMs).toFixed(2);
  result.endToEndMs = tDone;
  result.endToEndFps = +((frames.length * 1000) / tDone).toFixed(2);
  result.encode = sink ? sink.file : null;
  result.hashes = hashes;
  result.frameErrors = frameErrors.slice(0, 20);
  if (a.probe) {
    await withTimeout(s.send("Runtime.evaluate", { expression: PROBE_DONE, awaitPromise: true }), 60000, "probe").catch(() => {});
    const pr = await s.send("Runtime.evaluate", { expression: "JSON.stringify(window.__probe ?? null)", returnByValue: true });
    result.probe = JSON.parse(pr.result.value);
  }
  if (isElectron) killTree("done");
  else await cdp.send("Browser.close").catch(() => {});
}

let failure = null;
try {
  await main();
} catch (e) {
  failure = String(e.stack ?? e).slice(0, 600);
  killTree("error");
}
const exit = await withTimeout(exited, 10000, "browser exit").catch(() => {
  killTree("exit-timeout");
  return exited;
});
result.memory = await mem.done;
result.exit = exit;
result.killed = killedAt;
if (watchdog) result.watchdog = watchdog;
result.failure = failure;
result.log = log;
if (failure) result.stderrTail = stderr.slice(-1500);
try {
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
} catch {} // a profile file still locked by Windows must not lose the result
if (a.json) writeJson(a.json, result);
const { hashes, log: l, ...brief } = result;
console.log(JSON.stringify({ ...brief, blocked: l.blocked.length, dialogs: l.dialogs.length }, null, 1).slice(0, 3000));
process.exit(failure ? 1 : 0);
