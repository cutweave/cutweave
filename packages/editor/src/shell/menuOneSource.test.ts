// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2H.04b: the menu bar and the palette are two views of one command catalog. A command that
// declares `menu` shows in the menu with no UI code change and, being a catalog command, in the
// palette; a menu item with no command behind it cannot be made.
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n/index.ts";
import { KEY_COMMANDS } from "../keymap/commands.ts";
import { registerBuiltinMenus } from "../menus/builtins.ts";
import { createMenuServices } from "../menus/services.ts";
import { alwaysAsks } from "../palette/argForm.ts";
import { type CatalogCommand, commandCatalog } from "../palette/catalog.ts";
import { registerPaletteCommands } from "../palette/commands.ts";
import { buildEntries, type PaletteEnv } from "../palette/entries.ts";
import { translator } from "../timeline/errors.ts";
import { listWorkspaceCommands } from "../workspace/commands.ts";
import {
  type AppMenu,
  type AppMenuState,
  appCommandOfId,
  buildAppMenu,
  COMMAND_IDS,
  menuLabelKey,
} from "./appMenu.ts";
import { MENU_LAYOUT, type MENU_ORDER, type MenuLine } from "./menuLayout.ts";

const t = translator(i18n.t.bind(i18n));

const state: AppMenuState = {
  platform: "windows",
  desktop: true,
  dev: true,
  live: true,
  readOnly: false,
  recovering: false,
  canUndo: true,
  canRedo: true,
  undoLabel: "Undo",
  redoLabel: "Redo",
  recent: [],
  exportAvailable: true,
  panels: [],
};

/** A catalog command that no UI code mentions: only its metadata does. */
const FIXTURE: CatalogCommand = {
  name: "fixture.zoom_fit",
  namespace: "fixture",
  summary: "Zoom the timeline to fit",
  undoable: false,
  destructive: false,
  readOnly: false,
  hidden: false,
  view: false,
  inputSchema: { type: "object" },
  menu: "View/ZoomFit",
};

const catalog = (extra: readonly CatalogCommand[] = []): CatalogCommand[] => [
  ...commandCatalog.getState().commands,
  ...extra,
];

function paletteIds(commands: readonly CatalogCommand[]): string[] {
  const services = createMenuServices({
    call: vi.fn(async () => ({})),
    keysFor: () => undefined,
    baseKeys: () => ({ "engine.live": true, "project.readOnly": false }),
    playhead: () => 0,
    t: (spec) => i18n.t(spec.key, spec.vars ?? {}) as string,
    now: () => 0,
    report: vi.fn(),
  });
  registerBuiltinMenus(services);
  registerPaletteCommands(services);
  const env: PaletteEnv = {
    services,
    catalog: () => commands,
    panels: () => [],
    workspaceCommands: listWorkspaceCommands,
    settingsPages: () => [],
    keys: () => ({ "engine.live": true, "project.readOnly": false, "selection.count": 1 }),
    prefill: () => ({ items: [], playhead: 0 }),
  };
  return buildEntries(env).map((e) => e.command);
}

const itemIds = (menus: readonly AppMenu[]): string[] =>
  menus.flatMap((m) =>
    m.items.flatMap((e) => {
      if (e.kind === "registry") return [e.id];
      if (e.kind === "command") return [e.command];
      return [];
    }),
  );

beforeAll(() => {
  i18n.addResource("en", "editor", "menu.zoomFit", "Zoom to fit");
});

afterEach(() => vi.restoreAllMocks());

