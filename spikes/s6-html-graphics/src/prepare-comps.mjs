// SPDX-License-Identifier: GPL-3.0-or-later
// Copies GSAP (from the spike's node_modules) and the Inter font (.bin/fonts, fetched from the
// google/fonts commit the repo's font manifest pins) into each composition's git-ignored
// vendor/ folder. GSAP is under the GSAP Standard License and is never committed here.
import { copyFileSync, existsSync, mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { COMPS, SPIKE } from "./paths.mjs";

const gsap = join(SPIKE, "node_modules", "gsap", "dist", "gsap.min.js");
const font = join(SPIKE, ".bin", "fonts", "Inter-Variable.ttf");
for (const f of [gsap, font]) if (!existsSync(f)) throw new Error(`missing ${f}`);

for (const name of readdirSync(COMPS, { withFileTypes: true })) {
  if (!name.isDirectory() || name.name.startsWith("_")) continue;
  const vendor = join(COMPS, name.name, "vendor");
  mkdirSync(vendor, { recursive: true });
  copyFileSync(gsap, join(vendor, "gsap.min.js"));
  copyFileSync(font, join(vendor, "Inter-Variable.ttf"));
  console.log(`prepared ${name.name}`);
}
