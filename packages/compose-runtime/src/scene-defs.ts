// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * The scene graph's definitions: the one source of `schema/scene-graph.json` (the contract with
 * the renderer, WP-3B.04) and of the node components' TypeScript types. The components import
 * only types from here, so none of this is in the runtime bundle; `scene-schema.ts` turns it
 * into the JSON Schema.
 */

/** A JSON value. */
export type Json =
  | null
  | boolean
  | number
  | string
  | readonly Json[]
  | { readonly [key: string]: Json };
/** A JSON object. */
export type JsonObject = { readonly [key: string]: Json };

declare const VALUE: unique symbol;
declare const NODES: unique symbol;

/** A schema fragment and, for the type checker only, the TypeScript type of its values. */
export interface Type<V> {
  readonly schema: JsonObject;
  readonly [VALUE]?: V;
}

/** The type of a field holding scene nodes: written as JSX, emitted as an array of nodes. */
export interface Nodes {
  readonly [NODES]: true;
}

/** A property of a node or of a shared object, required or with an optional default. */
export interface Field<V, R extends boolean> {
  readonly type: Type<V>;
  readonly required: R;
  readonly default?: Json;
}

/** The TypeScript type of the values of `T`. */
export type ValueOf<T> = T extends Type<infer V> ? V : never;

type Fields = Readonly<Record<string, Field<unknown, boolean>>>;
type RequiredKeys<F> = {
  [K in keyof F]: F[K] extends { readonly required: true } ? K : never;
}[keyof F];
type OptionalKeys<F> = Exclude<keyof F, RequiredKeys<F>>;
type FieldValue<F> = F extends { readonly type: infer T } ? ValueOf<T> : never;
type Simplify<T> = { [K in keyof T]: T[K] } & {};

/** The object type `fields` describe, with each field's type mapped through `M`. */
export type FromFields<F, M extends Mapper = Identity> = Simplify<
  { readonly [K in RequiredKeys<F>]: Apply<M, FieldValue<F[K]>> } & {
    readonly [K in OptionalKeys<F>]?: Apply<M, FieldValue<F[K]>>;
  }
>;

/** A type-level function, applied with `Apply` (the node components map `Nodes` with it). */
export interface Mapper {
  readonly in: unknown;
  readonly out: unknown;
}
interface Identity extends Mapper {
  readonly out: this["in"];
}
export type Apply<M extends Mapper, V> = (M & { readonly in: V })["out"];

// ----- builders ------------------------------------------------------------------------------------

const type = <V>(schema: JsonObject): Type<V> => ({ schema });
const number = (description: string) => type<number>({ type: "number", description });
const string = (description: string, extra: JsonObject = {}) =>
  type<string>({ type: "string", ...extra, description });
const boolean = (description: string) => type<boolean>({ type: "boolean", description });
const literal = <const V extends string | number>(value: V, description: string) =>
  type<V>({ const: value, description });
const oneOf = <const V extends readonly string[]>(values: V, description: string) =>
  type<V[number]>({ type: "string", enum: values, description });
const ref = <V>(name: string, _def: Type<V>, description: string) =>
  type<V>({ $ref: `#/$defs/${name}`, description });
const req = <V>(t: Type<V>): Field<V, true> => ({ type: t, required: true });
const opt = <V>(t: Type<V>, dflt?: Json): Field<V, false> =>
  dflt === undefined ? { type: t, required: false } : { type: t, required: false, default: dflt };

function object<const F extends Fields>(description: string, fields: F): Type<FromFields<F>> {
  return type({
    type: "object",
    description,
    properties: Object.fromEntries(Object.entries(fields).map(([k, f]) => [k, withDefault(f)])),
    required: Object.keys(fields).filter((k) => fields[k]?.required),
    additionalProperties: false,
  });
}

/** A field's schema with its default, if any. */
export function withDefault(f: Field<unknown, boolean>): JsonObject {
  return f.default === undefined ? f.type.schema : { ...f.type.schema, default: f.default };
}

// ----- shared definitions (`$defs`) ----------------------------------------------------------------

const COLOR = "^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$";
const PLUGIN_REF = "^[a-z0-9][a-z0-9_-]*(\\.[a-z0-9][a-z0-9_-]*)+(@[1-9][0-9]*)?$";

