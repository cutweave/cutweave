// SPDX-License-Identifier: GPL-3.0-or-later
/**
 * What every Vite/Vitest config in the repo shares: the workspace source aliases, and the test
 * timeouts that outlive a cold math-module build.
 *
 * Workspace packages import `@cutweave/preferences`, `/protocol`, `/timeline` and `/ui` as
 * *source*: their `main` points at an unbuilt `dist/`, so a bare resolve through `node_modules`
 * fails (`Cannot find package '@cutweave/protocol/test-support/math-wasm'`). Every config that
 * loads such a module therefore needs these aliases.
 *
 * Vite and Vitest resolve a config from the directory they are run in and never walk up, so the
 * root `vitest.config.ts` does not apply to `vitest` run inside a package. That is why a package
 * whose suites import another workspace package needs its own config -- and why the list lives
 * here instead of being copied into each one, where the copies drift apart (#333).
 *
 * `scripts/check-vitest-aliases.py` (`just lint-vitest-aliases`) fails if a package's suites
 * need an alias this list does not provide, or if a config hand-copies the list instead of
 * importing it.
 */
import { fileURLToPath } from "node:url";

const src = (pkg: string) => fileURLToPath(new URL(`./packages/${pkg}/src`, import.meta.url));

const preferencesSrc = src("preferences");
const protocolSrc = src("protocol");
const timelineSrc = src("timeline");
const uiSrc = src("ui");

export const workspaceAliases = [
  { find: /^@cutweave\/preferences$/, replacement: `${preferencesSrc}/index.ts` },
  { find: /^@cutweave\/protocol$/, replacement: `${protocolSrc}/index.ts` },
  { find: /^@cutweave\/protocol\/(.*)$/, replacement: `${protocolSrc}/$1` },
  { find: /^@cutweave\/timeline$/, replacement: `${timelineSrc}/index.ts` },
  { find: /^@cutweave\/ui$/, replacement: `${uiSrc}/index.ts` },
  { find: /^@cutweave\/ui\/(.*)$/, replacement: `${uiSrc}/$1` },
];

/**
 * Timeouts for any run of these suites, from the root or from inside a package: a suite that
 * calls `mathModuleBytes()` builds the math module in a hook when it is missing or stale, and
 * slow jsdom suites start slowly on a loaded machine. Vitest's defaults (5 s / 10 s) turn both
 * into failures that have nothing to do with the test.
 */
export const sharedTestTimeouts = {
  testTimeout: 20_000,
  hookTimeout: 30_000,
  teardownTimeout: 30_000,
};
