// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * Type tests: `tsc --strict` (`pnpm typecheck`) compiles this file, and every
 * `@ts-expect-error` line must be an error, so the public types are checked both ways. Nothing
 * here runs.
 */
import {
  defineComposition,
  Easing,
  Group,
  type InferProps,
  interpolate,
  p,
  Rect,
  type RenderContext,
  type SceneChild,
  type SceneNode,
  spring,
  Text,
} from "./index.ts";

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;
type Expect<T extends true> = T;

// ----- props inference ------------------------------------------------------------------------------

const lowerThird = p.object({
  name: p.string(),
  size: p.number().min(10).default(42),
  logo: p.asset("image").optional(),
  align: p.enum(["left", "right"]).default("left"),
  colors: p.array(p.color()),
  box: p.object({ pad: p.number().default(8), show: p.bool() }),
});

export type PropsAreInferred = Expect<
  Equal<
    InferProps<typeof lowerThird>,
    {
      name: string;
      size: number;
      logo?: string;
      align: "left" | "right";
      colors: string[];
      box: { pad: number; show: boolean };
    }
  >
>;

export const propsTypeErrors = () => {
  // @ts-expect-error a number's default is a number
  p.number().default("3");
  // @ts-expect-error an enum's default is one of its values
  p.enum(["a", "b"]).default("c");
  // @ts-expect-error min, max and step exist on numbers only
  p.string().min(1);
  // @ts-expect-error props are an object schema
  defineComposition({ id: "a.b", props: p.string(), duration: 1, render: () => null });
};

// ----- the render context ---------------------------------------------------------------------------

export const typedContext = defineComposition({
  id: "acme.typed",
  props: lowerThird,
  duration: 3,
  render: (ctx) => {
    type Check = [
      Expect<Equal<typeof ctx.props.size, number>>,
      Expect<Equal<typeof ctx.props.logo, string | undefined>>,
      Expect<Equal<typeof ctx, RenderContext<InferProps<typeof lowerThird>>>>,
    ];
    const ok: Check = [true, true, true];
    // @ts-expect-error props are read-only data, not a place to keep state
    ctx.frame = 3;
    // @ts-expect-error unknown props do not exist
    ctx.props.colour;
    const r: number = ctx.random("x") + ctx.random(1);
    return ctx.seq(0, 1, (local) =>
      local.series([
        { duration: 1, render: () => (ok.length + r > 0 ? <Rect w={1} h={1} /> : null) },
      ]),
    );
  },
});

export const withoutProps = defineComposition({
  id: "acme.no-props",
  duration: 1,
  render: ({ props }) => {
    type Check = Expect<Equal<typeof props, Record<string, never>>>;
    const ok: Check = true;
    return ok ? null : null;
  },
});

// ----- math -----------------------------------------------------------------------------------------

export const mathTypes = () => {
  const a: number = interpolate(1, [0, 2], [0, 1], { clamp: false, easing: Easing.backOut });
  const b: number = spring({ frame: 1, fps: 30, stiffness: 200 });
  const c: number = Easing.cubicBezier(0.4, 0, 0.2, 1)(0.5);
  // @ts-expect-error spring needs the frame rate
  spring({ frame: 1 });
  // @ts-expect-error interpolate has no extrapolate options: clamp is the only switch
  interpolate(1, [0, 2], [0, 1], { extrapolateLeft: "clamp" });
  return a + b + c;
};

// ----- JSX ------------------------------------------------------------------------------------------

export const jsxTypes = (): SceneChild => {
  const node: SceneChild = (
    <Group x={10} scale={{ x: 1, y: 2 }} blend="multiply" clip={{ w: 10, h: 10 }}>
      <Rect
        w={10}
        h={10}
        fill={{ kind: "linear", angle: 0, stops: [{ at: 0, color: "#000000" }] }} // no-literals: allow
      />
      <Text font="Inter 700" size={20} anchor={{ x: 0.5, y: 0.5 }}>
        {"a"}
        {1}
      </Text>
      {[1, 2].map((i) => (
        <Rect key={i} w={i} h={i} />
      ))}
      {false}
      {null}
    </Group>
  );
  // @ts-expect-error there are no DOM elements
  const dom = <rect w={1} />;
  // @ts-expect-error a rectangle needs its size
  const noSize = <Rect w={1} />;
  // @ts-expect-error unknown props are errors (a typo is not silently ignored)
  const typo = <Rect w={1} h={1} colour="white" />;
  const nested = (
    <Text>
      {/* @ts-expect-error <Text> holds text, not nodes */}
      <Rect w={1} h={1} />
    </Text>
  );
  // @ts-expect-error groups have no anchor: they turn around their local origin
  const anchored = <Group anchor={{ x: 0.5, y: 0.5 }} />;
  // @ts-expect-error blend modes are the engine's names
  const blend = <Rect w={1} h={1} blend="dissolve" />;
  const nodes: SceneChild[] = [node, dom, noSize, typo, nested, anchored, blend];
  return nodes;
};

export const outputNodes = (n: SceneNode): string => {
  switch (n.type) {
    case "rect":
      return `${n.w}x${n.h}`;
    case "text":
      return n.text;
    case "group":
      return String(n.children.length);
    default:
      return n.type;
  }
};
