// SPDX-License-Identifier: MIT OR Apache-2.0
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { defineComposition } from "./composition.ts";
import type { RenderContext } from "./context.ts";
import { type FrameInput, renderFrame } from "./host.ts";
import { Rect } from "./nodes.ts";
import { p } from "./props.ts";

interface RandomRow {
  item: number;
  seed: number | string;
  negZero?: true;
  value: number;
}

const randomTable = (
  JSON.parse(readFileSync(new URL("../fixtures/math.json", import.meta.url), "utf8")) as {
    random: RandomRow[];
  }
).random;

const props = p.object({ label: p.string().default("hi"), count: p.number() });
type Props = { label: string; count: number };

/** Renders one frame and returns the context `render` saw. */
function contextAt(input: Partial<FrameInput> = {}): RenderContext<Props> {
  let seen: RenderContext<Props> | undefined;
  const def = defineComposition({
    id: "test.context",
    props,
    duration: 4,
    render: (ctx) => {
      seen = ctx;
      return null;
    },
  });
  renderFrame(def, {
    frame: 0,
    fps: 30,
    frames: 120,
    size: { w: 1920, h: 1080 },
    props: { count: 3 },
    ...input,
  });
  if (seen === undefined) throw new Error("render was not called");
  return seen;
}

describe("the render context", () => {
  it("passes the frame, the frame rate, the canvas size and the props with defaults applied", () => {
    const ctx = contextAt({ frame: 7, fps: 25, frames: 50, size: { w: 1080, h: 1920 } });
    expect(ctx.frame).toBe(7);
    expect(ctx.fps).toBe(25);
    expect(ctx.size).toEqual({ w: 1080, h: 1920 });
    expect(ctx.props).toEqual({ label: "hi", count: 3 });
  });

  it("derives time and duration in seconds from frames", () => {
    const ctx = contextAt({ frame: 45, fps: 30, frames: 120 });
    expect(ctx.time).toBe(1.5);
    expect(ctx.duration).toBe(4);
  });

  it("runs progress from exactly 0 on the first frame to exactly 1 on the last", () => {
    expect(contextAt({ frame: 0, frames: 120 }).progress).toBe(0);
    expect(contextAt({ frame: 119, frames: 120 }).progress).toBe(1);
    expect(contextAt({ frame: 60, frames: 120 }).progress).toBe(60 / 119);
  });

  it("clamps progress outside the instance and gives a one-frame instance progress 1", () => {
    expect(contextAt({ frame: -3, frames: 120 }).progress).toBe(0);
    expect(contextAt({ frame: 500, frames: 120 }).progress).toBe(1);
    expect(contextAt({ frame: 0, frames: 1 }).progress).toBe(1);
  });

  it("rejects a frame input the host should never send", () => {
    expect(() => contextAt({ fps: 0 })).toThrow(RangeError);
    expect(() => contextAt({ frames: 0 })).toThrow(RangeError);
    expect(() => contextAt({ frames: 2.5 })).toThrow(RangeError);
    expect(() => contextAt({ frame: Number.NaN })).toThrow(RangeError);
    expect(() => contextAt({ size: { w: 0, h: 1080 } })).toThrow(RangeError);
    expect(() => contextAt({ seed: -1 })).toThrow(RangeError);
    expect(() => contextAt({ seed: 2 ** 32 })).toThrow(RangeError);
  });
});

describe("ctx.random", () => {
  it("matches the reference table exactly (FNV-1a key, first mulberry32 output)", () => {
    for (const row of randomTable) {
      const seed = row.negZero === true ? -0 : row.seed;
      const ctx = contextAt({ seed: row.item });
      expect(ctx.random(seed), `item ${row.item}, seed ${String(seed)}`).toBe(row.value);
    }
  });

  it("returns values in [0, 1)", () => {
    const ctx = contextAt({ seed: 7 });
    for (let i = 0; i < 2000; i++) {
      const v = ctx.random(i);
      expect(v).toBeGreaterThanOrEqual(0);
      expect(v).toBeLessThan(1);
    }
  });

  it("depends on the seed and the item, never on the frame or on earlier calls", () => {
    const a = contextAt({ frame: 0, seed: 11 });
    const b = contextAt({ frame: 90, seed: 11 });
    const first = a.random("x");
    a.random(1);
    a.random(2);
    expect(a.random("x")).toBe(first);
    expect(b.random("x")).toBe(first);
    expect(contextAt({ seed: 12 }).random("x")).not.toBe(first);
  });

  it("works when destructured from the context", () => {
    const { random } = contextAt({ seed: 3 });
    expect(random(1)).toBe(contextAt({ seed: 3 }).random(1));
  });

  it("rejects seeds that are not finite numbers or strings", () => {
    const ctx = contextAt();
    expect(() => ctx.random(Number.NaN)).toThrow(RangeError);
    expect(() => ctx.random(Number.POSITIVE_INFINITY)).toThrow(RangeError);
    expect(() => ctx.random({} as unknown as number)).toThrow(TypeError);
  });
});

