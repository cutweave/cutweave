// SPDX-License-Identifier: GPL-3.0-or-later
import { useState } from "react";
import { Icon } from "../icons/index.ts";
import { Radio, RadioGroup } from "./RadioGroup.tsx";

export default { title: "Inputs/RadioGroup", component: RadioGroup, tags: ["autodocs"] };

const col = {
  padding: "var(--space-4)",
  display: "flex",
  flexDirection: "column",
  gap: "var(--space-4)",
  width: "var(--layer-width-sm)",
} as const;
const row = { display: "flex", gap: "var(--space-2)", alignItems: "center" } as const;

const MODES = [
  { value: "keep_duration", label: "Keep the clip's length" },
  { value: "fit_to_source", label: "Fit to the new media" },
  { value: "keep_source_in", label: "Keep the source in point" },
];

/** Unchosen, chosen, hover (point at one) and disabled; Tab reaches the chosen one, arrows move. */
export const States = {
  render: () => {
    function Demo() {
      const [mode, setMode] = useState("keep_duration");
      return (
        <div style={col}>
          <RadioGroup aria-label="Length" value={mode} onValueChange={setMode}>
            {MODES.map((m) => (
              <Radio key={m.value} value={m.value}>
                <span className="body">{m.label}</span>
              </Radio>
            ))}
          </RadioGroup>
          <RadioGroup aria-label="Length, locked" value="fit_to_source" onValueChange={() => {}}>
            {MODES.map((m) => (
              <Radio key={m.value} value={m.value} disabled>
                <span className="body">{m.label}</span>
              </Radio>
            ))}
          </RadioGroup>
        </div>
      );
    }
    return <Demo />;
  },
};

/** Rows with an icon; one cannot be chosen and says why on hover. */
export const WithIcons = {
  render: () => {
    function Demo() {
      const [target, setTarget] = useState<string | null>(null);
      return (
        <div style={col}>
          <RadioGroup aria-label="Move to" value={target} onValueChange={setTarget}>
            <Radio value="top">
              <Icon name="folder" size="md" />
              <span className="body">Media</span>
            </Radio>
            <Radio value="b-roll" style={{ paddingInlineStart: "var(--space-4)" }}>
              <Icon name="folder" size="md" />
              <span className="body">B-roll</span>
            </Radio>
            <Radio value="here" disabled title="Already in this folder">
              <Icon name="folder" size="md" />
              <span className="body">Interviews</span>
            </Radio>
          </RadioGroup>
        </div>
      );
    }
    return <Demo />;
  },
};

const SWATCHES = [
  { token: "label-red", name: "Red" },
  { token: "label-orange", name: "Orange" },
  { token: "label-green", name: "Green" },
  { token: "label-blue", name: "Blue" },
];

/** `bare`: a radio drawn by its content alone, here a colour swatch named by `aria-label`. */
export const Bare = {
  render: () => {
    function Demo() {
      const [color, setColor] = useState("label-blue");
      const swatch = (on: boolean) =>
        ({
          display: "inline-block",
          width: "var(--icon-lg)",
          height: "var(--icon-lg)",
          borderRadius: "var(--radius-full)",
          outline: on
            ? "var(--border-thick) solid var(--text-primary)"
            : "var(--border-thin) solid var(--border-default)",
        }) as const;
      return (
        <div style={col}>
          <RadioGroup aria-label="Colour" value={color} onValueChange={setColor}>
            <div style={row}>
              {SWATCHES.map(({ token, name }) => (
                <Radio key={token} value={token} bare aria-label={name}>
                  <span style={{ ...swatch(color === token), background: `var(--${token})` }} />
                </Radio>
              ))}
            </div>
          </RadioGroup>
        </div>
      );
    }
    return <Demo />;
  },
};
