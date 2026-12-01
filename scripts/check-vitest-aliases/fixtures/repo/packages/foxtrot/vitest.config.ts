// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vitest/config";
import { workspaceAliases } from "../../vite-shared.ts";

export default defineConfig({ resolve: { alias: workspaceAliases } });
