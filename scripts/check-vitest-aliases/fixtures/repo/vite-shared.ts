// SPDX-License-Identifier: GPL-3.0-or-later
// Stand-in shared alias list for the check-vitest-aliases self-test. `@cutweave/gone` points at a
// package that is deliberately absent, so the alias-target-missing rule has something to catch.
import { fileURLToPath } from "node:url";

const src = (pkg: string) => fileURLToPath(new URL(`./packages/${pkg}/src`, import.meta.url));

const betaSrc = src("beta");
const goneSrc = src("gone");

export const workspaceAliases = [
  { find: /^@cutweave\/beta$/, replacement: `${betaSrc}/index.ts` },
  { find: /^@cutweave\/gone$/, replacement: `${goneSrc}/index.ts` },
];
