// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vitest/config";
import { sharedTestTimeouts, workspaceAliases } from "../../vite-shared.ts";

// `pnpm --filter @cutweave/timeline test`, or plain `vitest run` from inside this package: Vitest
// resolves its config from the directory it runs in and never walks up, so without this file the
// root config's aliases do not apply and the eight suites that import
// `@cutweave/protocol/test-support/math-wasm` and `@cutweave/protocol/wasm` fail to load (#333).
export default defineConfig({
  resolve: { alias: workspaceAliases },
  test: { include: ["src/**/*.test.ts"], passWithNoTests: false, ...sharedTestTimeouts },
});