const Color = string("An sRGB colour, #rrggbb or #rrggbbaa (alpha last).", { pattern: COLOR });
const Vec2 = object("A point or a pair of factors.", {
  x: req(number("Horizontal component.")),
  y: req(number("Vertical component (down is positive).")),
});
const GradientStop = object("One stop of a gradient.", {
  at: req(number("Position along the gradient, 0 to 1.")),
  color: req(ref("Color", Color, "The colour there.")),
});
const stops = type<readonly ValueOf<typeof GradientStop>[]>({
  type: "array",
  items: { $ref: "#/$defs/GradientStop" },
  minItems: 2,
  maxItems: 16,
  description: "Two to sixteen stops, ascending by `at`.",
});
const LinearGradient = object("A straight gradient across the node's box (a path's: its bounds).", {
  kind: req(literal("linear", "A straight gradient.")),
  angle: req(number("Direction in degrees, clockwise from left to right (0).")),
  stops: req(stops),
});
const RadialGradient = object("A circular gradient in the node's box (a path's: its bounds).", {
  kind: req(literal("radial", "A circular gradient.")),
  center: req(ref("Vec2", Vec2, "Centre in box units: {x: 0.5, y: 0.5} is the middle.")),
  radius: req(number("Radius as a fraction of the box's larger side.")),
  stops: req(stops),
});
const Paint = type<
  ValueOf<typeof Color> | "none" | ValueOf<typeof LinearGradient> | ValueOf<typeof RadialGradient>
>({
  description: 'How an area is painted: a colour, "none", or a gradient.',
  oneOf: [
    { $ref: "#/$defs/Color" },
    { const: "none" },
    { $ref: "#/$defs/LinearGradient" },
    { $ref: "#/$defs/RadialGradient" },
  ],
});
const Scale = type<number | ValueOf<typeof Vec2>>({
  description: "A size multiplier: one number for both axes, or {x, y}.",
  oneOf: [{ type: "number" }, { $ref: "#/$defs/Vec2" }],
});
const BlendMode = oneOf(
  ["normal", "multiply", "screen", "overlay", "darken", "lighten", "add", "soft_light"],
  "How a node combines with what is below it: the engine's blend modes (arch §8).",
);
const ClipRect = object("A rectangle in the group's space that its children are clipped to.", {
  x: opt(number("Left edge in scene pixels."), 0),
  y: opt(number("Top edge in scene pixels."), 0),
  w: req(number("Width in scene pixels.")),
  h: req(number("Height in scene pixels.")),
  radius: opt(number("Corner radius in scene pixels."), 0),
});
const EffectParams = type<{ readonly [key: string]: Json }>({
  type: "object",
  description: "The effect's parameters, checked by the effect's own schema.",
});

/** The shared definitions, by `$defs` name. */
export const sharedDefs = {
  Color,
  Vec2,
  GradientStop,
  LinearGradient,
  RadialGradient,
  Paint,
  Scale,
  BlendMode,
  ClipRect,
};

export type Color = ValueOf<typeof Color>;
export type Vec2 = ValueOf<typeof Vec2>;
export type GradientStop = ValueOf<typeof GradientStop>;
export type LinearGradient = ValueOf<typeof LinearGradient>;
export type RadialGradient = ValueOf<typeof RadialGradient>;
export type Paint = ValueOf<typeof Paint>;
export type BlendMode = ValueOf<typeof BlendMode>;
export type ClipRect = ValueOf<typeof ClipRect>;

// ----- nodes ---------------------------------------------------------------------------------------

/** What a node holds: other nodes, text, or nothing. */
export type Children = "nodes" | "text" | "none";

export interface NodeDef {
  /** The component's name, also the node's `$defs` name. */
  readonly component: string;
  readonly description: string;
  readonly children: Children;
  readonly fields: Fields;
}

function node<const C extends Children, const F extends Fields>(
  component: string,
  description: string,
  children: C,
  fields: F,
) {
  return { component, description, children, fields };
}

const nodes = type<Nodes>({
  type: "array",
  items: { $ref: "#/$defs/Node" },
  description: "Scene nodes, drawn in order (later on top).",
});

/** Placement and look, on every node. */
const common = {
  x: opt(number("Horizontal position in the parent's space, in scene pixels; +x is right."), 0),
  y: opt(number("Vertical position in the parent's space, in scene pixels; +y is down."), 0),
  rotation: opt(
    number("Clockwise rotation in degrees around the anchor (a container: its local origin)."),
    0,
  ),
  scale: opt(
    ref("Scale", Scale, "Size multiplier around the anchor (a container: its origin)."),
    1,
  ),
  opacity: opt(
    number(
      "0 (transparent) to 1 (opaque); other values are clamped. A container fades its children as one layer.",
    ),
    1,
  ),
  blend: opt(ref("BlendMode", BlendMode, "How the node combines with what is below it."), "normal"),
};

/** On nodes with a box of their own (shapes, text, pictures). */
const anchor = {
  anchor: opt(
    ref(
      "Vec2",
      Vec2,
      "The point of the node's box that x and y place and that rotation and scale turn around, " +
        "in box units: {x: 0, y: 0} is the top-left corner, {x: 0.5, y: 0.5} the centre.",
    ),
    { x: 0, y: 0 },
  ),
};

const paint = {
  // White by default; these colours are scene data, not UI colours (hence `no-literals: allow`).
  fill: opt(ref("Paint", Paint, "How the inside is painted."), "#ffffff"), // no-literals: allow
  stroke: opt(ref("Paint", Paint, "How the outline is painted, centred on the edge."), "none"),
  strokeWidth: opt(number("Outline width in scene pixels."), 1),
};

