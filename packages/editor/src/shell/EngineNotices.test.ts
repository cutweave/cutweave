// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { ToastProvider } from "@cutweave/ui";
import { act, cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { engineStore, initialEngineState } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { EngineNotices, EngineStatusChip, RESTART_NOTICE_MS } from "./EngineNotices.tsx";

function mount() {
  return render(
    h(I18nextProvider, { i18n }, h(ToastProvider, null, h(EngineStatusChip), h(EngineNotices))),
  );
}

/** The restart notice on screen, if any. */
const restartToast = () => document.querySelector<HTMLElement>(".cw-toast");

beforeEach(() => engineStore.setState({ ...initialEngineState }));
afterEach(cleanup);

describe("engine status chip", () => {
  it("follows the connection, the supervisor and any block", () => {
    mount();
    const chip = () => document.querySelector(".cw-engine-status")?.textContent;
    expect(chip()).toBe("Engine not connected");
    act(() => engineStore.setState({ connection: "ready" }));
    expect(chip()).toBe("Engine connected");
    act(() => engineStore.setState({ connection: "reconnecting" }));
    expect(chip()).toBe("Reconnecting");
    act(() => engineStore.setState({ blocked: { kind: "engine-failed", message: null } }));
    expect(chip()).toBe("Engine stopped");
    act(() => engineStore.setState({ blocked: { kind: "schema-mismatch", engineVersion: "9" } }));
    expect(chip()).toBe("Engine mismatch");
  });

  // ADR-0051: a GPU that cannot be opened leaves the engine serving, so the person edits on and
  // the chip is where they read why preview and export are slow, for as long as it lasts.
  it("warns while the engine runs without a subsystem, and says which", () => {
    mount();
    const chip = () => document.querySelector(".cw-engine-status");
    const supervisor = (degraded: { subsystem: string; reason: string }[]) => ({
      state: "ready",
      degraded,
    });
    act(() =>
      engineStore.setState({
        connection: "ready",
        supervisor: supervisor([
          { subsystem: "gpu", reason: "no adapter; rendering on the CPU (slow)" },
        ]),
      }),
    );
    expect(chip()?.textContent).toBe(
      "No graphics card: preview and export render on the processor, slowly",
    );
    expect(chip()?.querySelector("svg")?.getAttribute("data-icon")).toBe("triangle-alert");
    // Another subsystem is named rather than described: the GPU is the one worth the words.
    act(() =>
      engineStore.setState({ supervisor: supervisor([{ subsystem: "audio", reason: "" }]) }),
    );
    expect(chip()?.textContent).toBe("Engine running without audio");
    // Nothing degraded: the usual connected chip, with no warning left behind.
    act(() => engineStore.setState({ supervisor: supervisor([]) }));
    expect(chip()?.textContent).toBe("Engine connected");
  });
});

describe("engine status chip without colour", () => {
  it("gives each state its own icon and its words as the chip's text", () => {
    mount();
    const seen = new Map<string, string>();
    const read = (name: string) => {
      const chip = document.querySelector(".cw-engine-status");
      const icon = chip?.querySelector("svg")?.getAttribute("data-icon") ?? "";
      expect(chip?.textContent).not.toBe("");
      seen.set(name, icon);
    };
    read("none");
    act(() => engineStore.setState({ connection: "ready" }));
    read("ready");
    act(() => engineStore.setState({ connection: "reconnecting" }));
    read("reconnecting");
    act(() => engineStore.setState({ blocked: { kind: "engine-failed", message: null } }));
    read("stopped");
    act(() => engineStore.setState({ blocked: { kind: "schema-mismatch", engineVersion: "9" } }));
    read("mismatch");
    // No two states share a shape, so none is told apart by its tone alone.
    expect(new Set(seen.values()).size).toBe(seen.size);
    expect(seen.get("reconnecting")).toBe("refresh-cw");
  });
});

describe("engine notices", () => {
  it("says what the restart recovered", async () => {
    mount();
    act(() =>
      engineStore.setState({
        notice: {
          id: 1,
          recovery: { project: "/w/film/film.cutweave", applied: 3, records_lost: false },
        },
      }),
    );
    expect(await screen.findByText("Engine restarted — recovered")).toBeTruthy();
    expect(screen.getByText("3 unsaved changes restored from film.cutweave.")).toBeTruthy();
  });

  it("warns that an untitled project was not kept", async () => {
    mount();
    act(() => engineStore.setState({ notice: { id: 2, recovery: null } }));
    expect(await screen.findByText("Engine restarted")).toBeTruthy();
    expect(screen.getByText(/untitled project were not kept/)).toBeTruthy();
    expect(restartToast()?.getAttribute("data-tone")).toBe("warning");
  });

  it("blocks editing with a message while the engine failed or mismatches", async () => {
    mount();
    expect(screen.queryByRole("dialog")).toBeNull();
    act(() => engineStore.setState({ blocked: { kind: "engine-failed", message: null } }));
    const dialog = await screen.findByRole("dialog", { name: "The engine stopped" });
    expect(dialog.textContent).toContain("Editing is paused");
    const results = await axe.run(dialog);
    expect(results.violations.map((v) => v.id)).toEqual([]);
    act(() =>
      engineStore.setState({ blocked: { kind: "schema-mismatch", engineVersion: "9.9.9" } }),
    );
    expect(
      await screen.findByRole("dialog", { name: "This editor does not match the engine" }),
    ).toBeTruthy();
    expect(screen.getByRole("dialog").textContent).toContain("Engine 9.9.9");
    act(() => engineStore.setState({ blocked: null }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

/**
 * #397: the restart notice follows the rule the toast after Restore follows (#394,
 * `session/recoveredToast.test.ts`), with the same words for what did not come back and for an
 * invariant break: a success that goes by itself only when everything came back sound, otherwise
 * a warning that waits for the person.
 */
describe("the restart notice after a recovery", () => {
  const LOST =
    "Some edits could not be read, so they are missing. Everything before them is back.";

  function restarted(recovery: {
    applied: number;
    records_lost: boolean;
    invalid?: number;
  }): void {
    act(() =>
      engineStore.setState({
        notice: { id: 7, recovery: { project: "/w/film/film.cutweave", ...recovery } },
      }),
    );
  }

  /** The notice's title and words, its tone, and whether it is still there after `ms`. */
  function seen(ms: number) {
    const toast = restartToast();
    const read = {
      tone: toast?.getAttribute("data-tone"),
      title: toast?.querySelector(".cw-toast__title")?.textContent,
      message: toast?.querySelector(".cw-toast__text")?.textContent,
    };
    act(() => {
      vi.advanceTimersByTime(ms);
    });
    return { ...read, stays: restartToast() !== null };
  }

  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("is a success that goes by itself when everything came back sound", () => {
    mount();
    restarted({ applied: 3, records_lost: false, invalid: 0 });
    expect(seen(RESTART_NOTICE_MS + 100)).toEqual({
      tone: "success",
      title: "Engine restarted — recovered",
      message: "3 unsaved changes restored from film.cutweave.",
      stays: false,
    });
  });

  it("treats an engine without `invalid` as one that found no invariant break", () => {
    mount();
    restarted({ applied: 3, records_lost: false });
    expect(seen(RESTART_NOTICE_MS + 100)).toMatchObject({ tone: "success", stays: false });
  });

  it("warns, and waits, when records were lost", () => {
    mount();
    restarted({ applied: 3, records_lost: true, invalid: 0 });
    expect(seen(60_000)).toEqual({
      tone: "warning",
      title: "Engine restarted — recovered",
      message: `3 unsaved changes restored from film.cutweave. ${LOST}`,
      stays: true,
    });
  });

  it("warns, and waits, when restored edits broke an invariant, and says so", () => {
    mount();
    restarted({ applied: 3, records_lost: false, invalid: 2 });
    expect(seen(60_000)).toEqual({
      tone: "warning",
      title: "Engine restarted — recovered",
      message:
        "3 unsaved changes restored from film.cutweave. 2 of those edits left the project in a state Cutweave did not expect. Nothing is lost, but look the project over when you can.",
      stays: true,
    });
  });

  it("says both when records were lost and restored edits broke an invariant", () => {
    mount();
    restarted({ applied: 3, records_lost: true, invalid: 1 });
    const shown = seen(60_000);
    expect(shown).toEqual({
      tone: "warning",
      title: "Engine restarted — recovered",
      message: `3 unsaved changes restored from film.cutweave. ${LOST} One of the edits that came back left the project in a state Cutweave did not expect. Look the project over when you can.`,
      stays: true,
    });
    expect(shown.message).not.toContain("Nothing is lost");
  });

  it("says the project is as it was left when there was nothing to restore", () => {
    mount();
    restarted({ applied: 0, records_lost: false, invalid: 0 });
    expect(seen(RESTART_NOTICE_MS + 100)).toEqual({
      tone: "success",
      title: "Engine restarted — recovered",
      message: "film.cutweave is as you left it.",
      stays: false,
    });
  });

  it("does not say recovered when nothing came back and records were lost", () => {
    mount();
    restarted({ applied: 0, records_lost: true, invalid: 0 });
    expect(seen(60_000)).toEqual({
      tone: "warning",
      title: "Engine restarted — not recovered",
      message:
        "film.cutweave is as you last saved it. None of the unsaved edits could be read, so they are missing.",
      stays: true,
    });
  });
});
