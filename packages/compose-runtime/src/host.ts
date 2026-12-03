// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * `@cutweave/compose/host`: how the engine's composition runtime (WP-3B.03) drives a composition.
 * Authors never import it. Docs: docs/reference/compose.md "Host entry".
 */
import type { Composition } from "./composition.ts";
import { createContext, type Size } from "./context.ts";
import { flatten, type SceneGraph, type SceneNode } from "./nodes.ts";
import { applyDefaults, type JsonSchema } from "./props.ts";
import { seededRandom } from "./random.ts";

/** The `version` of every scene graph this package produces (`schema/scene-graph.json`). */
export const SCENE_GRAPH_VERSION = 1;

/** What the host knows about the frame to render. */
export interface FrameInput {
  /** The frame, counted from 0 at the start of the instance. */
  readonly frame: number;
  /** Frames per second of the sequence. */
  readonly fps: number;
  /** Length of the instance in frames, at least 1. */
  readonly frames: number;
  /** The canvas in scene pixels; the same for preview and export. */
  readonly size: Size;
  /** The props at this frame (keyframes resolved), valid against the props schema. */
  readonly props?: unknown;
  /** The item's seed, an unsigned 32-bit integer derived from its id (default 0). */
  readonly seed?: number;
}

/** What the host stores about a composition when it loads it. */
export interface CompositionDescription {
  readonly id: string;
  /** Default length of a new instance, in seconds. */
  readonly duration: number;
  /** The props as a JSON Schema 2020-12 document, with `x-cutweave-ui` hints. */
  readonly props: JsonSchema;
}

function check(def: unknown): asserts def is Composition<unknown> {
  const d = def as Partial<Composition<unknown>> | null;
  if (
    typeof d !== "object" ||
    d === null ||
    typeof d.id !== "string" ||
    typeof d.render !== "function"
  ) {
    throw new TypeError("not a composition: export default defineComposition({ ... })");
  }
}

function fail(message: string): never {
  throw new RangeError(`renderFrame(): ${message}`);
}

/** The id, default duration and props schema of `def`. */
export function describe<P>(def: Composition<P>): CompositionDescription {
  check(def);
  return {
    id: def.id,
    duration: def.duration,
    props: { $schema: "https://json-schema.org/draft/2020-12/schema", ...def.props.toJSON() },
  };
}

/** Renders one frame of `def`: the scene graph the renderer draws. */
export function renderFrame<P>(def: Composition<P>, input: FrameInput): SceneGraph {
  check(def);
  const { frame, fps, frames, size, seed = 0 } = input;
  if (!Number.isFinite(frame)) fail("frame must be a finite number");
  if (!(fps > 0) || !Number.isFinite(fps)) fail("fps must be positive");
  if (!Number.isInteger(frames) || frames < 1) fail("frames must be a whole number, at least 1");
  if (!(size.w > 0 && size.h > 0) || !Number.isFinite(size.w + size.h))
    fail("size must be positive");
  if (!Number.isInteger(seed) || seed < 0 || seed > 0xffffffff)
    fail("seed must be an unsigned 32-bit integer");
  const props = applyDefaults(def.props, input.props ?? {}) as P;
  const ctx = createContext({ fps, size, props, random: seededRandom(seed) }, frame, frames);
  const nodes: SceneNode[] = flatten(def.render(ctx), [], "render()");
  return { version: SCENE_GRAPH_VERSION, nodes };
}
