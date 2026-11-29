// SPDX-License-Identifier: GPL-3.0-or-later
// Where the notice stack sits (#301). jsdom lays nothing out, so this reads what the stylesheet
// gives the editor's viewport: the top right of the preview's stage, which it anchors to,
// instead of the design system's bottom-right corner over the timeline's right-hand end.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/** `TOAST_VIEWPORT_CLASS` of `Toasts.tsx`, as a string: this file reads CSS, not React. */
const TOAST_VIEWPORT_CLASS = "cw-toast-viewport--editor";

describe("notice placement", () => {
  const css = readFileSync(new URL("../app.css", import.meta.url), "utf8").replace(
    /\/\*[\s\S]*?\*\//g,
    "",
  );
  const declarations = (selector: string): string => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const rule = new RegExp(`(?:^|})\\s*${escaped}\\s*\\{([^}]*)\\}`).exec(css);
    if (rule === null) throw new Error(`no rule for ${selector}`);
    return rule[1] ?? "";
  };
  const viewport = `.cw-toast-viewport.${TOAST_VIEWPORT_CLASS}`;
  /** The rules that only an engine with anchor positioning applies. */
  const anchored =
    /@supports \(anchor-name: --cw-preview-notices\) \{([\s\S]*?)\n\}/.exec(css)?.[1] ?? "";

  it("leaves the bottom-right corner, where the timeline's right-hand end is", () => {
    expect(declarations(viewport)).toContain("bottom: auto");
    expect(declarations(viewport)).toContain("top: var(--space-4)");
  });

  it("anchors to the preview's stage, inset by one step", () => {
    expect(anchored).toContain(".cw-preview__stage");
    expect(anchored).toContain("anchor-name: --cw-preview-notices");
    expect(anchored).toContain(viewport);
    expect(anchored).toContain("top: calc(anchor(--cw-preview-notices top, 0) + var(--space-4))");
    expect(anchored).toContain(
      "right: calc(anchor(--cw-preview-notices right, 0) + var(--space-4))",
    );
  });

  it("never reaches over the panel beside the preview", () => {
    expect(anchored).toContain("max-width: calc(anchor-size(--cw-preview-notices width, 100vw)");
  });
});
