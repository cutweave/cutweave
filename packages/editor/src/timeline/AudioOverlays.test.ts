// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2E.05: the fade handles, the volume line and the normalize badge laid over the timeline, with
// the pointer and the keys, against a fake engine. Each one has a name, a drag is one gesture
// transaction, a drag back to where it began is cancelled, and a locked track cannot be dragged.
import type { Project } from "@cutweave/protocol";
import { TooltipProvider } from "@cutweave/ui";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { i18n } from "../i18n/index.ts";
import { normalizeLedger, recordNormalize } from "../mixer/normalizeLedger.ts";
import { docStore } from "../state/docStore.ts";
import { initialViewState, viewStore } from "../state/viewStore.ts";
import { voiceEffectStore } from "../state/voiceEffectStore.ts";
import { createFakeEngine, type FakeEngine } from "../testing/fakeEngine.ts";
import { FLICKS, sampleProject, sec } from "../testing/fixtures.ts";
import { AudioOverlays } from "./AudioOverlays.tsx";
import type { TimelineHost } from "./host.ts";

let engine: FakeEngine;

// The clip is 4 s long and drawn 400 px wide at x = 100: 100 px a second.
const RECT = { x: 100, y: 20, w: 400, h: 60 };
const host = { itemRect: () => RECT } as unknown as TimelineHost;

const load = (project: Project): void =>
  docStore.getState().resync({ rev: 1, committed_rev: 1, project });

const select = (): void => {
  viewStore.setState({ selection: [{ kind: "item", id: "itm_a" }] } as never);
};

function mount() {
  render(
    h(I18nextProvider, { i18n }, h(TooltipProvider, null, h(AudioOverlays, { controller: host }))),
  );
}

const press = (el: Element, x: number, y = 0): void => {
  fireEvent.pointerDown(el, { pointerId: 1, button: 0, clientX: x, clientY: y });
};
const move = (el: Element, x: number, y = 0): void => {
  fireEvent.pointerMove(el, { pointerId: 1, clientX: x, clientY: y });
};
const release = (el: Element, x: number, y = 0): void => {
  fireEvent.pointerUp(el, { pointerId: 1, clientX: x, clientY: y });
};

beforeEach(() => {
  viewStore.setState({ ...initialViewState, layouts: {} });
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
  normalizeLedger.setState({ notes: new Map() });
  voiceEffectStore.getState().clear();
  engine = createFakeEngine();
  engine.install();
  load(sampleProject());
  select();
});

afterEach(() => {
  cleanup();
  engine.uninstall();
});

