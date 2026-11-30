// SPDX-License-Identifier: GPL-3.0-or-later
// `pnpm i18n:extract`: the message list a translator works from, extracted from the `en` catalog.
//
// `src/i18n/locales/en.json` is the source of truth (its keys are typed: `TKey`). This reads every
// message, parses it as ICU MessageFormat (so a bad plural or an unbalanced brace fails here and
// not at runtime) and writes `src/i18n/locales/en.messages.json`: one flat entry per key with the
// message and the arguments it takes, so a translator sees which ones a message needs (`count`,
// `name`) and which are plurals. The output is derived and deterministic: catalog order, 2-space
// JSON, LF, a final newline, so a second run changes nothing.
//
// Usage:
//   node scripts/i18n-extract.ts              # (re)write en.messages.json
//   node scripts/i18n-extract.ts --check      # fail when it is stale (the gate runs this)
//   node scripts/i18n-extract.ts --out FILE   # write somewhere else (the idempotency test)
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { IntlMessageFormat } from "intl-messageformat";

/** The kinds of ICU argument a translator has to know about. */
export type ArgKind = "argument" | "number" | "date" | "time" | "select" | "plural";

export interface MessageArg {
  name: string;
  kind: ArgKind;
}

export interface ExtractedMessage {
  message: string;
  /** Sorted by name; a name used twice (as a plural and as a plain `{n}`) lists its strongest kind. */
  args: MessageArg[];
}

export type Extracted = Record<string, ExtractedMessage>;

// The element types of `@formatjs/icu-messageformat-parser` (`TYPE`), which this does not depend
// on directly. The test pins them against a message of each kind.
const KIND: Readonly<Record<number, ArgKind>> = {
  1: "argument",
  2: "number",
  3: "date",
  4: "time",
  5: "select",
  6: "plural",
};
const STRENGTH: readonly ArgKind[] = ["argument", "number", "date", "time", "select", "plural"];

interface AstElement {
  type: number;
  value?: string;
  options?: Record<string, { value: AstElement[] }>;
  children?: AstElement[];
}

function collect(elements: readonly AstElement[], into: Map<string, ArgKind>): void {
  for (const el of elements) {
    const kind = KIND[el.type];
    if (kind !== undefined && el.value !== undefined) {
      const known = into.get(el.value);
      if (known === undefined || STRENGTH.indexOf(kind) > STRENGTH.indexOf(known)) {
        into.set(el.value, kind);
      }
    }
    for (const option of Object.values(el.options ?? {})) collect(option.value, into);
    if (el.children !== undefined) collect(el.children, into);
  }
}

/** The arguments a message takes; throws the parser's error for a malformed message. */
export function messageArgs(message: string): MessageArg[] {
  const ast = new IntlMessageFormat(message, "en").getAst() as unknown as AstElement[];
  const found = new Map<string, ArgKind>();
  collect(ast, found);
  return [...found]
    .map(([name, kind]) => ({ name, kind }))
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

function flatten(node: unknown, prefix: string, out: [string, string][]): void {
  if (typeof node === "string") {
    out.push([prefix, node]);
  } else if (typeof node === "object" && node !== null) {
    for (const [key, value] of Object.entries(node)) {
      flatten(value, prefix === "" ? key : `${prefix}.${key}`, out);
    }
  }
}

/** Every message of a catalog, in catalog order. Collects all problems before throwing. */
export function extractMessages(catalog: unknown): Extracted {
  const flat: [string, string][] = [];
  flatten(catalog, "", flat);
  const out: Extracted = {};
  const problems: string[] = [];
  for (const [key, message] of flat) {
    try {
      out[key] = { message, args: messageArgs(message) };
    } catch (error) {
      problems.push(`${key}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  if (problems.length > 0) {
    throw new Error(`${problems.length} message(s) are not valid ICU:\n  ${problems.join("\n  ")}`);
  }
  return out;
}

/** The bytes of the extracted file: stable for a given catalog. */
export function renderExtracted(extracted: Extracted): string {
  // Formatted as Biome formats JSON, so the formatter check leaves the file alone.
  return `${JSON.stringify(extracted, null, 2)}\n`;
}

const ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
export const CATALOG_PATH = join(ROOT, "src", "i18n", "locales", "en.json");
export const EXTRACT_PATH = join(ROOT, "src", "i18n", "locales", "en.messages.json");

/** Reads the catalog and returns the extracted file's text. */
export function extractFile(catalogPath: string = CATALOG_PATH): string {
  return renderExtracted(extractMessages(JSON.parse(readFileSync(catalogPath, "utf8"))));
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const check = args.includes("--check");
  const outIndex = args.indexOf("--out");
  const target = outIndex >= 0 ? resolve(args[outIndex + 1] ?? "") : EXTRACT_PATH;
  let text: string;
  try {
    text = extractFile();
  } catch (error) {
    console.error(`i18n:extract: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
  const current = existsSync(target) ? readFileSync(target, "utf8") : null;
  const shown = relative(process.cwd(), target);
  if (check) {
    if (current !== text) {
      console.error(`i18n:extract: ${shown} is stale. Run \`pnpm i18n:extract\` and commit it.`);
      process.exit(1);
    }
    console.log(`i18n:extract: ok (${shown} is up to date)`);
  } else if (current === text) {
    console.log(`i18n:extract: unchanged (${shown})`);
  } else {
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text, "utf8");
    console.log(`i18n:extract: wrote ${shown}`);
  }
}
