// SPDX-License-Identifier: GPL-3.0-or-later
// What the Settings dialog's test files share (`shell/SettingsDialog*.test.ts`): a preferences
// bridge that behaves like main's store, the hooks that open the dialog on it and close it again,
// and a `user` that stops acting on the page once its test is over.
//
// Why the `user` (issues #277, #315): a test that times out is not stopped. Its function goes on
// in the background, and user-event, which waits a task between keys by default, went on typing
// into whatever had the focus next: the dialog the next test opened, whose search field takes the
// focus. The next case then found "zz" + "split" in its search box, or search results where its
// page should be. Here keys go out without that wait (`delay: null`), so one `type` is one run a
// timeout cannot cut in two, and a test's `user` refuses to act once the test has ended.
import {
  defaultPreferences,
  type PreferenceChanges,
  type PreferenceMap,
} from "@cutweave/preferences";
import { TooltipProvider } from "@cutweave/ui";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, vi } from "vitest";
import { engineStore, initialEngineState } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { preferences, prefsStore } from "../prefs/prefsStore.ts";
import type { PrefsBridge } from "../session/desktop.ts";
import { sessionUiStore } from "../session/sessionUiStore.ts";
import { settingsStore } from "../settings/settingsStore.ts";
import { SettingsDialog } from "../shell/SettingsDialog.tsx";

/** A preferences bridge that behaves like main's store, and records what was asked of it. */
export function fakeBridge(initial: Partial<PreferenceMap> = {}) {
  const values: PreferenceMap = { ...defaultPreferences(), ...initial };
  const defaults = defaultPreferences();
  const listeners = new Set<(changes: PreferenceChanges) => void>();
  const calls: unknown[][] = [];
  const emit = (changes: PreferenceChanges) => {
    for (const listener of listeners) listener(changes);
  };
  const bridge: PrefsBridge = {
    get: async () => ({ values: { ...values }, defaults }),
    set: async (key, value) => {
      calls.push(["set", key, value]);
      (values as Record<string, unknown>)[key] = value;
      emit({ [key]: value } as PreferenceChanges);
    },
    reset: async (keys) => {
      calls.push(["reset", ...keys]);
      const changes: Record<string, unknown> = {};
      for (const key of keys) {
        changes[key] = (defaults as Record<string, unknown>)[key];
        (values as Record<string, unknown>)[key] = changes[key];
      }
      emit(changes as PreferenceChanges);
    },
    exportToFile: vi.fn(async () => ({
      status: "saved" as const,
      path: "C:\\out\\cutweave-settings.json",
      count: 2,
    })),
    importFromFile: vi.fn(async () => ({
      status: "imported" as const,
      applied: ["appearance.theme"],
      skipped: [{ key: "ghost", reason: "unknown setting" }],
    })),
    onChanged: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
  return { bridge, calls, values };
}

export type FakeBridge = ReturnType<typeof fakeBridge>;

/** Counts finished tests: a `user` made in one test is over once this moves on. */
let finished = 0;

/** A user-event `user` for one test: keys without a wait between them, and none after the test. */
export function setupUser() {
  const run = finished;
  const user = userEvent.setup({ delay: null });
  return new Proxy(user, {
    get(target, key, receiver) {
      const value: unknown = Reflect.get(target, key, receiver);
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => {
        if (run !== finished) {
          throw new Error(`user.${String(key)} after its test ended: it would act on the next one`);
        }
        return (value as (...a: unknown[]) => unknown).apply(target, args);
      };
    },
  });
}

/**
 * Puts `query` into an empty search field as one edit, a paste. Typed a letter at a time, each
 * prefix draws its own results first, and one letter matches nearly every row, the shortcut page's
 * hundred and forty among them: that, not the matching these cases check, made them slow enough
 * to time out on a busy machine (#277). "Says when nothing matches" still types its query.
 */
export async function search(
  user: ReturnType<typeof setupUser>,
  field: HTMLElement,
  query: string,
): Promise<void> {
  await user.click(field);
  await user.paste(query);
}

/**
 * The hooks of a Settings test file: each test starts with the dialog open on a fresh bridge, and
 * leaves nothing behind. Returns the bridge of the running test.
 */
export function settingsDialogHooks(): () => FakeBridge {
  let current: FakeBridge | null = null;
  beforeAll(() => {
    class ResizeObserverStub {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    globalThis.ResizeObserver ??= ResizeObserverStub as unknown as typeof ResizeObserver;
    Element.prototype.scrollIntoView ??= () => {};
  });
  beforeEach(async () => {
    current = fakeBridge();
    await preferences.attach(current.bridge);
    engineStore.setState({ ...initialEngineState, connection: "ready" });
    settingsStore.getState().setOpen(true);
  });
  afterEach(async () => {
    // First, so a test that timed out stops acting before the next one renders.
    finished += 1;
    cleanup();
    settingsStore.getState().setOpen(false);
    await preferences.attach(null);
    prefsStore.setState({ values: defaultPreferences() });
    engineStore.setState({ ...initialEngineState });
    sessionUiStore.getState().setRecent([]);
  });
  return () => {
    if (current === null) throw new Error("no Settings test is running");
    return current;
  };
}

/** Renders the dialog (open: the hooks open it). */
export const renderSettings = () =>
  render(h(I18nextProvider, { i18n }, h(TooltipProvider, null, h(SettingsDialog))));

/** The open dialog. */
export const settingsDialog = () => screen.findByRole("dialog", { name: "Settings" });

/** A radio group's options as `label:checked`. */
export const radios = (group: HTMLElement) =>
  within(group)
    .getAllByRole("radio")
    .map((r) => `${r.textContent}:${r.getAttribute("aria-checked")}`);

/**
 * axe's violations on the page, as `rule: html`. Colour contrast is off, since jsdom computes no
 * styles. Every rule runs; `resultTypes` only spares axe the selectors of the nodes that passed,
 * which it otherwise builds for every node of a page this size.
 */
export async function axeViolations(): Promise<string[]> {
  const results = await axe.run(document.body, {
    rules: { "color-contrast": { enabled: false } },
    resultTypes: ["violations"],
  });
  return results.violations.map((v) => `${v.id}: ${v.nodes[0]?.html}`);
}
