// SPDX-License-Identifier: GPL-3.0-or-later
// 200 scene nodes per frame in the shape of a typical template (ADR-0012's restated budget: "a
// typical 200-node template"): a dot-grid backdrop, a progress row and a title block, laid out
// from a handful of shared animated values per frame rather than helpers per node.
import { defineComposition, Easing, Ellipse, Group, interpolate, p, Rect, spring, Text } from "@cutweave/compose";

const COLS = 16;
const ROWS = 10;
const STEPS = 31;

export default defineComposition({
  id: "cutweave.test.typical-200",
  props: p.object({
    accent: p.color().default("#7c5cff"),
    title: p.string().default("Chapter two"),
    subtitle: p.string().default("Where the grid comes alive"),
  }),
  duration: 4,
  render: ({ frame, fps, props, size, progress }) => {
    // The shared animation: one spring, three interpolations.
    const enter = spring({ frame, fps, damping: 14 });
    const wave = (frame / fps) * Math.PI;
    const fade = interpolate(progress, [0, 0.1, 0.9, 1], [0, 1, 1, 0]);
    const reveal = interpolate(progress, [0.05, 0.6], [0, STEPS], { easing: Easing.easeInOut });

    const gapX = size.w / COLS;
    const gapY = size.h / ROWS;
    const dots = [];
    for (let r = 0; r < ROWS; r++) {
      for (let c = 0; c < COLS; c++) {
        const d = Math.sin(wave + (r + c) * 0.35);
        dots.push(
          <Ellipse
            x={gapX * (c + 0.5)}
            y={gapY * (r + 0.5) + d * 6}
            w={8 + 4 * d}
            h={8 + 4 * d}
            anchor={{ x: 0.5, y: 0.5 }}
            fill={props.accent}
            opacity={0.15 + 0.1 * d}
          />,
        );
      }
    }
    const steps = [];
    const stepW = (size.w - 240) / STEPS;
    for (let i = 0; i < STEPS; i++) {
      const on = i < reveal;
      steps.push(
        <Rect
          x={120 + i * stepW}
          y={size.h - 140}
          w={stepW - 6}
          h={on ? 18 : 10}
          radius={4}
          fill={on ? props.accent : "#ffffff"}
          opacity={on ? 1 : 0.25}
        />,
      );
    }
    return (
      <Group opacity={fade}>
        <Rect w={size.w} h={size.h} fill="#0b0b12" />
        <Group>{dots}</Group>
        <Group>{steps}</Group>
        <Group x={120} y={size.h / 2 - 120 + (1 - enter) * 60} opacity={enter}>
          <Rect w={12} h={180} radius={6} fill={props.accent} />
          <Text x={40} y={0} font="Inter 800" size={96}>
            {props.title}
          </Text>
          <Text x={40} y={120} font="Inter 400" size={36} opacity={0.75}>
            {props.subtitle}
          </Text>
          <Text x={40} y={180} font="Inter 600" size={22} opacity={0.5}>
            {`${Math.round(progress * 100)}%`}
          </Text>
        </Group>
      </Group>
    );
  },
});
