// SPDX-License-Identifier: GPL-3.0-or-later
// Position in pixels of the canvas (issue #362): canvas units times the canvas size, and back.
import { describe, expect, it } from "vitest";
import { fromPixels, toPixels, usableCanvas } from "./pixels.ts";

const HD = { width: 1920, height: 1080 };

describe("position in pixels", () => {
  it("scales each axis by its own side of the canvas, and back", () => {
    expect(toPixels({ x: 0.25, y: -0.5 }, HD)).toEqual({ x: 480, y: -540 });
    expect(fromPixels({ x: 480, y: -540 }, HD)).toEqual({ x: 0.25, y: -0.5 });
    expect(fromPixels({ x: 1, y: 1 }, HD)).toEqual({ x: 1 / 1920, y: 1 / 1080 });
  });

  it("shows pixels to a millionth, so float noise never reaches the field", () => {
    // Half of 100 px, kept in canvas units and read back: 50, not 50.00000000000001.
    const half = (fromPixels({ x: 100, y: 0 }, HD) as { x: number }).x / 2;
    expect(toPixels({ x: half, y: 0 }, HD)).toEqual({ x: 50, y: 0 });
    expect(toPixels({ x: 1 / 3, y: 0 }, HD)).toEqual({ x: 640, y: 0 });
  });

  it("leaves what is not an {x, y} of numbers alone, and keeps other fields", () => {
    expect(toPixels(null, HD)).toBeNull();
    expect(toPixels([0.5, 0.5], HD)).toEqual([0.5, 0.5]);
    expect(toPixels({ x: 0.5, y: "a" }, HD)).toEqual({ x: 0.5, y: "a" });
    expect(toPixels({ x: 0.5, y: 0.5, z: 1 }, HD)).toEqual({ x: 960, y: 540, z: 1 });
  });

  it("needs a canvas with both sides positive", () => {
    expect(usableCanvas(HD)).toBe(HD);
    expect(usableCanvas({ width: 0, height: 1080 })).toBeNull();
    expect(usableCanvas(undefined)).toBeNull();
  });
});
