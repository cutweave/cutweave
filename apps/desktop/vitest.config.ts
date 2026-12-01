// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vitest/config";
import { sharedTestTimeouts, workspaceAliases } from "../../vite-shared.ts";

// `pnpm --filter @cutweave/desktop test`: unit tests only; Playwright specs live in e2e/.
// No suite here imports another workspace package today; the aliases are present so that the
// first one that does keeps working on its own as well as from the root run (#333).
export default defineConfig({
  resolve: { alias: workspaceAliases },
  test: { include: ["src/**/*.test.ts", "e2e/perf/**/*.test.ts"], ...sharedTestTimeouts },
});
