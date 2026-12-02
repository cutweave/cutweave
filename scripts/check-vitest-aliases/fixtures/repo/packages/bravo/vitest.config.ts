// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vitest/config";

export default defineConfig({
  resolve: { alias: [{ find: /^@cutweave\/beta$/, replacement: "../beta/src/index.ts" }] },
});
