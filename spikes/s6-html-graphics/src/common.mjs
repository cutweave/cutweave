// SPDX-License-Identifier: GPL-3.0-or-later
// Shared by both renderers: argument parsing, frame order, the memory sidecar, the FFmpeg sink.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ffmpegBin, SPIKE } from "./paths.mjs";

export function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) continue;
    const k = a.slice(2);
    const v = argv[i + 1] && !argv[i + 1].startsWith("--") ? argv[++i] : "true";
    out[k] = v;
  }
  return out;
}

export function runtimeSource(fps, seed, extra = {}) {
  const rt = readFileSync(join(SPIKE, "src", "runtime.js"), "utf8");
  return `window.__CW_FRAME_CONFIG = ${JSON.stringify({ fps, seed, ...extra })};\n${rt}`;
}

/** Page expression that resolves once the planted probe page has finished (bounded by the caller). */
export const PROBE_DONE = `new Promise((r) => { (function w() { if (window.__probe && window.__probe.done) r(true); else window.__cw.realSetTimeout(w, 100); })(); })`;

/** Frame list from --frames ("all", "a-b", "1,5,9") and --order (forward|reverse|shuffle). */
export function frameList(spec, total, order, seed = 7) {
  let frames;
  if (!spec || spec === "all") frames = [...Array(total).keys()];
  else if (/^\d+-\d+$/.test(spec)) {
    const [a, b] = spec.split("-").map(Number);
    frames = [];
    for (let i = a; i <= b; i++) frames.push(i);
  } else frames = spec.split(",").map(Number);
  if (order === "reverse") frames.reverse();
  if (order === "shuffle") {
    let s = seed >>> 0;
    const r = () => {
      s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
      return s / 4294967296;
    };
    for (let i = frames.length - 1; i > 0; i--) {
      const j = Math.floor(r() * (i + 1));
      [frames[i], frames[j]] = [frames[j], frames[i]];
    }
  }
  return frames;
}

export function sha(buf) {
  return createHash("sha256").update(buf).digest("hex").slice(0, 16);
}

/** Starts the process-tree memory sampler; resolves with its final JSON when the tree exits. */
export function memSampler(pid, { killAboveMb = 0, maxSeconds = 900, onKill } = {}) {
  const args = ["-I", join(SPIKE, "src", "proctree.py"), "--pid", String(pid), "--max-seconds", String(maxSeconds)];
  if (killAboveMb) args.push("--kill-above-mb", String(killAboveMb));
  const p = spawn("python", args, { stdio: ["ignore", "pipe", "inherit"] });
  let last = null;
  let buf = "";
  p.stdout.on("data", (d) => {
    buf += d;
    let i;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i).trim();
      buf = buf.slice(i + 1);
      if (!line) continue;
      const j = JSON.parse(line);
      if (j.watchdog) onKill?.(j);
      else last = j;
    }
  });
  return {
    done: new Promise((resolve) => p.on("close", () => resolve(last))),
    stop: () => p.kill(),
  };
}

const CODECS = {
  prores: { ext: "mov", args: ["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le", "-vendor", "apl0"] },
  vp9: {
    ext: "webm",
    args: ["-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p", "-crf", "24", "-b:v", "0", "-deadline", "good", "-cpu-used", "4", "-row-mt", "1", "-auto-alt-ref", "0"],
  },
  ffv1: { ext: "mkv", args: ["-c:v", "ffv1", "-level", "3", "-pix_fmt", "bgra", "-slices", "16", "-g", "1"] },
};

/** FFmpeg sink fed PNG frames on stdin (image2pipe). */
export function ffmpegSink(codec, fps, outFile) {
  const c = CODECS[codec];
  if (!c) throw new Error(`unknown codec ${codec}`);
  const args = ["-hide_banner", "-loglevel", "error", "-y", "-f", "image2pipe", "-framerate", String(fps), "-c:v", "png", "-i", "-", ...c.args, `${outFile}.${c.ext}`];
  const p = spawn(ffmpegBin(), args, { stdio: ["pipe", "ignore", "inherit"] });
  return {
    file: `${outFile}.${c.ext}`,
    write: (buf) => new Promise((resolve) => (p.stdin.write(buf) ? resolve() : p.stdin.once("drain", resolve))),
    end: () =>
      new Promise((resolve, reject) => {
        p.on("close", (code) => (code === 0 ? resolve() : reject(new Error(`ffmpeg exited ${code}`))));
        p.stdin.end();
      }),
  };
}

export function writeJson(file, obj) {
  mkdirSync(join(file, ".."), { recursive: true });
  writeFileSync(file, `${JSON.stringify(obj, null, 2)}\n`);
}

export function stats(xs) {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  const sum = xs.reduce((a, b) => a + b, 0);
  return { n: xs.length, mean: +(sum / xs.length).toFixed(2), p50: +q(0.5).toFixed(2), p95: +q(0.95).toFixed(2), max: +s[s.length - 1].toFixed(2), sum: +sum.toFixed(1) };
}
