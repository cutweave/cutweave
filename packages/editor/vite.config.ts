// SPDX-License-Identifier: GPL-3.0-or-later
import { readFileSync } from "node:fs";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
// From `vitest/config`, not `vite`: Vite's `UserConfig` has no `test` key, so the timeouts below
// only typecheck through Vitest's `defineConfig` (the timeline and desktop configs do the same).
import { defineConfig } from "vitest/config";
import { sharedTestTimeouts, workspaceAliases } from "../../vite-shared.ts";
import { ensureMathModule, STAGED_MODULE } from "../protocol/wasm/ensure.ts";

const MATH_MODULE_ID = "virtual:cutweave-math-wasm";

/**
 * The shared math module (WP-2C.06, ADR-0033) as a script: `import bytes from
 * "virtual:cutweave-math-wasm"` is the module's bytes (a `Uint8Array`) inside a chunk from the app
 * origin, so the CSP needs `'wasm-unsafe-eval'` for compiling and nothing else (no `connect-src`
 * for the origin, no `data:` or `blob:`). Builds the module first when it is missing or stale, so
 * `just dev`, the e2e build and the packaged build all work on a fresh checkout.
 */
function mathModule(): Plugin {
  return {
    name: "cutweave-math-wasm",
    resolveId: (id) => (id === MATH_MODULE_ID ? `\0${MATH_MODULE_ID}` : null),
    load(id) {
      if (id !== `\0${MATH_MODULE_ID}`) return null;
      ensureMathModule();
      this.addWatchFile(STAGED_MODULE);
      const base64 = readFileSync(STAGED_MODULE).toString("base64");
      return `const text = atob("${base64}");
const bytes = new Uint8Array(text.length);
for (let i = 0; i < text.length; i += 1) bytes[i] = text.charCodeAt(i);
export default bytes;
`;
    },
  };
}

// Plain Vite app: `pnpm --filter @cutweave/editor dev` runs the editor with no engine.
// `@cutweave/ui`, `/protocol` and `/timeline` resolve to their source so the editor needs no prior build.
export default defineConfig({
  plugins: [react(), mathModule()],
  resolve: { alias: workspaceAliases },
  server: { port: 5173 },
  // Only the timeouts: the file selection stays Vitest's default, so a package-local
  // `vitest run` picks the same suites it always did. Without these it would get Vitest's
  // 5 s per-test default while the gate's root config allows 20 s, so a local run judged
  // a test harsher than CI did and reproduced a different failure (#277, #315).
  test: { ...sharedTestTimeouts },
});
