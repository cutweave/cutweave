// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Scene nodes: components that return plain JSON objects `{ type, ...props }`. The renderer
 * draws them (WP-3B.04); their shape is `schema/scene-graph.json`, generated from
 * `scene-defs.ts`, which is also where the prop types below come from.
 */
import type { FromFields, Mapper, NodeDefs, Nodes } from "./scene-defs.ts";

export type {
  BlendMode,
  ClipRect,
  Color,
  GradientStop,
  Json,
  LinearGradient,
  Paint,
  RadialGradient,
  Vec2,
} from "./scene-defs.ts";

/** What JSX children can be: nodes, text (inside `<Text>` only), nothing, or arrays of these. */
export type SceneChild =
  | SceneNode
  | string
  | number
  | boolean
  | null
  | undefined
  | readonly SceneChild[];

/** The children of `<Text>`: strings and numbers, joined into its text. */
export type TextContent = string | number | boolean | null | undefined | readonly TextContent[];

/** Every node kind, by its `type` tag. */
export type NodeKind = keyof NodeDefs;

interface InputMapper extends Mapper {
  readonly out: this["in"] extends Nodes ? SceneChild : this["in"];
}
interface OutputMapper extends Mapper {
  readonly out: this["in"] extends Nodes ? readonly SceneNode[] : this["in"];
}

type ChildrenIn<C> = C extends "nodes"
  ? { readonly children?: SceneChild }
  : C extends "text"
    ? { readonly children?: TextContent }
    : unknown;
type ChildrenOut<C> = C extends "nodes"
  ? { readonly children: readonly SceneNode[] }
  : C extends "text"
    ? { readonly text: string }
    : unknown;
type Simplify<T> = { [K in keyof T]: T[K] } & {};

/** The props of the component for node kind `K`. */
export type NodeProps<K extends NodeKind> = Simplify<
  FromFields<NodeDefs[K]["fields"], InputMapper> & ChildrenIn<NodeDefs[K]["children"]>
>;

/** A node of kind `K` as the renderer receives it. */
export type NodeOf<K extends NodeKind> = Simplify<
  { readonly type: K } & FromFields<NodeDefs[K]["fields"], OutputMapper> &
    ChildrenOut<NodeDefs[K]["children"]>
>;

/** A scene node as the renderer receives it. */
export type SceneNode = { [K in NodeKind]: NodeOf<K> }[NodeKind];

/** What one frame of a composition draws (`schema/scene-graph.json`). */
export interface SceneGraph {
  readonly version: 1;
  readonly nodes: readonly SceneNode[];
}

type Props = Readonly<Record<string, unknown>>;

/** A copy of `props` tagged `type`, without `children` and without undefined values. */
function copy(type: string, props: Props): Record<string, unknown> {
  const node: Record<string, unknown> = { type };
  for (const key in props) {
    const value = props[key];
    if (value !== undefined && key !== "children") node[key] = value;
  }
  return node;
}

/** Appends the nodes of `child` to `out`, dropping null, undefined and booleans. */
export function flatten(child: unknown, out: SceneNode[], where: string): SceneNode[] {
  if (child === null || child === undefined || typeof child === "boolean") return out;
  if (Array.isArray(child)) {
    for (const c of child) flatten(c, out, where);
    return out;
  }
  if (typeof child === "object" && typeof (child as { type?: unknown }).type === "string") {
    out.push(child as SceneNode);
    return out;
  }
  throw new TypeError(
    typeof child === "string" || typeof child === "number"
      ? `${where}: text belongs inside <Text>`
      : `${where}: ${Object.prototype.toString.call(child)} is not a scene node`,
  );
}

function textOf(child: unknown): string {
  if (child === null || child === undefined || typeof child === "boolean") return "";
  if (typeof child === "string") return child;
  if (typeof child === "number") return String(child);
  if (Array.isArray(child)) {
    let text = "";
    for (const c of child) text += textOf(c);
    return text;
  }
  throw new TypeError("<Text> holds text only: put shapes next to it in a <Group>");
}

function leaf<K extends NodeKind>(type: K) {
  return (props: NodeProps<K>) => copy(type, props) as NodeOf<K>;
}

function container<K extends "group" | "effect" | "mask">(type: K, name: string) {
  return (props: NodeProps<K>): NodeOf<K> => {
    const node = copy(type, props);
    if (type === "mask") node.mask = flatten((props as Props).mask, [], "<Mask> mask");
    node.children = flatten((props as Props).children, [], `<${name}>`);
    return node as NodeOf<K>;
  };
}

/** A container: places, turns, scales, fades and blends its children as one. */
export const Group = container("group", "Group");
/** A rectangle with optional rounded corners. */
export const Rect = leaf("rect");
/** An ellipse filling its box. */
export const Ellipse = leaf("ellipse");
/** A vector outline in SVG path syntax. */
export const Path = leaf("path");
/** A still picture from the project or a pack, by asset id. */
export const Image = leaf("image");
/** A frame of a video from the project or a pack, by asset id and source time. */
export const Video = leaf("video");
/** Applies a plugin effect to its children. */
export const EffectRef = container("effect", "EffectRef");
/** Shows its children only where the mask nodes are opaque (or bright). */
export const Mask = container("mask", "Mask");

/** Text laid out and drawn by the engine; its children are the text. */
export function Text(props: NodeProps<"text">): NodeOf<"text"> {
  const node = copy("text", props);
  node.text = textOf(props.children);
  return node as NodeOf<"text">;
}
