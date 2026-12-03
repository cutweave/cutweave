// SPDX-License-Identifier: GPL-3.0-or-later
// A 200-line title card: the transpile benchmark's input (WP-3B.03, "transpile < 50 ms for a
// 200-line TSX") and a realistic composition for the runtime tests. Several components,
// sequencing, every `p` builder, gradients, masks and paths.
import {
  defineComposition,
  Easing,
  Ellipse,
  Group,
  interpolate,
  Mask,
  p,
  Path,
  Rect,
  type RenderContext,
  spring,
  Text,
} from "@cutweave/compose";

const props = p.object({
  title: p.string().default("Make it move").label("Title").describe("The big line."),
  subtitle: p.string().default("A composition in 200 lines").label("Subtitle"),
  accent: p.color().default("#7c5cff").label("Accent"),
  ink: p.color().default("#ffffff").label("Text colour"),
  font: p.font().default("Inter 800").label("Font"),
  size: p.number().min(24).max(200).step(1).default(96).label("Size"),
  tilt: p.angle().min(-30).max(30).default(-4).label("Tilt"),
  style: p.enum(["bars", "dots", "lines"]).default("bars").label("Style"),
  outline: p.bool().default(true).label("Outline"),
  logo: p.asset("image").optional().label("Logo"),
  tags: p.array(p.string()).default(["new", "motion", "design"]).label("Tags"),
  layout: p
    .object({
      margin: p.number().min(0).max(400).default(96),
      gap: p.number().min(0).max(200).default(24),
    })
    .label("Layout"),
});

type Props = {
  title: string;
  subtitle: string;
  accent: string;
  ink: string;
  font: string;
  size: number;
  tilt: number;
  style: "bars" | "dots" | "lines";
  outline: boolean;
  logo?: string;
  tags: string[];
  layout: { margin: number; gap: number };
};

type Ctx = RenderContext<Props>;

/** Two hex colours mixed at `t` (0..1). */
function mix(a: string, b: string, t: number): string {
  const channel = (hex: string, i: number) => Number.parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16);
  let out = "#";
  for (let i = 0; i < 3; i++) {
    const v = Math.round(channel(a, i) * (1 - t) + channel(b, i) * t);
    out += v.toString(16).padStart(2, "0");
  }
  return out;
}

/** A soft vertical gradient in the accent colour. */
function Backdrop({ ctx }: { ctx: Ctx }) {
  const { size, props } = ctx;
  const shift = interpolate(ctx.progress, [0, 1], [0, 30]);
  return (
    <Rect
      w={size.w}
      h={size.h}
      fill={{
        kind: "linear",
        angle: 90 + shift,
        stops: [
          { at: 0, color: mix(props.accent, "#000000", 0.75) },
          { at: 1, color: "#0b0b12" },
        ],
      }}
    />
  );
}

/** Animated decorations: bars, dots or lines, depending on the style prop. */
function Decor({ ctx }: { ctx: Ctx }) {
  const { frame, fps, size, props } = ctx;
  const items = [];
  for (let i = 0; i < 12; i++) {
    const t = spring({ frame: frame - i * 2, fps, stiffness: 140, damping: 16 });
    const x = (size.w / 12) * i + 20;
    const jitter = (ctx.random(`decor-${i}`) - 0.5) * 40;
    if (props.style === "bars") {
      items.push(
        <Rect x={x} y={size.h - 40} w={24} h={120 * t + jitter} anchor={{ x: 0, y: 1 }} radius={6} fill={props.accent} opacity={0.35} />,
      );
    } else if (props.style === "dots") {
      items.push(<Ellipse x={x} y={size.h - 80 + jitter} w={20 * t} h={20 * t} anchor={{ x: 0.5, y: 0.5 }} fill={props.accent} />);
    } else {
      items.push(<Path d={`M ${x} ${size.h} L ${x + 60 * t} ${size.h - 160 * t}`} fill="none" stroke={props.accent} strokeWidth={3} />);
    }
  }
  return <Group opacity={interpolate(frame, [0, 10], [0, 1])}>{items}</Group>;
}

