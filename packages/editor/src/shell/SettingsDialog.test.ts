// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// File > Settings… (WP-1M.11): the tabbed frame, its search, the rows on the preferences store,
// reset, import and export, and the deep link. The Keyboard shortcuts page, a row per command, is
// in `SettingsDialog.shortcuts.test.ts`; both files share `testing/settingsDialog.ts`.
import { act, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { engineStore, initialEngineState } from "../engine/engineStore.ts";
import { preferences, prefsStore } from "../prefs/prefsStore.ts";
import { sessionUiStore } from "../session/sessionUiStore.ts";
import { openSettings, settingsStore } from "../settings/settingsStore.ts";
import {
  axeViolations,
  type FakeBridge,
  fakeBridge,
  radios,
  renderSettings,
  search,
  settingsDialog,
  settingsDialogHooks,
  setupUser,
} from "../testing/settingsDialog.ts";

const bridgeOf = settingsDialogHooks();
/** The running test's preferences bridge; a test may attach another. */
let current: FakeBridge;
beforeEach(() => {
  current = bridgeOf();
});

const render_ = renderSettings;
const dialog = settingsDialog;

// Issue #277: a case that timed out went on typing into the next case's dialog. The two cases
// below run in this order (a file's cases run one after the other).
describe("Settings tests: a case's user stops with it", () => {
  let earlier: ReturnType<typeof setupUser> | null = null;

  it("types into the dialog it rendered", async () => {
    earlier = setupUser();
    render_();
    const field = within(await dialog()).getByRole("searchbox", { name: "Search settings" });
    await earlier.type(field, "zz");
    expect((field as HTMLInputElement).value).toBe("zz");
  });

  it("refuses to act once that case is over, so this dialog's search box stays empty", async () => {
    render_();
    const field = within(await dialog()).getByRole("searchbox", { name: "Search settings" });
    expect(() => earlier?.type(field, "zz")).toThrow(/after its test ended/);
    expect((field as HTMLInputElement).value).toBe("");
  });
});

describe("Settings: the frame", () => {
  it("lists the pages in groups and opens on General, with the search field focused", async () => {
    render_();
    const settings = await dialog();
    const tabs = within(within(settings).getByRole("tablist", { name: "Settings pages" }))
      .getAllByRole("tab")
      .map((t) => `${t.textContent}:${t.getAttribute("aria-selected")}`);
    // Pages of later work packages come in between: look at the ones this test knows.
    const known = [
      "General",
      "Appearance",
      "Export",
      "Saving and backups",
      "Keyboard shortcuts",
      "Notifications",
      "Agents and MCP",
      "Cache and storage",
      "Performance and hardware",
      "Advanced",
    ];
    expect(tabs.filter((t) => known.includes(t.split(":")[0] ?? ""))).toEqual([
      "General:true",
      "Appearance:false",
      "Export:false",
      "Saving and backups:false",
      "Keyboard shortcuts:false",
      "Notifications:false",
      "Agents and MCP:false",
      "Cache and storage:false",
      "Performance and hardware:false",
      "Advanced:false",
    ]);
    expect(within(settings).getByText("Preferences")).toBeTruthy();
    expect(within(settings).getByText("This computer")).toBeTruthy();
    expect(within(settings).getByRole("heading", { name: "General" })).toBeTruthy();
    expect(document.activeElement).toBe(
      within(settings).getByRole("searchbox", { name: "Search settings" }),
    );
  });

  it("shows the General rows with their defaults", async () => {
    render_();
    const settings = await dialog();
    expect(radios(within(settings).getByRole("radiogroup", { name: "On startup" }))).toEqual([
      "Empty project:true",
      "Last project:false",
    ]);
    expect(
      (
        within(settings).getByRole("spinbutton", {
          name: "Recent projects to list",
        }) as HTMLInputElement
      ).value,
    ).toBe("10");
    expect(within(settings).getByRole("button", { name: "Clear recent projects" })).toBeTruthy();
    // Nothing differs from its default, so no row has a reset button, and the page has none.
    expect(within(settings).queryByRole("button", { name: /^Reset (?!choices)/ })).toBeNull();
  });

  it("changes the theme at once, on the store, and shows its reset", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Appearance" }));
    const theme = within(settings).getByRole("radiogroup", { name: "Theme" });
    expect(radios(theme)).toEqual(["Dark:true", "Light:false", "Match system:false"]);
    await user.click(within(theme).getByRole("radio", { name: "Light" }));
    expect(prefsStore.getState().values["appearance.theme"]).toBe("light");
    expect(current.calls).toContainEqual(["set", "appearance.theme", "light"]);
    await user.click(within(settings).getByRole("button", { name: "Reset Theme" }));
    expect(prefsStore.getState().values["appearance.theme"]).toBe("dark");
    expect(current.calls).toContainEqual(["reset", "appearance.theme"]);
  });

  it("moves between pages with the arrow keys", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "General" }));
    await user.keyboard("{ArrowDown}");
    expect(within(settings).getByRole("heading", { name: "Appearance" })).toBeTruthy();
  });

  it("closes with Done and with Escape", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
    act(() => settingsStore.getState().setOpen(true));
    await dialog();
    await user.click(screen.getByRole("tab", { name: "General" }));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
  });
});

