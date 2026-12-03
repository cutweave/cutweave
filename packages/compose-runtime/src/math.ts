// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Motion helpers (WP-3B.02): `interpolate`, `spring` and `Easing`. All are pure functions of
 * their arguments, so any frame can be computed on its own, in any order. The reference tables in
 * `fixtures/math.json` pin them to 1e-9; docs/reference/compose.md gives the formulas.
 */

/** Maps progress 0..1 to eased progress (0 → 0, 1 → 1). */
export type EasingFunction = (t: number) => number;

/** Exact at both ends: `a` for t = 0, `b` for t = 1. */
const lerp = (a: number, b: number, t: number) => (1 - t) * a + t * b;

function fail(message: string): never {
  throw new RangeError(message);
}

/** Options of `interpolate`. */
export interface InterpolateOptions {
  /** Hold the end values outside the input range (default `true`); `false` continues the first or last segment in a straight line. */
  readonly clamp?: boolean;
  /** The curve within each segment (default linear). */
  readonly easing?: EasingFunction;
}

/**
 * Maps `value` from the `input` stops to the `output` stops, piecewise linearly, with `easing`
 * within each segment. `input` must increase strictly and both ranges need the same length (at
 * least 2).
 */
export function interpolate(
  value: number,
  input: readonly number[],
  output: readonly number[],
  options: InterpolateOptions = {},
): number {
  const n = input.length;
  if (n < 2 || output.length !== n) {
    fail("interpolate(): input and output need the same length, at least 2");
  }
  for (let i = 1; i < n; i++) {
    if (!((input[i - 1] as number) < (input[i] as number)))
      fail("interpolate(): input must increase");
  }
  const { clamp = true, easing } = options;
  const first = input[0] as number;
  const last = input[n - 1] as number;
  if (value <= first && (clamp || value === first)) return output[0] as number;
  if (value >= last && (clamp || value === last)) return output[n - 1] as number;
  let i = 0;
  if (value > last) i = n - 2;
  else while (i < n - 2 && (input[i + 1] as number) <= value) i++;
  const a = input[i] as number;
  let t = (value - a) / ((input[i + 1] as number) - a);
  if (easing !== undefined && t >= 0 && t <= 1) t = easing(t);
  return lerp(output[i] as number, output[i + 1] as number, t);
}

/** Options of `spring`. */
export interface SpringOptions {
  /** The frame to evaluate (frame 0 is the release). */
  readonly frame: number;
  /** Frames per second: the spring runs in seconds, so it looks the same at any frame rate. */
  readonly fps: number;
  /** Start value (default 0). */
  readonly from?: number;
  /** Rest value (default 1). */
  readonly to?: number;
  /** Spring constant k (default 120): higher is faster. */
  readonly stiffness?: number;
  /** Damping coefficient c (default 14): higher overshoots less; 0 never settles. */
  readonly damping?: number;
  /** Mass m (default 1): higher is slower and swings longer. */
  readonly mass?: number;
}

/**
 * A damped spring released at rest at `from` on frame 0, settling at `to`: the closed-form
 * solution of m·x″ + c·x′ + k·(x − 1) = 0, so every frame costs the same. Before frame 0 it is
 * `from`. The defaults settle in about 0.6 s with a 7% overshoot.
 */
export function spring({
  frame,
  fps,
  from = 0,
  to = 1,
  stiffness = 120,
  damping = 14,
  mass = 1,
}: SpringOptions): number {
  if (!Number.isFinite(frame) || !(fps > 0) || !Number.isFinite(fps)) {
    fail("spring(): frame must be finite and fps positive");
  }
  if (
    !(stiffness > 0 && mass > 0 && damping >= 0) ||
    !Number.isFinite(stiffness + mass + damping)
  ) {
    fail("spring(): stiffness and mass must be positive, damping zero or more");
  }
  const t = frame / fps;
  if (t <= 0) return from;
  const w0 = Math.sqrt(stiffness / mass);
  const zeta = damping / (2 * Math.sqrt(stiffness * mass));
  let x: number;
  if (zeta < 1) {
    const wd = w0 * Math.sqrt(1 - zeta * zeta);
    x = 1 - Math.exp(-zeta * w0 * t) * (Math.cos(wd * t) + ((zeta * w0) / wd) * Math.sin(wd * t));
  } else if (zeta === 1) {
    x = 1 - (1 + w0 * t) * Math.exp(-w0 * t);
  } else {
    const root = w0 * Math.sqrt(zeta * zeta - 1);
    const r1 = -zeta * w0 + root;
    const r2 = -zeta * w0 - root;
    x = 1 + (r2 * Math.exp(r1 * t) - r1 * Math.exp(r2 * t)) / (r1 - r2);
  }
  return lerp(from, to, x);
}

// ----- easing --------------------------------------------------------------------------------------

/** Clamps the input to 0..1 and makes both ends exact. */
const clamped =
  (f: EasingFunction): EasingFunction =>
  (t) =>
    t <= 0 ? 0 : t >= 1 ? 1 : f(t);
