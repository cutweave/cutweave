// SPDX-License-Identifier: MIT OR Apache-2.0
import { describe, expect, it } from "vitest";
import { applyDefaults, p } from "./props.ts";

const COLOR = "^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$";

describe("p: JSON Schema 2020-12 with x-cutweave-ui hints", () => {
  it("string, bool and enum", () => {
    expect(p.string().toJSON()).toEqual({ type: "string", "x-cutweave-ui": { widget: "text" } });
    expect(p.bool().default(true).toJSON()).toEqual({
      type: "boolean",
      default: true,
      "x-cutweave-ui": { widget: "toggle" },
    });
    expect(p.enum(["left", "center", "right"]).default("left").toJSON()).toEqual({
      type: "string",
      enum: ["left", "center", "right"],
      default: "left",
      "x-cutweave-ui": { widget: "select" },
    });
  });

  it("number and angle are animatable, with bounds and a step", () => {
    expect(
      p.number().min(0).max(1).step(0.1).default(0.5).label("Amount").describe("How much").toJSON(),
    ).toEqual({
      type: "number",
      minimum: 0,
      maximum: 1,
      title: "Amount",
      description: "How much",
      default: 0.5,
      "x-cutweave-ui": { widget: "number", animatable: true, step: 0.1 },
    });
    expect(p.angle().default(90).toJSON()).toEqual({
      type: "number",
      default: 90,
      "x-cutweave-ui": { widget: "angle", animatable: true },
    });
  });

  it("color is a #rrggbb or #rrggbbaa string and is animatable", () => {
    expect(p.color().default("#7c5cff").toJSON()).toEqual({
      type: "string",
      pattern: COLOR,
      default: "#7c5cff",
      "x-cutweave-ui": { widget: "color", animatable: true },
    });
  });

  it("font and asset are non-empty strings with their own pickers", () => {
    expect(p.font().default("Inter 700").toJSON()).toEqual({
      type: "string",
      minLength: 1,
      default: "Inter 700",
      "x-cutweave-ui": { widget: "font" },
    });
    expect(p.asset("image").toJSON()).toEqual({
      type: "string",
      minLength: 1,
      "x-cutweave-ui": { widget: "asset", asset: "image" },
    });
    expect(p.asset().toJSON()).toEqual({
      type: "string",
      minLength: 1,
      "x-cutweave-ui": { widget: "asset" },
    });
  });

  it("array of items", () => {
    expect(p.array(p.string()).default(["a", "b"]).toJSON()).toEqual({
      type: "array",
      items: { type: "string", "x-cutweave-ui": { widget: "text" } },
      default: ["a", "b"],
      "x-cutweave-ui": { widget: "list" },
    });
  });

  it("object: required unless optional or defaulted, closed, with the authored order", () => {
    const schema = p.object({
      name: p.string(),
      title: p.string(),
      accent: p.color().default("#7c5cff"),
      logo: p.asset("image").optional(),
    });
    expect(schema.toJSON()).toEqual({
      type: "object",
      properties: {
        name: { type: "string", "x-cutweave-ui": { widget: "text" } },
        title: { type: "string", "x-cutweave-ui": { widget: "text" } },
        accent: {
          type: "string",
          pattern: COLOR,
          default: "#7c5cff",
          "x-cutweave-ui": { widget: "color", animatable: true },
        },
        logo: {
          type: "string",
          minLength: 1,
          "x-cutweave-ui": { widget: "asset", asset: "image" },
        },
      },
      required: ["name", "title"],
      additionalProperties: false,
      "x-cutweave-ui": { widget: "group", order: ["name", "title", "accent", "logo"] },
    });
  });

  it("an object with nothing required has no required list", () => {
    expect(p.object({ a: p.number().default(1) }).toJSON()).toEqual({
      type: "object",
      properties: {
        a: { type: "number", default: 1, "x-cutweave-ui": { widget: "number", animatable: true } },
      },
      additionalProperties: false,
      "x-cutweave-ui": { widget: "group", order: ["a"] },
    });
  });

  it("builders are immutable: a modifier returns a new schema", () => {
    const base = p.number();
    const bounded = base.min(0);
    expect(base.toJSON()).toEqual({
      type: "number",
      "x-cutweave-ui": { widget: "number", animatable: true },
    });
    expect(bounded.toJSON()).toMatchObject({ minimum: 0 });
  });

  it("serialises through JSON.stringify", () => {
    expect(JSON.parse(JSON.stringify({ s: p.bool() }))).toEqual({
      s: { type: "boolean", "x-cutweave-ui": { widget: "toggle" } },
    });
  });

  it("rejects defaults that do not fit the schema", () => {
    expect(() => p.color().default("red")).toThrow(TypeError);
    expect(() => p.color().default("#12345")).toThrow(TypeError);
    expect(() => p.number().default(Number.NaN)).toThrow(TypeError);
    expect(() => p.enum(["a", "b"]).default("c" as "a")).toThrow(TypeError);
    expect(() => p.string().default(3 as unknown as string)).toThrow(TypeError);
    expect(() => p.bool().default("yes" as unknown as boolean)).toThrow(TypeError);
    expect(() => p.array(p.string()).default("a" as unknown as string[])).toThrow(TypeError);
  });

  it("rejects an empty or repeated enum and a bad asset kind", () => {
    expect(() => p.enum([])).toThrow(RangeError);
    expect(() => p.enum(["a", "a"])).toThrow(RangeError);
    expect(() => p.asset("sound" as "audio")).toThrow(RangeError);
  });
});

describe("applyDefaults", () => {
  const schema = p.object({
    name: p.string(),
    accent: p.color().default("#7c5cff"),
    logo: p.asset("image").optional(),
    box: p.object({ pad: p.number().default(8), round: p.bool().default(true) }),
    lines: p.array(p.object({ text: p.string(), size: p.number().default(40) })).default([]),
  });

  it("fills missing props from their defaults, also in nested objects and array items", () => {
    expect(applyDefaults(schema, { name: "Ada", lines: [{ text: "x" }] })).toEqual({
      name: "Ada",
      accent: "#7c5cff",
      box: { pad: 8, round: true },
      lines: [{ text: "x", size: 40 }],
    });
  });

  it("keeps given values and leaves optional props absent", () => {
    const out = applyDefaults(schema, {
      name: "Ada",
      accent: "#000000",
      box: { pad: 2 },
    }) as object;
    expect(out).toEqual({
      name: "Ada",
      accent: "#000000",
      box: { pad: 2, round: true },
      lines: [],
    });
    expect("logo" in out).toBe(false);
  });

  it("does not modify the input", () => {
    const input = { name: "Ada" };
    applyDefaults(schema, input);
    expect(input).toEqual({ name: "Ada" });
  });

  it("does not share mutable default objects between calls", () => {
    const s = p.object({ list: p.array(p.number()).default([1, 2]) });
    const a = applyDefaults(s, {}) as { list: number[] };
    expect(Object.isFrozen(a.list)).toBe(true);
  });
});
