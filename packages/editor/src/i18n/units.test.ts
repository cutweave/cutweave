// SPDX-License-Identifier: GPL-3.0-or-later
import { describe, expect, it } from "vitest";
import en from "./locales/en.json";
import { UNIT_SPACE, withUnit } from "./units.ts";

describe("units", () => {
  it("sets a value and its unit with a narrow no-break space (U+202F)", () => {
    expect(UNIT_SPACE).toBe("\u202f");
    expect(withUnit(23.976, "fps")).toBe("23.976\u202ffps");
    expect(withUnit("-12.5", "dB")).toBe("-12.5\u202fdB");
  });

  it("keeps the number a plain number: the unit is split off, not glued in", () => {
    expect(Number.parseFloat(withUnit(23.976, "fps"))).toBe(23.976);
    expect(withUnit(30, "fps").split(UNIT_SPACE)).toEqual(["30", "fps"]);
  });

  it("uses it in the message templates that put a unit after a value", () => {
    expect(en.mixer.db).toBe(`{db}${UNIT_SPACE}dB`);
    expect(en.mediaBin.card.fps).toBe(`{fps}${UNIT_SPACE}fps`);
  });
});
