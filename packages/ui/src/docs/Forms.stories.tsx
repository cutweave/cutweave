// SPDX-License-Identifier: GPL-3.0-or-later
// Stacked fields (design/README.md, Space, size and shape): in a column of labels and controls,
// every select, number field and text field is `field-width` wide, so their right edges line up
// and their units sit inside them. Switches and checkboxes keep their own size.
import { useState } from "react";
import { Checkbox } from "../components/Checkbox.tsx";
import { InspectorRow } from "../components/InspectorSection.tsx";
import { NumberScrubber } from "../components/NumberScrubber.tsx";
import { Select } from "../components/Select.tsx";
import { SettingRow } from "../components/SettingRow.tsx";
import { Switch } from "../components/Switch.tsx";
import { TextField } from "../components/TextField.tsx";
import { SchemaForm } from "../schema-form/SchemaForm.tsx";
import type { JsonSchema, UiHints } from "../schema-form/types.ts";
import { setPath } from "../schema-form/values.ts";

export default { title: "Foundations/Stacked fields" };

const frame = {
  padding: "var(--space-6)",
  width: "var(--layer-width-md)",
  background: "var(--surface-2)",
  borderRadius: "var(--radius-lg)",
} as const;
const column = { display: "flex", flexDirection: "column", gap: "var(--space-2)" } as const;

const MODES = [
  { value: "crf", label: "CRF" },
  { value: "cbr", label: "CBR" },
  { value: "vbr", label: "VBR" },
];
const EXISTS = [
  { value: "ask", label: "Ask me" },
  { value: "rename", label: "Add a number" },
  { value: "overwrite", label: "Replace it" },
];

/**
 * A dialog form: `.cw-fields` on the column lines up a Select, number fields with their units
 * inside, a text field, a switch and a checkbox.
 */
export const MixedColumn = {
  render: () => {
    function Demo() {
      const [mode, setMode] = useState("crf");
      const [bitrate, setBitrate] = useState(8000);
      const [keyint, setKeyint] = useState("2");
      const [name, setName] = useState("Review copy");
      const [exists, setExists] = useState("ask");
      const [hardware, setHardware] = useState(true);
      const [closed, setClosed] = useState(false);
      return (
        <div style={frame}>
          <div className="cw-fields" style={column}>
            <InspectorRow label="Mode" htmlFor="sf-mode">
              <Select
                id="sf-mode"
                size="sm"
                aria-label="Mode"
                options={MODES}
                value={mode}
                onValueChange={setMode}
              />
            </InspectorRow>
            <InspectorRow label="Bitrate">
              <NumberScrubber
                aria-label="Bitrate"
                value={bitrate}
                unit="kb/s"
                step={100}
                min={0}
                onChange={setBitrate}
              />
            </InspectorRow>
            <InspectorRow label="Keyframe every" htmlFor="sf-keyint">
              <TextField id="sf-keyint" numeric unit="s" value={keyint} onChange={setKeyint} />
            </InspectorRow>
            <InspectorRow label="Preset name" htmlFor="sf-name">
              <TextField id="sf-name" value={name} onChange={setName} />
            </InspectorRow>
            <InspectorRow label="If the file exists" htmlFor="sf-exists">
              <Select
                id="sf-exists"
                size="sm"
                aria-label="If the file exists"
                options={EXISTS}
                value={exists}
                onValueChange={setExists}
              />
            </InspectorRow>
            <InspectorRow label="Hardware encoding" htmlFor="sf-hw">
              <Switch id="sf-hw" checked={hardware} onCheckedChange={setHardware} />
            </InspectorRow>
            <InspectorRow label="Closed GOP">
              <Checkbox aria-label="Closed GOP" checked={closed} onCheckedChange={setClosed} />
            </InspectorRow>
          </div>
        </div>
      );
    }
    return <Demo />;
  },
};