/** The "out" curve of an "in" curve: mirrored in time and value. */
const outOf =
  (f: EasingFunction): EasingFunction =>
  (t) =>
    1 - f(1 - t);
/** The "in" curve at double speed for the first half, its "out" curve for the second. */
const inOutOf =
  (f: EasingFunction): EasingFunction =>
  (t) =>
    t < 0.5 ? f(2 * t) / 2 : 1 - f(2 - 2 * t) / 2;

const BACK = 1.70158;
const backIn: EasingFunction = (t) => (BACK + 1) * t * t * t - BACK * t * t;
const elasticIn: EasingFunction = (t) =>
  -(2 ** (10 * t - 10)) * Math.sin((10 * t - 10.75) * ((2 * Math.PI) / 3));
const bounceOut: EasingFunction = (t) => {
  const n = 7.5625;
  const d = 2.75;
  if (t < 1 / d) return n * t * t;
  if (t < 2 / d) return n * (t - 1.5 / d) ** 2 + 0.75;
  if (t < 2.5 / d) return n * (t - 2.25 / d) ** 2 + 0.9375;
  return n * (t - 2.625 / d) ** 2 + 0.984375;
};
const bounceIn = outOf(bounceOut);

/**
 * The CSS `cubic-bezier(x1, y1, x2, y2)` curve: x1 and x2 within 0..1, y1 and y2 any number.
 * Solved by Newton's method with a bisection fallback, to 1e-14 in x.
 */
function cubicBezier(x1: number, y1: number, x2: number, y2: number): EasingFunction {
  if (!(x1 >= 0 && x1 <= 1 && x2 >= 0 && x2 <= 1) || !Number.isFinite(y1) || !Number.isFinite(y2)) {
    fail("Easing.cubicBezier(): x1 and x2 must be within 0..1, y1 and y2 finite");
  }
  // Power form: B(s) = ((a·s + b)·s + c)·s.
  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const xAt = (s: number) => ((ax * s + bx) * s + cx) * s;
  const yAt = (s: number) => ((ay * s + by) * s + cy) * s;
  return clamped((t) => {
    let s = t;
    for (let i = 0; i < 8; i++) {
      const err = xAt(s) - t;
      if (Math.abs(err) < 1e-14) return yAt(s);
      const slope = (3 * ax * s + 2 * bx) * s + cx;
      if (Math.abs(slope) < 1e-9) break;
      s -= err / slope;
      if (s < 0 || s > 1) break;
    }
    let lo = 0;
    let hi = 1;
    for (let i = 0; i < 64; i++) {
      s = (lo + hi) / 2;
      if (xAt(s) < t) lo = s;
      else hi = s;
    }
    return yAt((lo + hi) / 2);
  });
}

/**
 * Easing curves for `interpolate` (or to call directly). Every curve clamps its input to 0..1 and
 * returns exactly 0 and 1 at the ends. `xOut(t) = 1 − xIn(1 − t)`; `xInOut` runs `xIn` at double
 * speed for the first half and `xOut` for the second.
 */
export const Easing = Object.freeze({
  /** No easing. */
  linear: clamped((t) => t),
  /** CSS `ease`: cubic-bezier(0.25, 0.1, 0.25, 1). */
  ease: cubicBezier(0.25, 0.1, 0.25, 1),
  /** CSS `ease-in`: cubic-bezier(0.42, 0, 1, 1). */
  easeIn: cubicBezier(0.42, 0, 1, 1),
  /** CSS `ease-out`: cubic-bezier(0, 0, 0.58, 1). */
  easeOut: cubicBezier(0, 0, 0.58, 1),
  /** CSS `ease-in-out`: cubic-bezier(0.42, 0, 0.58, 1). */
  easeInOut: cubicBezier(0.42, 0, 0.58, 1),
  /** A custom CSS cubic-bezier curve. */
  cubicBezier,
  /** Pulls back before it goes: 2.70158·t³ − 1.70158·t². */
  backIn: clamped(backIn),
  /** Overshoots, then settles. */
  backOut: clamped(outOf(backIn)),
  /** Pulls back, then overshoots. */
  backInOut: clamped(inOutOf(backIn)),
  /** Winds up in growing swings: −2^(10t − 10)·sin((10t − 10.75)·2π/3). */
  elasticIn: clamped(elasticIn),
  /** Shoots past and wobbles to rest. */
  elasticOut: clamped(outOf(elasticIn)),
  /** Winds up, then wobbles to rest. */
  elasticInOut: clamped(inOutOf(elasticIn)),
  /** Bounces off the start. */
  bounceIn: clamped(bounceIn),
  /** Lands with three shrinking bounces. */
  bounceOut: clamped(bounceOut),
  /** Bounces off the start, then lands with bounces. */
  bounceInOut: clamped(inOutOf(bounceIn)),
});