describe("Settings > Saving and backups (WP-1M.10's rows, on the store)", () => {
  async function openSaving() {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Saving and backups" }));
    return { user, settings };
  }

  it("shows the defaults: automatic, every 30 s, 10 backups", async () => {
    const { settings } = await openSaving();
    expect(
      within(settings)
        .getByRole("switch", { name: "Save automatically" })
        .getAttribute("aria-checked"),
    ).toBe("true");
    expect(
      radios(within(settings).getByRole("radiogroup", { name: "Save at least every" })),
    ).toEqual(["30\u202fs:true", "1\u202fmin:false", "2\u202fmin:false", "5\u202fmin:false"]);
    expect(radios(within(settings).getByRole("radiogroup", { name: "Backups to keep" }))).toEqual([
      "5:false",
      "10:true",
      "20:false",
    ]);
  });

  it("changes the preference at once, and the choices follow the switch", async () => {
    const { user, settings } = await openSaving();
    await user.click(within(settings).getByRole("radio", { name: "2\u202fmin" }));
    await user.click(within(settings).getByRole("radio", { name: "20" }));
    expect(prefsStore.getState().values).toMatchObject({
      "saving.autosave": true,
      "saving.interval": 120,
      "saving.backups": 20,
    });
    await user.click(within(settings).getByRole("switch", { name: "Save automatically" }));
    expect(prefsStore.getState().values["saving.autosave"]).toBe(false);
    expect(
      within(settings).getByRole("radio", { name: "5\u202fmin" }).hasAttribute("disabled"),
    ).toBe(true);
  });

  it("is disabled with a note while the engine is not connected", async () => {
    engineStore.setState({ ...initialEngineState, connection: "reconnecting" });
    const { settings } = await openSaving();
    expect(
      within(settings).getByRole("switch", { name: "Save automatically" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(within(settings).getAllByText("Needs the engine")).toHaveLength(3);
  });
});

describe("Settings > Playback (WP-2H.10)", () => {
  async function openPlayback() {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Playback" }));
    return { user, settings };
  }
  const toggle = (settings: HTMLElement, name: string) =>
    within(settings).getByRole("switch", { name });

  it("shows the defaults: Auto while playing, Full when paused, proxies on, no loop, no return", async () => {
    const { settings } = await openPlayback();
    expect(
      radios(within(settings).getByRole("radiogroup", { name: "Preview quality while playing" })),
    ).toEqual(["Auto:true", "Full:false", "Half:false", "Quarter:false"]);
    expect(
      radios(within(settings).getByRole("radiogroup", { name: "Preview quality when paused" })),
    ).toEqual(["Full:true", "Same as playing:false"]);
    expect(toggle(settings, "Use proxies in the preview").getAttribute("aria-checked")).toBe(
      "true",
    );
    expect(toggle(settings, "Loop playback").getAttribute("aria-checked")).toBe("false");
    expect(toggle(settings, "Go back to where playback started").getAttribute("aria-checked")).toBe(
      "false",
    );
  });

  it("changes each preference at once", async () => {
    const { user, settings } = await openPlayback();
    await user.click(within(settings).getByRole("radio", { name: "Half" }));
    await user.click(within(settings).getByRole("radio", { name: "Same as playing" }));
    await user.click(toggle(settings, "Use proxies in the preview"));
    await user.click(toggle(settings, "Loop playback"));
    await user.click(toggle(settings, "Go back to where playback started"));
    expect(prefsStore.getState().values).toMatchObject({
      "playback.quality_playing": "half",
      "playback.quality_paused": "auto",
      "playback.proxies": false,
      "playback.loop": true,
      "playback.return_to_start": true,
    });
  });

  it("shows what the transport bar changed: its proxy and loop buttons and its quality menu are these values", async () => {
    const { settings } = await openPlayback();
    // What the transport bar's buttons and the quality menu do: set the preference.
    await act(async () => {
      await preferences.set("playback.loop", true);
      await preferences.set("playback.proxies", false);
      await preferences.set("playback.quality_playing", "quarter");
    });
    expect(toggle(settings, "Loop playback").getAttribute("aria-checked")).toBe("true");
    expect(toggle(settings, "Use proxies in the preview").getAttribute("aria-checked")).toBe(
      "false",
    );
    expect(
      radios(within(settings).getByRole("radiogroup", { name: "Preview quality while playing" })),
    ).toEqual(["Auto:false", "Full:false", "Half:false", "Quarter:true"]);
  });

  it("needs the engine for the rows the engine applies, not for going back to the start", async () => {
    engineStore.setState({ ...initialEngineState, connection: "reconnecting" });
    const { settings } = await openPlayback();
    expect(toggle(settings, "Loop playback").hasAttribute("disabled")).toBe(true);
    expect(toggle(settings, "Go back to where playback started").hasAttribute("disabled")).toBe(
      false,
    );
    expect(within(settings).getAllByText("Needs the engine")).toHaveLength(4);
  });
});

describe("Settings: search", () => {
  it("finds rows across pages, grouped by page, with the match marked", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await search(
      user,
      within(settings).getByRole("searchbox", { name: "Search settings" }),
      "auto",
    );
    const results = within(settings).getByRole("region", { name: "Search results" });
    const group = within(results).getByRole("region", { name: "Saving and backups" });
    // Autosave, its interval and its backups all carry "autosave" as a keyword.
    // (jsdom puts a space around the <mark>; a browser's accessible name has none.)
    expect(within(group).getByRole("switch", { name: /^Save\s?auto\s?matically$/ })).toBeTruthy();
    expect(within(group).getByRole("radiogroup", { name: "Save at least every" })).toBeTruthy();
    expect(within(group).getByRole("radiogroup", { name: "Backups to keep" })).toBeTruthy();
    expect(within(group).getByText("auto", { selector: "mark" })).toBeTruthy();
    // Other pages with "auto" in a row (Export's hardware encoders) add to the count.
    expect(within(settings).getByText(/^\d+ found$/)).toBeTruthy();
    expect(within(settings).getByRole("heading", { name: "Results for “auto”" })).toBeTruthy();
    // No page is selected while the results show.
    for (const tab of within(settings).getAllByRole("tab")) {
      expect(tab.getAttribute("aria-selected")).toBe("false");
    }
  });

  it("matches words in any order, ignoring case and accents", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await search(
      user,
      within(settings).getByRole("searchbox", { name: "Search settings" }),
      "PROJECTS recent",
    );
    const results = within(settings).getByRole("region", { name: "Search results" });
    expect(
      within(results).getByRole("spinbutton", { name: "Recent projects to list" }),
    ).toBeTruthy();
  });

  it("says when nothing matches, and Esc clears the search and returns to the page that was open", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Appearance" }));
    const field = within(settings).getByRole("searchbox", { name: "Search settings" });
    await user.type(field, "zzz");
    expect(within(settings).getByText("No settings match “zzz”")).toBeTruthy();
    await user.keyboard("{Escape}");
    expect((field as HTMLInputElement).value).toBe("");
    // The dialog is still open, and the Appearance page is back.
    expect(screen.queryByRole("dialog", { name: "Settings" })).not.toBeNull();
    expect(within(settings).getByRole("heading", { name: "Appearance" })).toBeTruthy();
    expect(
      within(settings).getByRole("tab", { name: "Appearance" }).getAttribute("aria-selected"),
    ).toBe("true");
  });

  it("leaves the field for the page list on a second Esc", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(within(settings).getByRole("tab", { name: "General" }));
    expect(screen.queryByRole("dialog", { name: "Settings" })).not.toBeNull();
  });
});

