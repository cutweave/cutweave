// SPDX-License-Identifier: GPL-3.0-or-later
// Smaller trials, one job at a time unless stated (run through scripts/gpu-lock.py):
//   preview  capture speed at preview size (device scale 0.5 = 960x540) per renderer
//   clock    determinism of time-derived vs stateful (rAF-integrated, timer-counting) animation
//   pool     export throughput with 1, 2 and 4 renderer processes on disjoint frame chunks
//   fastpng  Chrome's fast PNG path (optimizeForSpeed) against the default, same frames
//   tile     whole-tile raster (--disable-partial-raster): forward vs shuffled, and its speed cost
//
//   node src/extras.mjs [--only preview,clock,pool,fastpng,tile] [--renderer substring] [--comp name]
//                       [--mode screenshot|beginframe]
// Take the GPU lock per piece (one renderer and one composition per call), not for the whole run.
// Every piece writes results/raw/extra-*.json; analysis/extras_table.py builds the tables.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs, writeJson } from "./common.mjs";
import { SPIKE } from "./paths.mjs";

const a = parseArgs(process.argv.slice(2));
const only = (a.only ?? "preview,clock,pool,fastpng,tile").split(",");
const RAW = join(SPIKE, "results", "raw");
const out = {};
const pick = (name, comp) => (!a.renderer || name.includes(a.renderer)) && (!a.comp || comp === a.comp);

function run(script, args) {
  return new Promise((resolve) => {
    const t0 = performance.now();
    const p = spawn(process.execPath, [join(SPIKE, "src", script), ...args], { stdio: ["ignore", "ignore", "ignore"] });
    const t = setTimeout(() => p.kill(), 1200000);
    p.on("close", (code) => {
      clearTimeout(t);
      resolve({ code, ms: performance.now() - t0 });
    });
  });
}
const read = (f) => JSON.parse(readFileSync(f, "utf8"));

const R = {
  "chrome screenshot": ["render-chrome.mjs", ["--mode", "screenshot"]],
  "chrome beginframe": ["render-chrome.mjs", ["--mode", "beginframe"]],
  "electron (CDP) screenshot": ["render-chrome.mjs", ["--mode", "screenshot", "--binary", "electron"]],
  "electron capturePage": ["render-electron.mjs", ["--mode", "capture"]],
};

if (only.includes("preview")) {
  out.preview = [];
  for (const [name, [script, extra]] of Object.entries(R)) {
    for (const comp of ["lower-third", "heavy"]) {
      if (!pick(name, comp)) continue;
      const json = join(RAW, `extra-preview-${name.replace(/\W+/g, "_")}-${comp}.json`);
      await run(script, ["--comp", comp, "--scale", "0.5", "--json", json, ...extra]);
      const j = read(json);
      out.preview.push({ renderer: name, comp, failure: j.failure, size: "960x540", captureFps: j.captureFps, captureMsP50: j.captureMs?.p50, seekMsP50: j.seekMs?.p50 });
      console.log(JSON.stringify(out.preview.at(-1)));
    }
  }
}

if (only.includes("clock")) {
  out.clock = [];
  for (const comp of ["clock-stateless", "clock-stateful"]) {
    if (a.comp && comp !== a.comp) continue;
    const h = {};
    for (const [k, extra] of [["a", []], ["b", []], ["shuffle", ["--order", "shuffle"]], ["reverse", ["--order", "reverse"]]]) {
      const json = join(RAW, `extra-clock-${comp}-${k}.json`);
      await run("render-chrome.mjs", ["--comp", comp, "--mode", "screenshot", "--json", json, ...extra]);
      h[k] = read(json).hashes;
    }
    const diff = (x, y) => Object.keys(x).filter((f) => x[f] !== y[f]).length;
    out.clock.push({ comp, frames: Object.keys(h.a).length, acrossProcesses: diff(h.a, h.b), shuffled: diff(h.a, h.shuffle), reversed: diff(h.a, h.reverse) });
    console.log(JSON.stringify(out.clock.at(-1)));
  }
}

if (only.includes("pool")) {
  out.pool = [];
  for (const [name, [script, extra]] of [["chrome screenshot", R["chrome screenshot"]], ["electron (CDP) screenshot", R["electron (CDP) screenshot"]]]) {
    for (const comp of ["lower-third", "heavy"]) {
      if (!pick(name, comp)) continue;
      for (const n of [1, 2, 4]) {
        const per = Math.ceil(150 / n);
        const jobs = [];
        const t0 = performance.now();
        for (let k = 0; k < n; k++) {
          const from = k * per;
          const to = Math.min(149, from + per - 1);
          jobs.push(run(script, ["--comp", comp, "--frames", `${from}-${to}`, "--json", join(RAW, `extra-pool-${name.replace(/\W+/g, "_")}-${comp}-${n}-${k}.json`), ...extra]));
        }
        await Promise.all(jobs);
        const wall = performance.now() - t0;
        out.pool.push({ renderer: name, comp, processes: n, wallS: +(wall / 1000).toFixed(1), fps: +((150 * 1000) / wall).toFixed(2) });
        writeJson(join(RAW, `extra-poolsum-${name.replace(/\W+/g, "_")}-${comp}-${n}.json`), out.pool.at(-1));
        console.log(JSON.stringify(out.pool.at(-1)));
      }
    }
  }
}
if (only.includes("fastpng")) {
  out.fastpng = [];
  for (const mode of ["screenshot", "beginframe"]) {
    if (a.mode && mode !== a.mode) continue;
    for (const [comp, scale] of [["lower-third", 1], ["chart", 1], ["heavy", 1], ["lower-third", 2]]) {
      if (a.comp && comp !== a.comp) continue;
      const row = { mode, comp, scale, frames: "30-89" };
      for (const fast of [false, true]) {
        const json = join(RAW, `extra-fastpng-${mode}-${comp}-${scale}x-${fast ? "fast" : "default"}.json`);
        await run("render-chrome.mjs", ["--comp", comp, "--mode", mode, "--scale", String(scale), "--frames", "30-89", "--json", json, ...(fast ? ["--fast-png"] : [])]);
        const j = read(json);
        row[fast ? "fast" : "default"] = { captureFps: j.captureFps, captureMsP50: j.captureMs?.p50, failure: j.failure };
      }
      out.fastpng.push(row);
      console.log(JSON.stringify(row));
    }
  }
}
if (only.includes("tile")) {
  out.tile = [];
  for (const [name, [script, extra]] of Object.entries(R)) {
    for (const comp of ["lower-third", "chart", "heavy"]) {
      if (!pick(name, comp)) continue;
      const h = {};
      const row = { renderer: name, comp };
      for (const [k, more] of [["forward", []], ["shuffle", ["--order", "shuffle"]]]) {
        const json = join(RAW, `extra-tile-${name.replace(/\W+/g, "_")}-${comp}-${k}.json`);
        await run(script, ["--comp", comp, "--whole-tile", "--json", json, ...extra, ...more]);
        const j = read(json);
        h[k] = j.hashes ?? {};
        if (k === "forward") row.captureFps = j.captureFps;
        if (j.failure) row.failure = j.failure;
      }
      row.frames = Object.keys(h.forward).length;
      row.shuffledDiffer = Object.keys(h.forward).filter((f) => h.forward[f] !== h.shuffle[f]).length;
      out.tile.push(row);
      console.log(JSON.stringify(row));
    }
  }
}
console.log(JSON.stringify({ done: only, renderer: a.renderer ?? null, comp: a.comp ?? null }));
