// SPDX-License-Identifier: GPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  FADER_MAX_DB,
  faderDb,
  faderPosition,
  formatDb,
  meterFill,
  panAt,
  panPosition,
  SILENT_DB,
} from "./taper.ts";

describe("the fader law", () => {
  it("puts 0 dB three quarters up, silence at the bottom stop and the maximum at the top", () => {
    expect(faderPosition(0)).toBeCloseTo(0.75, 6);
    expect(faderDb(0)).toBe(SILENT_DB);
    expect(faderDb(1)).toBe(FADER_MAX_DB);
    expect(faderDb(0.75)).toBe(0);
  });

  it("is monotone and reads back what it was given, to a tenth of a dB", () => {
    let last = -1;
    for (const db of [-59, -40, -20, -10, -6, -3, 0, 3, 6, 12]) {
      const p = faderPosition(db);
      expect(p).toBeGreaterThan(last);
      last = p;
      expect(Math.abs(faderDb(p) - db)).toBeLessThanOrEqual(0.1);
    }
  });

  it("holds silence and levels past the ends where they belong", () => {
    expect(faderPosition(SILENT_DB)).toBe(0);
    expect(faderPosition(-200)).toBe(0);
    expect(faderPosition(30)).toBe(1);
    expect(faderDb(-5)).toBe(SILENT_DB);
    expect(faderDb(7)).toBe(FADER_MAX_DB);
  });
});

describe("readouts", () => {
  it("says a level with its sign and one decimal, and silence as minus infinity", () => {
    expect(formatDb(0)).toBe("0.0");
    expect(formatDb(-6.04)).toBe("-6.0");
    expect(formatDb(3)).toBe("+3.0");
    expect(formatDb(SILENT_DB)).toBe("-∞");
  });

  it("fills a meter from -60 dBFS to 0 and leaves it empty for silence", () => {
    expect(meterFill(null)).toBe(0);
    expect(meterFill(-60)).toBe(0);
    expect(meterFill(-30)).toBeCloseTo(0.5, 6);
    expect(meterFill(0)).toBe(1);
    expect(meterFill(6)).toBe(1);
  });

  it("detents the pan at the centre", () => {
    expect(panAt(0.5)).toBe(0);
    expect(panAt(0.51)).toBe(0);
    expect(panAt(0)).toBe(-1);
    expect(panAt(1)).toBe(1);
    expect(panPosition(0)).toBe(0.5);
    expect(panPosition(-1)).toBe(0);
  });
});
