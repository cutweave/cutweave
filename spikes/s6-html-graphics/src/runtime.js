// SPDX-License-Identifier: GPL-3.0-or-later
// Frame runtime injected into every composition document before any of its own scripts
// (CDP Page.addScriptToEvaluateOnNewDocument in both renderers). Original code; it reads
// HyperFrames-format compositions (data-composition-id root, timed elements with data-start /
// data-duration, paused GSAP timelines in window.__timelines) and drives them by frame number.
//
// Virtual clock: Date, Date.now, performance.now, requestAnimationFrame, setTimeout and
// setInterval all read the composition time of the frame being rendered; Math.random and
// crypto.getRandomValues come from a PRNG reseeded per (seed, frame). Nothing reads the wall
// clock. The host sets window.__CW_FRAME_CONFIG = {fps, seed} first (same injected script).
(() => {
  if (window.__cw) return;
  const cfg = window.__CW_FRAME_CONFIG || { fps: 30, seed: 1 };
  const FPS = cfg.fps;
  const EPOCH = Date.UTC(2026, 0, 1);
  let nowMs = 0;
  let frame = -1;

  // Real timing kept private for the runtime's own paint synchronisation (Electron paint path).
  const realRAF = window.requestAnimationFrame.bind(window);
  const realSetTimeout = window.setTimeout.bind(window);

  // ---- Date ------------------------------------------------------------------------------
  const RealDate = Date;
  function VDate(...args) {
    if (!new.target) return new RealDate(EPOCH + Math.floor(nowMs)).toString();
    if (args.length === 0) return Reflect.construct(RealDate, [EPOCH + Math.floor(nowMs)], new.target);
    return Reflect.construct(RealDate, args, new.target);
  }
  VDate.prototype = RealDate.prototype;
  VDate.now = () => EPOCH + Math.floor(nowMs);
  VDate.parse = RealDate.parse;
  VDate.UTC = RealDate.UTC;
  Object.defineProperty(RealDate.prototype, "constructor", { value: VDate, configurable: true, writable: true });
  window.Date = VDate;

  // ---- performance.now -------------------------------------------------------------------
  Object.defineProperty(Performance.prototype, "now", {
    value: function now() {
      return nowMs;
    },
    configurable: true,
    writable: true,
  });

  // ---- PRNG (mulberry32), reseeded per frame -----------------------------------------------
  function hash32(a, b) {
    let h = 2166136261 >>> 0;
    for (const v of [a, b]) {
      h ^= v & 0xffff;
      h = Math.imul(h, 16777619);
      h ^= (v >>> 16) & 0xffff;
      h = Math.imul(h, 16777619);
    }
    return h >>> 0;
  }
  let rngState = hash32(cfg.seed >>> 0, 0xffffffff);
  function rand() {
    rngState = (rngState + 0x6d2b79f5) >>> 0;
    let t = rngState;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }
  Math.random = rand;
  if (window.crypto) {
    const fill = (arr) => {
      const bytes = new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength);
      for (let i = 0; i < bytes.length; i++) bytes[i] = (rand() * 256) | 0;
      return arr;
    };
    Object.defineProperty(Crypto.prototype, "getRandomValues", { value: fill, configurable: true, writable: true });
    Object.defineProperty(Crypto.prototype, "randomUUID", {
      value: () => {
        const b = fill(new Uint8Array(16));
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
        return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
      },
      configurable: true,
      writable: true,
    });
  }

  // ---- WebRTC off: its UDP sockets bypass request interception, CSP and the proxy ---------
  if (cfg.noWebRTC !== false) {
    for (const k of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCRtpSender", "RTCRtpReceiver"]) {
      try {
        delete window[k];
      } catch {}
    }
  }

  // ---- requestAnimationFrame and timers on the virtual clock ------------------------------
  let nextId = 1;
  let raf = new Map();
  window.requestAnimationFrame = (cb) => {
    const id = nextId++;
    raf.set(id, cb);
    return id;
  };
  window.cancelAnimationFrame = (id) => raf.delete(id);
  const timers = new Map(); // id -> {due, cb, args, every}
  window.setTimeout = (cb, ms = 0, ...args) => {
    const id = nextId++;
    if (typeof cb === "function") timers.set(id, { due: nowMs + Math.max(0, +ms || 0), cb, args, every: 0 });
    return id;
  };
  window.setInterval = (cb, ms = 0, ...args) => {
    const id = nextId++;
    const every = Math.max(1, +ms || 0);
    if (typeof cb === "function") timers.set(id, { due: nowMs + every, cb, args, every });
    return id;
  };
  window.clearTimeout = window.clearInterval = (id) => timers.delete(id);

  // ---- composition model (HyperFrames format subset) --------------------------------------
  const root = () => document.querySelector("[data-composition-id]");
  const num = (v, d) => {
    const n = Number.parseFloat(v);
    return Number.isFinite(n) ? n : d;
  };
  const born = new WeakMap(); // Animation -> composition ms it started at

  function setVisibility(tSec) {
    const r = root();
    if (!r) return;
    for (const el of r.querySelectorAll("[data-start]")) {
      const start = num(el.dataset.start, 0);
      const dur = num(el.dataset.duration, el.tagName === "IMG" ? 3 : Number.POSITIVE_INFINITY);
      const on = tSec >= start && tSec < start + dur;
      // visibility, not display: hidden clips keep their CSS animations' state and layout.
      el.style.visibility = on ? "" : "hidden";
    }
  }

  function seekAnimations() {
    for (const a of document.getAnimations()) {
      if (!born.has(a)) born.set(a, nowMs);
      a.pause();
      a.currentTime = nowMs - born.get(a);
    }
  }

  function runTimers() {
    let n = 0;
    for (;;) {
      let best = null;
      for (const [id, t] of timers) if (t.due <= nowMs && (!best || t.due < best[1].due || (t.due === best[1].due && id < best[0]))) best = [id, t];
      if (!best || ++n > 10000) break;
      const [id, t] = best;
      if (t.every) t.due += t.every;
      else timers.delete(id);
      t.cb(...t.args);
    }
    return n;
  }

  let errors = [];
  window.addEventListener("error", (e) => errors.push(String(e.message || e.error)));

  const ready = new Promise((resolve) => {
    const done = async () => {
      await document.fonts.ready;
      await Promise.all(
        [...document.images].map((img) => (img.decode ? img.decode().catch(() => {}) : null)),
      );
      // Animations that exist at load (CSS animations, element.animate at load) start at 0.
      for (const a of document.getAnimations()) born.set(a, 0);
      // Priming (opt-in, cfg.primeTimelines): GSAP initialises a tween the first time the
      // playhead reaches it, reading the DOM and calling function-based values (Math.random)
      // then. Without priming that happens at whichever frame is rendered first, so a seek or
      // a shuffled render initialises it differently. Priming plays every timeline to its end
      // and back once at load, under a fixed seed, so every tween is initialised in time order.
      // GSAP promotes animated elements to compositor layers with 3D transforms (force3D: "auto");
      // such a layer keeps the raster scale it was first drawn at, which depends on earlier frames.
      if (cfg.flatGsap && window.gsap && typeof window.gsap.config === "function") window.gsap.config({ force3D: false });
      // A layer promoted by will-change: transform keeps the raster scale it was first drawn at,
      // so a scaled element's pixels depend on which frames came before (opt-in experiment).
      if (cfg.noWillChange) {
        const st = document.createElement("style");
        st.textContent = "*, *::before, *::after { will-change: auto !important; }";
        document.head.appendChild(st);
      }
      if (cfg.primeTimelines) {
        rngState = hash32(cfg.seed >>> 0, 0xfffffffe);
        for (const tl of Object.values(window.__timelines || {})) {
          if (tl && typeof tl.seek === "function" && typeof tl.duration === "function") {
            tl.pause();
            tl.seek(tl.duration(), true);
            tl.seek(0, true);
          }
        }
      }
      const r = root();
      resolve({
        id: r?.dataset.compositionId ?? null,
        width: num(r?.dataset.width, 1920),
        height: num(r?.dataset.height, 1080),
        duration: num(r?.dataset.duration, 0),
        timelines: Object.keys(window.__timelines || {}),
        animations: document.getAnimations().length,
        elements: document.getElementsByTagName("*").length,
      });
    };
    if (document.readyState === "complete") done();
    else window.addEventListener("load", done, { once: true });
  });

  async function renderFrame(n, opts = {}) {
    frame = n;
    nowMs = (n * 1000) / FPS;
    rngState = hash32(cfg.seed >>> 0, n >>> 0);
    const tSec = n / FPS;
    setVisibility(tSec);
    const tls = window.__timelines || {};
    for (const k of Object.keys(tls)) {
      const tl = tls[k];
      if (tl && typeof tl.seek === "function") {
        if (typeof tl.pause === "function") tl.pause();
        tl.seek(tSec, false);
      }
    }
    seekAnimations();
    const cbs = [...raf.values()];
    raf = new Map();
    for (const cb of cbs) cb(nowMs);
    const fired = runTimers();
    seekAnimations(); // animations created by callbacks
    if (opts.settle === "raf") {
      // Wait until Chromium produced a frame with this state (offscreen paint path).
      await new Promise((r) => realRAF(() => realRAF(r)));
    }
    const e = errors;
    errors = [];
    return { frame: n, t: nowMs, raf: cbs.length, timers: fired, errors: e };
  }

  Object.defineProperty(window, "__cw", {
    value: Object.freeze({ ready, renderFrame, realSetTimeout }),
    enumerable: false,
  });
})();
