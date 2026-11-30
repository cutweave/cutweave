// SPDX-License-Identifier: GPL-3.0-or-later
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import {
  EXTRACT_PATH,
  extractFile,
  extractMessages,
  messageArgs,
} from "../../scripts/i18n-extract.ts";
import { createI18n } from "./index.ts";
import en from "./locales/en.json";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const dir = mkdtempSync(join(tmpdir(), "cw-i18n-extract-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

const script = (...args: string[]) =>
  spawnSync(process.execPath, ["scripts/i18n-extract.ts", ...args], {
    cwd: PKG,
    encoding: "utf8",
  });

describe("i18n:extract", () => {
  it("is idempotent: a second run changes nothing", () => {
    const out = join(dir, "en.messages.json");
    const first = script("--out", out);
    expect(first.status, first.stderr).toBe(0);
    expect(first.stdout).toContain("wrote");
    const written = readFileSync(out, "utf8");
    const stamp = statSync(out).mtimeMs;

    const second = script("--out", out);
    expect(second.status, second.stderr).toBe(0);
    expect(second.stdout).toContain("unchanged");
    expect(readFileSync(out, "utf8")).toBe(written);
    // Not rewritten either, so a watcher or a build cache sees no change.
    expect(statSync(out).mtimeMs).toBe(stamp);
  });

  it("matches the committed en.messages.json (run `pnpm i18n:extract` when it fails)", () => {
    expect(readFileSync(EXTRACT_PATH, "utf8")).toBe(extractFile());
    const check = script("--check");
    expect(check.status, check.stderr).toBe(0);
  });

  it("--check fails when the file is stale", () => {
    const stale = join(dir, "stale.json");
    const check = script("--check", "--out", stale);
    expect(check.status).toBe(1);
    expect(check.stderr).toContain("stale");
  });

  it("lists every catalog message once, in catalog order, with its arguments", () => {
    const extracted = extractMessages(en);
    expect(extracted["topbar.undoAction"]).toEqual({
      message: "Undo {label}",
      args: [{ name: "label", kind: "argument" }],
    });
    expect(extracted["mediaBin.import.file"]?.args).toEqual([{ name: "count", kind: "plural" }]);
    expect(Object.keys(extracted)[0]).toBe("app.name");
  });

  it("names each kind of ICU argument", () => {
    expect(
      messageArgs(
        "{a} {b, number} {c, date, short} {d, time} {e, select, x {X} other {Y}} {f, plural, one {#} other {#s}}",
      ),
    ).toEqual([
      { name: "a", kind: "argument" },
      { name: "b", kind: "number" },
      { name: "c", kind: "date" },
      { name: "d", kind: "time" },
      { name: "e", kind: "select" },
      { name: "f", kind: "plural" },
    ]);
  });

  it("takes arguments inside plural branches, and the strongest kind of a repeated name", () => {
    expect(messageArgs("{n, plural, one {{who} has #} other {{who} have #}} {n}")).toEqual([
      { name: "n", kind: "plural" },
      { name: "who", kind: "argument" },
    ]);
  });

  it("fails on a message that is not valid ICU, naming its key", () => {
    expect(() => extractMessages({ a: { b: "{count, plural, one {# file}}" } })).toThrow(/a\.b/);
    expect(() => extractMessages({ a: "Unclosed {name" })).toThrow(/not valid ICU/);
  });
});

describe("ICU plurals in the en catalog", () => {
  const i18n = createI18n("en");
  const t = i18n.t.bind(i18n) as unknown as (key: string, vars?: object) => string;

  it("picks the plural form from the count", () => {
    expect(t("mediaBin.import.file", { count: 1 })).toBe("1 file");
    expect(t("mediaBin.import.file", { count: 214 })).toBe("214 files");
    expect(t("mediaBin.import.duplicate", { count: 1 })).toBe("1 was already in the project.");
    expect(t("mediaBin.import.duplicate", { count: 3 })).toBe("3 were already in the project.");
  });

  it("has an exact-zero form where the empty case reads differently", () => {
    expect(t("mediaBin.folder.count", { count: 0 })).toBe("Empty");
    expect(t("mediaBin.folder.count", { count: 1 })).toBe("1 item");
    expect(t("mediaBin.folder.count", { count: 12 })).toBe("12 items");
  });

  it("agrees a verb and a possessive with the count", () => {
    expect(t("mediaBin.folder.renamed", { count: 1 })).toBe(
      "Moved. 1 folder was renamed because its name was taken.",
    );
    expect(t("mediaBin.folder.renamed", { count: 2 })).toBe(
      "Moved. 2 folders were renamed because their names were taken.",
    );
  });

  it("keeps arguments next to a plural, and groups large numbers", () => {
    expect(t("engine.restarted.applied", { count: 1, project: "Reel" })).toBe(
      "1 unsaved change restored from Reel.",
    );
    expect(t("engine.restarted.applied", { count: 1200, project: "Reel" })).toBe(
      "1,200 unsaved changes restored from Reel.",
    );
  });

  it("shows braces that the catalog quotes literally", () => {
    const text = t("settings.rows.exportFileName.description");
    expect(text).toContain("{project}");
  });
});