const OPTIONS: JsonSchema = {
  type: "object",
  properties: {
    mode: { type: "string", enum: ["crf", "cbr", "vbr", "cq"], default: "crf" },
    crf: { type: "integer", minimum: 0, maximum: 51, default: 23 },
    bitrate_kbps: { type: "integer", minimum: 0, default: 8000 },
    keyint_seconds: { type: "number", minimum: 0, default: 2 },
    preset: {
      type: "string",
      enum: ["ultrafast", "veryfast", "medium", "slow", "veryslow"],
      default: "medium",
    },
    level: { type: "string", default: "4.1" },
    closed_gop: { type: "boolean", default: false },
    sample_rate: { type: "integer", enum: [44100, 48000, 96000], default: 48000 },
  },
};
const HINTS: Readonly<Record<string, UiHints>> = {
  mode: { label: "Mode", widget: "select" },
  crf: { label: "Quality (CRF)" },
  bitrate_kbps: { label: "Bitrate", unit: "kb/s", step: 100 },
  keyint_seconds: { label: "Keyframe every", unit: "s" },
  preset: { label: "Speed", widget: "select" },
  level: { label: "Level" },
  closed_gop: { label: "Closed GOP" },
  sample_rate: { label: "Sample rate", widget: "select" },
};

/**
 * Export > Advanced: a schema form. Its rows keep the reset's place, so a changed value (the
 * bitrate here) does not move its field.
 */
export const SchemaFormColumn = {
  render: () => {
    function Demo() {
      const [value, setValue] = useState<Record<string, unknown>>({ bitrate_kbps: 12000 });
      return (
        <div style={frame}>
          <SchemaForm
            aria-label="Encoder options"
            schema={OPTIONS}
            hints={HINTS}
            value={value}
            onChange={(path, next) =>
              setValue((v) => setPath(v, path, next) as Record<string, unknown>)
            }
          />
        </div>
      );
    }
    return <Demo />;
  },
};

const MEMORY = [
  { value: "1", label: "1 GB" },
  { value: "2", label: "2 GB" },
  { value: "4", label: "4 GB" },
];

/** Settings rows: the control slot lines its fields up the same way. */
export const SettingsColumn = {
  render: () => {
    function Demo() {
      const [memory, setMemory] = useState("2");
      const [jobs, setJobs] = useState("2");
      const [folder, setFolder] = useState("D:\\Exports");
      const [scrub, setScrub] = useState(true);
      return (
        <div style={{ ...frame, width: "var(--layer-width-lg)" }}>
          <div style={column}>
            <SettingRow
              id="sf-memory"
              label="Memory for decoded frames"
              description="More keeps more frames ready for playback."
              htmlFor="sf-memory-control"
            >
              <Select
                id="sf-memory-control"
                size="sm"
                aria-label="Memory for decoded frames"
                options={MEMORY}
                value={memory}
                onValueChange={setMemory}
              />
            </SettingRow>
            <SettingRow
              id="sf-jobs"
              label="Proxy jobs at once"
              description="How many proxies are made at the same time."
              htmlFor="sf-jobs-control"
            >
              <TextField
                id="sf-jobs-control"
                type="number"
                numeric
                unit="jobs"
                value={jobs}
                onChange={setJobs}
              />
            </SettingRow>
            <SettingRow
              id="sf-folder"
              label="Export folder"
              description="Where File > Export saves when it does not ask."
              htmlFor="sf-folder-control"
            >
              <TextField id="sf-folder-control" value={folder} onChange={setFolder} />
            </SettingRow>
            <SettingRow
              id="sf-scrub"
              label="Hover scrub"
              description="Move the pointer across a video card to see its frames."
              htmlFor="sf-scrub-control"
            >
              <Switch id="sf-scrub-control" checked={scrub} onCheckedChange={setScrub} />
            </SettingRow>
          </div>
        </div>
      );
    }
    return <Demo />;
  },
};
