// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * The JSX runtime of `@cutweave/compose` (`jsxImportSource: "@cutweave/compose"`): JSX calls the
 * components right away and yields plain scene nodes. There is no DOM, no state and no
 * re-rendering; keys are accepted and ignored.
 */
import type { SceneChild } from "./nodes.ts";

type Component = (props: never) => SceneChild;

/** Calls the component `type` with `props` (the automatic runtime's entry point). */
export function jsx(type: Component, props: object, _key?: unknown): SceneChild {
  if (typeof type !== "function") {
    throw new TypeError(
      `<${String(type)}> is not a scene node: use the components of @cutweave/compose (<Group>, <Rect>, <Text>, ...)`,
    );
  }
  return (type as (props: object) => SceneChild)(props);
}

/** Same as `jsx` (the runtime does not care how many children there are). */
export const jsxs = jsx;

/** `<>...</>`: its children, as they are. */
export function Fragment(props: { readonly children?: SceneChild }): SceneChild {
  return props.children ?? null;
}

/**
 * The classic factory, which TypeScript and oxc emit for a `key` after a spread
 * (`<X {...rest} key={k} />`). Same result as `jsx`.
 */
export function createElement(
  type: Component,
  config: Readonly<Record<string, unknown>> | null,
  ...children: SceneChild[]
): SceneChild {
  const props: Record<string, unknown> = {};
  for (const key in config) if (key !== "key") props[key] = config[key];
  if (children.length > 0) props.children = children.length === 1 ? children[0] : children;
  return jsx(type, props);
}

export declare namespace JSX {
  /** The value of a JSX expression. */
  type Element = SceneChild;
  /** What can be used as a tag: a function from props to scene nodes. */
  type ElementType = Component;
  /** Children are passed as the `children` prop. */
  interface ElementChildrenAttribute {
    children: unknown;
  }
  /** There are no lower-case (DOM) elements. */
  type IntrinsicElements = Record<never, never>;
  /** Accepted on every tag and ignored. */
  interface IntrinsicAttributes {
    key?: string | number;
  }
}
