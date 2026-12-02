// SPDX-License-Identifier: GPL-3.0-or-later
// Renderer (b), the Electron side: Electron's own Chromium, an offscreen transparent window in
// an in-memory session. Started by src/render-electron.mjs (which samples memory and kills the
// tree on a time or memory watchdog), never directly. Writes its result JSON to --json.
//
//   capture modes: --mode capture (webContents.capturePage after a real two-rAF settle)
//                  --mode paint   (the next offscreen 'paint' event after the settle)
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BrowserWindow, app, session } from "electron";
import { PROBE_DONE, ffmpegSink, frameList, parseArgs, runtimeSource, sha, stats, writeJson } from "./common.mjs";
import { COMPS, SPIKE } from "./paths.mjs";
import { ORIGIN, compDir, resolve } from "./serve.mjs";

const a = parseArgs(process.argv.slice(2));
const mode = a.mode ?? "capture";
const scale = Number(a.scale ?? 1);
const fps = Number(a.fps ?? 30);
const seed = Number(a.seed ?? 1);
const dir = compDir(a.comp ?? "lower-third", COMPS);
const frameTimeout = Number(a["frame-timeout-ms"] ?? 5000);
const t0 = performance.now();
const trace = (s) => a.trace && process.stderr.write(`S6TRACE ${s} ${(performance.now() - t0).toFixed(0)}
`);
const ms = () => +(performance.now() - t0).toFixed(1);
const log = { blocked: [], dialogs: [], targets: [], console: [], exceptions: [], csp: [], permissions: [], navigations: [], downloads: [], served: 0 };
let goneReject;
const gone = new Promise((_, rej) => (goneReject = rej));
gone.catch(() => {});
const result = { renderer: "electron-offscreen", version: process.versions.electron, chrome: process.versions.chrome, primeTimelines: !a["no-prime"], mode, scale, fps, comp: a.comp, gpu: !!a.gpu };

app.commandLine.appendSwitch("force-color-profile", "srgb");
if (!a["no-netblock"]) {
  app.commandLine.appendSwitch("proxy-server", "http://127.0.0.1:9");
  app.commandLine.appendSwitch("proxy-bypass-list", "<-loopback>");
  app.commandLine.appendSwitch("host-resolver-rules", "MAP * ~NOTFOUND");
  app.commandLine.appendSwitch("webrtc-ip-handling-policy", "disable_non_proxied_udp");
  app.commandLine.appendSwitch("force-webrtc-ip-handling-policy");
}
app.commandLine.appendSwitch("js-flags", `--max-old-space-size=${Number(a["js-heap-mb"] ?? 512)}`);
app.commandLine.appendSwitch("disable-features", "Translate,MediaRouter,OptimizationHints,DialMediaRouteProvider");
if (!a.gpu) app.disableHardwareAcceleration();
if (a["whole-tile"]) app.commandLine.appendSwitch("disable-partial-raster");
app.on("window-all-closed", () => {});

const timeout = (p, msLimit, what) => {
  let t;
  return Promise.race([
    p,
    new Promise((_, rej) => {
      t = setTimeout(() => rej(Object.assign(new Error(`timeout: ${what}`), { timeout: true })), msLimit);
    }),
  ]).finally(() => clearTimeout(t));
};

