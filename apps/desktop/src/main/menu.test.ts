// SPDX-License-Identifier: GPL-3.0-or-later
import { readFileSync } from "node:fs";
import type { MenuItemConstructorOptions } from "electron";
import { describe, expect, it, vi } from "vitest";
import { MENU_COMMANDS, type MenuCommand, menuCommandName } from "../shared/api.ts";
import { NATIVE_MENU_COMMANDS } from "../shared/generated/menu.ts";
import { applicationMenuTemplate, buildMenuTemplate } from "./menu.ts";

function flatten(items: MenuItemConstructorOptions[]): MenuItemConstructorOptions[] {
  return items.flatMap((i) => [i, ...(Array.isArray(i.submenu) ? flatten(i.submenu) : [])]);
}

describe("buildMenuTemplate", () => {
  it("routes accelerators to validated renderer commands", () => {
    const send = vi.fn<(c: MenuCommand) => void>();
    const items = flatten(
      buildMenuTemplate({ platform: "win32", appName: "Cutweave", isDev: false, send }),
    );
    const byAccel = new Map(items.filter((i) => i.accelerator).map((i) => [i.accelerator, i]));
    for (const accel of [
      "CmdOrCtrl+Z",
      "Ctrl+Y",
      "CmdOrCtrl+S",
      "CmdOrCtrl+Shift+S",
      "CmdOrCtrl+N",
      "CmdOrCtrl+O",
      "CmdOrCtrl+M",
    ]) {
      byAccel.get(accel)?.click?.({} as never, undefined, {} as never);
    }
    expect(send.mock.calls.map((c) => c[0])).toEqual([
      "undo",
      "redo",
      "save",
      "saveAs",
      "new",
      "open",
      "export",
    ]);
  });

  it("has a File menu first and dev tools only in dev", () => {
    const build = (isDev: boolean) =>
      flatten(buildMenuTemplate({ platform: "linux", appName: "Cutweave", isDev, send: () => {} }));
    expect(build(false)[0]?.label).toBe("&File");
    expect(build(false).some((i) => i.role === "toggleDevTools")).toBe(false);
    expect(build(true).some((i) => i.role === "toggleDevTools")).toBe(true);
  });
});

describe("applicationMenuTemplate (WP-1M.09)", () => {
  const deps = (platform: NodeJS.Platform) => ({
    platform,
    appName: "Cutweave",
    isDev: true,
    send: () => {},
  });

  it("has no native menu on Windows and Linux (the editor draws its own menu bar)", () => {
    expect(applicationMenuTemplate(deps("win32"))).toBeNull();
    expect(applicationMenuTemplate(deps("linux"))).toBeNull();
  });

  it("keeps the native app menu on macOS, routing accelerators to the renderer", () => {
    const send = vi.fn<(c: MenuCommand) => void>();
    const template = applicationMenuTemplate({ ...deps("darwin"), send });
    expect(template?.map((m) => m.label)).toEqual([
      "Cutweave",
      "&File",
      "&Edit",
      "&Timeline",
      "&Clip",
      "&View",
      "&Help",
    ]);
    const items = flatten(template ?? []);
    items
      .find((i) => i.accelerator === "Cmd+Shift+Z")
      ?.click?.({} as never, undefined, {} as never);
    expect(send).toHaveBeenCalledWith("redo");
    // The app menu: About, then Settings… (⌘,), which the editor opens as its own dialog.
    const appMenu = flatten((template?.[0]?.submenu as MenuItemConstructorOptions[]) ?? []);
    expect(appMenu.map((i) => i.role ?? i.label).slice(0, 3)).toEqual([
      "about",
      undefined,
      "Settings…",
    ]);
    appMenu.find((i) => i.accelerator === "Cmd+,")?.click?.({} as never, undefined, {} as never);
    expect(send).toHaveBeenCalledWith("settings");
    // macOS needs the edit roles: Cmd+C/V/X/A in text fields go through them.
    expect(items.filter((i) => i.role).map((i) => i.role)).toEqual(
      expect.arrayContaining(["cut", "copy", "paste", "togglefullscreen", "about", "quit"]),
    );
  });

  it("lists View > Save Layout As… and sends it to the editor (WP-2H.01b; not run on macOS)", () => {
    const send = vi.fn<(c: MenuCommand) => void>();
    const template = applicationMenuTemplate({ ...deps("darwin"), send });
    const view = template?.find((m) => m.label === "&View")
      ?.submenu as MenuItemConstructorOptions[];
    expect(view.map((i) => i.label).filter(Boolean)[0]).toBe("Save Layout As…");
    view[0]?.click?.({} as never, undefined, {} as never);
    expect(send).toHaveBeenCalledWith("workspace.save_layout_as");
    // And it is on the list of commands the renderer accepts from the menu.
    expect(MENU_COMMANDS).toContain("workspace.save_layout_as");
  });

  it("sends Select all to the editor instead of highlighting the page's text (issue #270)", () => {
    const send = vi.fn<(c: MenuCommand) => void>();
    const items = flatten(applicationMenuTemplate({ ...deps("darwin"), send }) ?? []);
    expect(items.some((i) => i.role === "selectAll")).toBe(false);
    const item = items.find((i) => i.label === "Select All");
    // The key is shown and left to reach the page, where the timeline and the fields take it.
    expect(item).toMatchObject({ accelerator: "CmdOrCtrl+A", registerAccelerator: false });
    item?.click?.({} as never, undefined, {} as never);
    expect(send).toHaveBeenCalledWith("selectAll");
  });
});

describe("the native menu mirrors the command metadata (WP-2H.04b)", () => {
  const catalog = JSON.parse(
    readFileSync(new URL("../../../../schema/commands.json", import.meta.url), "utf8"),
  ) as { commands: { name: string; menu?: string }[] };
  const declared = catalog.commands.filter((c) => c.menu !== undefined);

  it("lists exactly the commands that declare a menu", () => {
    expect([...NATIVE_MENU_COMMANDS].sort()).toEqual(declared.map((c) => c.name).sort());
  });

  it("puts each command in the menu its metadata names and sends its name", () => {
    const send = vi.fn<(c: MenuCommand) => void>();
    const template =
      applicationMenuTemplate({ platform: "darwin", appName: "Cutweave", isDev: false, send }) ??
      [];
    for (const command of declared) {
      const [menu = ""] = (command.menu ?? "").split("/");
      const top = template.find((m) => m.label === `&${menu}`);
      const items = flatten((top?.submenu as MenuItemConstructorOptions[]) ?? []);
      send.mockClear();
      const sent = items
        .filter((i) => i.click !== undefined && i.role === undefined)
        .map((i) => {
          i.click?.({} as never, undefined, {} as never);
          return send.mock.calls.at(-1)?.[0];
        });
      expect(sent, command.name).toContain(menuCommandName(command.name as never));
    }
  });

  it("allows every name it sends on the menu channel", () => {
    for (const command of NATIVE_MENU_COMMANDS) {
      expect(MENU_COMMANDS).toContain(menuCommandName(command));
    }
  });
});