describe("the controls of a selected audio clip", () => {
  it("names the fade handles and the volume line", () => {
    mount();
    expect(screen.getByRole("slider", { name: "Fade in of itm_a" })).toBeTruthy();
    expect(screen.getByRole("slider", { name: "Fade out of itm_a" })).toBeTruthy();
    expect(screen.getByRole("slider", { name: "Volume of itm_a" })).toBeTruthy();
  });

  it("makes the handles and the line context-menu surfaces", () => {
    mount();
    expect(
      screen.getByRole("slider", { name: "Fade in of itm_a" }).getAttribute("data-context-surface"),
    ).toBe("audio.fade");
    expect(
      screen.getByRole("slider", { name: "Volume of itm_a" }).getAttribute("data-context-surface"),
    ).toBe("audio.volume");
  });

  it("shows nothing on a picture clip or when nothing is selected", () => {
    viewStore.setState({ selection: [{ kind: "item", id: "itm_v" }] } as never);
    mount();
    expect(screen.queryByRole("slider")).toBeNull();
  });

  it("makes the fade one transaction: a drag to one second is a fade in of one second", async () => {
    mount();
    const handle = screen.getByRole("slider", { name: "Fade in of itm_a" });
    press(handle, 100);
    move(handle, 150);
    move(handle, 200);
    release(handle, 200);
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect(engine.names()[0]).toBe("edit.begin_tx");
    expect(engine.calls[0]?.input).toMatchObject({ kind: "gesture", label: "Change fade in" });
    const sets = engine.calls.filter((c) => c.name === "audio.set_fade");
    expect(sets.length).toBeGreaterThan(0);
    const last = sets.at(-1)?.input as { item: string; in: number };
    expect(last.item).toBe("itm_a");
    expect(Math.abs(last.in - FLICKS)).toBeLessThanOrEqual(FLICKS / 30);
    expect(engine.names().filter((n) => n === "edit.commit_tx")).toHaveLength(1);
  });

  it("commits nothing when the handle is dragged back to where it began", async () => {
    mount();
    const handle = screen.getByRole("slider", { name: "Fade in of itm_a" });
    press(handle, 100);
    move(handle, 180);
    await waitFor(() => expect(engine.names()).toContain("audio.set_fade"));
    move(handle, 100);
    release(handle, 100);
    await waitFor(() => expect(engine.names()).toContain("edit.cancel_tx"));
    expect(engine.names()).not.toContain("edit.commit_tx");
  });

  it("opens nothing for a click on a handle", async () => {
    mount();
    const handle = screen.getByRole("slider", { name: "Fade out of itm_a" });
    press(handle, 500);
    release(handle, 500);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(engine.names()).toEqual([]);
  });

  it("rolls a fade back on Esc", async () => {
    mount();
    const handle = screen.getByRole("slider", { name: "Fade in of itm_a" });
    press(handle, 100);
    move(handle, 200);
    await waitFor(() => expect(engine.names()).toContain("audio.set_fade"));
    fireEvent.keyDown(handle, { key: "Escape" });
    await waitFor(() => expect(engine.names()).toContain("edit.cancel_tx"));
    expect(engine.names()).not.toContain("edit.commit_tx");
  });

  it("turns a flat volume line into two keys when it is dragged, in one transaction", async () => {
    mount();
    const line = screen.getByRole("slider", { name: "Volume of itm_a" });
    press(line, 300, 40);
    move(line, 300, 25);
    release(line, 300, 25);
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    const set = engine.calls.filter((c) => c.name === "keyframe.set").at(-1)?.input as {
      item: string;
      prop: string;
      replace: boolean;
      keys: { t: number; value: number }[];
    };
    expect(set.prop).toBe("audio_gain");
    expect(set.replace).toBe(true);
    expect(set.keys).toHaveLength(2);
    expect(set.keys[0]?.t).toBe(0);
    expect(set.keys[0]?.value).toBeGreaterThan(0);
    expect(set.keys[1]?.value).toBe(set.keys[0]?.value);
    expect(engine.names().filter((n) => n === "edit.begin_tx")).toHaveLength(1);
  });

  it("takes a key off with Delete and moves it a frame with the arrows", async () => {
    load(
      sampleProject({
        itm_a: {
          audio: {
            gain: {
              keyframes: [
                { t: 0, value: -6, interp: { kind: "linear" } },
                { t: sec(2), value: 0, interp: { kind: "linear" } },
              ],
            },
            pan: 0,
          },
        },
      }),
    );
    mount();
    const second = screen.getByRole("slider", { name: "Volume point 2 of 2, itm_a" });
    expect(second.getAttribute("aria-valuetext")).toBe("0.0\u202fdB");
    fireEvent.keyDown(second, { key: "ArrowRight" });
    await waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    const moved = engine.calls.find((c) => c.name === "keyframe.set")?.input as {
      keys: { t: number }[];
    };
    expect(moved.keys[1]?.t).toBe(sec(2) + FLICKS / 30);
    engine.calls.length = 0;
    fireEvent.keyDown(second, { key: "Delete" });
    await waitFor(() => expect(engine.names()).toContain("keyframe.delete"));
    expect(engine.calls.find((c) => c.name === "keyframe.delete")?.input).toMatchObject({
      item: "itm_a",
      keys: [{ prop: "audio_gain", t: sec(2) }],
    });
  });

  it("does not start a drag on a locked track", async () => {
    const project = sampleProject();
    const tracks = (
      Object.values(project.sequences)[0] as unknown as { tracks: Record<string, object> }
    ).tracks;
    tracks.trk_a = { ...tracks.trk_a, locked: true };
    load(project);
    mount();
    const handle = screen.getByRole("slider", { name: "Fade in of itm_a" });
    expect(handle.getAttribute("aria-disabled")).toBe("true");
    press(handle, 100);
    move(handle, 200);
    release(handle, 200);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(engine.names()).toEqual([]);
  });
});

