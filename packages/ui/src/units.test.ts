// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { createElement } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { UNIT_SPACE, withSize, withUnit } from "./units.ts";

afterEach(cleanup);

describe("units", () => {
  it("names the narrow no-break space (U+202F), and not the ordinary space or the no-break space", () => {
    expect(UNIT_SPACE).toBe("\u202f");
    expect(UNIT_SPACE).not.toBe(" ");
    expect(UNIT_SPACE).not.toBe(" ");
  });

  it("joins a unit word or symbol to its value with U+202F", () => {
    expect(withUnit(23.976, "fps")).toBe("23.976\u202ffps");
    expect(withUnit("-12.5", "dB")).toBe("-12.5\u202fdB");
    for (const unit of [
      "s",
      "ms",
      "min",
      "hr",
      "h",
      "Hz",
      "kHz",
      "ch",
      "LUFS",
      "LU",
      "px",
      "KB",
      "MB",
      "GB",
    ]) {
      expect(withUnit(5, unit)).toBe(`5\u202f${unit}`);
    }
  });

  it("attaches % and ° with nothing between", () => {
    expect(withUnit(100, "%")).toBe("100%");
    expect(withUnit("12.5", "%")).toBe("12.5%");
    expect(withUnit(90, "°")).toBe("90°");
    expect(withUnit(-15, "°")).toBe("-15°");
  });

  it("sets a size with U+202F on both sides of the ×", () => {
    expect(withSize(1920, 1080)).toBe("1920\u202f×\u202f1080");
    expect(withSize("1080", "1920")).toBe("1080\u202f×\u202f1920");
  });

  it("never produces an ordinary space or a no-break space", () => {
    for (const text of [withUnit(1, "fps"), withUnit(1, "%"), withUnit(1, "°"), withSize(1, 2)]) {
      expect(text).not.toContain(" ");
      expect(text).not.toContain(" ");
    }
  });

  it("keeps the number a plain number: the unit is split off, not glued in", () => {
    expect(Number.parseFloat(withUnit(23.976, "fps"))).toBe(23.976);
    expect(withUnit(30, "fps").split(UNIT_SPACE)).toEqual(["30", "fps"]);
  });

  it("cannot be seen by a plain-space query under Testing Library's default normalizer, which is why tests assert the exact string", () => {
    render(createElement("span", null, withUnit(30, "fps")));
    // The default normalizer collapses whitespace in the node's text (\s matches U+202F) but not in the query, so the
    // WRONG spelling is found: a test written like this passes whatever separator the code uses.
    expect(screen.queryByText("30 fps")).not.toBeNull();
    // Exact strings are the only assertion that holds the character.
    const exact = { normalizer: (s: string) => s };
    expect(screen.queryByText("30 fps", exact)).toBeNull();
    expect(screen.queryByText("30\u202ffps", exact)).not.toBeNull();
    expect(screen.getByText("30\u202ffps", exact).textContent).toBe("30\u202ffps");
  });
});