describe("Settings: reset", () => {
  it("resets one row, then the whole page", async () => {
    const user = setupUser();
    current = fakeBridge({ "general.startup": "last", "general.recent_count": 3 });
    await preferences.attach(current.bridge);
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("button", { name: "Reset On startup" }));
    expect(prefsStore.getState().values["general.startup"]).toBe("empty");
    expect(prefsStore.getState().values["general.recent_count"]).toBe(3);
    await user.click(within(settings).getByRole("button", { name: "Reset page" }));
    expect(prefsStore.getState().values["general.recent_count"]).toBe(10);
    expect(within(settings).queryByRole("button", { name: "Reset page" })).toBeNull();
  });

  it("asks before resetting everything, and does nothing on Cancel", async () => {
    const user = setupUser();
    current = fakeBridge({ "appearance.theme": "light", "saving.backups": 20 });
    await preferences.attach(current.bridge);
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Advanced" }));
    await user.click(within(settings).getByRole("button", { name: "Reset all settings…" }));
    const confirm = await screen.findByRole("dialog", { name: "Reset all settings?" });
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(prefsStore.getState().values["appearance.theme"]).toBe("light");
    await user.click(within(settings).getByRole("button", { name: "Reset all settings…" }));
    await user.click(
      within(await screen.findByRole("dialog", { name: "Reset all settings?" })).getByRole(
        "button",
        {
          name: "Reset all settings",
        },
      ),
    );
    await waitFor(() =>
      expect(prefsStore.getState().values).toEqual(prefsStore.getState().defaults),
    );
    expect(within(settings).getByRole("status").textContent).toContain("back to their defaults");
  });
});

