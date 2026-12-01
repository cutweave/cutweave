// SPDX-License-Identifier: GPL-3.0-or-later
// Renderer (b): launches Electron 45 (the binary the desktop app already ships) on
// src/electron-main.mjs, samples the process tree's memory, enforces an overall time watchdog
// and an optional memory watchdog from outside the tree, and merges the result.
//
//   node src/render-electron.mjs --comp lower-third --mode capture|paint --scale 1|2 [--gpu]
//        [--frames ...] [--order ...] [--out DIR] [--encode prores] [--json result.json]
//        [--overall-timeout-ms 600000] [--mem-limit-mb 0] [--probe]
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { memSampler, parseArgs, writeJson } from "./common.mjs";
import { SPIKE, electronPath } from "./paths.mjs";

const argv = process.argv.slice(2);
const a = parseArgs(argv);
mkdirSync(join(SPIKE, ".tmp"), { recursive: true });
const scratch = mkdtempSync(join(SPIKE, ".tmp", "electron-"));
const inner = join(scratch, "result.json");
const passArgs = argv.filter((x, i) => !(x === "--json" || argv[i - 1] === "--json"));
const t0 = performance.now();
const ms = () => +(performance.now() - t0).toFixed(1);

const env = { ...process.env, ELECTRON_ENABLE_LOGGING: "0", ELECTRON_NO_ATTACH_CONSOLE: "1" };
delete env.ELECTRON_RUN_AS_NODE;
const proc = spawn(
  electronPath(),
  [`--user-data-dir=${join(scratch, "profile")}`, join(SPIKE, "src", "electron-main.mjs"), ...passArgs, "--json", inner],
  { stdio: ["ignore", "pipe", "pipe"], env },
);
let readyAt = null;
proc.stdout.on("data", (d) => {
  if (readyAt === null && String(d).includes("S6READY")) readyAt = ms();
});
let stderr = "";
proc.stderr.on("data", (d) => {
  stderr = (stderr + d).slice(-20000);
});
let watchdog = null;
let killed = null;
const killTree = (reason) => {
  if (killed) return;
  killed = { reason, at: ms() };
  spawn("taskkill", ["/T", "/F", "/PID", String(proc.pid)], { stdio: "ignore" });
};
const mem = memSampler(proc.pid, {
  killAboveMb: Number(a["mem-limit-mb"] ?? 0),
  onKill: (j) => {
    watchdog = { kind: "memory", ...j };
    killed = { reason: "memory", at: ms() };
  },
});
const overall = setTimeout(() => {
  watchdog = { kind: "overall-time", at: ms() };
  killTree("overall-timeout");
}, Number(a["overall-timeout-ms"] ?? 600000));
const exit = await new Promise((r) => proc.on("exit", (code, sig) => r({ code, sig, at: ms() })));
clearTimeout(overall);
const memory = await mem.done;
const result = existsSync(inner) ? JSON.parse(readFileSync(inner, "utf8")) : { renderer: "electron-offscreen", failure: "no result (killed or crashed)" };
result.memory = memory;
result.exit = exit;
result.killed = killed;
if (watchdog) result.watchdog = { ...(result.watchdog ?? {}), ...watchdog };
result.endToEndMs = exit.at;
if (result.frames) result.endToEndFps = +((result.frames * 1000) / exit.at).toFixed(2);
if (result.coldStartMs) result.coldStartMs.spawnToReady = readyAt;
if (result.failure) result.stderrTail = stderr.slice(-1500);
try {
  rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
} catch {} // a profile file still locked by Windows must not lose the result
if (a.json) writeJson(a.json, result);
const { hashes, log, ...brief } = result;
console.log(JSON.stringify({ ...brief, blocked: log?.blocked?.length, dialogs: log?.dialogs?.length }, null, 1).slice(0, 3000));
process.exit(result.failure ? 1 : 0);
