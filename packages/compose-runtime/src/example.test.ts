// SPDX-License-Identifier: MIT OR Apache-2.0
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { describe as describeComposition, renderFrame } from "./host.ts";
import type { SceneGraph } from "./nodes.ts";
import { SCENE_GRAPH_SCHEMA_PATH } from "./scene-schema.ts";
import { loadComposition } from "./test-support/compile.ts";
import { validate } from "./test-support/json-schema.ts";

const root = new URL("../../../", import.meta.url);
const read = (path: string) => readFileSync(new URL(path, root), "utf8").replace(/\r\n/g, "\n");
const EXAMPLE = "packages/compose-runtime/examples/lower-third.tsx";

/** The first ```tsx block of `markdown` that defines `acme.lower-third`. */
function exampleBlock(markdown: string): string | undefined {
  for (const m of markdown.matchAll(/```tsx\n([\s\S]*?)```/g)) {
    if (m[1]?.includes('"acme.lower-third"')) return m[1];
  }
  return undefined;
}

describe("the architecture §12 example", () => {
  it("is the same text in docs/01-architecture.md, docs/reference/compose.md and examples/", () => {
    const example = read(EXAMPLE).replace(/^\/\/ SPDX-License-Identifier: .*\n/, "");
    const architecture = read("docs/01-architecture.md");
    const section12 = architecture.slice(
      architecture.indexOf("## 12."),
      architecture.indexOf("## 13."),
    );
    expect(exampleBlock(section12)).toBe(example);
    expect(exampleBlock(read("docs/reference/compose.md"))).toBe(example);
    expect(example).toContain(
      'import { defineComposition, p, interpolate, spring, Text, Rect, Group } from "@cutweave/compose";',
    );
  });

  it("compiles, describes itself and renders scenes that match the scene-graph schema", async () => {
    const def = await loadComposition(new URL(EXAMPLE, root));
    const description = describeComposition(def);
    expect(description.id).toBe("acme.lower-third");
    expect(description.duration).toBe(4);
    expect(description.props).toEqual({
      $schema: "https://json-schema.org/draft/2020-12/schema",
      type: "object",
      properties: {
        name: { type: "string", "x-cutweave-ui": { widget: "text" } },
        title: { type: "string", "x-cutweave-ui": { widget: "text" } },
        accent: {
          type: "string",
          pattern: "^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$",
          default: "#7c5cff",
          "x-cutweave-ui": { widget: "color", animatable: true },
        },
      },
      required: ["name", "title"],
      additionalProperties: false,
      "x-cutweave-ui": { widget: "group", order: ["name", "title", "accent"] },
    });

    const schema = JSON.parse(read(SCENE_GRAPH_SCHEMA_PATH)) as Record<string, never>;
    const at = (frame: number): SceneGraph =>
      renderFrame(def, {
        frame,
        fps: 30,
        frames: 120,
        size: { w: 1920, h: 1080 },
        props: { name: "Ada Lovelace", title: "Engineer" },
      });
    for (const frame of [0, 60, 119]) {
      expect(validate(schema, at(frame)), `frame ${frame}`).toEqual([]);
    }

    expect(at(0)).toEqual({
      version: 1,
      nodes: [
        {
          type: "group",
          opacity: 1,
          x: -400,
          y: 860,
          children: [
            { type: "rect", w: 520, h: 110, radius: 18, fill: "#7c5cff" },
            { type: "text", x: 24, y: 18, font: "Inter 700", size: 42, text: "Ada Lovelace" },
            {
              type: "text",
              x: 24,
              y: 66,
              font: "Inter 400",
              size: 26,
              opacity: 0.85,
              text: "Engineer",
            },
          ],
        },
      ],
    });
    const last = at(119).nodes[0] as { opacity: number; x: number };
    expect(last.opacity).toBeCloseTo(0.05, 12);
    expect(last.x).toBeCloseTo(80, 3);
  });
});
