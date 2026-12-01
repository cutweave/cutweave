// SPDX-License-Identifier: GPL-3.0-or-later
// Benchmark matrix, one job at a time. Take scripts/gpu-lock.py per job (`--only <job name>`, the
// names from `--list`), never around the whole matrix: other gates need the GPU in between. Each job is one
// renderer process; results go to results/raw/bench-*.json and are skipped when present
// (resume), unless --force. Kinds:
//   speed   all 150 frames forward, frames kept in memory (capture fps, cold start, memory, hashes)
//   again   a second process, same frames (determinism across processes)
//   shuffle a third process, frames in a seeded random order (determinism under seeking)
//   e2e     spawn to a finished ProRes 4444 file, frames piped into FFmpeg
//   xr      every 15th frame written as PNG (cross-renderer pixel comparison)
// The heavy scene at 4K renders frames 0-59 only (except xr).
//
//   node src/bench.mjs [--set software|gpu|all] [--only substring] [--force] [--list]
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "./common.mjs";
import { OUT, SPIKE } from "./paths.mjs";

const a = parseArgs(process.argv.slice(2));
const RAW = join(SPIKE, "results", "raw");
mkdirSync(RAW, { recursive: true });
const comps = ["lower-third", "chart", "heavy"];
const sw = [
  { r: "chrome", mode: "screenshot" },
  { r: "chrome", mode: "beginframe" },
  { r: "electron", mode: "capture" },
];
const jobs = [];
const set = a.set ?? "software";
if (set === "software" || set === "all") {
  for (const { r, mode } of sw) {
    for (const scale of [1, 2]) {
      for (const comp of comps) {
        const base = { r, mode, scale, comp, gpu: false };
        jobs.push({ ...base, kind: "speed" });
        if (scale === 1) jobs.push({ ...base, kind: "again" }); // across processes: 1080p only (time)
        jobs.push({ ...base, kind: "shuffle" });
        jobs.push({ ...base, kind: "e2e" });
        jobs.push({ ...base, kind: "xr" });
      }
    }
  }
  jobs.push({ r: "electron", mode: "paint", scale: 1, comp: "lower-third", gpu: false, kind: "speed" });
}
if (set === "ecdp" || set === "all") {
  // The CDP driver against Electron's Chromium (src/electron-cdp-host.mjs), software.
  for (const scale of [1, 2]) {
    for (const comp of comps) {
      const base = { r: "electroncdp", mode: "screenshot", scale, comp, gpu: false };
      jobs.push({ ...base, kind: "speed" });
      if (scale === 1) jobs.push({ ...base, kind: "again" });
      jobs.push({ ...base, kind: "shuffle" });
      jobs.push({ ...base, kind: "e2e" });
      jobs.push({ ...base, kind: "xr" });
    }
  }
}
if (set === "gpu" || set === "all") {
  for (const { r, mode } of [...sw, { r: "electron", mode: "paint" }]) {
    for (const scale of [1, 2]) {
      for (const comp of ["lower-third", "heavy"]) {
        const base = { r, mode, scale, comp, gpu: true };
        jobs.push({ ...base, kind: "speed" });
        jobs.push({ ...base, kind: "again" });
        jobs.push({ ...base, kind: "xr" });
      }
    }
  }
}

const name = (j) => `bench-${j.r}-${j.mode}${j.gpu ? "-gpu" : ""}-${j.comp}-${j.scale === 2 ? "4k" : "1080p"}-${j.kind}`;
const todo = jobs.filter((j) => !a.only || name(j).includes(a.only));
if (a.list) {
  for (const j of todo) console.log(name(j));
  process.exit(0);
}

function run(j) {
  const script = j.r === "electron" ? "render-electron.mjs" : "render-chrome.mjs";
  const args = ["--comp", j.comp, "--mode", j.mode, "--scale", String(j.scale), "--json", join(RAW, `${name(j)}.json`), "--frame-timeout-ms", "60000"];
  if (j.gpu) args.push("--gpu");
  if (j.r === "electroncdp") args.push("--binary", "electron");
  if (j.kind === "shuffle") args.push("--order", "shuffle");
  if (j.kind === "e2e") args.push("--encode", "prores", "--out", join(OUT, "e2e"));
  if (j.kind === "xr") args.push("--frames", "0,15,30,45,60,75,90,105,120,135", "--out", join(OUT, "xr", name(j).replace(/-xr$/, "")));
  // The heavy scene at 4K runs at well under 1 fps in software: two seconds of it is enough.
  else if (j.comp === "heavy" && j.scale === 2) args.push("--frames", "0-59");
  if (j.r === "electron") args.push("--overall-timeout-ms", "1800000");
  return new Promise((resolve) => {
    const t0 = performance.now();
    const p = spawn(process.execPath, [join(SPIKE, "src", script), ...args], { stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    p.stdout.on("data", (d) => (out = (out + d).slice(-400)));
    p.stderr.on("data", (d) => (out = (out + d).slice(-400)));
    const kill = setTimeout(() => p.kill(), 1900000);
    p.on("close", (code) => {
      clearTimeout(kill);
      resolve({ code, s: ((performance.now() - t0) / 1000).toFixed(1), tail: code ? out : "" });
    });
  });
}

let i = 0;
for (const j of todo) {
  i++;
  const file = join(RAW, `${name(j)}.json`);
  if (existsSync(file) && !a.force) continue;
  const r = await run(j);
  if (j.kind === "e2e" && existsSync(file)) {
    // Keep the number, not the file (4K ProRes 4444 is ~120 MB a second).
    const res = JSON.parse(readFileSync(file, "utf8"));
    if (res.encode && existsSync(res.encode)) {
      res.encodeBytes = statSync(res.encode).size;
      rmSync(res.encode, { force: true });
      writeFileSync(file, `${JSON.stringify(res, null, 2)}
`);
    }
  }
  console.log(`[${i}/${todo.length}] ${name(j)}: exit ${r.code} in ${r.s} s ${r.tail.replace(/\s+/g, " ").slice(-200)}`);
}
console.log("bench done");