describe("Settings > Advanced: export and import", () => {
  it("exports through main and says where the file went", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Advanced" }));
    await user.click(within(settings).getByRole("button", { name: "Export settings…" }));
    expect(current.bridge.exportToFile).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(within(settings).getByRole("status").textContent).toBe(
        "Settings exported to C:\\out\\cutweave-settings.json.",
      ),
    );
  });

  it("imports through main and reports what it skipped", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Advanced" }));
    await user.click(within(settings).getByRole("button", { name: "Import settings…" }));
    await waitFor(() =>
      expect(within(settings).getByRole("status").textContent).toBe(
        "Settings imported: 1. Skipped: ghost (unknown setting).",
      ),
    );
  });

  it("says when the file is not settings", async () => {
    vi.mocked(current.bridge.importFromFile).mockResolvedValueOnce({
      status: "invalid",
      reason: "not-settings",
    });
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Advanced" }));
    await user.click(within(settings).getByRole("button", { name: "Import settings…" }));
    await waitFor(() =>
      expect(within(settings).getByRole("status").textContent).toBe(
        "That file is not a Cutweave settings file.",
      ),
    );
  });
});

describe("Settings: General actions", () => {
  it("clears the recent projects", async () => {
    const clear = vi.fn(async () => undefined);
    (globalThis as { cutweave?: unknown }).cutweave = {
      dialog: { openProjectFolder: async () => null },
      recent: {
        list: async () => [],
        add: async () => undefined,
        remove: async () => undefined,
        clear,
      },
    };
    try {
      sessionUiStore.getState().setRecent(["C:\\p\\a"]);
      const user = setupUser();
      render_();
      const settings = await dialog();
      await user.click(within(settings).getByRole("button", { name: "Clear recent projects" }));
      await waitFor(() => expect(clear).toHaveBeenCalledTimes(1));
      expect(sessionUiStore.getState().recent).toEqual([]);
    } finally {
      delete (globalThis as { cutweave?: unknown }).cutweave;
    }
  });

  it("resets remembered 'Don't ask again' choices", async () => {
    current = fakeBridge({ "general.dialog_choices": { "close.unsaved": "discard" } });
    await preferences.attach(current.bridge);
    const user = setupUser();
    render_();
    const settings = await dialog();
    expect(within(settings).getByText("1 stored")).toBeTruthy();
    await user.click(within(settings).getByRole("button", { name: "Reset choices" }));
    expect(prefsStore.getState().values["general.dialog_choices"]).toEqual({});
    expect(within(settings).getByText("None stored")).toBeTruthy();
  });
});

const MB = 1_048_576;
const GB = 1_073_741_824;

