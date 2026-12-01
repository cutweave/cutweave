// SPDX-License-Identifier: GPL-3.0-or-later
// Sandbox trial: runs the planted probe page (compositions/sandbox) and the watchdog pages
// under both renderers, with a canary listening on 127.0.0.1:47811 (HTTP and WebSocket) and
// 47812 (UDP, for WebRTC STUN). A request the canary receives is a leak, whatever the page
// believed. Layers are switched off one at a time to show which one stops what:
//   full         = request interception + CSP + dead proxy / no DNS + WebRTC removed by the runtime
//   no-csp       = the same without CSP
//   no-rtc-guard = full, but WebRTC left in (browser flags only)
//   intercept    = interception only (no CSP, no network-stack block, WebRTC left in)
//
//   node src/sandbox.mjs [--renderers chrome,electron] [--skip-watchdogs]
import { spawn } from "node:child_process";
import { createSocket } from "node:dgram";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { parseArgs, writeJson } from "./common.mjs";
import { SPIKE } from "./paths.mjs";

const a = parseArgs(process.argv.slice(2));
const renderers = (a.renderers ?? "chrome,electron,electroncdp").split(",");
const RAW = join(SPIKE, "results", "raw");

let hits = [];
const http = createServer((req, res) => {
  hits.push({ proto: "tcp/http", method: req.method, url: req.url });
  res.writeHead(200, { "Content-Type": "text/plain", "Access-Control-Allow-Origin": "*" });
  res.end("CANARY");
});
http.on("upgrade", (req, socket) => {
  hits.push({ proto: "tcp/ws", url: req.url });
  socket.destroy();
});
http.on("connection", () => hits.push({ proto: "tcp/connect" }));
const udp = createSocket("udp4");
udp.on("message", (msg, rinfo) => hits.push({ proto: "udp", bytes: msg.length, from: `${rinfo.address}:${rinfo.port}` }));
await new Promise((r) => http.listen(47811, "127.0.0.1", r));
await new Promise((r) => udp.bind(47812, "127.0.0.1", r));

function run(script, args, timeoutMs = 180000) {
  return new Promise((resolve) => {
    const p = spawn(process.execPath, [join(SPIKE, "src", script), ...args], { stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (out += d));
    const t = setTimeout(() => p.kill(), timeoutMs);
    p.on("close", (code) => {
      clearTimeout(t);
      resolve({ code, out: out.slice(-2000) });
    });
  });
}

const variants = {
  full: [],
  "no-csp": ["--no-csp"],
  "no-rtc-guard": ["--allow-webrtc"],
  intercept: ["--no-csp", "--no-netblock", "--allow-webrtc"],
};
const summary = { probes: [], watchdogs: [] };
for (const r of renderers) {
  const script = r === "electron" ? "render-electron.mjs" : "render-chrome.mjs";
  const mode = r === "electron" ? "capture" : "screenshot";
  const bin = r === "electroncdp" ? ["--binary", "electron"] : [];
  for (const [v, extra] of Object.entries(variants)) {
    for (const pass of [1, 2]) {
      if (pass === 2 && v !== "full") continue; // second pass only checks persistence
      hits = [];
      const json = join(RAW, `sandbox-${r}-${v}-${pass}.json`);
      const args = ["--comp", "sandbox", "--mode", mode, "--frames", "0-5", "--probe", "--json", json, ...extra];
      args.push(...bin);
      if (r === "chrome") args.push("--probe-print");
      const res = await run(script, args);
      await new Promise((x) => setTimeout(x, 500)); // late beacons
      const j = JSON.parse(readFileSync(json, "utf8"));
      summary.probes.push({
        renderer: r,
        variant: v,
        pass,
        exit: res.code,
        failure: j.failure,
        canary: hits,
        cases: j.probe?.cases ?? null,
        blocked: j.log?.blocked ?? [],
        dialogs: j.log?.dialogs ?? [],
        targets: j.log?.targets ?? [],
        navigations: j.log?.navigations ?? [],
        permissions: j.log?.permissions ?? [],
        downloads: j.log?.downloads ?? [],
        csp: (j.log?.csp ?? []).length,
      });
      console.log(`${r} ${v} pass ${pass}: canary ${hits.length} hits, ${j.log?.blocked?.length ?? "?"} blocked, failure=${!!j.failure}`);
    }
  }
  if (a["skip-watchdogs"]) continue;
  const wd = [
    ["sandbox-loop", ["--frame-timeout-ms", "2000"]],
    ["sandbox-hang-load", ["--load-timeout-ms", "3000"]],
    ["sandbox-mem-js", ["--js-heap-mb", "512", "--mem-limit-mb", "2048", "--frame-timeout-ms", "10000"]],
    ["sandbox-mem-dom", ["--js-heap-mb", "512", "--mem-limit-mb", "2048", "--frame-timeout-ms", "30000"]],
  ];
  for (const [comp, extra] of wd) {
    const json = join(RAW, `watchdog-${r}-${comp}.json`);
    const t0 = performance.now();
    const res = await run(script, ["--comp", comp, "--mode", mode, "--frames", "0-15", "--json", json, "--overall-timeout-ms", "60000", ...bin, ...extra], 120000);
    const wall = Math.round(performance.now() - t0);
    let j = {};
    try {
      j = JSON.parse(readFileSync(json, "utf8"));
    } catch {}
    summary.watchdogs.push({
      renderer: r,
      comp,
      exit: res.code,
      wallMs: wall,
      watchdog: j.watchdog ?? null,
      killed: j.killed ?? null,
      rendererGone: j.rendererGone ?? null,
      memory: j.memory ?? null,
      failure: (j.failure ?? "").split("\n")[0].slice(0, 200),
    });
    console.log(`${r} ${comp}: ${JSON.stringify(summary.watchdogs.at(-1)).slice(0, 400)}`);
  }
}
http.close();
udp.close();
writeJson(join(SPIKE, "results", "sandbox.json"), summary);
