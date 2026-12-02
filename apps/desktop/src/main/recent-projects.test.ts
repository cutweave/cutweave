// SPDX-License-Identifier: GPL-3.0-or-later
import { describe, expect, it } from "vitest";
import { CloseGuard } from "./close-guard.ts";
import { MAX_RECENT, type RecentFiles, RecentProjects } from "./recent-projects.ts";

function memory(initial?: string): RecentFiles & { text: string | null } {
  const files = {
    text: initial ?? null,
    read: () => files.text,
    write: (_file: string, text: string) => {
      files.text = text;
    },
  };
  return files;
}

const root = process.platform === "win32" ? "C:\\projects" : "/projects";
const at = (name: string) => `${root}${process.platform === "win32" ? "\\" : "/"}${name}`;

describe("RecentProjects", () => {
  it("keeps the newest first, without repeats, and persists", () => {
    const files = memory();
    const recent = new RecentProjects("recent.json", files);
    recent.add(at("a"));
    recent.add(at("b"));
    recent.add(at("a"));
    expect(recent.list()).toEqual([at("a"), at("b")]);
    expect(new RecentProjects("recent.json", files).list()).toEqual([at("a"), at("b")]);
  });

  it("caps the list and removes entries", () => {
    const recent = new RecentProjects("recent.json", memory());
    for (let i = 0; i < MAX_RECENT + 5; i++) recent.add(at(`p${i}`));
    expect(recent.list()).toHaveLength(MAX_RECENT);
    expect(recent.list()[0]).toBe(at(`p${MAX_RECENT + 4}`));
    recent.remove(at(`p${MAX_RECENT + 4}`));
    expect(recent.list()).not.toContain(at(`p${MAX_RECENT + 4}`));
  });

  it("shows as many entries as the setting says, and keeps the older ones for when it grows", () => {
    let limit = 3;
    const recent = new RecentProjects("recent.json", memory(), () => limit);
    for (let i = 0; i < 8; i++) recent.add(at(`p${i}`));
    expect(recent.list()).toEqual([at("p7"), at("p6"), at("p5")]);
    limit = 5;
    expect(recent.list()).toHaveLength(5);
    limit = 0;
    expect(recent.list()).toEqual([]);
  });

  it("clears everything, the entries beyond the shown count too", () => {
    const files = memory();
    const recent = new RecentProjects("recent.json", files, () => 2);
    for (let i = 0; i < 5; i++) recent.add(at(`p${i}`));
    recent.clear();
    expect(recent.list()).toEqual([]);
    expect(new RecentProjects("recent.json", files, () => 25).list()).toEqual([]);
  });

  it("ignores relative paths and a damaged file", () => {
    const recent = new RecentProjects("recent.json", memory("not json"));
    expect(recent.list()).toEqual([]);
    recent.add("relative/path");
    recent.add("");
    expect(recent.list()).toEqual([]);
    const mixed = new RecentProjects("r.json", memory(JSON.stringify([at("ok"), "rel", 7, null])));
    expect(mixed.list()).toEqual([at("ok")]);
  });
});

describe("CloseGuard", () => {
  it("holds the first close while there are unsaved changes, then lets the confirmed one go", () => {
    const guard = new CloseGuard();
    expect(guard.holds(true)).toBe(false);
    guard.setDirty(true);
    expect(guard.holds(true)).toBe(true);
    expect(guard.holds(false)).toBe(false); // a dead renderer cannot answer
    guard.confirm();
    expect(guard.holds(true)).toBe(false);
    guard.setDirty(true); // more unsaved work asks again
    expect(guard.holds(true)).toBe(true);
    guard.reset();
    expect(guard.holds(true)).toBe(false);
  });

  it("holds nothing once the quit is past its point of no return (#343)", () => {
    const guard = new CloseGuard();
    guard.setDirty(true);
    expect(guard.holds(true)).toBe(true);
    // The engine is on its way out: unsaved changes reported from here cannot be settled, so
    // asking about them would hold the window open for an answer that never comes.
    guard.releaseForQuit();
    expect(guard.holds(true)).toBe(false);
    expect(guard.dirty).toBe(true); // still worth a log line, just not worth asking about
    guard.setDirty(true);
    expect(guard.holds(true)).toBe(false);
    // A window state that follows does not put the quit back before that point.
    guard.reset();
    guard.setDirty(true);
    expect(guard.holds(true)).toBe(false);
  });
});