/** An engine that answers the "This computer" pages' reads and records what the UI asks. */
function fakeEngine(initial: { thumbnails: number; waveforms: number; gpu?: boolean }) {
  const used = { thumbnails: initial.thumbnails, waveforms: initial.waveforms };
  const calls: [string, unknown][] = [];
  const rpc = {
    call: vi.fn(async (method: string, params: unknown) => {
      calls.push([method, params]);
      switch (method) {
        case "media.cache_status":
          return {
            folder: "C:\\Users\\me\\AppData\\Local\\cutweave",
            kinds: [
              { kind: "thumbnails", bytes: used.thumbnails, limit_bytes: 2 * GB, entries: 4 },
              { kind: "waveforms", bytes: used.waveforms, limit_bytes: 512 * MB, entries: 1 },
            ],
            decode_hw: "auto",
            frame_cache_bytes: GB,
          };
        case "media.clear_cache":
          for (const kind of (params as { kinds: ("thumbnails" | "waveforms")[] }).kinds) {
            used[kind] = 0;
          }
          return { cleared: [] };
        case "media.capabilities":
          return {
            available: true,
            codecs: [],
            hw_encode: [
              { device: "cuda", codec: "h264", implementation: "h264_nvenc" },
              { device: "amf", codec: "h264", implementation: "h264_amf" },
            ],
            hw_decode: [],
            ...(initial.gpu === false
              ? {}
              : {
                  gpu: {
                    name: "Test GPU 3000",
                    backend: "vulkan",
                    device_type: "DiscreteGpu",
                    software: false,
                  },
                }),
          };
        default:
          return {};
      }
    }),
  };
  engineStore.setState({ ...initialEngineState, connection: "ready", rpc: rpc as never });
  return { calls, rpc };
}

