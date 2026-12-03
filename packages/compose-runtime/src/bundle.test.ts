// SPDX-License-Identifier: MIT OR Apache-2.0
import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { BUNDLE_BUDGET_BYTES, bundleCompose } from "../scripts/bundle.ts";

/**
 * Determinism (WP-3B.02): a composition renders the same frame the same way on every machine and
 * in any order, so the runtime never reads a clock and never draws an unseeded random number. The
 * Biome rules in biome.json catch this while editing; this test checks the shipped bundle and the
 * sources, whatever the lint configuration says.
 */
const FORBIDDEN: [string, RegExp][] = [
  ["Date", /\bDate\b/],
  ["performance", /\bperformance\b/],
  ["Math.random", /\bMath\s*(?:\.\s*random\b|\[\s*["'`]random["'`]\s*\])/],
];

/** Source text without comments (strings stay: a forbidden name in a string is still flagged). */
function stripComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`\\])\/\/.*$/gm, "$1");
}

function forbiddenIn(code: string): string[] {
  const text = stripComments(code);
  return FORBIDDEN.filter(([, re]) => re.test(text)).map(([name]) => name);
}

const srcDir = new URL("./", import.meta.url);
const runtimeSources = readdirSync(srcDir).filter(
  (f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f) && f !== "type-tests.tsx",
);

describe("the runtime bundle", () => {
  it(`is at most ${BUNDLE_BUDGET_BYTES} bytes minified (all three entry points together)`, async () => {
    const bundle = await bundleCompose();
    console.info(
      `@cutweave/compose bundle: ${bundle.bytes} bytes minified, ${bundle.gzipBytes} gzipped ` +
        `(${bundle.files.map((f) => `${f.name} ${f.code.length}`).join(", ")})`,
    );
    expect(bundle.files.map((f) => f.name)).toEqual(
      expect.arrayContaining(["index.js", "jsx-runtime.js", "host.js"]),
    );
    expect(bundle.bytes).toBeLessThanOrEqual(BUNDLE_BUDGET_BYTES);
  });

  it("leaves out the scene definitions: the components import only their types", async () => {
    const bundle = await bundleCompose();
    for (const file of bundle.files) {
      expect(file.code, file.name).not.toContain("SVG path syntax");
      expect(file.code, file.name).not.toContain("#/$defs/");
    }
  });

  it("never reads a clock or Math.random", async () => {
    const bundle = await bundleCompose();
    for (const file of bundle.files) {
      expect(forbiddenIn(file.code), file.name).toEqual([]);
    }
  });
});

describe("the runtime sources", () => {
  it("are all scanned", () => {
    expect(runtimeSources).toEqual(
      expect.arrayContaining(["index.ts", "math.ts", "context.ts", "host.ts"]),
    );
  });

  for (const file of runtimeSources) {
    it(`${file} never reads a clock or Math.random`, () => {
      expect(forbiddenIn(readFileSync(new URL(file, srcDir), "utf8"))).toEqual([]);
    });
  }

  it("the scan finds what it looks for and ignores comments", () => {
    expect(forbiddenIn("const t = Date.now();")).toEqual(["Date"]);
    expect(forbiddenIn("new Date()")).toEqual(["Date"]);
    expect(forbiddenIn("performance.now()")).toEqual(["performance"]);
    expect(forbiddenIn("Math.random()")).toEqual(["Math.random"]);
    expect(forbiddenIn('Math["random"]()')).toEqual(["Math.random"]);
    expect(forbiddenIn("Math . random ()")).toEqual(["Math.random"]);
    expect(
      forbiddenIn("// Date.now() in a comment\n/* Math.random() */ const x = Math.sin(1);"),
    ).toEqual([]);
    expect(forbiddenIn("const updated = 1; const randomize = 2;")).toEqual([]);
  });
});
