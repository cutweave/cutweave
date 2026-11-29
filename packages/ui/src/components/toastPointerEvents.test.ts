// SPDX-License-Identifier: GPL-3.0-or-later
// A notice nobody has to act on must not take the clicks of what it covers (#301). jsdom lays
// nothing out, so this reads the declarations the stylesheet gives a toast by `data-actionable`;
// `Toast.test.ts` asserts which toasts carry which value, and a browser does the hit testing.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("./components.css", import.meta.url), "utf8").replace(
  /\/\*[\s\S]*?\*\//g,
  "",
);

/** The declarations of the rule whose selector list is exactly `selector`. */
function declarations(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const rule = new RegExp(`(?:^|})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  if (rule === null) throw new Error(`no rule for ${selector}`);
  return rule[1] ?? "";
}

describe("toast pointer events", () => {
  it("makes the stack itself no target, so its gaps take no clicks", () => {
    expect(declarations(".cw-toast-viewport")).toContain("pointer-events: none");
  });

  it("makes each toast in it one again", () => {
    expect(declarations(".cw-toast")).toContain("pointer-events: auto");
  });

  it("takes them from a toast that goes by itself and carries no action", () => {
    expect(declarations('.cw-toast[data-actionable="false"]')).toContain("pointer-events: none");
  });

  it("gives its buttons theirs back, so a Dismiss that is drawn works", () => {
    expect(declarations('.cw-toast[data-actionable="false"] button')).toContain(
      "pointer-events: auto",
    );
  });

  it("says nothing about an actionable one, which keeps every click it had", () => {
    expect(() => declarations('.cw-toast[data-actionable="true"]')).toThrow();
  });
});