/** The title: springs up, letter spacing settles, an outline follows. */
function Title({ ctx }: { ctx: Ctx }) {
  const { frame, fps, size, props } = ctx;
  const rise = spring({ frame, fps, from: 80, to: 0, damping: 12 });
  const spacing = interpolate(frame, [0, 30], [0.3, 0], { easing: Easing.easeOut });
  const y = size.h / 2 - props.size / 2;
  return (
    <Group x={props.layout.margin} y={y + rise} rotation={props.tilt}>
      {props.outline ? (
        <Text font={props.font} size={props.size} fill="none" letterSpacing={spacing} opacity={0.5} x={4} y={4}>
          {props.title}
        </Text>
      ) : null}
      <Text font={props.font} size={props.size} fill={props.ink} letterSpacing={spacing}>
        {props.title}
      </Text>
    </Group>
  );
}

/** The subtitle, revealed by a sliding mask. */
function Subtitle({ ctx }: { ctx: Ctx }) {
  const { size, props } = ctx;
  const reveal = interpolate(ctx.progress, [0, 0.3], [0, size.w], { easing: Easing.easeInOut });
  const y = size.h / 2 + props.size / 2 + props.layout.gap;
  return (
    <Mask mask={<Rect w={reveal} h={size.h} />}>
      <Text x={props.layout.margin} y={y} font="Inter 400" size={props.size * 0.4} fill={props.ink} opacity={0.8}>
        {props.subtitle}
      </Text>
    </Mask>
  );
}

/** A thin rule under the title, drawn left to right. */
function Rule({ ctx }: { ctx: Ctx }) {
  const w = interpolate(ctx.progress, [0.1, 0.4], [0, ctx.size.w / 3], { easing: Easing.easeOut });
  return <Rect x={ctx.props.layout.margin} y={ctx.size.h / 2 + 4} w={w} h={4} fill={ctx.props.accent} />;
}
/** Tags as pills that pop in one after another. */
function Tags({ ctx }: { ctx: Ctx }) {
  const { props, size } = ctx;
  let x = props.layout.margin;
  const pills = props.tags.map((tag, i) => {
    const pop = spring({ frame: ctx.frame - 20 - i * 6, fps: ctx.fps, stiffness: 200, damping: 10 });
    const w = 40 + tag.length * 18;
    const node = (
      <Group key={tag} x={x} y={size.h - props.layout.margin - 48} scale={pop}>
        <Rect w={w} h={48} radius={24} fill={mix(props.accent, "#ffffff", 0.2)} />
        <Text x={w / 2} y={10} anchor={{ x: 0.5, y: 0 }} font="Inter 600" size={22} fill="#ffffff" align="center">
          {tag}
        </Text>
      </Group>
    );
    x += w + 12;
    return node;
  });
  return <Group>{pills}</Group>;
}

/** The logo, if there is one, with a slow turn. */
function Logo({ ctx }: { ctx: Ctx }) {
  const { props, size } = ctx;
  if (props.logo === undefined) return null;
  return (
    <Group x={size.w - props.layout.margin} y={props.layout.margin} rotation={ctx.time * 6}>
      <Ellipse w={120} h={120} anchor={{ x: 0.5, y: 0.5 }} fill="none" stroke={props.accent} strokeWidth={4} />
    </Group>
  );
}

export default defineComposition({
  id: "cutweave.test.title-card",
  props,
  duration: 6,
  render: (ctx) => {
    const fadeOut = interpolate(ctx.progress, [0.9, 1], [1, 0]);
    return (
      <Group opacity={fadeOut}>
        <Backdrop ctx={ctx} />
        <Decor ctx={ctx} />
        {ctx.seq(0.2, 6, (local) => (
          <Title ctx={{ ...ctx, frame: local.frame }} />
        ))}
        <Subtitle ctx={ctx} />
        <Rule ctx={ctx} />
        <Tags ctx={ctx} />
        <Logo ctx={ctx} />
      </Group>
    );
  },
});