describe("ctx.seq and ctx.series", () => {
  /** Which local context `seq(from, duration)` gives at a global frame (null when inactive). */
  function seqAt(frame: number, from: number, duration: number, fps = 30) {
    let local: RenderContext<Props> | null = null;
    contextAt({ frame, fps, frames: 300 }).seq(from, duration, (c) => {
      local = c;
      return null;
    });
    return local as RenderContext<Props> | null;
  }

  it("is active from the first frame at or after `from` for `duration` seconds", () => {
    expect(seqAt(14, 0.5, 1)).toBeNull();
    expect(seqAt(15, 0.5, 1)?.frame).toBe(0);
    expect(seqAt(44, 0.5, 1)?.frame).toBe(29);
    expect(seqAt(45, 0.5, 1)).toBeNull();
  });

  it("gives the local clock its own time, duration and progress", () => {
    const local = seqAt(30, 0.5, 1);
    expect(local?.time).toBe(0.5);
    expect(local?.duration).toBe(1);
    expect(local?.progress).toBe(15 / 29);
    expect(seqAt(44, 0.5, 1)?.progress).toBe(1);
  });

  it("keeps the props, size, frame rate and random of the outer context", () => {
    const outer = contextAt({ frame: 20, seed: 5 });
    let local: RenderContext<Props> | undefined;
    outer.seq(0, 1, (c) => {
      local = c;
      return null;
    });
    expect(local?.props).toBe(outer.props);
    expect(local?.size).toBe(outer.size);
    expect(local?.fps).toBe(30);
    expect(local?.random("k")).toBe(outer.random("k"));
  });

  it("snaps `from` to whole frames with a tolerance for floating-point error", () => {
    // 1/3 s at 30 fps is 10.000000000000002 frames: it starts on frame 10, not 11.
    expect(seqAt(10, 1 / 3, 1)?.frame).toBe(0);
    expect(seqAt(9, 1 / 3, 1)).toBeNull();
    // 0.01 s at 30 fps is 0.3 frames: it starts on the next whole frame.
    expect(seqAt(0, 0.01, 1)).toBeNull();
    expect(seqAt(1, 0.01, 1)?.frame).toBe(0);
  });

  it("nests: a sequence inside a sequence counts from the outer sequence's start", () => {
    const found: number[] = [];
    for (let frame = 0; frame < 120; frame++) {
      contextAt({ frame, frames: 300 }).seq(1, 2, (c) =>
        c.seq(0.5, 1, (inner) => {
          if (inner.frame === 0) found.push(frame);
          return null;
        }),
      );
    }
    expect(found).toEqual([45]);
  });

  it("is never active with a duration of zero or less", () => {
    expect(seqAt(0, 0, 0)).toBeNull();
    expect(seqAt(0, 0, -1)).toBeNull();
  });

  it("returns what the callback returns", () => {
    const node = Rect({ w: 1, h: 1 });
    expect(contextAt({ frame: 3 }).seq(0, 1, () => node)).toBe(node);
    expect(contextAt({ frame: 40 }).seq(0, 1, () => node)).toBeNull();
  });

  it("series plays steps one after another, each with its own local clock", () => {
    const at = (frame: number) =>
      contextAt({ frame, frames: 300 }).series([
        { duration: 1, render: (c) => `a${c.frame}` },
        { duration: 0.5, render: (c) => `b${c.frame}` },
      ]);
    expect(at(0)).toBe("a0");
    expect(at(29)).toBe("a29");
    expect(at(30)).toBe("b0");
    expect(at(44)).toBe("b14");
    expect(at(45)).toBeNull();
  });

  it("works when destructured from the context", () => {
    const { seq, series } = contextAt({ frame: 2 });
    expect(seq(0, 1, (c) => String(c.frame))).toBe("2");
    expect(series([{ duration: 1, render: (c) => String(c.frame) }])).toBe("2");
  });
});
