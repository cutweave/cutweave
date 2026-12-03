// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * The render context (`ctx`) a composition's `render` receives, and the local contexts of
 * `ctx.seq` and `ctx.series` (WP-3B.02). Docs: docs/reference/compose.md "The render context".
 */
import type { SceneChild } from "./nodes.ts";
import type { RandomFunction } from "./random.ts";

/** A canvas size in scene pixels. */
export interface Size {
  readonly w: number;
  readonly h: number;
}

/** One step of `ctx.series`. */
export interface SeriesStep<P> {
  /** How long the step lasts, in seconds. */
  readonly duration: number;
  /** Renders the step with a context local to it. */
  readonly render: (ctx: RenderContext<P>) => SceneChild;
}

/** What `render(ctx)` receives. Everything is data or a pure function: nothing keeps state. */
export interface RenderContext<P> {
  /** The frame, counted from 0 at the start of the instance (or of the sequence). */
  readonly frame: number;
  /** Seconds since the start: frame / fps. */
  readonly time: number;
  /** Frames per second of the sequence the composition is in. */
  readonly fps: number;
  /** Length of the instance (or of the sequence) in seconds. */
  readonly duration: number;
  /** 0 on the first frame, 1 on the last, linear in between. */
  readonly progress: number;
  /** The canvas, in scene pixels. */
  readonly size: Size;
  /** The props, with defaults filled in. */
  readonly props: P;
  /** A random number in [0, 1) for `seed`, the same on every frame and every machine. */
  readonly random: RandomFunction;
  /**
   * Renders `render` with a local clock from `from` for `duration` seconds, or returns null
   * outside that time. The local clock starts on the first frame at or after `from`.
   */
  readonly seq: (
    from: number,
    duration: number,
    render: (ctx: RenderContext<P>) => SceneChild,
  ) => SceneChild;
  /** Plays `steps` one after another from time 0, each like `seq`; null after the last. */
  readonly series: (steps: readonly SeriesStep<P>[]) => SceneChild;
}

/** What every context of one frame shares. */
export interface Shared<P> {
  readonly fps: number;
  readonly size: Size;
  readonly props: P;
  readonly random: RandomFunction;
}

/** The context of `frame` in a span of `frames` frames. */
export function createContext<P>(
  shared: Shared<P>,
  frame: number,
  frames: number,
): RenderContext<P> {
  const { fps } = shared;
  // The first frame at or after `seconds`; 1e-6 of a frame absorbs floating-point error
  // (1/3 s at 30 fps is 10.000000000000002 frames).
  const frameAt = (seconds: number) => Math.ceil(seconds * fps - 1e-6);
  const within = (start: number, end: number, render: (ctx: RenderContext<P>) => SceneChild) =>
    frame >= start && frame < end
      ? render(createContext(shared, frame - start, end - start))
      : null;
  return {
    frame,
    time: frame / fps,
    fps,
    duration: frames / fps,
    progress: frames > 1 ? Math.min(1, Math.max(0, frame / (frames - 1))) : 1,
    size: shared.size,
    props: shared.props,
    random: shared.random,
    seq: (from, duration, render) => within(frameAt(from), frameAt(from + duration), render),
    series: (steps) => {
      let at = 0;
      for (const step of steps) {
        const start = frameAt(at);
        at += step.duration;
        const end = frameAt(at);
        if (frame >= start && frame < end) return within(start, end, step.render);
      }
      return null;
    },
  };
}
