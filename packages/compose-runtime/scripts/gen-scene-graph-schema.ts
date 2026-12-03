// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Writes `schema/scene-graph.json` from the node definitions (`src/scene-defs.ts`).
 *
 *   pnpm --filter @cutweave/compose gen:schema
 */
import { writeFileSync } from "node:fs";
import { SCENE_GRAPH_SCHEMA_PATH, sceneGraphSchemaText } from "../src/scene-schema.ts";

const target = new URL(`../../../${SCENE_GRAPH_SCHEMA_PATH}`, import.meta.url);
writeFileSync(target, sceneGraphSchemaText());
console.info(`wrote ${SCENE_GRAPH_SCHEMA_PATH}`);