describe("Settings > Cache and storage and Performance and hardware (WP-1D.08)", () => {
  async function openPage(name: string) {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name }));
    return { user, settings };
  }

  it("shows the cache folder, each cache's usage and limit, and clears one kind", async () => {
    const engine = fakeEngine({ thumbnails: 5 * MB, waveforms: 300 * 1024 });
    const { user, settings } = await openPage("Cache and storage");
    // No folder chosen: the folder the engine is using is shown.
    expect(
      (within(settings).getByRole("textbox", { name: "Cache folder" }) as HTMLInputElement).value,
    ).toBe("C:\\Users\\me\\AppData\\Local\\cutweave");
    await waitFor(() =>
      expect(within(settings).getByTestId("cache-usage-thumbnails").textContent).toBe(
        "5\u202fMB in use",
      ),
    );
    expect(within(settings).getByTestId("cache-usage-waveforms").textContent).toBe(
      "300\u202fKB in use",
    );
    const limit = within(settings).getByRole("button", {
      name: "Limit for Thumbnails and filmstrips 2\u202fGB",
    });
    // The limit lines up with the page's other fields: it is the design system's Select.
    expect(limit.classList.contains("cw-select")).toBe(true);
    // Picking another limit writes the machine preference (the runtime sends it to the engine).
    await user.click(limit);
    await user.click(screen.getByRole("menuitemradio", { name: "1\u202fGB" }));
    expect(prefsStore.getState().values["cache.thumbnails_limit"]).toBe(GB);
    expect(
      within(settings).getByRole("button", {
        name: "Limit for Thumbnails and filmstrips 1\u202fGB",
      }),
    ).toBeTruthy();
    expect(current.calls).toContainEqual(["set", "cache.thumbnails_limit", GB]);
    // "Clear thumbnails" empties that cache only.
    await user.click(within(settings).getByRole("button", { name: "Clear thumbnails" }));
    expect(engine.calls).toContainEqual(["media.clear_cache", { kinds: ["thumbnails"] }]);
    await waitFor(() =>
      expect(within(settings).getByTestId("cache-usage-thumbnails").textContent).toBe("Empty"),
    );
    expect(within(settings).getByTestId("cache-usage-waveforms").textContent).toBe(
      "300\u202fKB in use",
    );
    expect(
      (within(settings).getByRole("button", { name: "Clear thumbnails" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("clears every cache after a confirmation, and keeps them when the person says no", async () => {
    const engine = fakeEngine({ thumbnails: 2 * MB, waveforms: 2 * MB });
    const { user, settings } = await openPage("Cache and storage");
    await user.click(within(settings).getByRole("button", { name: "Clear all caches\u2026" }));
    await user.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(engine.calls.some(([m]) => m === "media.clear_cache")).toBe(false);
    await user.click(within(settings).getByRole("button", { name: "Clear all caches\u2026" }));
    await user.click(await screen.findByRole("button", { name: "Clear all caches" }));
    await waitFor(() =>
      expect(engine.calls).toContainEqual([
        "media.clear_cache",
        { kinds: ["thumbnails", "waveforms"] },
      ]),
    );
    await waitFor(() =>
      expect(within(settings).getByTestId("cache-usage-waveforms").textContent).toBe("Empty"),
    );
  });

  it("chooses another cache folder with the OS picker and says it applies at the next start", async () => {
    fakeEngine({ thumbnails: 0, waveforms: 0 });
    (globalThis as { cutweave?: unknown }).cutweave = {
      dialog: { openProjectFolder: async () => "D:\\Cutweave cache" },
    };
    try {
      const { user, settings } = await openPage("Cache and storage");
      await user.click(within(settings).getByRole("button", { name: "Choose\u2026" }));
      await waitFor(() =>
        expect(
          (within(settings).getByRole("textbox", { name: "Cache folder" }) as HTMLInputElement)
            .value,
        ).toBe("D:\\Cutweave cache"),
      );
      expect(current.calls).toContainEqual(["set", "cache.folder", "D:\\Cutweave cache"]);
      const row = settings.querySelector('[data-setting="cache.folder"]');
      expect(row?.textContent).toContain("Applies at the next start");
      // Back to the default folder.
      await user.click(within(settings).getByRole("button", { name: "Reset Cache folder" }));
      expect(prefsStore.getState().values["cache.folder"]).toBe("");
    } finally {
      delete (globalThis as { cutweave?: unknown }).cutweave;
    }
  });

  it("offers hardware decoding Auto or Off and the memory for decoded frames", async () => {
    const { user, settings } = await openPage("Performance and hardware");
    fakeEngine({ thumbnails: 0, waveforms: 0 });
    const hw = within(settings).getByRole("radiogroup", { name: "Hardware decoding" });
    expect(radios(hw)).toEqual(["Auto:true", "Off:false"]);
    await user.click(within(hw).getByRole("radio", { name: "Off" }));
    expect(prefsStore.getState().values["performance.hw_decode"]).toBe("off");
    expect(current.calls).toContainEqual(["set", "performance.hw_decode", "off"]);
    // Auto (0) is the stored value, and the trigger says so.
    await user.click(
      within(settings).getByRole("button", { name: "Memory for decoded frames Auto" }),
    );
    expect(screen.getAllByRole("menuitemradio").map((o) => o.textContent)).toEqual([
      "Auto",
      "512\u202fMB",
      "1\u202fGB",
      "2\u202fGB",
      "4\u202fGB",
    ]);
    await user.click(screen.getByRole("menuitemradio", { name: "2\u202fGB" }));
    expect(prefsStore.getState().values["performance.frame_memory"]).toBe(2 * GB);
  });

  it("names the GPU in use and the hardware encoders found", async () => {
    fakeEngine({ thumbnails: 0, waveforms: 0 });
    const { settings } = await openPage("Performance and hardware");
    await waitFor(() =>
      expect(within(settings).getByTestId("gpu-name").textContent).toBe("Test GPU 3000 (vulkan)"),
    );
    expect(within(settings).getByTestId("hw-encode").textContent).toBe("h264_nvenc, h264_amf");
    expect(within(settings).getByTestId("hw-decode").textContent).toBe("None found");
  });

  // ADR-0051: no adapter means two opposite things — the device is still opening, which is the
  // usual case for the first second or two of a launch now that the ready line does not wait for
  // it, or it could not be opened at all. The words must not send the person off to wait for a
  // device that is never coming.
  it("says a graphics adapter is still starting while nothing reports it failed", async () => {
    fakeEngine({ thumbnails: 0, waveforms: 0, gpu: false });
    const { settings } = await openPage("Performance and hardware");
    await waitFor(() =>
      expect(within(settings).getByTestId("gpu-name").textContent).toBe(
        "Starting up — the processor draws until it is ready",
      ),
    );
  });

  it("says the processor draws once the engine reports the GPU as degraded", async () => {
    fakeEngine({ thumbnails: 0, waveforms: 0, gpu: false });
    const { settings } = await openPage("Performance and hardware");
    act(() =>
      engineStore.setState({
        supervisor: {
          state: "ready",
          degraded: [{ subsystem: "gpu", reason: "no adapter; rendering on the CPU (slow)" }],
        },
      }),
    );
    await waitFor(() =>
      expect(within(settings).getByTestId("gpu-name").textContent).toBe(
        "None: the processor draws the preview and exports, slowly",
      ),
    );
  });

  it("disables the engine rows and says so while no engine is connected", async () => {
    engineStore.setState({ ...initialEngineState, connection: "none" });
    const { settings } = await openPage("Performance and hardware");
    const row = settings.querySelector('[data-setting="performance.hw_decode"]');
    expect(row?.textContent).toContain("Needs the engine");
    expect(
      within(settings)
        .getAllByRole("radio")
        .every((r) => (r as HTMLButtonElement).disabled),
    ).toBe(true);
  });
});

describe("Settings: deep link", () => {
  it("opens on the page of a row and focuses it", async () => {
    act(() => settingsStore.getState().setOpen(false));
    render_();
    act(() => openSettings("saving", "saving.interval"));
    const settings = await dialog();
    expect(within(settings).getByRole("heading", { name: "Saving and backups" })).toBeTruthy();
    await waitFor(() =>
      expect(document.activeElement?.closest('[data-setting="saving.interval"]')).not.toBeNull(),
    );
    expect(
      settings.querySelector('[data-setting="saving.interval"]')?.getAttribute("data-highlighted"),
    ).toBe("true");
  });
});

describe("Settings: accessibility", () => {
  // One case per page: axe over the whole dialog is the slowest step of this file, and ten of
  // them in one case left it a timeout's width from failing on a busy machine (#315).
  it.each([
    "General",
    "Appearance",
    "Export",
    "Saving and backups",
    "Keyboard shortcuts",
    "Notifications",
    "Agents and MCP",
    "Cache and storage",
    "Performance and hardware",
    "Advanced",
  ])("has no axe violations on %s", async (page) => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: page }));
    expect(await axeViolations(), page).toEqual([]);
  });
});

