// SPDX-License-Identifier: GPL-3.0-or-later
import { useState } from "react";
import { Select } from "./Select.tsx";

export default {
  title: "Inputs/Select",
  component: Select,
  tags: ["autodocs"],
};

const pad = {
  padding: "var(--space-4)",
  display: "flex",
  flexDirection: "column",
  gap: "var(--space-4)",
  alignItems: "flex-start",
} as const;
const strip = { width: "calc(var(--space-12) * 2)" } as const;
const row = { display: "flex", gap: "var(--space-4)", alignItems: "center" } as const;

const ROLES = [
  { value: "none", label: "No role" },
  { value: "voice", label: "Voice" },
  { value: "music", label: "Music" },
  { value: "sfx", label: "Effects" },
];
const RATES = [
  { value: "23.976", label: "23.976 fps" },
  { value: "25", label: "25 fps" },
  { value: "29.97", label: "29.97 fps" },
  { value: "30", label: "30 fps" },
  { value: "60", label: "60 fps", disabled: true },
];

function Sizes() {
  const [role, setRole] = useState("music");
  const [rate, setRate] = useState("25");
  return (
    <div style={pad}>
      <div style={row}>
        <div style={strip}>
          <Select
            aria-label="A1 role"
            size="sm"
            options={ROLES}
            value={role}
            onValueChange={setRole}
            className="cw-select--fill"
          />
        </div>
        <Select aria-label="Frame rate" options={RATES} value={rate} onValueChange={setRate} />
        <Select
          aria-label="Frame rate, locked"
          options={RATES}
          value="25"
          onValueChange={() => {}}
          disabled
        />
      </div>
    </div>
  );
}

export const AtRest = { render: () => <Sizes /> };

/** Open on the current value: the list is at least as wide as the trigger, the value ticked. */
export const Open = {
  render: () => (
    <div style={{ ...pad, minHeight: "calc(var(--space-12) * 4)" }}>
      <div style={strip}>
        <Select
          aria-label="A2 role"
          size="sm"
          options={ROLES}
          value="music"
          onValueChange={() => {}}
          defaultOpen
        />
      </div>
    </div>
  ),
};

/** Options under headings (the export presets), and a placeholder while no option has the value. */
export const GroupedAndPlaceholder = {
  render: () => (
    <div style={{ ...pad, minHeight: "calc(var(--space-12) * 6)" }}>
      <div style={row}>
        <Select
          aria-label="Blend"
          size="sm"
          options={ROLES}
          value="__mixed"
          placeholder="Mixed"
          onValueChange={() => {}}
        />
        <Select
          aria-label="Preset"
          size="sm"
          value="tiktok"
          options={[{ value: "", label: "The last one used" }]}
          groups={[
            {
              label: "Social",
              options: [
                { value: "tiktok", label: "TikTok" },
                { value: "reels", label: "Instagram Reels" },
              ],
            },
            {
              label: "General",
              options: [
                { value: "h264", label: "H.264 1080p" },
                { value: "gif", label: "GIF (not in this build)", disabled: true },
              ],
            },
          ]}
          onValueChange={() => {}}
          defaultOpen
        />
      </div>
    </div>
  ),
};

const DEVICES = [
  { value: "", label: "System default (Speakers (Focusrite USB Audio))" },
  { value: "a", label: "Speakers (Focusrite USB Audio)" },
  { value: "b", label: "Headset Earphone (Logitech PRO X 2 LIGHTSPEED Gaming Headset)" },
  { value: "c", label: "LG ULTRAGEAR (NVIDIA High Definition Audio)" },
];

/**
 * Long names in a field of the usual width: the trigger ends in an ellipsis (and a tooltip gives
 * the whole name), the open list grows to fit the longest name.
 */
export const LongLabels = {
  render: () => (
    <div style={{ ...pad, minHeight: "calc(var(--space-12) * 5)" }}>
      <div style={strip}>
        <Select
          aria-label="Output device"
          size="sm"
          options={DEVICES}
          value=""
          onValueChange={() => {}}
          className="cw-select--fill"
          defaultOpen
        />
      </div>
    </div>
  ),
};
