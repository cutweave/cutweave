// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * `@cutweave/compose`: the scene API compositions are written in (arch §12, WP-3B.02). The
 * reference, with every export and the names we chose, is docs/reference/compose.md.
 */
export type { Composition, CompositionDefinition } from "./composition.ts";
export { defineComposition } from "./composition.ts";
export type { RenderContext, SeriesStep, Size } from "./context.ts";
export { createElement, Fragment } from "./jsx-runtime.ts";
export type { EasingFunction, InterpolateOptions, SpringOptions } from "./math.ts";
export { Easing, interpolate, spring } from "./math.ts";
export type {
  BlendMode,
  ClipRect,
  Color,
  GradientStop,
  Json,
  LinearGradient,
  NodeKind,
  NodeOf,
  NodeProps,
  Paint,
  RadialGradient,
  SceneChild,
  SceneGraph,
  SceneNode,
  TextContent,
  Vec2,
} from "./nodes.ts";
export { EffectRef, Ellipse, Group, Image, Mask, Path, Rect, Text, Video } from "./nodes.ts";
export type {
  AssetKind,
  InferProps,
  JsonSchema,
  NumberSchema,
  ObjectSchema,
  PropSchema,
} from "./props.ts";
export { p } from "./props.ts";