describe("Settings > Export (WP-1M.13)", () => {
  it("shows the defaults and writes each choice through the store", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Export" }));
    const quality = within(settings).getByRole("radiogroup", { name: "Default quality" });
    expect(radios(quality)).toEqual(["Low:false", "Medium:true", "High:false"]);
    const hw = within(settings).getByRole("radiogroup", { name: "Hardware encoders" });
    expect(radios(hw)).toEqual(["Auto:true", "Off:false"]);
    // The chosen folder only counts when exports go to a chosen folder.
    expect(within(settings).getByRole("textbox", { name: "Chosen folder" })).toBeTruthy();

    await user.click(within(quality).getByRole("radio", { name: "High" }));
    await user.click(within(hw).getByRole("radio", { name: "Off" }));
    await user.click(
      within(settings).getByRole("button", { name: "Save exports in Project folder" }),
    );
    await user.click(screen.getByRole("menuitemradio", { name: "A folder I choose" }));
    await waitFor(() => expect(prefsStore.getState().values["export.folder"]).toBe("chosen"));
    expect(prefsStore.getState().values["export.quality"]).toBe("high");
    expect(prefsStore.getState().values["export.hw"]).toBe("off");
    expect(current.calls).toContainEqual(["set", "export.quality", "high"]);
  });

  it("forgets the last folder used", async () => {
    const user = setupUser();
    render_();
    const settings = await dialog();
    await user.click(within(settings).getByRole("tab", { name: "Export" }));
    expect(within(settings).getByRole("button", { name: "Forget" }).hasAttribute("disabled")).toBe(
      true,
    );
    expect(within(settings).getByText("None yet")).toBeTruthy();
    await act(() => preferences.set("export.last_folder", "D:\\Renders"));
    expect(within(settings).getByText("D:\\Renders")).toBeTruthy();
    await user.click(within(settings).getByRole("button", { name: "Forget" }));
    await waitFor(() => expect(prefsStore.getState().values["export.last_folder"]).toBe(""));
  });
});
