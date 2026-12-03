// SPDX-License-Identifier: MIT OR Apache-2.0
/** `defineComposition` (WP-3B.02): what a composition module exports by default. */
import type { RenderContext } from "./context.ts";
import type { SceneChild } from "./nodes.ts";
import { isObjectSchema, type ObjectSchema, p } from "./props.ts";

/** What `defineComposition` takes. */
export interface CompositionDefinition<P> {
  /** Contribution id: two or more lower-case dot-separated parts ("acme.lower-third"). */
  readonly id: string;
  /** The props schema, a `p.object({...})`; none means no props. */
  readonly props?: ObjectSchema<P>;
  /** Length of a new instance, in seconds. */
  readonly duration: number;
  /** Draws one frame: a pure function of `ctx`. */
  readonly render: (ctx: RenderContext<P>) => SceneChild;
}

/** A checked, frozen composition definition. */
export interface Composition<P> {
  readonly id: string;
  readonly props: ObjectSchema<P>;
  readonly duration: number;
  readonly render: (ctx: RenderContext<P>) => SceneChild;
}

/** The contribution id grammar of plugin manifests (docs/reference/plugin-manifest.md). */
const ID = /^[a-z0-9][a-z0-9_-]*(\.[a-z0-9][a-z0-9_-]*)+$/;

/** Declares a composition; its module exports the result as default. */
export function defineComposition<P = Record<string, never>>(
  def: CompositionDefinition<P>,
): Composition<P> {
  const { id, duration, render } = def;
  if (typeof id !== "string" || id.length > 128 || !ID.test(id)) {
    throw new RangeError(
      `defineComposition(): id ${JSON.stringify(id)} must be two or more lower-case dot-separated parts, like "acme.lower-third"`,
    );
  }
  if (typeof duration !== "number" || !(duration > 0) || !Number.isFinite(duration)) {
    throw new RangeError("defineComposition(): duration must be a positive number of seconds");
  }
  if (typeof render !== "function") {
    throw new TypeError("defineComposition(): render must be a function");
  }
  const props = def.props ?? (p.object({}) as unknown as ObjectSchema<P>);
  if (!isObjectSchema(props)) {
    throw new TypeError("defineComposition(): props must be a p.object({...})");
  }
  return Object.freeze({ id, props, duration, render });
}
