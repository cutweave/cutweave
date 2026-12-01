// SPDX-License-Identifier: GPL-3.0-or-later
import { fileURLToPath } from "node:url";
import type { StorybookConfig } from "@storybook/react-vite";
import { mergeConfig } from "vite";

/** A workspace package's source folder, found from this file's own place. */
function source(pkg: string): string {
  return fileURLToPath(new URL(`../../${pkg}/src`, import.meta.url));
}

const preferencesSrc = source("preferences");
const protocolSrc = source("protocol");
const timelineSrc = source("timeline");
const uiSrc = source("ui");

// Picks up every `*.stories.tsx` under src/ (components land in src/components/, docs pages in
// src/docs/, the icon gallery beside the icons), the timeline canvas stories (packages/timeline)
// and the editor's patterns (packages/editor), which render the editor's own components.
const config: StorybookConfig = {
  stories: [
    "../src/**/*.stories.@(ts|tsx)",
    "../../timeline/src/**/*.stories.@(ts|tsx)",
    "../../editor/src/**/*.stories.@(ts|tsx)",
  ],
  addons: ["@storybook/addon-a11y"],
  framework: { name: "@storybook/react-vite", options: {} },
  core: { disableTelemetry: true, disableWhatsNewNotifications: true },
  typescript: { reactDocgen: false },
  // The editor imports the workspace packages by name: resolve them to their source, as the
  // editor's own Vite config does (packages/editor/vite.config.ts), so nothing needs a build.
  viteFinal(vite) {
    return mergeConfig(vite, {
      resolve: {
        alias: [
          { find: /^@cutweave\/preferences$/, replacement: `${preferencesSrc}/index.ts` },
          { find: /^@cutweave\/protocol$/, replacement: `${protocolSrc}/index.ts` },
          { find: /^@cutweave\/protocol\/(.*)$/, replacement: `${protocolSrc}/$1` },
          { find: /^@cutweave\/timeline$/, replacement: `${timelineSrc}/index.ts` },
          { find: /^@cutweave\/ui$/, replacement: `${uiSrc}/index.ts` },
          { find: /^@cutweave\/ui\/(.*)$/, replacement: `${uiSrc}/$1` },
        ],
      },
    });
  },
};

export default config;
