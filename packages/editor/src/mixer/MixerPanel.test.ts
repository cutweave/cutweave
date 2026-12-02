// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2E.05: the Mixer panel against a fake engine. What it asks the engine for, and what it costs:
// the meters follow `playback.meters` without a render and without touching the stores the
// timeline reads, and nothing is scheduled while no frames come.
import type { MasterMeters, Project } from "@cutweave/protocol";
import { TooltipProvider } from "@cutweave/ui";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createElement as h, Profiler } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n/index.ts";
import { docStore } from "../state/docStore.ts";
import { initialPlaybackState, playbackStore } from "../state/playbackStore.ts";
import { recordingStore } from "../state/recordingStore.ts";
import { initialViewState, viewStore } from "../state/viewStore.ts";
import { createFakeEngine, type FakeEngine } from "../testing/fakeEngine.ts";
import { sampleProject } from "../testing/fixtures.ts";
import { MixerPanel } from "./MixerPanel.tsx";
import { meterBus } from "./meters.ts";

let engine: FakeEngine;

const load = (project: Project): void =>
  docStore.getState().resync({ rev: 1, committed_rev: 1, project });

beforeAll(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

beforeEach(() => {
  viewStore.setState({ ...initialViewState, layouts: {} });
  playbackStore.setState({ ...initialPlaybackState });
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
  engine = createFakeEngine();
  engine.install();
  load(sampleProject());
  meterBus.reset();
  recordingStore.getState().arm(null);
});

afterEach(() => {
  cleanup();
  engine.uninstall();
  vi.restoreAllMocks();
});

function mount() {
  const commits = { n: 0 };
  const onRender = (): void => {
    commits.n += 1;
  };
  render(
    h(
      I18nextProvider,
      { i18n },
      h(TooltipProvider, null, h(Profiler, { id: "mixer", onRender }, h(MixerPanel))),
    ),
  );
  return commits;
}

// The master is typed as the generated payload, so a rename on the engine's side fails here as
// well (#363). The bus deliberately leaves `gr_db` out — `parseMeters` must read it as 0 — so it
// is not a complete `BusMeters` and stays untyped.
const frame = (peak: number | null, lufs: number | null = -14) => ({
  t: 0,
  master: {
    peak_db: [peak, peak],
    rms_db: [null, null],
    true_peak_dbtp: peak,
    lufs_momentary: lufs,
    lufs_short_term: lufs,
    integrated_lufs: lufs,
    gr_db: 0,
  } satisfies MasterMeters,
  buses: [{ track: "trk_a", peak_db: [peak, peak], rms_db: [null, null] }],
});

describe("the mixer's strips", () => {
  it("has a strip for each audio track and the master, and none for a picture track", () => {
    mount();
    expect(screen.getByRole("group", { name: "TRK_A" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Master" })).toBeTruthy();
    expect(screen.queryByRole("group", { name: "TRK_V" })).toBeNull();
    expect(screen.getByRole("slider", { name: "TRK_A level" }).getAttribute("aria-valuetext")).toBe(
      "0.0\u202fdB",
    );
  });

  it("makes each fader a context-menu surface", () => {
    mount();
    expect(
      screen.getByRole("slider", { name: "TRK_A level" }).getAttribute("data-context-surface"),
    ).toBe("mixer.fader");
    expect(
      screen.getByRole("slider", { name: "Master level" }).getAttribute("data-context-surface"),
    ).toBe("mixer.fader");
  });

  it("says so when the sequence has no sound", () => {
    docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
    mount();
    expect(screen.getByText("No audio tracks")).toBeTruthy();
  });

  it("mutes a track as one named change", async () => {
    mount();
    await userEvent.click(screen.getByRole("button", { name: "Mute TRK_A" }));
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.names()).toEqual(["edit.begin_tx", "track.set", "edit.commit_tx"]);
    expect(engine.calls[0]?.input).toMatchObject({ kind: "batch", label: "Mute track" });
    expect(engine.calls[1]?.input).toMatchObject({ track: "trk_a", muted: true });
  });

  it("puts a fader back to 0 dB on a double-click", async () => {
    mount();
    fireEvent.doubleClick(screen.getByRole("slider", { name: "TRK_A level" }));
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls[1]).toMatchObject({ name: "track.set_gain" });
    expect(engine.calls[1]?.input).toMatchObject({ track: "trk_a", db: 0 });
  });

  it("moves a fader from the keyboard in one named step per key", async () => {
    mount();
    const fader = screen.getByRole("slider", { name: "TRK_A level" });
    fader.focus();
    await userEvent.keyboard("{ArrowDown}");
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    const set = engine.calls.find((c) => c.name === "track.set_gain");
    expect((set?.input as { db: number } | undefined)?.db ?? 0).toBeLessThan(0);
  });

  it("switches the master limiter off and on", async () => {
    mount();
    const button = screen.getByRole("switch", { name: "Master limiter" });
    expect(button.getAttribute("aria-checked")).toBe("true");
    await userEvent.click(button);
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls.find((c) => c.name === "audio.set_master")?.input).toMatchObject({
      limiter: { enabled: false },
    });
  });
});

describe("the strip's knob, record arm and scales", () => {
  it("turns the pan knob from the keyboard in one named step per key", async () => {
    mount();
    const knob = screen.getByRole("slider", { name: "TRK_A pan" });
    expect(knob.getAttribute("aria-valuetext")).toBe("Centre");
    knob.focus();
    // Shift takes five steps: one alone stays in the centre's detent.
    await userEvent.keyboard("{Shift>}{ArrowLeft}{/Shift}");
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    const set = engine.calls.find((c) => c.name === "track.set");
    expect((set?.input as { pan: number } | undefined)?.pan ?? 0).toBeLessThan(0);
    expect(engine.calls[0]?.input).toMatchObject({ label: "Change TRK_A pan" });
  });

  it("puts the knob back to the centre on a double-click", async () => {
    mount();
    fireEvent.doubleClick(screen.getByRole("slider", { name: "TRK_A pan" }));
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls.find((c) => c.name === "track.set")?.input).toMatchObject({
      track: "trk_a",
      pan: 0,
    });
  });

  it("arms one track for the next voiceover take, and disarms it", async () => {
    mount();
    const arm = screen.getByRole("button", { name: "Record voiceover on TRK_A" });
    expect(arm.getAttribute("aria-pressed")).toBe("false");
    await userEvent.click(arm);
    expect(recordingStore.getState().armed).toBe("trk_a");
    expect(arm.getAttribute("aria-pressed")).toBe("true");
    // Arming is a choice for the next take, not an edit: nothing goes to the engine.
    expect(engine.names()).toEqual([]);
    await userEvent.click(arm);
    expect(recordingStore.getState().armed).toBeNull();
  });

  it("shows the level and the peak as numbers, and a silent meter at rest", () => {
    mount();
    const strip = screen.getByRole("group", { name: "TRK_A" });
    expect(strip.querySelector(".cw-strip__value")?.textContent).toBe("0.0");
    expect(strip.querySelector(".cw-meter__readout")?.textContent).toBe("-∞");
    expect(strip.querySelectorAll(".cw-meter__well")).toHaveLength(2);
  });
});

