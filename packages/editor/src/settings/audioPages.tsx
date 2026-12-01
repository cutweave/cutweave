// SPDX-License-Identifier: GPL-3.0-or-later
// The Audio page (WP-2E.08). Two parts: "This computer" (the output and input devices, the output
// buffer and the recording latency: machine preferences, sent to the engine after every
// handshake and on change with `audio.set_devices`, `engine/runtime.ts`) and "Preferences" (the
// count-in before a recording and the loudness target Normalize aims for: the editor passes
// them on when it runs the commands).
//
// A device is stored by the id the engine lists it with; the empty id is the system default,
// which follows the operating system. A device that is saved but not there (an unplugged
// headset) stays chosen and is listed as "not connected": the engine plays on the system default
// meanwhile and says so with `audio.output_moved`, which the editor shows as a toast.

import {
  AUDIO_BUFFER_CHOICES,
  AUDIO_LATENCY_MAX_MS,
  COUNT_IN_CHOICES,
  LOUDNESS_MAX,
  LOUDNESS_MIN,
  LOUDNESS_PRESETS,
  type PreferenceKey,
} from "@cutweave/preferences";
import { Select, TextField } from "@cutweave/ui";
import { useState } from "react";
import { useEngineReady } from "../engine/engineStore.ts";
import { deviceChoices, refreshAudioDevices, useAudioDevices } from "./audioDevices.ts";
import {
  type ChoiceOption,
  registerSettingsPage,
  type SettingsContext,
  type SettingsPageDef,
} from "./registry.ts";

const BUFFER_LABELS = {
  0: "settings.rows.audioBuffer.auto",
  256: "settings.rows.audioBuffer.s256",
  512: "settings.rows.audioBuffer.s512",
  1024: "settings.rows.audioBuffer.s1024",
} as const;
const bufferOptions: readonly ChoiceOption[] = AUDIO_BUFFER_CHOICES.map((value) => ({
  value,
  label: BUFFER_LABELS[value],
}));

const COUNT_IN_LABELS = {
  0: "settings.rows.countIn.off",
  1: "settings.rows.countIn.s1",
  3: "settings.rows.countIn.s3",
  5: "settings.rows.countIn.s5",
} as const;
const countInOptions: readonly ChoiceOption[] = COUNT_IN_CHOICES.map((value) => ({
  value,
  label: COUNT_IN_LABELS[value],
}));

const PRESET_LABELS = {
  [-14]: "settings.rows.loudnessTarget.social",
  [-16]: "settings.rows.loudnessTarget.podcast",
  [-23]: "settings.rows.loudnessTarget.broadcast",
} as const;

/** The choice that opens the number field of the loudness target. */
const CUSTOM = "custom";

interface DeviceSelectProps {
  readonly ctx: SettingsContext;
  readonly controlId: string;
  readonly prefKey: "audio.output_device" | "audio.input_device";
  readonly which: "outputs" | "devices";
  readonly name: string;
}

/**
 * A device row: the system default, then each device the engine lists, then (when the saved one
 * is not among them) the saved one, marked as not connected.
 */
function DeviceSelect({ ctx, controlId, prefKey, which, name }: DeviceSelectProps) {
  const list = useAudioDevices();
  const engineReady = useEngineReady();
  const { t } = ctx;
  const saved = ctx.values[prefKey];
  const devices = list?.[which] ?? [];
  const { choices, missing } = deviceChoices(devices, saved);
  const systemDefault = choices.find((c) => c.isDefault);
  // A device chosen by its name (from an exported file) is the same as by its id.
  const shown = choices.find((c) => c.name === saved)?.id ?? saved;
  const defaultLabel =
    systemDefault === undefined
      ? t("settings.rows.audioDevice.systemDefault")
      : t("settings.rows.audioDevice.systemDefaultNamed", { name: systemDefault.name });
  const options = [
    { value: "", label: defaultLabel },
    ...choices.map((c) => ({ value: c.id, label: c.name })),
    ...(missing === null
      ? []
      : [
          { value: missing, label: t("settings.rows.audioDevice.notConnected", { name: missing }) },
        ]),
  ];
  return (
    <Select
      id={controlId}
      size="sm"
      aria-label={name}
      value={shown}
      disabled={!engineReady}
      options={options}
      onValueChange={(next) => {
        void ctx.client
          .set(prefKey, next as never)
          .then(() => window.setTimeout(() => void refreshAudioDevices(), 300))
          .catch(() => undefined);
      }}
    />
  );
}

/**
 * The loudness target: the three names the presets have, or a value of the person's own (whole
 * LUFS). A value that is not a preset opens the number field; choosing "Custom" opens it on the
 * value the target has.
 */
