// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * The runtime bundle of `@cutweave/compose`: its three entry points (the API, the JSX runtime and
 * the host entry) as minified ES modules, with shared code in chunks, built by Vite (Rolldown and
 * the Oxc minifier). `src/bundle.test.ts` holds it to BUNDLE_BUDGET_BYTES (WP-3B.02).
 *
 *   node scripts/bundle.ts          # print the sizes
 *   node scripts/bundle.ts --write  # also write dist/bundle/
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { build } from "vite";

/** WP-3B.02: at most 30 KB minified, counted as 30,000 bytes. */
export const BUNDLE_BUDGET_BYTES = 30_000;

const src = (file: string) => fileURLToPath(new URL(`../src/${file}`, import.meta.url));

export interface Bundle {
  /** Every output file: the entry points and any shared chunk. */
  files: { name: string; code: string }[];
  /** Bytes of all files together (UTF-8). */
  bytes: number;
  /** Bytes of all files gzipped one by one, for information. */
  gzipBytes: number;
}

export async function bundleCompose(): Promise<Bundle> {
  const out = await build({
    configFile: false,
    logLevel: "silent",
    build: {
      write: false,
      minify: true,
      target: "es2023",
      lib: {
        entry: {
          index: src("index.ts"),
          "jsx-runtime": src("jsx-runtime.ts"),
          host: src("host.ts"),
        },
        formats: ["es"],
        fileName: (_format, name) => `${name}.js`,
      },
      // Vite keeps whitespace in ES library builds; the budget is for fully minified code.
      rollupOptions: { output: { minify: true, comments: false } },
    },
  });
  const outputs = Array.isArray(out) ? out : [out];
  const files = outputs
    .flatMap((o) => ("output" in o ? o.output : []))
    .filter((c) => c.type === "chunk")
    .map((c) => ({ name: c.fileName, code: c.type === "chunk" ? c.code : "" }));
  const bytes = files.reduce((n, f) => n + Buffer.byteLength(f.code, "utf8"), 0);
  const gzipBytes = files.reduce((n, f) => n + gzipSync(f.code).length, 0);
  return { files, bytes, gzipBytes };
}

if (process.argv[1] !== undefined && fileURLToPath(import.meta.url) === process.argv[1]) {
  const bundle = await bundleCompose();
  for (const f of bundle.files)
    console.info(`${f.name}: ${Buffer.byteLength(f.code, "utf8")} bytes`);
  console.info(
    `total: ${bundle.bytes} bytes minified (budget ${BUNDLE_BUDGET_BYTES}), ${bundle.gzipBytes} gzipped`,
  );
  if (process.argv.includes("--write")) {
    const dir = new URL("../dist/bundle/", import.meta.url);
    mkdirSync(dir, { recursive: true });
    for (const f of bundle.files) writeFileSync(new URL(f.name, dir), f.code);
  }
  process.exitCode = bundle.bytes <= BUNDLE_BUDGET_BYTES ? 0 : 1;
}
