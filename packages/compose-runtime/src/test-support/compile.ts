// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Loads a composition source file the way the engine will (WP-3B.03): TS and JSX are transpiled
 * with the automatic JSX runtime of `@cutweave/compose`, and the package's modules are provided by
 * the host rather than bundled into the composition. Here the host is the test, and the modules are
 * this package's sources.
 */
import { fileURLToPath } from "node:url";
import { build } from "vite";
import type { Composition } from "../composition.ts";
import * as host from "../host.ts";
import * as compose from "../index.ts";
import * as jsxRuntime from "../jsx-runtime.ts";

const MODULES: Record<string, unknown> = {
  "@cutweave/compose": compose,
  "@cutweave/compose/jsx-runtime": jsxRuntime,
  "@cutweave/compose/host": host,
};

/** Transpiles `file` to CommonJS and returns its default export. */
export async function loadComposition(file: URL): Promise<Composition<Record<string, unknown>>> {
  const out = await build({
    configFile: false,
    logLevel: "silent",
    mode: "production",
    oxc: { jsx: { runtime: "automatic", importSource: "@cutweave/compose", development: false } },
    build: {
      write: false,
      minify: false,
      lib: { entry: fileURLToPath(file), formats: ["cjs"], fileName: "composition" },
      rollupOptions: { external: Object.keys(MODULES), output: { exports: "named" } },
    },
  });
  const outputs = Array.isArray(out) ? out : [out];
  const chunk = outputs
    .flatMap((o) => ("output" in o ? o.output : []))
    .find((c) => c.type === "chunk" && c.isEntry);
  if (chunk === undefined || chunk.type !== "chunk") throw new Error("no entry chunk was built");

  const module = { exports: {} as Record<string, unknown> };
  const require = (id: string) => {
    if (!(id in MODULES)) throw new Error(`a composition cannot import ${id}`);
    return MODULES[id];
  };
  new Function("module", "exports", "require", chunk.code)(module, module.exports, require);
  return module.exports.default as Composition<Record<string, unknown>>;
}
