// SPDX-License-Identifier: GPL-3.0-or-later
// 200 scene nodes per frame, every one animated with its own spring, eased interpolation and
// seeded jitter (the S4b stress case, rewritten for the v1 API): the worst case of the WP-3B.03
// "200-node scene eval < 1 ms/frame" criterion.
import { defineComposition, Easing, Ellipse, Group, interpolate, p, Rect, spring, Text } from "@cutweave/compose";

const ROWS = 8;
const COLS = 23;
const PALETTE = ["#7c5cff", "#14b8a6", "#f59e0b", "#ef4444", "#3b82f6", "#22c55e"];

export default defineComposition({
  id: "cutweave.test.animated-200",
  props: p.object({
    speed: p.number().min(0.1).max(4).default(1),
    title: p.string().default("200 animated nodes"),
  }),
  duration: 4,
  render: ({ frame, fps, props, size, random }) => {
    const cell = Math.min((size.w - 160) / COLS, (size.h - 220) / ROWS);
    const rows = [];
    for (let r = 0; r < ROWS; r++) {
      const shapes = [];
      for (let c = 0; c < COLS; c++) {
        const i = r * COLS + c;
        const t = spring({ frame: frame * props.speed - (r + c) * 2, fps, stiffness: 140, damping: 11 });
        const jitter = (random(`j${i}`) - 0.5) * 8;
        const phase = ((frame / fps) * props.speed + random(i)) % 1;
        const glow = interpolate(phase, [0, 0.5, 1], [0, 1, 0], { easing: Easing.easeInOut });
        const s = cell * 0.8 * t;
        const shape = {
          x: c * cell + cell / 2,
          y: cell / 2 + jitter,
          w: s,
          h: s,
          anchor: { x: 0.5, y: 0.5 },
          fill: PALETTE[(i + Math.floor(glow * 3)) % PALETTE.length],
          opacity: 0.4 + 0.6 * Math.min(1, t),
          rotation: 90 * Easing.easeOut(Math.min(1, t)),
        };
        shapes.push(c % 2 === 0 ? <Rect {...shape} radius={s * 0.2} /> : <Ellipse {...shape} />);
      }
      rows.push(
        <Group x={120} y={160 + r * cell} opacity={interpolate(frame, [r * 4, r * 4 + 20], [0, 1])}>
          {shapes}
        </Group>,
      );
    }
    return (
      <Group>
        <Rect w={size.w} h={size.h} fill="#0b1020" />
        <Text x={60} y={50} font="Inter 700" size={48}>
          {props.title}
        </Text>
        <Text x={60} y={size.h - 60} font="Inter 400" size={24} opacity={0.6}>
          {`frame ${frame}`}
        </Text>
        {[0, 1, 2, 3].map((k) => (
          <Ellipse
            x={k % 2 === 1 ? size.w - 40 : 40}
            y={k < 2 ? size.h - 40 : 40}
            w={24}
            h={24}
            anchor={{ x: 0.5, y: 0.5 }}
            fill={PALETTE[k]}
            opacity={0.5 + 0.5 * Math.sin(frame / 10 + k)}
          />
        ))}
        {rows}
      </Group>
    );
  },
});