async function main() {
  trace("main");
  await app.whenReady();
  trace("ready");
  const tApp = ms();
  const ses = session.fromPartition(`s6-gfx-${process.pid}`, { cache: false });
  const extra = {};
  if (a.underlay) extra["/__underlay.png"] = readFileSync(a.underlay);
  ses.protocol.handle("https", (req) => {
    const r = resolve(dir, req.url, { csp: !a["no-csp"], extra });
    if (!r.ok) {
      log.blocked.push({ url: req.url.slice(0, 200), reason: r.reason, via: "protocol", at: ms() });
      return new Response("blocked", { status: 403 });
    }
    log.served++;
    return new Response(r.body, { status: r.status, headers: r.headers });
  });
  ses.protocol.handle("http", (req) => {
    log.blocked.push({ url: req.url.slice(0, 200), reason: "http", via: "protocol", at: ms() });
    return new Response("blocked", { status: 403 });
  });
  ses.webRequest.onBeforeRequest({ urls: ["<all_urls>"] }, (d, cb) => {
    const ok = d.url.startsWith(`${ORIGIN}/`) || d.url.startsWith("data:") || d.url.startsWith("blob:");
    if (!ok) log.blocked.push({ url: d.url.slice(0, 200), type: d.resourceType, reason: "webRequest", via: "webRequest", at: ms() });
    cb(ok ? {} : { cancel: true });
  });
  ses.setPermissionRequestHandler((_wc, permission, cb) => {
    log.permissions.push({ permission, at: ms() });
    cb(false);
  });
  ses.setPermissionCheckHandler(() => false);
  ses.on("will-download", (e, item) => {
    log.downloads.push({ url: item.getURL().slice(0, 200), at: ms() });
    e.preventDefault();
  });

  const W = 1920 * scale;
  const H = 1080 * scale;
  const win = new BrowserWindow({
    show: false,
    width: W,
    height: H,
    useContentSize: true,
    frame: false,
    transparent: true,
    backgroundColor: "#00000000",
    enableLargerThanScreen: true,
    webPreferences: {
      offscreen: true,
      session: ses,
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      webSecurity: true,
      spellcheck: false,
      backgroundThrottling: false,
      disableDialogs: true,
      zoomFactor: scale,
      navigateOnDragDrop: false,
      autoplayPolicy: "document-user-activation-required",
    },
  });
  win.setContentSize(W, H);
  const wc = win.webContents;
  wc.setFrameRate(240);
  if (!a["no-netblock"]) wc.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
  wc.setWindowOpenHandler(({ url }) => {
    log.targets.push({ type: "window.open", url: url.slice(0, 200), at: ms() });
    return { action: "deny" };
  });
  let navigatedOnce = false;
  wc.on("will-navigate", (e, url) => {
    if (navigatedOnce) {
      log.navigations.push({ url: url.slice(0, 200), at: ms() });
      e.preventDefault();
    }
  });
  wc.on("will-frame-navigate", (e) => {
    if (!e.isMainFrame) return;
    if (navigatedOnce && !e.url.startsWith(`${ORIGIN}/`)) {
      log.navigations.push({ url: e.url.slice(0, 200), frame: "main", at: ms() });
      e.preventDefault();
    }
  });
  wc.on("render-process-gone", (_e, d) => {
    result.rendererGone = { ...d, at: ms() };
    goneReject(new Error(`renderer gone: ${d.reason}`));
  });

  // CDP commands wait for a renderer: give the window one before attaching.
  await timeout(wc.loadURL("about:blank"), 20000, "about:blank");
  const dbg = wc.debugger;
  trace("window");
  dbg.attach("1.3");
  trace("attached");
  dbg.on("message", (_e, method, p) => {
    if (method === "Runtime.consoleAPICalled" && log.console.length < 200) log.console.push(p.args.map((x) => x.value ?? x.description).join(" ").slice(0, 300));
    if (method === "Runtime.exceptionThrown" && log.exceptions.length < 50) log.exceptions.push(String(p.exceptionDetails.exception?.description ?? p.exceptionDetails.text).slice(0, 300));
    if (method === "Log.entryAdded" && log.csp.length < 200 && /Content Security Policy|blocked|Not allowed/i.test(p.entry.text)) log.csp.push(p.entry.text.slice(0, 300));
    if (method === "Page.javascriptDialogOpening") {
      log.dialogs.push({ type: p.type, message: String(p.message).slice(0, 100), at: ms() });
      dbg.sendCommand("Page.handleJavaScriptDialog", { accept: false }).catch(() => {});
    }
  });
  const send = (m, p = {}) => dbg.sendCommand(m, p);
  await Promise.all([
    send("Page.enable"),
    send("Runtime.enable"),
    send("Log.enable"),
    send("Page.addScriptToEvaluateOnNewDocument", { source: runtimeSource(fps, seed, { probePrint: !!a["probe-print"], noWebRTC: !a["allow-webrtc"], primeTimelines: !a["no-prime"], flatGsap: !!a["flat-gsap"], noWillChange: !!a["no-will-change"] }), runImmediately: true }),
  ]);
  if (a.underlay) {
    await send("Page.addScriptToEvaluateOnNewDocument", {
      source: `document.addEventListener("DOMContentLoaded", () => { const st = document.createElement("style"); st.textContent = "html{background:url(/__underlay.png) 0 0/100% 100% no-repeat !important}"; document.head.appendChild(st); });`,
    });
  }

  let lastPaint = null;
  let paintWaiter = null;
  let paints = 0;
  wc.on("paint", (_e, _dirty, image) => {
    paints++;
    lastPaint = image;
    if (paintWaiter) {
      const w = paintWaiter;
      paintWaiter = null;
      w(image);
    }
  });

  trace("loading");
  await timeout(wc.loadURL(`${ORIGIN}/index.html`), Number(a["load-timeout-ms"] ?? 20000), "load").catch((e) => {
    if (e.timeout) {
      result.watchdog = { kind: "load-time", at: ms() };
      wc.forcefullyCrashRenderer();
    }
    throw e;
  });
  navigatedOnce = true;
  trace("loaded");
  const ready = await timeout(send("Runtime.evaluate", { expression: "window.__cw.ready", awaitPromise: true, returnByValue: true }), 20000, "ready");
  result.info = ready.result.value;
  result.coldStartMs = { app: tApp, ready: ms() };
  process.stdout.write("S6READY\n");

  const total = Math.round((result.info.duration || 1) * fps);
  const frames = frameList(a.frames, total, a.order);
  const outDir = a.out ?? null;
  if (outDir) mkdirSync(outDir, { recursive: true });
  const sink = a.encode ? ffmpegSink(a.encode, fps, join(outDir ?? join(SPIKE, "out"), `${a.comp}-electron-${mode}-${scale}x`)) : null;
  const seekMs = [];
  const capMs = [];
  const hashes = {};
  const frameErrors = [];
  const tLoop = performance.now();
  let rawSaved = false;
  for (const n of frames) {
    const t1 = performance.now();
    let r;
    try {
      r = await timeout(Promise.race([gone, send("Runtime.evaluate", { expression: `window.__cw.renderFrame(${n}, {settle: "raf"})`, awaitPromise: true, returnByValue: true })]), frameTimeout, `renderFrame(${n})`);
    } catch (e) {
      if (e.timeout) {
        result.watchdog = { kind: "time", frame: n, at: ms() };
        send("Runtime.terminateExecution").catch(() => {});
        wc.forcefullyCrashRenderer();
      }
      throw e;
    }
    if (r.exceptionDetails) frameErrors.push({ frame: n, error: r.exceptionDetails.exception?.description?.slice(0, 200) });
    const t2 = performance.now();
    let image;
    if (mode === "paint") {
      image = await timeout(
        new Promise((res) => {
          paintWaiter = res;
          wc.invalidate();
        }),
        frameTimeout,
        `paint(${n})`,
      );
    } else {
      image = await timeout(wc.capturePage(), frameTimeout, `capturePage(${n})`);
    }
    const png = image.toPNG();
    const t3 = performance.now();
    seekMs.push(t2 - t1);
    capMs.push(t3 - t2);
    hashes[n] = sha(png);
    if (sink) await sink.write(png);
    else if (outDir) {
      writeFileSync(join(outDir, `f${String(n).padStart(4, "0")}.png`), png);
      if (!rawSaved && a["raw-frame"] && Number(a["raw-frame"]) === n) {
        const sz = image.getSize();
        writeFileSync(join(outDir, `f${String(n).padStart(4, "0")}.bgra`), image.toBitmap());
        writeFileSync(join(outDir, `f${String(n).padStart(4, "0")}.bgra.json`), JSON.stringify(sz));
        rawSaved = true;
      }
    }
  }
  const loopMs = performance.now() - tLoop;
  if (sink) await sink.end();
  result.encode = sink ? sink.file : null;
  result.frames = frames.length;
  result.order = a.order ?? "forward";
  result.paints = paints;
  result.seekMs = stats(seekMs);
  result.captureMs = stats(capMs);
  result.captureFps = +((frames.length * 1000) / (seekMs.reduce((x, y) => x + y, 0) + capMs.reduce((x, y) => x + y, 0))).toFixed(2);
  result.loopFps = +((frames.length * 1000) / loopMs).toFixed(2);
  result.imageSize = lastPaint?.getSize?.() ?? null;
  result.hashes = hashes;
  result.frameErrors = frameErrors.slice(0, 20);
  if (a.probe) {
    await timeout(send("Runtime.evaluate", { expression: PROBE_DONE, awaitPromise: true }), 60000, "probe").catch(() => {});
    const pr = await send("Runtime.evaluate", { expression: "JSON.stringify(window.__probe ?? null)", returnByValue: true });
    result.probe = JSON.parse(pr.result.value);
  }
}

// No top-level await: an ESM main module that awaits app.whenReady() at top level deadlocks,
// because 'ready' fires only after the main module has finished evaluating.
main().then(
  () => finish(null),
  (e) => finish(String(e.stack ?? e).slice(0, 600)),
);
function finish(failure) {
  result.failure = failure;
  result.log = log;
  result.mainDoneMs = ms();
  if (a.json) writeJson(a.json, result);
  app.exit(failure ? 1 : 0);
}
