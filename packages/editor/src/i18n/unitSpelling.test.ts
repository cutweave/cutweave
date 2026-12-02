// SPDX-License-Identifier: GPL-3.0-or-later
// One spelling for a value and its unit (design/README.md, Numbers; #387): a unit word after U+202F, `%` and `°`
// attached, `×` between dimensions with U+202F on both sides. This reads every English template, so a new one
// that spells it another way fails here and not in a review.
import { UNIT_SPACE, withSize, withUnit } from "@cutweave/ui";
import { describe, expect, it } from "vitest";
import en from "./locales/en.json";

const WORDS = "dB|fps|s|ms|min|hr|d|h|Hz|kHz|ch|LUFS|LU|px|KB|MB|GB";

function templates(node: unknown, path: string, out: [string, string][]): [string, string][] {
  if (typeof node === "string") out.push([path, node]);
  else if (node && typeof node === "object") {
    for (const [key, value] of Object.entries(node)) templates(value, `${path}.${key}`, out);
  }
  return out;
}

const all = templates(en, "en", []);
const shown = (text: string) => text.replaceAll(UNIT_SPACE, "<U+202F>");

describe("unit spelling in en.json", () => {
  it("reads a good number of templates", () => {
    expect(all.length).toBeGreaterThan(1000);
  });

  it("has no ordinary space between a value and a unit word", () => {
    // A digit or a `{placeholder}`, one ordinary space, a unit word that ends there: `30 fps`, `{count} min ago`.
    const wrong = new RegExp(`(?:[0-9]|\\})[ \\u00a0](?:${WORDS})(?![A-Za-z])`);
    const found = all
      .filter(([, text]) => wrong.test(text))
      .map(([path, text]) => `${path}: ${shown(text)}`);
    expect(found).toEqual([]);
  });

  it("has no separator before % or °", () => {
    const wrong = /[0-9}][   ][%°]/;
    const found = all
      .filter(([, text]) => wrong.test(text))
      .map(([path, text]) => `${path}: ${shown(text)}`);
    expect(found).toEqual([]);
  });

  it("sets × between dimensions with U+202F on both sides", () => {
    const wrong = /[0-9}] ?× ?[0-9{]/;
    const right = new RegExp(`[0-9}]${UNIT_SPACE}×${UNIT_SPACE}[0-9{]`);
    const found = all
      .filter(([, text]) => wrong.test(text) && !right.test(text))
      .map(([path, text]) => `${path}: ${shown(text)}`);
    expect(found).toEqual([]);
  });

  it("agrees with the helpers on the templates that the code also builds", () => {
    expect(en.mixer.db).toBe(`{db}${UNIT_SPACE}dB`);
    expect(en.mediaBin.card.fps).toBe(`{fps}${UNIT_SPACE}fps`);
    expect(withUnit("{db}", "dB")).toBe(en.mixer.db);
    expect(withSize("{width}", "{height}")).toBe(en.export.summary.size);
  });
});