describe("the normalize badge", () => {
  const answer = (gain: number, limited: boolean) =>
    ({
      mode: "gain_per_clip",
      target_lufs: -14,
      ceiling_dbtp: -1,
      items: [
        {
          item: "itm_a",
          measured_lufs: -20,
          true_peak_dbtp: -3,
          gain_db: gain,
          resulting_lufs: limited ? -15 : -14,
          limited,
          skipped: null,
        },
      ],
      master: null,
      limited,
    }) as never;

  it("says Normalized, or Limited with the word, while the volume is what normalize set", () => {
    viewStore.setState({ selection: [] } as never);
    load(sampleProject({ itm_a: { audio: { gain: 6, pan: 0 } } }));
    mount();
    expect(screen.queryByText("Limited")).toBeNull();
    act(() => recordNormalize(answer(6, true)));
    expect(screen.getByText("Limited")).toBeTruthy();
    act(() => recordNormalize(answer(6, false)));
    expect(screen.getByText("Normalized")).toBeTruthy();
  });

  it("says on the badge that it is a hint for this session and will not survive a restart", () => {
    viewStore.setState({ selection: [] } as never);
    load(sampleProject({ itm_a: { audio: { gain: 6, pan: 0 } } }));
    mount();
    act(() => recordNormalize(answer(6, false)));
    const tip = screen.getByText("Normalized").closest("[title]")?.getAttribute("title") ?? "";
    expect(tip).toContain("this editing session");
    expect(tip).toContain("gone after a restart");
    expect(tip).toContain("keeps its gain");
  });

  it("goes when the volume is changed afterwards", () => {
    viewStore.setState({ selection: [] } as never);
    load(sampleProject({ itm_a: { audio: { gain: 6, pan: 0 } } }));
    mount();
    act(() => recordNormalize(answer(6, false)));
    expect(screen.getByText("Normalized")).toBeTruthy();
    act(() => load(sampleProject({ itm_a: { audio: { gain: 2, pan: 0 } } })));
    expect(screen.queryByText("Normalized")).toBeNull();
  });
});

describe("the voice effect badge", () => {
  it("says the effect is being prepared while the engine lists the clip, and goes when it is done", () => {
    viewStore.setState({ selection: [] } as never);
    load(sampleProject());
    mount();
    expect(screen.queryByText("Preparing voice effect")).toBeNull();
    act(() => voiceEffectStore.getState().apply({ pending: ["itm_a"] }));
    expect(screen.getByText("Preparing voice effect")).toBeTruthy();
    // Another clip's effect does not mark this one.
    act(() => voiceEffectStore.getState().apply({ pending: ["itm_other"] }));
    expect(screen.queryByText("Preparing voice effect")).toBeNull();
    act(() => voiceEffectStore.getState().apply({ pending: ["itm_a"] }));
    act(() => voiceEffectStore.getState().apply({ pending: [] }));
    expect(screen.queryByText("Preparing voice effect")).toBeNull();
  });

  it("ignores an event it does not understand and forgets everything on clear", () => {
    voiceEffectStore.getState().apply({ pending: ["itm_a"] });
    voiceEffectStore.getState().apply({ nonsense: true });
    expect([...voiceEffectStore.getState().pending]).toEqual(["itm_a"]);
    voiceEffectStore.getState().clear();
    expect(voiceEffectStore.getState().pending.size).toBe(0);
  });
});
