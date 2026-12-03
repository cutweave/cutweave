// SPDX-License-Identifier: MIT OR Apache-2.0
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { defineComposition } from "./composition.ts";
import { renderFrame } from "./host.ts";
import { createElement, Fragment, jsx, jsxs } from "./jsx-runtime.ts";
import {
  EffectRef,
  Ellipse,
  Group,
  Image,
  Mask,
  Path,
  Rect,
  type SceneChild,
  type SceneNode,
  Text,
  Video,
} from "./nodes.ts";
import { nodeDefs } from "./scene-defs.ts";
import { SCENE_GRAPH_SCHEMA_PATH, sceneGraphSchemaText } from "./scene-schema.ts";
import { validate } from "./test-support/json-schema.ts";

const schemaUrl = new URL(`../../../${SCENE_GRAPH_SCHEMA_PATH}`, import.meta.url);
const committed = readFileSync(schemaUrl, "utf8");
const schema = JSON.parse(committed) as Record<string, never>;

describe("scene nodes", () => {
  it("are plain JSON objects tagged with their type", () => {
    expect(Rect({ w: 10, h: 20, fill: "#ff0000" })).toEqual({
      type: "rect",
      w: 10,
      h: 20,
      fill: "#ff0000",
    });
    expect(Ellipse({ w: 4, h: 4 })).toEqual({ type: "ellipse", w: 4, h: 4 });
    expect(Path({ d: "M0 0 L10 10", stroke: "#ffffff", strokeWidth: 2 })).toEqual({
      type: "path",
      d: "M0 0 L10 10",
      stroke: "#ffffff",
      strokeWidth: 2,
    });
    expect(Image({ asset: "media:logo" })).toEqual({ type: "image", asset: "media:logo" });
    expect(Video({ asset: "media:clip", time: 1.5, w: 640 })).toEqual({
      type: "video",
      asset: "media:clip",
      time: 1.5,
      w: 640,
    });
  });

  it("drop props that are undefined", () => {
    expect(Rect({ w: 1, h: 1, radius: undefined as unknown as number })).toEqual({
      type: "rect",
      w: 1,
      h: 1,
    });
  });

  it("flatten container children: arrays, fragments, null, undefined and booleans", () => {
    const a = Rect({ w: 1, h: 1 });
    const b = Ellipse({ w: 2, h: 2 });
    const children: SceneChild = [
      a,
      null,
      false,
      [b, undefined, [true]],
      Fragment({ children: [a] }),
    ];
    expect(Group({ children })).toEqual({ type: "group", children: [a, b, a] });
    expect(Group({ x: 3 })).toEqual({ type: "group", x: 3, children: [] });
  });

  it("put the text children of <Text> into its text", () => {
    expect(Text({ font: "Inter 700", size: 42, children: ["Hello ", 42, ["!"]] })).toEqual({
      type: "text",
      font: "Inter 700",
      size: 42,
      text: "Hello 42!",
    });
    expect(Text({})).toEqual({ type: "text", text: "" });
  });

  it("reject text outside <Text> and nodes inside it", () => {
    expect(() => Group({ children: ["loose"] as SceneChild })).toThrow(TypeError);
    expect(() => Group({ children: [3] as SceneChild })).toThrow(TypeError);
    expect(() => Text({ children: Rect({ w: 1, h: 1 }) as unknown as string })).toThrow(TypeError);
  });

  it("mask and effect hold children like a group", () => {
    const shape = Rect({ w: 100, h: 20 });
    const content = Text({ children: "Hi" });
    expect(Mask({ mask: shape, invert: true, children: content })).toEqual({
      type: "mask",
      mask: [shape],
      invert: true,
      children: [content],
    });
    expect(
      EffectRef({
        effect: "cutweave.fx.gaussian-blur@1",
        params: { radius: 8 },
        children: [content],
      }),
    ).toEqual({
      type: "effect",
      effect: "cutweave.fx.gaussian-blur@1",
      params: { radius: 8 },
      children: [content],
    });
  });

  it("cover every node kind of the scene-graph schema", () => {
    const components = [Group, Rect, Ellipse, Path, Text, Image, Video, EffectRef, Mask];
    const tags = components.map(
      (c) =>
        (
          c({
            w: 1,
            h: 1,
            d: "",
            asset: "a",
            time: 0,
            effect: "a.b",
            mask: null,
          } as never) as SceneNode
        ).type,
    );
    expect(tags.sort()).toEqual(Object.keys(nodeDefs).sort());
  });
});

describe("the JSX runtime", () => {
  it("calls components with their props and ignores keys", () => {
    expect(jsx(Rect, { w: 1, h: 2 }, "k")).toEqual({ type: "rect", w: 1, h: 2 });
    expect(jsxs(Group, { children: [jsx(Rect, { w: 1, h: 1 })] })).toEqual({
      type: "group",
      children: [{ type: "rect", w: 1, h: 1 }],
    });
  });

  it("runs user components immediately", () => {
    const Badge = (props: { n: number }) => jsx(Text, { size: 10, children: props.n });
    expect(jsx(Badge, { n: 3 })).toEqual({ type: "text", size: 10, text: "3" });
  });

  it("returns fragments as arrays", () => {
    const a = Rect({ w: 1, h: 1 });
    expect(jsx(Fragment, { children: [a, a] })).toEqual([a, a]);
  });

  it("supports the classic createElement fallback (a key after a spread)", () => {
    const a = Rect({ w: 1, h: 1 });
    expect(createElement(Group, { x: 1, key: "g" }, a, a)).toEqual({
      type: "group",
      x: 1,
      children: [a, a],
    });
    expect(createElement(Text, null, "Hi")).toEqual({ type: "text", text: "Hi" });
  });

  it("rejects lower-case element names: there is no DOM", () => {
    expect(() => jsx("rect" as never, { w: 1, h: 1 })).toThrow(TypeError);
  });
});

