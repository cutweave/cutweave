// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * `p`, the props schema builder (WP-3B.02). Each builder emits a JSON Schema 2020-12 fragment
 * with `x-cutweave-ui` hints; the engine turns a composition's schema into its inspector, its MCP
 * parameters and its keyframeable props (arch §12). Builders are immutable: every modifier returns
 * a new schema.
 */

/** A JSON Schema object. */
export type JsonSchema = { readonly [key: string]: unknown };

/** Kinds of asset a `p.asset()` prop accepts. */
export type AssetKind = "image" | "video" | "audio";
const ASSET_KINDS: readonly AssetKind[] = ["image", "video", "audio"];

declare const VALUE: unique symbol;

/** A props schema whose values have type `T`. */
export interface PropSchema<T> {
  /** Type marker for the type checker; never set. */
  readonly [VALUE]?: T;
  /** True once `.optional()` was called. */
  readonly isOptional: boolean;
  /** The value used when the prop is not given. */
  default(value: T): this;
  /** The prop may be left out: it has no value and no default. */
  optional(): this & { readonly isOptional: true };
  /** The name the inspector shows (JSON Schema `title`). */
  label(text: string): this;
  /** A sentence for the inspector's tooltip and for agents (JSON Schema `description`). */
  describe(text: string): this;
  /** The JSON Schema 2020-12 fragment, with `x-cutweave-ui` hints. */
  toJSON(): JsonSchema;
}

/** A number or an angle: with bounds and an inspector step. */
export interface NumberSchema extends PropSchema<number> {
  /** The smallest allowed value (JSON Schema `minimum`). */
  min(value: number): this;
  /** The largest allowed value (JSON Schema `maximum`). */
  max(value: number): this;
  /** The inspector's increment. */
  step(value: number): this;
}

/** An object of named props: what `defineComposition` takes as `props`. */
export interface ObjectSchema<T> extends PropSchema<T> {
  readonly shape: Readonly<Record<string, PropSchema<unknown>>>;
}

/** The value type of a props schema: `InferProps<typeof schema>`. */
export type InferProps<S> = S extends PropSchema<infer T> ? T : never;

type Shape = Readonly<Record<string, PropSchema<unknown>>>;
type OptionalKeys<S> = {
  [K in keyof S]: S[K] extends { readonly isOptional: true } ? K : never;
}[keyof S];
type ShapeValue<S> = {
  [K in Exclude<keyof S, OptionalKeys<S>>]: InferProps<S[K]>;
} & { [K in OptionalKeys<S>]?: InferProps<S[K]> };
type Simplify<T> = { [K in keyof T]: T[K] };

type Kind =
  | "string"
  | "number"
  | "bool"
  | "enum"
  | "color"
  | "font"
  | "asset"
  | "angle"
  | "object"
  | "array";

interface Spec {
  readonly kind: Kind;
  /** JSON Schema keywords before the annotations (`type`, `enum`, `pattern`, bounds). */
  readonly base: JsonSchema;
  /** The `x-cutweave-ui` hints. */
  readonly ui: JsonSchema;
  /** `title` and `description`. */
  readonly meta: JsonSchema;
  readonly dflt?: unknown;
  readonly isOptional: boolean;
  readonly shape?: Shape;
  readonly item?: Prop;
}

const COLOR = /^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;

function fits(s: Spec, v: unknown): boolean {
  switch (s.kind) {
    case "number":
    case "angle":
      return typeof v === "number" && Number.isFinite(v);
    case "bool":
      return typeof v === "boolean";
    case "enum":
      return (s.base.enum as readonly unknown[]).includes(v);
    case "color":
      return typeof v === "string" && COLOR.test(v);
    case "font":
    case "asset":
      return typeof v === "string" && v.length > 0;
    case "array":
      return Array.isArray(v);
    case "object":
      return typeof v === "object" && v !== null && !Array.isArray(v);
    default:
      return typeof v === "string";
  }
}

function freeze<T>(v: T): T {
  if (typeof v === "object" && v !== null && !Object.isFrozen(v)) {
    for (const x of Object.values(v)) freeze(x);
    Object.freeze(v);
  }
  return v;
}

function finite(v: number, what: string): number {
  if (!Number.isFinite(v)) throw new RangeError(`p: ${what} must be a finite number`);
  return v;
}

class Prop {
  constructor(readonly spec: Spec) {}

  get isOptional(): boolean {
    return this.spec.isOptional;
  }

  get shape(): Shape | undefined {
    return this.spec.shape;
  }

  private with(patch: Partial<Spec>): this {
    return new Prop({ ...this.spec, ...patch }) as this;
  }

  default(value: unknown): this {
    if (!fits(this.spec, value)) {
      throw new TypeError(
        this.spec.kind === "color"
          ? `p.color(): default ${JSON.stringify(value)} is not a colour like "#rrggbb" or "#rrggbbaa"`
          : `p.${this.spec.kind}(): default ${JSON.stringify(value)} does not fit`,
      );
    }
    return this.with({ dflt: freeze(value) });
  }

  optional(): this {
    return this.with({ isOptional: true });
  }

  label(text: string): this {
    return this.with({ meta: { ...this.spec.meta, title: text } });
  }

