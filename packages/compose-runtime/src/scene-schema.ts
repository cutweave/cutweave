// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Builds `schema/scene-graph.json` from `scene-defs.ts`. `scripts/gen-scene-graph-schema.ts`
 * writes it (`pnpm --filter @cutweave/compose gen:schema`); `src/scene.test.ts` fails when the
 * committed file is stale. Keys are sorted, like the schemas `cargo xtask gen` writes.
 */
import {
  type Json,
  type JsonObject,
  type NodeDef,
  nodeDefs,
  sharedDefs,
  withDefault,
} from "./scene-defs.ts";

/** Where the schema lives, relative to the repository root. */
export const SCENE_GRAPH_SCHEMA_PATH = "schema/scene-graph.json";

const NODE_REF = { $ref: "#/$defs/Node" };

function nodeSchema(tag: string, def: NodeDef): JsonObject {
  const properties: Record<string, Json> = {
    type: { const: tag, description: "The node kind." },
  };
  const required = ["type"];
  for (const [name, field] of Object.entries(def.fields)) {
    properties[name] = withDefault(field);
    if (field.required) required.push(name);
  }
  if (def.children === "nodes") {
    properties.children = {
      type: "array",
      items: NODE_REF,
      default: [],
      description: "The children, drawn in order (later on top).",
    };
  } else if (def.children === "text") {
    properties.text = { type: "string", description: "The text (the children of <Text>, joined)." };
    required.push("text");
  }
  return {
    type: "object",
    description: def.description,
    properties,
    required,
    additionalProperties: false,
  };
}

function sorted(value: Json): Json {
  if (Array.isArray(value)) return value.map(sorted);
  if (typeof value === "object" && value !== null) {
    const obj = value as JsonObject;
    return Object.fromEntries(
      Object.keys(obj)
        .sort()
        .map((k) => [k, sorted(obj[k] as Json)]),
    );
  }
  return value;
}

/** The scene-graph JSON Schema (2020-12). */
export function sceneGraphSchema(): JsonObject {
  const defs: Record<string, Json> = {};
  for (const [name, t] of Object.entries(sharedDefs)) defs[name] = t.schema;
  const kinds = Object.entries(nodeDefs) as [string, NodeDef][];
  for (const [tag, def] of kinds) defs[def.component] = nodeSchema(tag, def);
  defs.Node = {
    description: "A scene node, told apart by `type`.",
    oneOf: kinds.map(([, def]) => ({ $ref: `#/$defs/${def.component}` })),
  };
  return sorted({
    $schema: "https://json-schema.org/draft/2020-12/schema",
    title: "Cutweave scene graph, version 1",
    description:
      "What one frame of a composition draws (WP-3B.02; docs/reference/compose.md). Generated from " +
      "packages/compose-runtime/src/scene-defs.ts; never edit by hand. Coordinates are scene pixels " +
      "(the canvas is ctx.size), +y down, angles in degrees clockwise. Numbers are finite. Defaults " +
      "apply to absent properties.",
    type: "object",
    properties: {
      version: { const: 1, description: "The scene-graph format version." },
      nodes: {
        type: "array",
        items: NODE_REF,
        description: "The nodes, drawn in order (later on top).",
      },
    },
    required: ["version", "nodes"],
    additionalProperties: false,
    $defs: defs,
  }) as JsonObject;
}

/** The file's text: two-space indented JSON with a final newline. */
export function sceneGraphSchemaText(): string {
  return `${JSON.stringify(sceneGraphSchema(), null, 2)}\n`;
}
