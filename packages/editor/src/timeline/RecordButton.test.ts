// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2E.04: the timeline toolbar's record button, its 3-2-1 countdown and its level meter. The
// button goes through the host (which sends the commands); everything it shows comes from the
// `audio.recording` events the engine sends while a take runs.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { AudioRecording } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { act, cleanup, render, screen } from "@testing-library/react";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n/index.ts";
import { prefsStore } from "../prefs/prefsStore.ts";
import { recordingStore } from "../state/recordingStore.ts";
import type { TimelineHost } from "./host.ts";
import { RecordButton } from "./RecordButton.tsx";
import { levelPercent } from "./recordingDisplay.ts";

afterEach(() => {
  cleanup();
  act(() => {
    recordingStore.setState({ live: null, busy: false });
  });
});

function event(over: Partial<AudioRecording> = {}): AudioRecording {
  return {
    state: "recording",
    level: [null, null],
    at: 0,
    duration: 0,
    device: "Built-in Microphone",
    ...over,
  } as AudioRecording;
}

function mount(live = true) {
  const host = {
    startVoiceover: vi.fn(),
    stopVoiceover: vi.fn(),
  } as unknown as TimelineHost;
  render(h(I18nextProvider, { i18n }, h(RecordButton, { host, live })));
  return host;
}

const button = () => screen.getByRole("button", { name: /^(Record a voiceover|Stop recording)/ });

describe("the record button", () => {
  it("starts a take with the default count-in and stops the one that runs", () => {
    const host = mount();
    expect(button().getAttribute("aria-pressed")).toBe("false");
    act(() => button().click());
    // Settings > Audio's count-in: three seconds unless the person chose another.
    expect(host.startVoiceover).toHaveBeenCalledWith(3);
    // The engine's first event turns the button into Stop.
    act(() => recordingStore.getState().apply(event({ state: "count_in" })));
    expect(button().getAttribute("aria-pressed")).toBe("true");
    // Stopped while it still counts in: the take is thrown away, since nothing was written.
    act(() => button().click());
    expect(host.stopVoiceover).toHaveBeenCalledWith(true);
    expect(host.startVoiceover).toHaveBeenCalledTimes(1);
  });

  it("counts in as long as Settings > Audio says, and not at all when it says off", () => {
    const before = prefsStore.getState().values;
    try {
      for (const seconds of [5, 1, 0] as const) {
        prefsStore.setState({ values: { ...before, "audio.count_in": seconds } });
        const host = mount();
        act(() => button().click());
        expect(host.startVoiceover).toHaveBeenCalledWith(seconds);
        cleanup();
      }
    } finally {
      prefsStore.setState({ values: before });
    }
  });

  it("keeps the take when it is stopped after the count-in", () => {
    const host = mount();
    act(() => recordingStore.getState().apply(event()));
    act(() => button().click());
    expect(host.stopVoiceover).toHaveBeenCalledWith(false);
  });

  it("is off without a sequence and while a start or stop is in flight", () => {
    mount(false);
    expect((button() as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    mount();
    expect((button() as HTMLButtonElement).disabled).toBe(false);
    act(() => recordingStore.getState().setBusy(true));
    expect((button() as HTMLButtonElement).disabled).toBe(true);
  });

  it("counts 3, 2, 1 while the count-in runs and then shows the level and the length", () => {
    mount();
    expect(screen.queryByRole("status")).toBe(null);
    expect(screen.queryByRole("progressbar")).toBe(null);
    for (const left of [3, 2, 1]) {
      act(() =>
        recordingStore
          .getState()
          .apply(event({ state: "count_in", count_in_left: left * FLICKS_PER_SECOND })),
      );
      // The number comes with a word and an icon, not the danger colour alone.
      const status = screen.getByRole("status");
      expect(status.textContent?.trim()).toBe(`Recording starts in ${left}`);
      expect(status.querySelector("svg")?.getAttribute("data-icon")).toBe("mic");
      expect(status.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    }
    // Nothing of the take is on the meter yet: the countdown is the whole status.
    expect(screen.queryByRole("progressbar")).toBe(null);
    act(() =>
      recordingStore.getState().apply(event({ level: [-3, -6], duration: 65 * FLICKS_PER_SECOND })),
    );
    expect(screen.queryByRole("status")).toBe(null);
    const meter = screen.getByRole("progressbar", { name: "Input level" });
    expect(meter.getAttribute("aria-valuenow")).toBe("95");
    expect(screen.getByRole("timer", { name: "Recorded so far" }).textContent).toBe("1:05");
  });

  it("says so when the microphone stops, and the take can still be placed", () => {
    const host = mount();
    act(() => recordingStore.getState().apply(event({ state: "interrupted" })));
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toBe("The microphone stopped");
    // The words come with an icon, so the warning colour is not the only sign.
    expect(alert.querySelector("svg")?.getAttribute("data-icon")).toBe("triangle-alert");
    expect(button().getAttribute("aria-pressed")).toBe("true");
    act(() => button().click());
    expect(host.stopVoiceover).toHaveBeenCalledTimes(1);
  });

  it("goes idle when the take ends", () => {
    mount();
    act(() => recordingStore.getState().apply(event()));
    expect(button().getAttribute("aria-pressed")).toBe("true");
    act(() => recordingStore.getState().apply(event({ state: "stopped" })));
    expect(button().getAttribute("aria-pressed")).toBe("false");
    expect(screen.queryByRole("progressbar")).toBe(null);
  });
});

describe("the input meter's zones", () => {
  const css = readFileSync(join(import.meta.dirname, "../app.css"), "utf8");
  const fill = css.slice(css.indexOf(".cw-record__meter .cw-bar__fill"));
  const stops = (token: string): number[] =>
    [...fill.matchAll(new RegExp(String.raw`var\(--${token}\) (\d+)%? (\d+)%`, "g"))]
      .slice(0, 1)
      .flatMap((m) => [Number(m[1]), Number(m[2])]);
  const level = (db: number): number => levelPercent(event({ level: [db, null] }));

  it("switches from safe to hot at -18 dBFS and from hot to over at -6 dBFS", () => {
    // The scale is -60 to 0 dBFS, linear: -18 is 70 % of the bar and -6 is 90 %.
    expect(level(-18)).toBe(70);
    expect(level(-6)).toBe(90);
    expect(level(-60)).toBe(0);
    expect(level(0)).toBe(100);
    expect(stops("meter-safe")).toEqual([0, 70]);
    expect(stops("meter-hot")).toEqual([70, 90]);
    expect(stops("meter-over")).toEqual([90, 100]);
  });
});
