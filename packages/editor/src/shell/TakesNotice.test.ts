// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// Issue #380, ADR-0060: the notice that offers the voiceover takes a crash left behind, and its
// two answers. Which takes are offered when is `media/takes.test.ts`.
import type { OrphanedTake } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { ToastProvider } from "@cutweave/ui";
import { act, cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { engineStore, initialEngineState } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { createTakesStore } from "../media/takes.ts";
import { toastStore } from "../state/toastStore.ts";
import { TakesNotice } from "./TakesNotice.tsx";

const FILM = "/work/Film/Film.cutweave";

function take(n: number, seconds: number | null = 2): OrphanedTake {
  const name = `med_${String(n).padStart(32, "0")}.wav`;
  return {
    path: `/work/Film/generated/recordings/${name}`,
    path_rel: `generated/recordings/${name}`,
    duration: seconds === null ? null : seconds * FLICKS_PER_SECOND,
    size: 44 + 4 * 48_000 * (seconds ?? 1),
  } as OrphanedTake;
}

/** A store offering `takes` in the open project. */
function offering(takes: OrphanedTake[]) {
  const store = createTakesStore();
  store.getState().applyStatus({ path: FILM, orphaned_takes: takes });
  return store;
}

function mount(store: ReturnType<typeof createTakesStore>) {
  return render(h(I18nextProvider, { i18n }, h(ToastProvider, null, h(TakesNotice, { store }))));
}

const notice = () => document.querySelector(".cw-toast");
const button = (name: string) => screen.getByRole("button", { name });

/** An engine whose `media.import` imports every path it is given. */
function engineImporting() {
  const call = vi.fn(async (_method: string, params: { paths: string[] }) => ({
    media: params.paths.map((path, i) => ({
      path,
      media_id: `med_${i}`,
      kind: "audio",
      duplicate: false,
    })),
    media_ids: params.paths.map((_, i) => `med_${i}`),
    failed: [],
    job_ids: [],
    skipped: { unsupported: 0, unreadable: 0, too_deep: 0 },
    folders: 0,
  }));
  engineStore.setState({ rpc: { call, on: () => () => {} } as never });
  return call;
}

beforeEach(() => {
  engineStore.setState({ ...initialEngineState });
  toastStore.getState().clear();
});
afterEach(cleanup);

describe("takes notice", () => {
  it("says how many takes were found and how long they are, and waits for an answer", () => {
    mount(offering([take(1, 72)]));
    expect(
      screen.getByText("1 voiceover take from an interrupted recording was found"),
    ).toBeTruthy();
    expect(notice()?.textContent).toContain(
      "It holds 1:12 of audio that is not in the project yet. Not now keeps the file and asks " +
        "again the next time the project opens.",
    );
    expect(notice()?.getAttribute("data-actionable")).toBe("true");
    expect(button("Import")).toBeTruthy();
    expect(button("Not now")).toBeTruthy();
  });

  it("counts several takes, and says when they cannot be read", () => {
    const { unmount } = mount(offering([take(1, 72), take(2, 2)]));
    expect(
      screen.getByText("2 voiceover takes from interrupted recordings were found"),
    ).toBeTruthy();
    expect(notice()?.textContent).toContain("They hold 1:14 of audio");
    unmount();
    mount(offering([take(3, null)]));
    expect(notice()?.textContent).toContain("It could not be read, so importing it may fail.");
  });

  it("shows nothing while no take waits", () => {
    mount(offering([]));
    expect(notice()).toBe(null);
  });

  it("Import sends the takes to the media import and closes", async () => {
    const call = engineImporting();
    const store = offering([take(1), take(2)]);
    mount(store);
    act(() => button("Import").click());
    expect(call).toHaveBeenCalledWith("media.import", { paths: [take(1).path, take(2).path] });
    expect(store.getState().offered).toEqual([]);
    expect(notice()).toBe(null);
    // The import says what it did, as every import does.
    await vi.waitFor(() =>
      expect(toastStore.getState().notices.map((n) => n.title)).toEqual(["Import finished"]),
    );
  });

  it("Not now closes it and leaves the files, until the project opens again", () => {
    const call = engineImporting();
    const store = offering([take(1)]);
    mount(store);
    act(() => button("Not now").click());
    expect(call).not.toHaveBeenCalled();
    expect(notice()).toBe(null);
    // The same takes again while the project stays open (a reconnect): not asked again.
    act(() => store.getState().applyStatus({ path: FILM, orphaned_takes: [take(1)] }));
    expect(notice()).toBe(null);
    // Closed and opened again: asked again.
    act(() => {
      store.getState().clear();
      store.getState().applyStatus({ path: FILM, orphaned_takes: [take(1)] });
    });
    expect(
      screen.getByText("1 voiceover take from an interrupted recording was found"),
    ).toBeTruthy();
  });

  it("dismissing it is Not now", () => {
    const call = engineImporting();
    const store = offering([take(1)]);
    mount(store);
    act(() => button("Dismiss").click());
    expect(call).not.toHaveBeenCalled();
    expect(store.getState().offered).toEqual([]);
    expect(notice()).toBe(null);
  });

  it("has no accessibility violations", async () => {
    mount(offering([take(1)]));
    const results = await axe.run(notice() as Element);
    expect(results.violations.map((v) => v.id)).toEqual([]);
  });
});
