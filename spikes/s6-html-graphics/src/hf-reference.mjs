// SPDX-License-Identifier: GPL-3.0-or-later
// Reference run of HyperFrames' own CLI (npm `hyperframes`, Apache-2.0, heygen-com) on the same
// compositions: transparent MOV (ProRes 4444), WebM (VP9) and PNG sequence, with our
// chrome-headless-shell and the repo's FFmpeg, telemetry and update checks off. Each
// composition is copied to .tmp/hf/ first so the CLI's caches stay out of the repo tree.
//
//   node src/hf-reference.mjs [--comps lower-third,chart,heavy] [--formats mov,webm,png-sequence]
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { parseArgs, writeJson } from "./common.mjs";
import { COMPS, SPIKE, chromePath, ffmpegBin } from "./paths.mjs";

const a = parseArgs(process.argv.slice(2));
const comps = (a.comps ?? "lower-third,chart,heavy").split(",");
const formats = (a.formats ?? "mov,webm,png-sequence").split(",");
const workersList = (a.workers ?? "1,4").split(","); // at most 4 renderers at once (machine rule)
const work = join(SPIKE, ".tmp", "hf");
const outDir = join(SPIKE, "out", "hf");
mkdirSync(outDir, { recursive: true });
const ff = ffmpegBin();
const env = {
  ...process.env,
  HYPERFRAMES_BROWSER_PATH: chromePath().executablePath,
  PRODUCER_HEADLESS_SHELL_PATH: chromePath().executablePath,
  HYPERFRAMES_FFMPEG_PATH: ff,
  HYPERFRAMES_FFPROBE_PATH: join(dirname(ff), process.platform === "win32" ? "ffprobe.exe" : "ffprobe"),
  HYPERFRAMES_NO_TELEMETRY: "1",
  HYPERFRAMES_NO_UPDATE_CHECK: "1",
  HYPERFRAMES_SKIP_SKILLS: "1",
  HYPERFRAMES_CONFIG_DIR: join(SPIKE, ".tmp", "hf-config"),
  HYPERFRAMES_RENDER_LOCK: "off",
  PUPPETEER_CACHE_DIR: join(SPIKE, ".bin", "puppeteer"),
  DO_NOT_TRACK: "1",
};

function size(p) {
  if (!existsSync(p)) return null;
  const s = statSync(p);
  if (!s.isDirectory()) return s.size;
  return readdirSync(p).reduce((n, f) => n + statSync(join(p, f)).size, 0);
}

const results = [];
for (const comp of comps) {
  const dir = join(work, comp);
  rmSync(dir, { recursive: true, force: true });
  cpSync(join(COMPS, comp), dir, { recursive: true });
  for (const format of formats) {
    for (const workers of format === "mov" ? workersList : ["1"]) {
      const ext = format === "png-sequence" ? "" : `.${format}`;
      const out = join(outDir, `${comp}-${format}-w${workers}${ext}`);
      rmSync(out, { recursive: true, force: true });
      const args = [join(SPIKE, "node_modules", "hyperframes", "bin", "hyperframes.mjs"), "render", dir, "--format", format,
        "--workers", workers, "--no-browser-gpu", "--quiet", "-o", out];
      const t0 = performance.now();
      const res = await new Promise((resolve) => {
        const p = spawn(process.execPath, args, { env, stdio: ["ignore", "pipe", "pipe"] });
        let log = "";
        p.stdout.on("data", (d) => (log = (log + d).slice(-3000)));
        p.stderr.on("data", (d) => (log = (log + d).slice(-3000)));
        const t = setTimeout(() => p.kill(), 900000);
        p.on("close", (code) => {
          clearTimeout(t);
          resolve({ code, log });
        });
      });
      const s = (performance.now() - t0) / 1000;
      const row = { comp, format, workers, exit: res.code, seconds: +s.toFixed(1), fps: +(150 / s).toFixed(2), bytes: size(out), out };
      if (res.code) row.log = res.log.slice(-1200);
      results.push(row);
      writeJson(join(SPIKE, "results", "raw", `hf-${comp}-${format}-w${workers}.json`), row);
      console.log(JSON.stringify({ ...row, log: row.log?.slice(-300) }));
    }
  }
}

