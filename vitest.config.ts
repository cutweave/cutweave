// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vitest/config";
import { sharedTestTimeouts, workspaceAliases } from "./vite-shared.ts";

// One root run covers every workspace package. A package that can also be tested on its own keeps
// its own config next to its package.json; every config takes the aliases from the same list.
export default defineConfig({
  resolve: { alias: workspaceAliases },
  test: {
    // The second pattern: the unit tests of the UI benchmarks' own arithmetic (WP-2J.02); the
    // Playwright files next to them are `*.spec.ts` and `*.perf.ts`.
    include: ["{packages,apps}/*/src/**/*.test.ts", "apps/desktop/e2e/perf/**/*.test.ts"],
    passWithNoTests: false,
    // The merge gate often runs while agents compile Rust in parallel: cap workers so load never
    // turns into a false failure. The timeouts that give worker startup and slow jsdom suites
    // headroom are shared, so a package-local run gets them too.
    maxWorkers: 4,
    ...sharedTestTimeouts,
  },
});
