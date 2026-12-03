// SPDX-License-Identifier: MIT OR Apache-2.0
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { Easing, type EasingFunction, interpolate, spring } from "./math.ts";

/** The reference tables written by fixtures/gen_math_fixtures.py (an independent implementation). */
interface Fixtures {
  easing: Record<string, [number, number][]>;
  cubicBezier: { points: [number, number, number, number]; values: [number, number][] }[];
  interpolate: {
    input: number[];
    output: number[];
    clamp: boolean;
    easing: string | null;
    samples: [number, number][];
  }[];
  spring: {
    name: string;
    fps: number;
    from: number;
    to: number;
    stiffness: number;
    damping: number;
    mass: number;
    values: [number, number][];
  }[];
}

const fixtures = JSON.parse(
  readFileSync(new URL("../fixtures/math.json", import.meta.url), "utf8"),
) as Fixtures;

const TOLERANCE = 1e-9;

function curve(name: string): EasingFunction {
  const f = (Easing as unknown as Record<string, EasingFunction | undefined>)[name];
  if (typeof f !== "function") throw new Error(`Easing.${name} is missing`);
  return f;
}

describe("Easing", () => {
  it("has exactly the curves the reference tables cover, plus cubicBezier", () => {
    expect(Object.keys(Easing).sort()).toEqual(
      [...Object.keys(fixtures.easing), "cubicBezier"].sort(),
    );
  });

  for (const [name, table] of Object.entries(fixtures.easing)) {
    it(`${name} matches the reference table to 1e-9`, () => {
      const f = curve(name);
      for (const [t, want] of table) {
        expect(Math.abs(f(t) - want), `${name}(${t})`).toBeLessThanOrEqual(TOLERANCE);
      }
    });
  }

  it("every curve starts at exactly 0 and ends at exactly 1", () => {
    for (const name of Object.keys(fixtures.easing)) {
      expect(curve(name)(0), name).toBe(0);
      expect(curve(name)(1), name).toBe(1);
    }
  });

  for (const { points, values } of fixtures.cubicBezier) {
    it(`cubicBezier(${points.join(", ")}) matches the reference table to 1e-9`, () => {
      const f = Easing.cubicBezier(...points);
      for (const [t, want] of values) {
        expect(Math.abs(f(t) - want), `t = ${t}`).toBeLessThanOrEqual(TOLERANCE);
      }
    });
  }

  it("cubicBezier rejects control points whose x is outside 0..1", () => {
    expect(() => Easing.cubicBezier(-0.1, 0, 0.5, 1)).toThrow(RangeError);
    expect(() => Easing.cubicBezier(0.5, 0, 1.1, 1)).toThrow(RangeError);
    expect(() => Easing.cubicBezier(0.5, Number.NaN, 0.5, 1)).toThrow(RangeError);
  });
});

describe("interpolate", () => {
  fixtures.interpolate.forEach((c, i) => {
    it(`case ${i} (${c.input.length} stops, clamp ${c.clamp}, easing ${c.easing}) matches to 1e-9`, () => {
      const easing = c.easing === null ? undefined : curve(c.easing);
      const options = easing === undefined ? { clamp: c.clamp } : { clamp: c.clamp, easing };
      for (const [x, want] of c.samples) {
        const got = interpolate(x, c.input, c.output, options);
        expect(Math.abs(got - want), `x = ${x}`).toBeLessThanOrEqual(TOLERANCE);
      }
    });
  });

  it("clamps by default and returns the end values exactly", () => {
    expect(interpolate(-5, [0, 10], [0.1, 0.7])).toBe(0.1);
    expect(interpolate(50, [0, 10], [0.1, 0.7])).toBe(0.7);
    expect(interpolate(10, [0, 10], [0.1, 0.7])).toBe(0.7);
    expect(interpolate(0, [0, 10], [0.1, 0.7])).toBe(0.1);
  });

  it("extrapolates the first and last segments linearly when clamp is false", () => {
    expect(interpolate(-5, [0, 10], [0, 1], { clamp: false })).toBeCloseTo(-0.5, 12);
    expect(interpolate(15, [0, 10, 20], [0, 1, 3], { clamp: false })).toBeCloseTo(2, 12);
  });

  it("rejects ranges of different lengths, fewer than two stops or inputs that do not increase", () => {
    expect(() => interpolate(0, [0, 1], [0, 1, 2])).toThrow(RangeError);
    expect(() => interpolate(0, [0], [1])).toThrow(RangeError);
    expect(() => interpolate(0, [0, 0], [0, 1])).toThrow(RangeError);
    expect(() => interpolate(0, [1, 0], [0, 1])).toThrow(RangeError);
    expect(() => interpolate(0, [0, Number.NaN], [0, 1])).toThrow(RangeError);
  });
});

describe("spring", () => {
  for (const c of fixtures.spring) {
    it(`${c.name} matches the reference table to 1e-9`, () => {
      for (const [frame, want] of c.values) {
        const got = spring({
          frame,
          fps: c.fps,
          from: c.from,
          to: c.to,
          stiffness: c.stiffness,
          damping: c.damping,
          mass: c.mass,
        });
        expect(Math.abs(got - want), `frame ${frame}`).toBeLessThanOrEqual(TOLERANCE);
      }
    });
  }

  it("defaults to 0 → 1 with stiffness 120, damping 14 and mass 1", () => {
    const table = fixtures.spring.find((c) => c.name === "defaults");
    expect(table).toBeDefined();
    for (const [frame, want] of table?.values ?? []) {
      expect(Math.abs(spring({ frame, fps: 30 }) - want)).toBeLessThanOrEqual(TOLERANCE);
    }
  });

  it("with the defaults overshoots by about 7% and is within 2% of rest from 0.6 s on", () => {
    let peak = 0;
    for (let frame = 0; frame <= 600; frame++) peak = Math.max(peak, spring({ frame, fps: 600 }));
    expect(peak).toBeGreaterThan(1.07);
    expect(peak).toBeLessThan(1.08);
    for (let frame = 360; frame <= 3000; frame++) {
      expect(Math.abs(spring({ frame, fps: 600 }) - 1), `frame ${frame}`).toBeLessThan(0.02);
    }
  });

  it("starts exactly at `from` and stays there before frame 0", () => {
    expect(spring({ frame: 0, fps: 30, from: -400, to: 80 })).toBe(-400);
    expect(spring({ frame: -10, fps: 30, from: -400, to: 80 })).toBe(-400);
  });

  it("depends on time, not on the frame number: the same instant at 30 and 60 fps", () => {
    expect(spring({ frame: 15, fps: 30 })).toBe(spring({ frame: 30, fps: 60 }));
  });

  it("rejects a frame rate, stiffness or mass that is not positive and negative damping", () => {
    expect(() => spring({ frame: 1, fps: 0 })).toThrow(RangeError);
    expect(() => spring({ frame: 1, fps: 30, stiffness: 0 })).toThrow(RangeError);
    expect(() => spring({ frame: 1, fps: 30, mass: -1 })).toThrow(RangeError);
    expect(() => spring({ frame: 1, fps: 30, damping: -1 })).toThrow(RangeError);
    expect(() => spring({ frame: Number.NaN, fps: 30 })).toThrow(RangeError);
  });
});
