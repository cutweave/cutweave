// SPDX-License-Identifier: GPL-3.0-or-later
// Settings > Audio (WP-2E.08): the page sits after Playback, its rows are the catalog's, found by
// what people type, and a saved device that is not plugged in stays chosen and says so.
import {
  AUDIO_BUFFER_CHOICES,
  COUNT_IN_CHOICES,
  defaultPreferences,
  LOUDNESS_PRESETS,
  PREFERENCES,
  validatePreference,
} from "@cutweave/preferences";
import { describe, expect, it } from "vitest";
import { i18n, type TKey } from "../i18n/index.ts";
import { deviceChoices } from "./audioDevices.ts";
import "./core.ts";
import "./featurePages.tsx";
import { pageKeys, settingsPages } from "./registry.ts";
import { searchSettings } from "./search.ts";

const t = (key: TKey): string => i18n.t(key) as unknown as string;
const find = (query: string) =>
  searchSettings(settingsPages(), query, t).flatMap((m) => m.rows.map((r) => r.row.id));

describe("Settings > Audio", () => {
  const page = settingsPages().find((p) => p.id === "audio");

  it("is the page after Playback, in Preferences", () => {
    const ids = settingsPages().map((p) => p.id);
    expect(ids.indexOf("audio")).toBe(ids.indexOf("playback") + 1);
    expect(t(page?.title as TKey)).toBe("Audio");
    expect(page?.group).toBe("preferences");
  });

  it("has This computer's rows, then the preferences, each on its key", () => {
    expect(pageKeys(page as NonNullable<typeof page>)).toEqual([
      "audio.output_device",
      "audio.buffer",
      "audio.input_device",
      "audio.latency",
      "audio.count_in",
      "audio.loudness_target",
    ]);
    const sections = (page?.rows ?? []).map((r) => t(r.section as TKey));
    expect(sections).toEqual([
      "This computer",
      "This computer",
      "This computer",
      "This computer",
      "Preferences",
      "Preferences",
    ]);
  });

  it("keeps the devices on this computer and the count-in and the target with the person", () => {
    for (const key of [
      "audio.output_device",
      "audio.buffer",
      "audio.input_device",
      "audio.latency",
    ] as const) {
      expect(PREFERENCES[key].scope).toBe("machine");
    }
    for (const key of ["audio.count_in", "audio.loudness_target"] as const) {
      expect(PREFERENCES[key].scope).toBe("app");
    }
  });

  it("starts as the work package says", () => {
    const values = defaultPreferences();
    expect(values["audio.output_device"]).toBe("");
    expect(values["audio.input_device"]).toBe("");
    expect(values["audio.buffer"]).toBe(0);
    expect(values["audio.latency"]).toBe(0);
    expect(values["audio.count_in"]).toBe(3);
    expect(values["audio.loudness_target"]).toBe(-14);
  });

  it("takes the buffers, the count-ins and the loudness targets it offers, and not others", () => {
    for (const buffer of AUDIO_BUFFER_CHOICES) {
      expect(validatePreference("audio.buffer", buffer).ok).toBe(true);
    }
    expect(validatePreference("audio.buffer", 300).ok).toBe(false);
    for (const seconds of COUNT_IN_CHOICES) {
      expect(validatePreference("audio.count_in", seconds).ok).toBe(true);
    }
    expect(validatePreference("audio.count_in", 2).ok).toBe(false);
    for (const lufs of LOUDNESS_PRESETS) {
      expect(validatePreference("audio.loudness_target", lufs).ok).toBe(true);
    }
    expect(validatePreference("audio.loudness_target", -18).ok).toBe(true);
    expect(validatePreference("audio.loudness_target", -70).ok).toBe(false);
    expect(validatePreference("audio.loudness_target", 0).ok).toBe(false);
    expect(validatePreference("audio.latency", 1001).ok).toBe(false);
    expect(validatePreference("audio.latency", 20).ok).toBe(true);
  });

  it("is found by the words people use", () => {
    expect(find("headphones")).toContain("audio.output_device");
    expect(find("microphone")).toContain("audio.input_device");
    expect(find("lufs")).toContain("audio.loudness_target");
    expect(find("countdown")).toContain("audio.count_in");
    expect(find("crackle")).toContain("audio.buffer");
    expect(find("out of sync")).toContain("audio.latency");
  });
});

describe("a saved device that is not there", () => {
  const listed = [
    { id: "spk", name: "Speakers", default: true },
    { id: "hp", name: "Headphones", default: false },
  ];

  it("stays chosen, and is offered as not connected, rather than being replaced", () => {
    expect(deviceChoices(listed, "usb-dac").missing).toBe("usb-dac");
    expect(deviceChoices(listed, "hp").missing).toBeNull();
    expect(deviceChoices(listed, "Headphones").missing).toBeNull();
    expect(deviceChoices(listed, "").missing).toBeNull();
    expect(deviceChoices(listed, "hp").choices.map((c) => c.name)).toEqual([
      "Speakers",
      "Headphones",
    ]);
  });

  it("says which one is the system default", () => {
    expect(deviceChoices(listed, "").choices.find((c) => c.isDefault)?.name).toBe("Speakers");
  });
});