const size = {
  w: req(number("Width in scene pixels.")),
  h: req(number("Height in scene pixels.")),
};

const picture = {
  asset: req(
    string(
      "Asset id, resolved by the host: a project media item or a pack asset. A composition cannot read files.",
      { minLength: 1 },
    ),
  ),
  w: opt(
    number(
      "Width in scene pixels. Without w and h the picture keeps its own pixel size; with one of them, its aspect ratio.",
    ),
  ),
  h: opt(number("Height in scene pixels.")),
  fit: opt(
    oneOf(
      ["contain", "cover", "fill"],
      "With both w and h: contain shows all of it, cover fills the box and crops, fill stretches.",
    ),
    "contain",
  ),
};

/** Every node kind, by its `type` tag. */
export const nodeDefs = {
  group: node(
    "Group",
    "A container: places, turns, scales, fades and blends its children as one, around its local origin.",
    "nodes",
    {
      ...common,
      clip: opt(ref("ClipRect", ClipRect, "Clips the children to this rectangle.")),
    },
  ),
  rect: node(
    "Rect",
    "A rectangle with optional rounded corners; its box is (0, 0) to (w, h).",
    "none",
    {
      ...common,
      ...anchor,
      ...size,
      radius: opt(number("Corner radius in scene pixels, at most half the shorter side."), 0),
      ...paint,
    },
  ),
  ellipse: node("Ellipse", "An ellipse filling its box, (0, 0) to (w, h).", "none", {
    ...common,
    ...anchor,
    ...size,
    ...paint,
  }),
  path: node(
    "Path",
    "A vector outline in the node's own space; it turns and scales around its local origin.",
    "none",
    {
      ...common,
      d: req(
        string("The outline in SVG path syntax (M, L, H, V, C, S, Q, T, A, Z and relative forms)."),
      ),
      ...paint,
      dash: opt(
        type<readonly number[]>({
          type: "array",
          items: { type: "number" },
          description:
            "Dash pattern: dash and gap lengths in scene pixels, repeated; empty is solid.",
        }),
        [],
      ),
      dashOffset: opt(number("How far into the dash pattern the line starts, in scene pixels."), 0),
      cap: opt(oneOf(["butt", "round", "square"], "The ends of open lines and dashes."), "butt"),
      join: opt(oneOf(["miter", "round", "bevel"], "The corners of the outline."), "miter"),
      fillRule: opt(
        oneOf(["nonzero", "evenodd"], "Which areas of a self-crossing outline are inside."),
        "nonzero",
      ),
    },
  ),
  text: node(
    "Text",
    "Text laid out by the engine. Its box is `width` wide (or as wide as its longest line) and one line height per line tall; its top is the top of the first line.",
    "text",
    {
      ...common,
      ...anchor,
      font: opt(
        string(
          'Family, then optionally a weight (1 to 1000, default 400) and "italic": "Inter", "Inter 700", "Noto Sans JP 700 italic".',
          { minLength: 1 },
        ),
        "Inter",
      ),
      size: opt(number("Font size in scene pixels."), 48),
      fill: opt(ref("Paint", Paint, "How the glyphs are painted."), "#ffffff"), // no-literals: allow
      align: opt(
        oneOf(["left", "center", "right", "justify"], "How lines align in the box."),
        "left",
      ),
      width: opt(
        number("Width of the box in scene pixels; lines wrap to it. Without it, lines never wrap."),
      ),
      lineHeight: opt(number("Line height as a multiple of the size."), 1.2),
      letterSpacing: opt(number("Extra space between letters, in em."), 0),
    },
  ),
  image: node("Image", "A still picture.", "none", { ...common, ...anchor, ...picture }),
  video: node("Video", "A video frame.", "none", {
    ...common,
    ...anchor,
    ...picture,
    time: req(
      number(
        "Source time in seconds to show (usually ctx.time); past the end, the last frame shows.",
      ),
    ),
  }),
  effect: node(
    "EffectRef",
    "Applies a plugin effect to its children, drawn as one layer. Until effects exist (Phase 4) the children show unchanged.",
    "nodes",
    {
      ...common,
      effect: req(
        string('The effect: a contribution reference such as "cutweave.fx.gaussian-blur@1".', {
          pattern: PLUGIN_REF,
        }),
      ),
      params: opt(EffectParams, {}),
    },
  ),
  mask: node(
    "Mask",
    "Shows its children only where the mask nodes are opaque (or bright).",
    "nodes",
    {
      ...common,
      mask: req(
        type<Nodes>({ ...nodes.schema, description: "The mask, drawn in the mask node's space." }),
      ),
      mode: opt(
        oneOf(["alpha", "luminance"], "What of the mask counts: its alpha or its brightness."),
        "alpha",
      ),
      invert: opt(boolean("Show the children where the mask is clear instead."), false),
    },
  ),
} satisfies Record<string, NodeDef>;

export type NodeDefs = typeof nodeDefs;