describe("schema/scene-graph.json", () => {
  it("is generated from the node definitions and up to date", () => {
    expect(
      committed,
      "schema/scene-graph.json is stale: run `pnpm --filter @cutweave/compose gen:schema`",
    ).toBe(sceneGraphSchemaText());
  });

  it("has its keys sorted at every level, like the schemas cargo xtask gen writes", () => {
    const unsorted: string[] = [];
    const walk = (v: unknown, path: string): void => {
      if (Array.isArray(v)) {
        for (const [i, x] of v.entries()) walk(x, `${path}/${i}`);
      } else if (typeof v === "object" && v !== null) {
        const keys = Object.keys(v);
        if (keys.join() !== [...keys].sort().join()) unsorted.push(path || "/");
        for (const k of keys) walk((v as Record<string, unknown>)[k], `${path}/${k}`);
      }
    };
    walk(schema, "");
    expect(unsorted).toEqual([]);
  });

  it("lists exactly the node kinds the package defines", () => {
    const defs = (schema as unknown as { $defs: Record<string, { oneOf?: { $ref: string }[] }> })
      .$defs;
    const refs = (defs.Node?.oneOf ?? []).map((r) => r.$ref);
    expect(refs.length).toBe(Object.keys(nodeDefs).length);
  });

  it("accepts every node the components can produce", () => {
    const gradient = {
      kind: "linear" as const,
      angle: 90,
      stops: [
        { at: 0, color: "#ff0000" },
        { at: 1, color: "#0000ff80" },
      ],
    };
    const def = defineComposition({
      id: "test.kitchen-sink",
      duration: 2,
      render: ({ size, time }) =>
        Group({
          x: size.w / 2,
          y: 10,
          rotation: 5,
          scale: { x: 1, y: 2 },
          opacity: 0.5,
          blend: "soft_light",
          clip: { w: 100, h: 50, radius: 4 },
          children: [
            Rect({
              w: 10,
              h: 20,
              radius: 3,
              fill: gradient,
              stroke: "#000000",
              strokeWidth: 2,
              anchor: { x: 0.5, y: 0.5 },
            }),
            Ellipse({
              w: 5,
              h: 6,
              fill: {
                kind: "radial",
                center: { x: 0.5, y: 0.5 },
                radius: 0.5,
                stops: gradient.stops,
              },
            }),
            Path({
              d: "M0 0 C10 0 10 10 0 10 Z",
              fill: "none",
              stroke: "#ffffff",
              dash: [4, 2],
              dashOffset: 1,
              cap: "round",
              join: "bevel",
              fillRule: "evenodd",
            }),
            Text({
              font: "Noto Sans JP 700 italic",
              size: 40,
              fill: "#ffffffcc",
              align: "justify",
              width: 300,
              lineHeight: 1.1,
              letterSpacing: 0.05,
              anchor: { x: 0, y: 1 },
              children: "Hi",
            }),
            Image({ asset: "pack:cutweave.pack.core/star", w: 64, fit: "cover" }),
            Video({ asset: "media:01H", time, h: 120, fit: "fill" }),
            EffectRef({
              effect: "cutweave.fx.gaussian-blur@1",
              params: { radius: 8, tint: [1, 2], on: true, name: "x", deep: { a: null } },
              children: Rect({ w: 1, h: 1 }),
            }),
            Mask({
              mask: [Ellipse({ w: 10, h: 10 })],
              mode: "luminance",
              invert: true,
              children: Text({ children: "masked" }),
            }),
          ],
        }),
    });
    const scene = renderFrame(def, { frame: 3, fps: 30, frames: 60, size: { w: 1920, h: 1080 } });
    expect(validate(schema, scene)).toEqual([]);
    expect(scene.version).toBe(1);
  });

  it("rejects unknown node kinds, unknown props and malformed values", () => {
    const ok = { version: 1, nodes: [{ type: "rect", w: 1, h: 1 }] };
    expect(validate(schema, ok)).toEqual([]);
    expect(validate(schema, { version: 2, nodes: [] })).not.toEqual([]);
    expect(validate(schema, { version: 1, nodes: [{ type: "star", w: 1 }] })).not.toEqual([]);
    expect(
      validate(schema, { version: 1, nodes: [{ type: "rect", w: 1, h: 1, colour: "#ffffff" }] }),
    ).not.toEqual([]);
    expect(
      validate(schema, { version: 1, nodes: [{ type: "rect", w: 1, h: 1, fill: "red" }] }),
    ).not.toEqual([]);
    expect(validate(schema, { version: 1, nodes: [{ type: "rect", w: 1 }] })).not.toEqual([]);
    expect(
      validate(schema, { version: 1, nodes: [{ type: "group", anchor: { x: 0, y: 0 } }] }),
    ).not.toEqual([]);
    expect(
      validate(schema, { version: 1, nodes: [{ type: "effect", effect: "Blur", children: [] }] }),
    ).not.toEqual([]);
    expect(
      validate(schema, { version: 1, nodes: [{ type: "text", text: "a", blend: "dissolve" }] }),
    ).not.toEqual([]);
  });
});