function LoudnessTarget({ ctx, controlId }: { ctx: SettingsContext; controlId: string }) {
  const { t } = ctx;
  const target = ctx.values["audio.loudness_target"];
  const isPreset = (LOUDNESS_PRESETS as readonly number[]).includes(target);
  const [custom, setCustom] = useState(!isPreset);
  const [draft, setDraft] = useState(String(target));
  const [lastTarget, setLastTarget] = useState(target);
  if (target !== lastTarget) {
    // Follow the stored value (a reset, an import, another window).
    setLastTarget(target);
    setDraft(String(target));
    if (!(LOUDNESS_PRESETS as readonly number[]).includes(target)) setCustom(true);
  }
  const parsed = draft.trim() === "" ? Number.NaN : Number(draft);
  const valid = Number.isInteger(parsed) && parsed >= LOUDNESS_MIN && parsed <= LOUDNESS_MAX;
  const set = (value: number): void => {
    void ctx.client.set("audio.loudness_target", value as never).catch(() => undefined);
  };
  return (
    <>
      <Select
        id={controlId}
        size="sm"
        aria-label={t("settings.rows.loudnessTarget.label")}
        value={custom || !isPreset ? CUSTOM : String(target)}
        options={[
          ...LOUDNESS_PRESETS.map((lufs) => ({
            value: String(lufs),
            label: t(PRESET_LABELS[lufs]),
          })),
          { value: CUSTOM, label: t("settings.rows.loudnessTarget.custom") },
        ]}
        onValueChange={(next) => {
          if (next === CUSTOM) {
            setCustom(true);
            return;
          }
          setCustom(false);
          set(Number(next));
        }}
      />
      {custom || !isPreset ? (
        <>
          <TextField
            type="number"
            numeric
            min={LOUDNESS_MIN}
            max={LOUDNESS_MAX}
            aria-label={t("settings.rows.loudnessTarget.value")}
            value={draft}
            invalid={!valid}
            onChange={(text) => {
              setDraft(text);
              const next = text.trim() === "" ? Number.NaN : Number(text);
              if (Number.isInteger(next) && next >= LOUDNESS_MIN && next <= LOUDNESS_MAX) {
                set(next);
              }
            }}
            onBlur={() => setDraft(String(target))}
          />
          <span className="caption">{t("settings.rows.loudnessTarget.unit")}</span>
        </>
      ) : null}
    </>
  );
}

const THIS_COMPUTER = "settings.audio.thisComputer";
const PREFERENCES = "settings.audio.preferences";

const audio: SettingsPageDef = {
  id: "audio",
  title: "settings.pages.audio",
  icon: "volume-2",
  group: "preferences",
  order: 60,
  rows: [
    {
      id: "audio.output_device",
      key: "audio.output_device",
      section: THIS_COMPUTER,
      label: "settings.rows.audioOutput.label",
      description: "settings.rows.audioOutput.description",
      keywords: "settings.rows.audioOutput.keywords",
      control: {
        kind: "custom",
        render: (ctx, controlId) => (
          <DeviceSelect
            ctx={ctx}
            controlId={controlId}
            prefKey="audio.output_device"
            which="outputs"
            name={ctx.t("settings.rows.audioOutput.label")}
          />
        ),
      },
      applies: "engine",
    },
    {
      id: "audio.buffer",
      key: "audio.buffer",
      section: THIS_COMPUTER,
      label: "settings.rows.audioBuffer.label",
      description: "settings.rows.audioBuffer.description",
      keywords: "settings.rows.audioBuffer.keywords",
      control: { kind: "select", options: bufferOptions },
      applies: "engine",
    },
    {
      id: "audio.input_device",
      key: "audio.input_device",
      section: THIS_COMPUTER,
      label: "settings.rows.audioInput.label",
      description: "settings.rows.audioInput.description",
      keywords: "settings.rows.audioInput.keywords",
      control: {
        kind: "custom",
        render: (ctx, controlId) => (
          <DeviceSelect
            ctx={ctx}
            controlId={controlId}
            prefKey="audio.input_device"
            which="devices"
            name={ctx.t("settings.rows.audioInput.label")}
          />
        ),
      },
      applies: "engine",
    },
    {
      id: "audio.latency",
      key: "audio.latency",
      section: THIS_COMPUTER,
      label: "settings.rows.audioLatency.label",
      description: "settings.rows.audioLatency.description",
      keywords: "settings.rows.audioLatency.keywords",
      control: {
        kind: "number",
        min: 0,
        max: AUDIO_LATENCY_MAX_MS,
        unit: "settings.rows.audioLatency.unit",
      },
      applies: "engine",
    },
    {
      id: "audio.count_in",
      key: "audio.count_in",
      section: PREFERENCES,
      label: "settings.rows.countIn.label",
      description: "settings.rows.countIn.description",
      keywords: "settings.rows.countIn.keywords",
      control: { kind: "segmented", options: countInOptions },
    },
    {
      id: "audio.loudness_target",
      key: "audio.loudness_target",
      section: PREFERENCES,
      label: "settings.rows.loudnessTarget.label",
      description: "settings.rows.loudnessTarget.description",
      keywords: "settings.rows.loudnessTarget.keywords",
      control: {
        kind: "custom",
        render: (ctx, controlId) => <LoudnessTarget ctx={ctx} controlId={controlId} />,
      },
    },
  ],
};

/** The keys the engine is sent (the rest are the editor's own). */
export const AUDIO_ENGINE_KEYS: readonly PreferenceKey[] = [
  "audio.output_device",
  "audio.buffer",
  "audio.input_device",
  "audio.latency",
];

export const AUDIO_PAGES: readonly SettingsPageDef[] = [audio];

/** Registers the page of this work package (idempotent). */
export function registerAudioPages(): void {
  for (const page of AUDIO_PAGES) registerSettingsPage(page);
}
registerAudioPages();