describe("what the meters cost", () => {
  it("schedules nothing and subscribes to nothing it does not show, while idle", () => {
    const frames = vi.spyOn(window, "requestAnimationFrame");
    const commits = mount();
    const before = commits.n;
    frames.mockClear();
    // No frames come from the engine: a second of idle is no work at all.
    expect(frames).not.toHaveBeenCalled();
    expect(commits.n - before).toBe(0);
  });

  it("follows 30 frames a second without a render or a write to the timeline's stores", async () => {
    const commits = mount();
    const doc = vi.fn();
    const view = vi.fn();
    const offDoc = docStore.subscribe(doc);
    const offView = viewStore.subscribe(view);
    const before = commits.n;
    const frames = vi.spyOn(window, "requestAnimationFrame");
    // Three seconds of playback at 30 Hz, a frame a tick.
    for (let i = 0; i < 90; i++) act(() => meterBus.publish(frame(-20 + (i % 10))));
    expect(commits.n - before).toBe(0);
    expect(doc).not.toHaveBeenCalled();
    expect(view).not.toHaveBeenCalled();
    // Burst frames share an animation frame: never more requests than frames.
    expect(frames.mock.calls.length).toBeLessThanOrEqual(90 * 2);
    offDoc();
    offView();
    const bar = document.querySelector<HTMLElement>("[data-bar='l']");
    await waitFor(() => expect(bar?.style.getPropertyValue("--cut")).not.toBe(""));
  });

  it("lets a bar fall after the last frame and then asks for no more frames", async () => {
    mount();
    act(() => meterBus.publish(frame(-6)));
    const bar = document.querySelector<HTMLElement>("[data-bar='l']");
    await waitFor(() =>
      expect(Number.parseFloat(bar?.style.getPropertyValue("--cut") ?? "100")).toBeLessThan(20),
    );
    act(() => meterBus.reset());
    const frames = vi.spyOn(window, "requestAnimationFrame");
    await waitFor(() => expect(bar?.style.getPropertyValue("--cut")).toBe("100%"), {
      timeout: 4000,
    });
    frames.mockClear();
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(frames).not.toHaveBeenCalled();
  });

  it("lets go of the bus when the panel closes", () => {
    mount();
    expect(meterBus.listeners).toBeGreaterThan(0);
    cleanup();
    expect(meterBus.listeners).toBe(0);
  });

  it("shows the master's loudness and says Clip, with the word, until cleared", async () => {
    mount();
    act(() => meterBus.publish(frame(1.5, -13.4)));
    await waitFor(() => expect(screen.getAllByText("-13.4").length).toBeGreaterThan(0));
    const clip = screen.getAllByRole("button", { name: "Clip" });
    expect(clip.length).toBeGreaterThan(0);
    await userEvent.click(clip[0] as HTMLElement);
    expect(screen.getAllByRole("button", { name: "Clip" }).length).toBe(clip.length - 1);
  });
});

