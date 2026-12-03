#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Reference tables for the math helpers of `@cutweave/compose` (WP-3B.02).

The Vitest suite `src/math.test.ts` checks `interpolate`, `spring`, every `Easing` curve and
`ctx.random` against `math.json` to 1e-9 (random: exactly). This script is a second, independent
implementation written from the definitions in docs/reference/compose.md, not from the
TypeScript code:

  * cubic Bezier curves are evaluated in Bernstein form and inverted by 200 bisection steps (the
    TypeScript code uses the power form and Newton's method);
  * every spring value is also integrated numerically (classic Runge-Kutta, 400 steps per
    frame) and the script fails if the closed form strays from it by more than 1e-9;
  * the random keys are built from `struct`-packed bytes (the TypeScript code uses a DataView).

Usage:
  python packages/compose-runtime/fixtures/gen_math_fixtures.py          # rewrite math.json
  python packages/compose-runtime/fixtures/gen_math_fixtures.py --check  # fail if it is stale
"""

import json
import math
import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().with_name("math.json")
U32 = 0xFFFFFFFF

# ----- easing --------------------------------------------------------------------------------------


def clamp01(t: float) -> float:
    return min(1.0, max(0.0, t))


def bezier(x1: float, y1: float, x2: float, y2: float):
    """CSS cubic-bezier(x1, y1, x2, y2): P0 = (0, 0), P3 = (1, 1)."""

    def coord(p1: float, p2: float, s: float) -> float:
        u = 1.0 - s
        return 3.0 * u * u * s * p1 + 3.0 * u * s * s * p2 + s * s * s

    def curve(t: float) -> float:
        t = clamp01(t)
        if t in (0.0, 1.0):
            return t
        lo, hi = 0.0, 1.0
        for _ in range(200):
            mid = (lo + hi) / 2.0
            if coord(x1, x2, mid) < t:
                lo = mid
            else:
                hi = mid
        return coord(y1, y2, (lo + hi) / 2.0)

    return curve


BACK = 1.70158


def back_in(t: float) -> float:
    return (BACK + 1.0) * t**3 - BACK * t**2


def elastic_in(t: float) -> float:
    if t in (0.0, 1.0):
        return t
    return -(2.0 ** (10.0 * t - 10.0)) * math.sin((10.0 * t - 10.75) * (2.0 * math.pi / 3.0))


def bounce_out(t: float) -> float:
    n, d = 7.5625, 2.75
    if t < 1.0 / d:
        return n * t * t
    if t < 2.0 / d:
        t -= 1.5 / d
        return n * t * t + 0.75
    if t < 2.5 / d:
        t -= 2.25 / d
        return n * t * t + 0.9375
    t -= 2.625 / d
    return n * t * t + 0.984375


def out_of(f):
    """The "out" curve of an "in" curve: mirrored in time and value."""
    return lambda t: 1.0 - f(1.0 - t)


def in_out_of(f):
    """First half: the "in" curve squeezed into [0, 0.5]; second half: its "out" curve."""
    return lambda t: f(2.0 * t) / 2.0 if t < 0.5 else 1.0 - f(2.0 - 2.0 * t) / 2.0


def clamped(f):
    """Inputs are clamped to 0..1 and the ends are exact."""
    return lambda t: 0.0 if t <= 0.0 else 1.0 if t >= 1.0 else f(t)


EASINGS = {
    "linear": lambda t: t,
    "ease": bezier(0.25, 0.1, 0.25, 1.0),
    "easeIn": bezier(0.42, 0.0, 1.0, 1.0),
    "easeOut": bezier(0.0, 0.0, 0.58, 1.0),
    "easeInOut": bezier(0.42, 0.0, 0.58, 1.0),
    "backIn": back_in,
    "backOut": out_of(back_in),
    "backInOut": in_out_of(back_in),
    "elasticIn": elastic_in,
    "elasticOut": out_of(elastic_in),
    "elasticInOut": in_out_of(elastic_in),
    "bounceIn": out_of(bounce_out),
    "bounceOut": bounce_out,
    "bounceInOut": in_out_of(out_of(bounce_out)),
}
EASINGS = {name: clamped(f) for name, f in EASINGS.items()}

BEZIERS = [
    (0.25, 0.1, 0.25, 1.0),
    (0.4, 0.0, 0.2, 1.0),
    (0.68, -0.55, 0.265, 1.55),
    (0.0, 0.0, 1.0, 1.0),
    (0.9, 0.1, 0.1, 0.9),
    (0.0, 1.0, 1.0, 0.0),
]

TS = [i / 20.0 for i in range(21)] + [-0.5, 1.5, 0.001, 0.999, 1.0 / 3.0, 2.0 / 3.0, 0.123456789]

# ----- interpolate ---------------------------------------------------------------------------------


def lerp(a: float, b: float, t: float) -> float:
    return (1.0 - t) * a + t * b


def interpolate(x, xs, ys, clamp=True, easing=None):
    last = len(xs) - 1
    if x <= xs[0] and (clamp or x == xs[0]):
        return ys[0]
    if x >= xs[last] and (clamp or x == xs[last]):
        return ys[last]
    if x < xs[0]:
        i = 0
    elif x > xs[last]:
        i = last - 1
    else:
        i = max(j for j in range(last) if xs[j] <= x)
    t = (x - xs[i]) / (xs[i + 1] - xs[i])
    if easing is not None and 0.0 <= t <= 1.0:
        t = EASINGS[easing](t)
    return lerp(ys[i], ys[i + 1], t)


INTERPOLATE_CASES = [
    {"input": [0, 1], "output": [0, 1], "clamp": True, "easing": None},
    {"input": [100, 120], "output": [1, 0], "clamp": True, "easing": None},
    {"input": [0, 10], "output": [-5, 5], "clamp": False, "easing": None},
    {"input": [0, 0.25, 0.75, 1], "output": [0, 100, 100, 0], "clamp": True, "easing": None},
    {"input": [-1, 2, 3], "output": [10, -20, 40], "clamp": False, "easing": None},
    {"input": [0, 1, 2], "output": [0, 300, 600], "clamp": True, "easing": "easeInOut"},
    {"input": [0, 30], "output": [-400, 80], "clamp": False, "easing": "backOut"},
]


def interpolate_samples(case):
    lo, hi = case["input"][0], case["input"][-1]
    span = hi - lo
    xs = [lo + span * (i / 16.0) for i in range(-4, 21)] + list(case["input"])
    return [[x, interpolate(x, case["input"], case["output"], case["clamp"], case["easing"])] for x in xs]


# ----- spring --------------------------------------------------------------------------------------


def spring_unit(t: float, k: float, c: float, m: float) -> float:
    """Position of a mass m on a spring k with damping c released at rest at 0 towards 1."""
    if t <= 0.0:
        return 0.0
    w0 = math.sqrt(k / m)
    zeta = c / (2.0 * math.sqrt(k * m))
    if zeta < 1.0:
        wd = w0 * math.sqrt(1.0 - zeta * zeta)
        return 1.0 - math.exp(-zeta * w0 * t) * (math.cos(wd * t) + (zeta * w0 / wd) * math.sin(wd * t))
    if zeta == 1.0:
        return 1.0 - (1.0 + w0 * t) * math.exp(-w0 * t)
    root = w0 * math.sqrt(zeta * zeta - 1.0)
    r1, r2 = -zeta * w0 + root, -zeta * w0 - root
    return 1.0 + (r2 * math.exp(r1 * t) - r1 * math.exp(r2 * t)) / (r1 - r2)


def spring_rk4(frames: list[int], fps: float, k: float, c: float, m: float, sub: int = 400):
    """The same motion integrated numerically: m x'' = -k (x - 1) - c x'."""

    def acc(x: float, v: float) -> float:
        return (-k * (x - 1.0) - c * v) / m

    h = 1.0 / (fps * sub)
    x, v, at = 0.0, 0.0, 0
    out = {}
    for f in sorted(frames):
        if f <= 0:
            out[f] = 0.0
            continue
        while at < f * sub:
            k1x, k1v = v, acc(x, v)
            k2x, k2v = v + h / 2 * k1v, acc(x + h / 2 * k1x, v + h / 2 * k1v)
            k3x, k3v = v + h / 2 * k2v, acc(x + h / 2 * k2x, v + h / 2 * k2v)
            k4x, k4v = v + h * k3v, acc(x + h * k3x, v + h * k3v)
            x += h / 6 * (k1x + 2 * k2x + 2 * k3x + k4x)
            v += h / 6 * (k1v + 2 * k2v + 2 * k3v + k4v)
            at += 1
        out[f] = x
    return out


SPRING_CASES = [
    {"name": "defaults", "fps": 30, "from": 0, "to": 1, "stiffness": 120, "damping": 14, "mass": 1},
    {"name": "arch-12-lower-third", "fps": 30, "from": -400, "to": 80, "stiffness": 120, "damping": 14, "mass": 1},
    {"name": "bouncy", "fps": 60, "from": 0, "to": 1, "stiffness": 100, "damping": 5, "mass": 1},
    {"name": "critical", "fps": 30, "from": 0, "to": 1, "stiffness": 100, "damping": 20, "mass": 1},
    {"name": "overdamped", "fps": 24, "from": 1, "to": 0, "stiffness": 100, "damping": 40, "mass": 1},
    {"name": "heavy", "fps": 25, "from": 0, "to": 360, "stiffness": 200, "damping": 10, "mass": 3},
    {"name": "undamped", "fps": 30, "from": 0, "to": 1, "stiffness": 50, "damping": 0, "mass": 1},
]
SPRING_FRAMES = [-3, -1] + list(range(0, 31)) + list(range(33, 91, 3))


def spring_table(case):
    k, c, m, fps = case["stiffness"], case["damping"], case["mass"], case["fps"]
    rk4 = spring_rk4(SPRING_FRAMES, fps, k, c, m)
    rows = []
    for f in SPRING_FRAMES:
        unit = spring_unit(f / fps, k, c, m)
        if abs(unit - rk4[f]) > 1e-9:
            raise SystemExit(f"spring {case['name']} frame {f}: closed form {unit} vs RK4 {rk4[f]}")
        rows.append([f, lerp(case["from"], case["to"], unit)])
    return rows


# ----- random ----------------------------------------------------------------------------------------


def imul(a: int, b: int) -> int:
    return (a * b) & U32


def fnv1a(data: bytes) -> int:
    h = 0x811C9DC5
    for byte in data:
        h = ((h ^ byte) * 0x01000193) & U32
    return h


def mulberry32_first(state: int) -> float:
    t = (state + 0x6D2B79F5) & U32
    t = imul(t ^ (t >> 15), t | 1)
    t ^= (t + imul(t ^ (t >> 7), t | 61)) & U32
    return ((t ^ (t >> 14)) & U32) / 4294967296.0


def random_value(item_seed: int, seed) -> float:
    key = struct.pack("<I", item_seed)
    if isinstance(seed, str):
        key += b"\x01" + seed.encode("utf-16-le")
    else:
        key += b"\x00" + struct.pack("<d", 0.0 if seed == 0 else float(seed))
    return mulberry32_first(fnv1a(key))


RANDOM_ITEM_SEEDS = [0, 1, 0xDEADBEEF, U32]
RANDOM_SEEDS = [0, 1, 2, 3, 41, 42, -1, 0.5, -0.0, 1e300, 2**53, 123456789, "", "a", "b",
                "lower-third", "héllo", "\U0001f600"]


def random_table():
    rows = []
    for item in RANDOM_ITEM_SEEDS:
        for seed in RANDOM_SEEDS:
            # -0.0 is written as 0 by JSON; the "negZero" flag tells the test to pass -0.
            neg_zero = isinstance(seed, float) and seed == 0 and math.copysign(1.0, seed) < 0
            row = {"item": item, "seed": seed, "value": random_value(item, seed)}
            if neg_zero:
                row["seed"] = 0
                row["negZero"] = True
            rows.append(row)
    return rows


# ----- output --------------------------------------------------------------------------------------


def tables():
    return {
        "about": "Generated by gen_math_fixtures.py (WP-3B.02); do not edit. Regenerate with "
                 "`python packages/compose-runtime/fixtures/gen_math_fixtures.py`.",
        "easing": {name: [[t, f(t)] for t in TS] for name, f in EASINGS.items()},
        "cubicBezier": [{"points": list(p), "values": [[t, bezier(*p)(t)] for t in TS]} for p in BEZIERS],
        "interpolate": [dict(case, samples=interpolate_samples(case)) for case in INTERPOLATE_CASES],
        "spring": [dict(case, values=spring_table(case)) for case in SPRING_CASES],
        "random": random_table(),
    }


def render() -> str:
    return json.dumps(tables(), indent=1, ensure_ascii=True) + "\n"


def main() -> int:
    text = render()
    if "--check" in sys.argv[1:]:
        if OUT.read_text(encoding="utf-8") != text:
            print(f"{OUT.name} is stale: run python {Path(__file__).name}", file=sys.stderr)
            return 1
        print(f"{OUT.name} is up to date")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
