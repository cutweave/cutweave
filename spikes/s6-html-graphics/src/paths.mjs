// SPDX-License-Identifier: GPL-3.0-or-later
// Where things are: the spike folder, the downloaded browser, Electron from the main checkout,
// and the repo's FFmpeg bundle (third_party/ffmpeg/ffmpeg.env, shared by worktrees).
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const SPIKE = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const COMPS = join(SPIKE, "compositions");
export const OUT = join(SPIKE, "out");
export const REPO = resolve(SPIKE, "..", "..");

function mainCheckout() {
  try {
    const common = execFileSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], {
      cwd: REPO,
      encoding: "utf8",
    }).trim();
    return dirname(common);
  } catch {
    return REPO;
  }
}

export function chromePath() {
  const f = join(SPIKE, ".bin", "browser.json");
  if (!existsSync(f)) throw new Error("no browser: run `node src/install-browser.mjs` first");
  return JSON.parse(readFileSync(f, "utf8"));
}

export function electronPath() {
  if (process.env.S6_ELECTRON) return process.env.S6_ELECTRON;
  for (const root of [REPO, mainCheckout()]) {
    const p = join(
      root,
      "node_modules",
      ".pnpm",
      "electron@45.4.1",
      "node_modules",
      "electron",
      "dist",
      process.platform === "win32" ? "electron.exe" : "electron",
    );
    if (existsSync(p)) return p;
  }
  throw new Error("Electron 45.4.1 not found: run `pnpm install` in the main checkout (ensure-electron)");
}

export function ffmpegBin() {
  if (process.env.S6_FFMPEG) return process.env.S6_FFMPEG;
  for (const root of [REPO, mainCheckout()]) {
    const env = join(root, "third_party", "ffmpeg", "ffmpeg.env");
    if (!existsSync(env)) continue;
    const m = /^FFMPEG_DIR="(.*)"/m.exec(readFileSync(env, "utf8"));
    if (m) {
      const exe = join(m[1], "bin", process.platform === "win32" ? "ffmpeg.exe" : "ffmpeg");
      if (existsSync(exe)) return exe;
    }
  }
  throw new Error("FFmpeg bundle not found (scripts/ffmpeg/env.sh, just ffmpeg-fetch)");
}

export function corpusFile(name) {
  for (const root of [REPO, mainCheckout()]) {
    const p = join(root, "testdata", "corpus", name);
    if (existsSync(p)) return p;
  }
  throw new Error(`corpus file ${name} not found (just corpus)`);
}