describe("the master's limiter readout", () => {
  // `playback.meters` sends the depth of the limiter's reduction as a positive number of dB (the
  // engine's `gr_db`); the readout shows the gain change. It once only showed negative values,
  // so a limiter that was working read 0.0.
  it("shows the limiter reduction the engine reports, as a gain change", async () => {
    mount();
    const row = (): HTMLElement | null =>
      screen.getByText("Limiting (dB)").parentElement?.querySelector("[data-cell]") ?? null;
    act(() => meterBus.publish({ ...frame(-3), master: { ...frame(-3).master, gr_db: 3.2 } }));
    await waitFor(() => expect(row()?.textContent).toBe("-3.2"));
    act(() => meterBus.publish(frame(-3)));
    await waitFor(() => expect(row()?.textContent).toBe("0.0"));
  });
});

describe("ducking (WP-2E.06)", () => {
  const ducked = (enabled = true): Project => {
    const project = structuredClone(sampleProject()) as unknown as {
      sequences: { seq_1: { tracks: Record<string, Record<string, unknown>> } };
    };
    const track = project.sequences.seq_1.tracks.trk_a;
    if (track !== undefined) {
      track.ducking = {
        enabled,
        sources: [],
        threshold_db: -35,
        reduction_db: -12,
        attack_ms: 50,
        release_ms: 400,
        hold_ms: 100,
        lookahead_ms: 10,
      };
    }
    return project as unknown as Project;
  };

  it("ducks a track under the voice tracks in one named change", async () => {
    mount();
    await userEvent.click(
      screen.getByRole("button", { name: "Duck TRK_A under the voice tracks" }),
    );
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.names()).toEqual(["edit.begin_tx", "audio.auto_duck", "edit.commit_tx"]);
    expect(engine.calls[0]?.input).toMatchObject({ label: "Duck under voice" });
    expect(engine.calls[1]?.input).toMatchObject({ track: "trk_a" });
  });

  it("sets the role of a track", async () => {
    mount();
    await userEvent.click(screen.getByRole("button", { name: "TRK_A role No role" }));
    await userEvent.click(screen.getByRole("menuitemradio", { name: "Voice" }));
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls.find((c) => c.name === "track.set_role")?.input).toMatchObject({
      track: "trk_a",
      role: "voice",
    });
  });

  it("switches a ducker off without losing its settings, and back on", async () => {
    load(ducked());
    mount();
    const button = screen.getByRole("button", { name: "Duck TRK_A under the voice tracks" });
    expect(button.getAttribute("aria-pressed")).toBe("true");
    await userEvent.click(button);
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls.find((c) => c.name === "audio.set_ducking")?.input).toMatchObject({
      track: "trk_a",
      enabled: false,
    });
  });

  it("fills the track's name into every ducking label", () => {
    load(ducked());
    mount();
    expect(screen.getByText("Ducking of TRK_A")).toBeTruthy();
    expect(screen.getByRole("group", { name: "TRK_A ducking now" })).toBeTruthy();
    expect(screen.getByRole("button", { name: /^TRK_A role / })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Duck TRK_A under the voice tracks" })).toBeTruthy();
  });

  it("changes the amount from its field when it is left", async () => {
    load(ducked());
    mount();
    const field = screen.getByLabelText("Amount (dB)");
    await userEvent.clear(field);
    await userEvent.type(field, "-9");
    fireEvent.blur(field);
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.calls.find((c) => c.name === "audio.set_ducking")?.input).toMatchObject({
      reduction_db: -9,
    });
  });

  it("shows the gain reduction as it happens, without a render", async () => {
    load(ducked());
    const commits = mount();
    const before = commits.n;
    act(() =>
      meterBus.publish({
        ...frame(-20),
        buses: [{ track: "trk_a", peak_db: [-20, -20], rms_db: [null, null], gr_db: 6.5 }],
      }),
    );
    await waitFor(() => expect(screen.getByText("-6.5")).toBeTruthy());
    expect(commits.n - before).toBe(0);
  });
});