  describe(text: string): this {
    return this.with({ meta: { ...this.spec.meta, description: text } });
  }

  min(value: number): this {
    return this.with({ base: { ...this.spec.base, minimum: finite(value, "min") } });
  }

  max(value: number): this {
    return this.with({ base: { ...this.spec.base, maximum: finite(value, "max") } });
  }

  step(value: number): this {
    return this.with({ ui: { ...this.spec.ui, step: finite(value, "step") } });
  }

  toJSON(): JsonSchema {
    const { base, ui, meta, dflt, shape, item } = this.spec;
    const out: Record<string, unknown> = { ...base };
    if (item !== undefined) out.items = item.toJSON();
    if (shape !== undefined) {
      const properties: Record<string, unknown> = {};
      const required: string[] = [];
      for (const key in shape) {
        const prop = shape[key] as unknown as Prop;
        properties[key] = prop.toJSON();
        if (!prop.spec.isOptional && prop.spec.dflt === undefined) required.push(key);
      }
      out.properties = properties;
      if (required.length > 0) out.required = required;
      out.additionalProperties = false;
    }
    Object.assign(out, meta);
    if (dflt !== undefined) out.default = dflt;
    out["x-cutweave-ui"] = ui;
    return out;
  }
}

/** A new builder; typed by the caller (the class implements every public schema interface). */
const make = (kind: Kind, base: JsonSchema, ui: JsonSchema, more: Partial<Spec> = {}): never =>
  new Prop({ kind, base, ui, meta: {}, isOptional: false, ...more }) as never;

/** The props schema builder. */
export const p = {
  /** A line of text. */
  string: (): PropSchema<string> => make("string", { type: "string" }, { widget: "text" }),
  /** A number (animatable). */
  number: (): NumberSchema =>
    make("number", { type: "number" }, { widget: "number", animatable: true }),
  /** On or off. */
  bool: (): PropSchema<boolean> => make("bool", { type: "boolean" }, { widget: "toggle" }),
  /** One of a fixed list of strings. */
  enum: <const V extends readonly string[]>(values: V): PropSchema<V[number]> => {
    if (values.length === 0 || new Set(values).size !== values.length) {
      throw new RangeError("p.enum(): give one or more different values");
    }
    return make("enum", { type: "string", enum: [...values] }, { widget: "select" });
  },
  /** An sRGB colour, "#rrggbb" or "#rrggbbaa" (animatable). */
  color: (): PropSchema<string> =>
    make("color", { type: "string", pattern: COLOR.source }, { widget: "color", animatable: true }),
  /** A font: family, then optionally a weight and "italic" ("Inter 700"). */
  font: (): PropSchema<string> =>
    make("font", { type: "string", minLength: 1 }, { widget: "font" }),
  /** An asset id from the project or a pack, optionally of one kind. */
  asset: (kind?: AssetKind): PropSchema<string> => {
    if (kind !== undefined && !ASSET_KINDS.includes(kind)) {
      throw new RangeError(`p.asset(): the kind is one of ${ASSET_KINDS.join(", ")}`);
    }
    const ui = kind === undefined ? { widget: "asset" } : { widget: "asset", asset: kind };
    return make("asset", { type: "string", minLength: 1 }, ui);
  },
  /** An angle in degrees, clockwise (animatable). */
  angle: (): NumberSchema =>
    make("angle", { type: "number" }, { widget: "angle", animatable: true }),
  /** Named props: required unless optional or with a default. */
  object: <const S extends Shape>(shape: S): ObjectSchema<Simplify<ShapeValue<S>>> =>
    make("object", { type: "object" }, { widget: "group", order: Object.keys(shape) }, { shape }),
  /** A list of values of one schema. */
  array: <T>(item: PropSchema<T>): PropSchema<T[]> =>
    make("array", { type: "array" }, { widget: "list" }, { item: item as unknown as Prop }),
};

/**
 * `value` with every missing prop that has a default filled in, also inside objects and array
 * items. A default is used as given (frozen). Values are not checked: the host validates props
 * against the JSON Schema before it renders. Never changes `value`.
 */
export function applyDefaults(schema: PropSchema<unknown>, value: unknown): unknown {
  const { kind, dflt, isOptional, shape, item } = (schema as unknown as Prop).spec;
  if (value === undefined) {
    if (dflt !== undefined) return dflt;
    if (isOptional || kind !== "object") return undefined;
    value = {};
  }
  if (shape !== undefined && typeof value === "object" && value !== null && !Array.isArray(value)) {
    const out: Record<string, unknown> = { ...value };
    for (const key in shape) {
      const v = applyDefaults(shape[key] as PropSchema<unknown>, out[key]);
      if (v !== undefined) out[key] = v;
    }
    return out;
  }
  if (item !== undefined && Array.isArray(value)) {
    return value.map((v) => applyDefaults(item as unknown as PropSchema<unknown>, v));
  }
  return value;
}

/** Whether `schema` is a `p.object()`. */
export function isObjectSchema(schema: unknown): schema is ObjectSchema<unknown> {
  return schema instanceof Prop && schema.spec.kind === "object";
}