describe("one source for the menu bar and the palette (WP-2H.04b)", () => {
  it("lists a command added to the metadata in the menu and the palette, with no UI code change", () => {
    const commands = catalog([FIXTURE]);
    const view = buildAppMenu(state, t, commands).find((m) => m.id === "view");
    const entry = view?.items.find((e) => e.kind === "registry" && e.id === FIXTURE.name);
    expect(entry).toMatchObject({ kind: "registry", label: "Zoom to fit", enabled: true });
    expect(paletteIds(commands)).toContain(FIXTURE.name);
    // Its text is looked up by the item key the metadata gave, nowhere else.
    expect(menuLabelKey("View/ZoomFit")).toBe("menu.zoomFit");
  });

  it("takes it out of the menu, and leaves it in the palette, when the metadata drops `menu`", () => {
    const { menu: _menu, ...bare } = FIXTURE;
    const commands = catalog([bare]);
    expect(itemIds(buildAppMenu(state, t, commands))).not.toContain(FIXTURE.name);
    expect(paletteIds(commands)).toContain(FIXTURE.name);
  });

  it("starts a menu the layout does not mention, from the metadata alone", () => {
    const orphan: CatalogCommand = {
      ...FIXTURE,
      name: "fixture.only_here",
      menu: "Timeline/ZoomFit",
    };
    const timeline = buildAppMenu(state, t, catalog([orphan])).find((m) => m.id === "timeline");
    expect(itemIds([timeline as AppMenu]).at(-1)).toBe("fixture.only_here");
  });

  it("lists every command of the real catalog that declares a menu, in the menu and the palette", () => {
    const declared = commandCatalog.getState().commands.filter((c) => c.menu !== undefined);
    expect(declared.length).toBeGreaterThan(0);
    const inMenu = itemIds(buildAppMenu(state, t));
    const inPalette = paletteIds(catalog());
    for (const command of declared) {
      expect(inPalette, command.name).toContain(command.name);
      // A command the page runs itself is listed under its menu command's name (`project.save`
      // is `save`); every other is listed by its id.
      expect(inMenu, command.name).toContain(appCommandOfId(command.name) ?? command.name);
    }
  });

  it("files a command under the menu its metadata names, wherever the layout puts it", () => {
    const misplaced: Record<(typeof MENU_ORDER)[number], readonly MenuLine[]> = {
      ...MENU_LAYOUT,
      file: [{ command: "clip.split" }, ...MENU_LAYOUT.file],
    };
    const menus = buildAppMenu(state, t, catalog(), misplaced);
    expect(itemIds(menus.filter((m) => m.id === "file"))).not.toContain("clip.split");
    expect(itemIds(menus.filter((m) => m.id === "clip"))).toContain("clip.split");
  });
});

describe("a menu item with no command cannot exist (WP-2H.04b)", () => {
  const names = new Set(commandCatalog.getState().commands.map((c) => c.name));
  const keyed = new Set(KEY_COMMANDS.map((c) => c.id));
  const workspace = new Set(listWorkspaceCommands().map((c) => c.id));
  // Help > About opens the editor's own dialog: a command with no key and no engine twin.
  const own = new Set(["app.about"]);

  it("drops a layout line whose id is no command", () => {
    const layout = {
      ...MENU_LAYOUT,
      file: [{ command: "bogus.nothing" }, ...MENU_LAYOUT.file],
    };
    expect(itemIds(buildAppMenu(state, t, catalog(), layout))).not.toContain("bogus.nothing");
    expect(
      buildAppMenu(state, t, catalog(), layout)
        .flatMap((m) => m.items)
        .every((e) => e.kind !== "registry" || names.has(e.id)),
    ).toBe(true);
  });

  it("names a command on every line of the layout file", () => {
    for (const line of Object.values(MENU_LAYOUT).flat()) {
      if ("command" in line) {
        expect(
          names.has(line.command) || keyed.has(line.command) || own.has(line.command),
          line.command,
        ).toBe(true);
      } else if ("workspace" in line) {
        expect(workspace.has(line.workspace), line.workspace).toBe(true);
      }
    }
  });

  it("builds every item of the real menus from a command that exists", () => {
    const menus = buildAppMenu(state, t);
    expect(menus.map((m) => m.id)).toEqual(["file", "edit", "timeline", "clip", "view", "help"]);
    for (const entry of menus.flatMap((m) => m.items)) {
      if (entry.kind === "registry") expect(names.has(entry.id), entry.id).toBe(true);
      if (entry.kind === "command") {
        const id = COMMAND_IDS[entry.command];
        expect(names.has(id) || keyed.has(id) || own.has(id), id).toBe(true);
      }
    }
  });
});

describe("read-only projects (WP-2H.04b)", () => {
  it("turns off every item that changes the project, Delete and Split included", () => {
    const menus = buildAppMenu({ ...state, readOnly: true }, t);
    const off = (id: string): boolean | undefined => {
      const entry = menus.flatMap((m) => m.items).find((e) => e.kind === "registry" && e.id === id);
      return entry?.kind === "registry" ? entry.enabled : undefined;
    };
    for (const id of ["item.delete", "clip.split", "track.add", "timeline.add_marker"]) {
      expect(off(id), id).toBe(false);
    }
  });
});

describe("an item that opens a form says so (WP-2H.04b)", () => {
  it("ends in an ellipsis exactly when the person is always asked for something", () => {
    const menus = buildAppMenu(state, t);
    for (const command of commandCatalog.getState().commands) {
      // The app's own items (New project…, Save as…) already follow the same rule by name.
      if (command.menu === undefined || appCommandOfId(command.name) !== undefined) continue;
      const label = t(menuLabelKey(command.menu));
      expect(label.endsWith("…"), command.name).toBe(alwaysAsks(command.inputSchema));
      expect(menus.flatMap((m) => m.items)).toContainEqual(
        expect.objectContaining({ kind: "registry", id: command.name, label }),
      );
    }
  });
});
