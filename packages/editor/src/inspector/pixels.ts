// SPDX-License-Identifier: GPL-3.0-or-later
// Position in pixels (issue #362). The engine keeps a clip's position in canvas units: 0 is the
// canvas centre, x = 1.0 one canvas width and y = 1.0 one canvas height. The schema's hint shows
// that as a share of the canvas, which is all a form that does not know the canvas can do. The
// Inspector knows the canvas of the clip's sequence, so it shows pixels instead and converts on
// the way in and out: a step of 1 moves the clip one pixel, and a typed 120 is 120 pixels.
import type { UiHints } from "@cutweave/ui";

/** A sequence's canvas, in pixels. */
export interface Canvas {
  readonly width: number;
  readonly height: number;
}

/** The properties (full dot paths inside `props`) the Inspector shows in canvas pixels. */
export const PIXEL_PATHS: ReadonlySet<string> = new Set(["transform.position"]);

/** What the Inspector shows a pixel property with, in place of the schema's share of the canvas. */
export const PIXEL_HINT: UiHints = { unit: "px", scale: 1, step: 1 };

/** A canvas both of whose sides are positive, or `null`: without one nothing is converted. */
export function usableCanvas(canvas: Canvas | null | undefined): Canvas | null {
  if (canvas === null || canvas === undefined) return null;
  return canvas.width > 0 && canvas.height > 0 ? canvas : null;
}

/** `v` with each axis mapped: `{x, y}` keeps its other fields; anything else is left alone. */
function mapAxes(v: unknown, f: (n: number, side: number) => number, canvas: Canvas): unknown {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return v;
  const { x, y } = v as { x?: unknown; y?: unknown };
  if (typeof x !== "number" || typeof y !== "number") return v;
  return { ...v, x: f(x, canvas.width), y: f(y, canvas.height) };
}

/** Pixels to a millionth: what is finer is the float arithmetic's, not the person's. */
const PIXEL_GRAIN = 1e6;

/** A position in canvas units, in pixels of `canvas`. */
export function toPixels(v: unknown, canvas: Canvas): unknown {
  return mapAxes(v, (n, side) => Math.round(n * side * PIXEL_GRAIN) / PIXEL_GRAIN, canvas);
}

/** A position in pixels of `canvas`, in canvas units. */
export function fromPixels(v: unknown, canvas: Canvas): unknown {
  return mapAxes(v, (n, side) => n / side, canvas);
}
