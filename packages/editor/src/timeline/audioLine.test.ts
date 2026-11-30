// SPDX-License-Identifier: GPL-3.0-or-later
import { describe, expect, it } from "vitest";
import {
  addedKey,
  dbAt,
  dragged,
  fadeGain,
  fadeLength,
  keyInputs,
  keysSignature,
  lastKeyTime,
  type VolumeLine,
} from "./audioLine.ts";

const FRAME = 100;
const flat = (db = 0): VolumeLine => ({ duration: 10_000, frame: FRAME, keys: null, flat: db });
const keyed: VolumeLine = {
  duration: 10_000,
  frame: FRAME,
  keys: [
    { t: 0, db: -6 },
    { t: 5_000, db: 0 },
    { t: 9_900, db: -12 },
  ],
  flat: -6,
};

describe("the volume line", () => {
  it("grows two keys, the clip's two ends, when a flat line is dragged", () => {
    const keys = dragged(flat(), { kind: "segment", index: -1 }, 0, 0.1);
    expect(keys).toHaveLength(2);
    expect(keys[0]?.t).toBe(0);
    expect(keys[1]?.t).toBe(lastKeyTime(flat()));
    expect(keys[0]?.db).toBeGreaterThan(0);
    expect(keys[1]?.db).toBe(keys[0]?.db);
  });

  it("is the same keys, so nothing, when a flat line is moved only sideways", () => {
    const home = keysSignature(dragged(flat(-3), { kind: "segment", index: -1 }, 0, 0));
    const up = keysSignature(dragged(flat(-3), { kind: "segment", index: -1 }, 0, 0.1));
    expect(up).not.toBe(home);
    expect(keysSignature(dragged(flat(-3), { kind: "segment", index: -1 }, 40, 0))).toBe(home);
  });

  it("moves both ends of a stretch together and leaves the rest", () => {
    const keys = dragged(keyed, { kind: "segment", index: 0 }, 0, 0.05);
    const shift = (keys[0]?.db ?? 0) - -6;
    expect(shift).toBeGreaterThan(0);
    expect((keys[1]?.db ?? 0) - 0).toBeCloseTo(shift, 0);
    expect(keys[2]).toEqual(keyed.keys?.[2]);
  });

  it("keeps a key on the frame grid and a frame away from its neighbours", () => {
    const early = dragged(keyed, { kind: "point", index: 1 }, -9_000, 0);
    expect(early[1]?.t).toBe(FRAME);
    const late = dragged(keyed, { kind: "point", index: 1 }, 9_000, 0);
    expect(late[1]?.t).toBe(9_800);
    const snapped = dragged(keyed, { kind: "point", index: 1 }, 130, 0);
    expect((snapped[1]?.t ?? 0) % FRAME).toBe(0);
  });

  it("keeps a level within the fader's travel", () => {
    const up = dragged(keyed, { kind: "point", index: 1 }, 0, 5);
    expect(up[1]?.db).toBe(12);
    const down = dragged(keyed, { kind: "point", index: 1 }, 0, -5);
    expect(down[1]?.db).toBe(-144);
  });

  it("reads the level at a time, held past the ends", () => {
    expect(dbAt(keyed, 0)).toBe(-6);
    expect(dbAt(keyed, 2_500)).toBe(-3);
    expect(dbAt(keyed, 99_999)).toBe(-12);
    expect(dbAt(flat(-2), 4_000)).toBe(-2);
  });

  it("adds a key at the level the line already has there, on a frame inside the clip", () => {
    const key = addedKey(keyed, 2_510);
    expect(key.t % FRAME).toBe(0);
    expect(key.db).toBeCloseTo(dbAt(keyed, key.t), 1);
    expect(addedKey(flat(-2), 99_999).t).toBe(lastKeyTime(flat()));
  });

  it("writes keys as the whole list, linear unless they carry a shape", () => {
    const inputs = keyInputs([{ t: 100.4, db: -3.04 }]);
    expect(inputs[0]).toMatchObject({ t: 100, value: -3, interp: { kind: "linear" } });
  });
});

describe("fades", () => {
  it("rises from nothing to unity, whatever the shape", () => {
    for (const curve of ["linear", "log", "equal_power", "s_curve"] as const) {
      expect(fadeGain(curve, 0)).toBeCloseTo(0, 6);
      expect(fadeGain(curve, 1)).toBeCloseTo(1, 6);
      expect(fadeGain(curve, 0.5)).toBeGreaterThan(0);
    }
  });

  it("keeps a handle's length on a frame and inside the room the other fade left", () => {
    expect(fadeLength(260, FRAME, 10_000)).toBe(300);
    expect(fadeLength(-50, FRAME, 10_000)).toBe(0);
    expect(fadeLength(20_000, FRAME, 4_000)).toBe(4_000);
  });
});
