// SPDX-License-Identifier: GPL-3.0-or-later
// Downloads chrome-headless-shell from Chrome for Testing (Google's storage) into .bin/ and
// records its path, version and size in .bin/browser.json. Usage:
//   node src/install-browser.mjs [channel-or-build-id]   (default: stable)
import { readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  Browser,
  detectBrowserPlatform,
  computeExecutablePath,
  install,
  resolveBuildId,
} from "@puppeteer/browsers";
import { SPIKE } from "./paths.mjs";

const cacheDir = join(SPIKE, ".bin", "cft");
const platform = detectBrowserPlatform();
const tag = process.argv[2] ?? "stable";
const buildId = /^\d/.test(tag) ? tag : await resolveBuildId(Browser.CHROMEHEADLESSSHELL, platform, tag);

const t0 = performance.now();
const installed = await install({ browser: Browser.CHROMEHEADLESSSHELL, buildId, cacheDir });
const ms = performance.now() - t0;
const executablePath = computeExecutablePath({
  browser: Browser.CHROMEHEADLESSSHELL,
  buildId,
  cacheDir,
});

function du(dir) {
  let n = 0;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    n += e.isDirectory() ? du(p) : statSync(p).size;
  }
  return n;
}
const root = installed.path;
const info = {
  browser: "chrome-headless-shell",
  buildId,
  platform,
  executablePath,
  installDir: root,
  installedBytes: du(root),
  downloadMs: Math.round(ms),
};
writeFileSync(join(SPIKE, ".bin", "browser.json"), `${JSON.stringify(info, null, 2)}\n`);
console.log(JSON.stringify(info, null, 2));
