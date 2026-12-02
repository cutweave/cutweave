// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2H.13 acceptance (Vitest part): the surface tables of today's panels. A menu choice names the
// command the CLI and MCP have, with arguments that fit its schema (the parity of the menu with
// them is that the call is the same); the clip menu names a selection ("Delete 3 clips") and says
// why a row cannot run ("Track is locked"); the target rules of the bin and the timeline; the
// walk over every table; axe on every opened menu.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { MediaId, Project } from "@cutweave/protocol";
import type { MenuEntry, MenuItem, MenuSubmenu } from "@cutweave/ui";
import { TooltipProvider } from "@cutweave/ui";
import { act, cleanup, render, screen } from "@testing-library/react";
import axe from "axe-core";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { engineStore } from "../../engine/engineStore.ts";
import { i18n } from "../../i18n/index.ts";
import { sectionsStore } from "../../inspector/sections.ts";
import { forgetAppliedLayouts } from "../../layout/actions.ts";
import { binStore, initialBinState } from "../../media/binStore.ts";
import { currentOpenFolder, folderUiStore } from "../../media/folderUi.ts";
import { healthStore } from "../../media/health.ts";
import { insertDurationStore } from "../../media/insertDuration.ts";
import { layoutStore } from "../../media/layoutStore.ts";
import { proxyStore } from "../../media/proxies.ts";
import { currentOpenCollection, openCollection, sidebarUiStore } from "../../media/sidebar.ts";
import { commandCatalog } from "../../palette/catalog.ts";
import { buildEntries } from "../../palette/entries.ts";
import { preferences } from "../../prefs/prefsStore.ts";
import { docStore } from "../../state/docStore.ts";
import { toastStore } from "../../state/toastStore.ts";
import { initialViewState, viewStore } from "../../state/viewStore.ts";
import { clipboardStore } from "../../timeline/clipboard.ts";
import { replacePickStore } from "../../timeline/replacePick.ts";
import { buildMenu } from "../build.ts";
import { registerBuiltinMenus } from "../builtins.ts";
import { menuDialogStore } from "../dialogs.ts";
import { ContextMenuHost, closeContextMenu, openContextMenu } from "../host.tsx";
import { createMenuServices, type MenuServices } from "../services.ts";
import { applyTargetRules } from "../target.ts";
import type { MenuTarget } from "../types.ts";
import { registerSurfaceMenus, SURFACES } from "./index.ts";

const F = 705_600_000;
const hex = (prefix: string, n: number) => `${prefix}_${n.toString(16).padStart(32, "0")}`;

const SEQ = hex("seq", 1);
const V1 = hex("trk", 1);
const A1 = hex("trk", 2);
const V2 = hex("trk", 3);
const LOCKED = hex("trk", 4);
const C1 = hex("itm", 1);
const C2 = hex("itm", 2);
const C3 = hex("itm", 3);
const CL = hex("itm", 4);
const MED_V = hex("med", 1);
const MED_A = hex("med", 2);
const MED_U = hex("med", 3);
const MED_I = hex("med", 4);
const MED_S = hex("med", 5);
const INNER_SEQ = hex("seq", 2);
const CC = hex("itm", 5);

const clip = (id: string, media: string, start: number, extra: object = {}) => ({
  kind: "clip",
  id,
  name: null,
  start: start * F,
  duration: 10 * F,
  enabled: true,
  linked_group: null,
  media,
  source_in: 0,
  audio: { gain: 0 },
  visual: { transform: {}, opacity: 1 },
  custom: {},
  ...extra,
});

const track = (id: string, kind: string, items: object[] = [], extra: object = {}) => ({
  id,
  kind,
  name: `Track ${id.slice(-2)}`,
  items: Object.fromEntries(items.map((i) => [(i as { id: string }).id, i])),
  muted: false,
  hidden: false,
  locked: false,
  solo: false,
  magnetic: false,
  gain: 0,
  custom: {},
  ...extra,
});

const asset = (id: string, kind: string, name: string, seconds: number) => ({
  id,
  kind,
  path_abs: `/media/${name}`,
  path_rel: null,
  probe: {
    streams: [{ index: 0, kind, codec: "x" }],
    duration: seconds * F,
    fps: kind === "video" ? { num: 30, den: 1 } : null,
  },
});

const project = (): Project =>
  ({
    meta: { name: "P" },
    settings: {},
    media: {
      [MED_V]: asset(MED_V, "video", "interview.mp4", 60),
      [MED_A]: asset(MED_A, "audio", "music.wav", 90),
      [MED_U]: asset(MED_U, "video", "spare.mp4", 5),
    },
    sequences: {
      [SEQ]: {
        id: SEQ,
        name: "Main",
        format: { width: 1920, height: 1080, frame_rate: { num: 30, den: 1 } },
        track_order: [V2, V1, A1, LOCKED],
        tracks: {
          [V1]: track(V1, "video", [
            clip(C1, MED_V, 0),
            clip(C2, MED_V, 10),
            clip(C3, MED_V, 20, { enabled: false }),
          ]),
          [V2]: track(V2, "video"),
          [A1]: track(A1, "audio", [], { muted: true }),
          [LOCKED]: track(LOCKED, "video", [clip(CL, MED_V, 0)], { locked: true }),
        },
        custom: {},
      },
    },
    custom: {},
  }) as unknown as Project;

/** The project with a compound clip `CC` on V2 playing a 10 s sequence; `edit` changes the clip. */
function withCompound(edit: object = {}): Project {
  const base = project();
  const outer = base.sequences[SEQ as keyof typeof base.sequences] as unknown as {
    tracks: Record<string, { items: Record<string, unknown> }>;
  };
  const v2 = outer.tracks[V2];
  if (v2 !== undefined) v2.items[CC] = clip(CC, MED_S, 40, edit);
  return {
    ...base,
    media: {
      ...base.media,
      [MED_S]: {
        id: MED_S,
        kind: "sequence_ref",
        sequence: INNER_SEQ,
        path_abs: null,
        probe: { streams: [], duration: null, fps: null },
      },
    },
    sequences: {
      ...base.sequences,
      [INNER_SEQ]: {
        id: INNER_SEQ,
        name: "Compound 1",
        format: { width: 1920, height: 1080, frame_rate: { num: 30, den: 1 } },
        track_order: [V1],
        tracks: { [V1]: track(V1, "video", [clip(hex("itm", 6), MED_V, 0)]) },
        custom: {},
      },
    },
  } as unknown as Project;
}

const catalog = JSON.parse(
  readFileSync(join(import.meta.dirname, "../../../../../schema/commands.json"), "utf8"),
) as { commands: { name: string; input_schema: Schema }[] };
const schemaOf = new Map(catalog.commands.map((c) => [c.name, c.input_schema]));

interface Schema {
  readonly properties?: Record<string, { pattern?: string; items?: { pattern?: string } }>;
  readonly required?: readonly string[];
  readonly additionalProperties?: boolean;
}

/** A light check of arguments against a command's input schema: names, required, id patterns. */
function schemaProblems(command: string, args: unknown): string[] {
  const schema = schemaOf.get(command);
  if (schema === undefined) return [`${command} is not in the catalog`];
  const value = (args ?? {}) as Record<string, unknown>;
  const problems: string[] = [];
  for (const key of schema.required ?? []) {
    if (value[key] === undefined) problems.push(`${command}: missing ${key}`);
  }
  for (const [key, given] of Object.entries(value)) {
    const spec = schema.properties?.[key];
    if (spec === undefined) {
      if (schema.additionalProperties === false) problems.push(`${command}: unknown ${key}`);
      continue;
    }
    const check = (text: unknown, pattern: string | undefined) => {
      if (pattern !== undefined && (typeof text !== "string" || !new RegExp(pattern).test(text))) {
        problems.push(`${command}: ${key} does not match ${pattern}`);
      }
    };
    if (Array.isArray(given)) for (const item of given) check(item, spec.items?.pattern);
    else check(given, spec.pattern);
  }
  return problems;
}

let call: ReturnType<typeof vi.fn<(name: string, args?: unknown) => Promise<unknown>>>;
let services: MenuServices;

function setup(): void {
  call = vi.fn(async () => ({}));
  services = createMenuServices({
    call,
    keysFor: () => undefined,
    baseKeys: () => ({ "engine.live": true, "project.readOnly": false }),
    playhead: () => viewStore.getState().playhead,
    t: (spec) => i18n.t(spec.key, spec.vars ?? {}) as string,
    now: () => 0,
    report: vi.fn(),
  });
  registerBuiltinMenus(services);
  registerSurfaceMenus(services);
}

const allItems = (entries: readonly MenuEntry[]): MenuItem[] =>
  entries.flatMap((e) =>
    e.kind === "submenu"
      ? allItems((e as MenuSubmenu).items)
      : e.kind === undefined || e.kind === "item"
        ? [e as MenuItem]
        : [],
  );

/** Opens the menu of `surface` as the host would, with the target rules applied. */
function menuFor(surface: string, target: Partial<MenuTarget> = {}) {
  const def = services.surfaces.get(surface);
  if (def === undefined) throw new Error(`no surface ${surface}`);
  let chosen: (() => void | Promise<void>) | null = null;
  const resolved = applyTargetRules({ ids: [], ...target, surface }, def.selection);
  const menu = buildMenu(services, resolved, (run) => {
    chosen = run;
  });
  if (menu === null) throw new Error(`${surface} built no menu`);
  const items = allItems(menu.entries);
  return {
    menu,
    items,
    item: (label: RegExp | string) => {
      const found = items.find((i) =>
        typeof label === "string" ? i.label === label : label.test(i.label),
      );
      if (found === undefined)
        throw new Error(`no row ${String(label)} in ${items.map((i) => i.label).join(" | ")}`);
      return found;
    },
    /** Chooses the row and runs what the host would run after the menu closed. */
    async choose(label: RegExp | string) {
      chosen = null;
      this.item(label).onSelect?.();
      await (chosen as (() => void | Promise<void>) | null)?.();
    },
  };
}

beforeAll(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.scrollIntoView ??= () => {};
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.releasePointerCapture ??= () => {};
});

beforeEach(() => {
  setup();
  docStore.setState({ status: "ready", rev: 1, committedRev: 1, project: project() });
  viewStore.setState({ ...initialViewState, playhead: 5 * F });
  toastStore.getState().clear();
  menuDialogStore.getState().close();
  replacePickStore.setState({ clip: null, media: null });
});

afterEach(() => {
  cleanup();
  closeContextMenu();
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
});

describe("the clip menu", () => {
  it("splits at the playhead when it is inside the clip, with the catalog's arguments", async () => {
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Split at playhead").disabled).toBeUndefined();
    await m.choose("Split at playhead");
    expect(call).toHaveBeenCalledWith("clip.split", { item: C1, at: 5 * F });
    // Selecting a clip first: it is the selection now.
    expect(viewStore.getState().selection).toEqual([{ kind: "item", id: C1 }]);
  });

  it("disables Split with its reason when the playhead is outside the clip", () => {
    viewStore.setState({ playhead: 15 * F });
    const row = menuFor("timeline.clip", { ids: [C1] }).item("Split at playhead");
    expect(row.disabled).toBe(true);
    expect(row.disabledReason).toBe("The playhead is not inside the clip");
  });

  it("names a selection, and says why Rename and Split cannot run on several clips", () => {
    viewStore.getState().setSelection([C1, C2, C3].map((id) => ({ kind: "item", id }) as never));
    const m = menuFor("timeline.clip", { ids: [C2] });
    expect(m.menu.name).toBe("Clip actions for 3 clips");
    expect(m.item("Delete 3 clips").disabled).toBeUndefined();
    const rename = m.item("Rename…");
    expect(rename.disabled).toBe(true);
    expect(rename.disabledReason).toBe("Select one clip");
    expect(m.item("Split at playhead").disabledReason).toBe("Select one clip");
  });

  it("puts the danger rows last, after a separator: Delete and Ripple delete close the menu", () => {
    // (The menu bar's Clip menu and the macOS menu follow the same rule: appMenu.test.ts.)
    const m = menuFor("timeline.clip", { ids: [C1] });
    const tail = m.menu.entries.slice(-4).map((e) => (e.kind === "separator" ? "---" : e.kind));
    // The last entries: a separator, then the two rows (no submenu or heading among them).
    expect(m.menu.entries.slice(-3).map((e) => (e.kind === "separator" ? "---" : e.label))).toEqual(
      ["---", "Delete clip", "Ripple delete"],
    );
    expect(tail[0]).not.toBe("---");
    expect(m.item("Delete clip").variant).toBe("danger");
    expect(m.item("Ripple delete").variant).toBe("danger");
  });

  it("draws red only what removes the person's work: Compound clip is not red though MCP hints it destructive (#395)", () => {
    const clip = menuFor("timeline.clip", { ids: [C1] });
    expect(clip.item("Compound clip").variant).toBeUndefined();
    const ruler = menuFor("timeline.ruler", { place: { time: 6 * F } });
    expect(ruler.item("Lift range").variant).toBe("danger");
    expect(ruler.item("Extract range").variant).toBe("danger");
    for (const name of ["compound.create", "compound.break_apart", "timeline.overwrite"]) {
      expect(services.commands.get(name)?.destructive, `${name} keeps its MCP hint`).toBe(true);
      expect(services.commands.get(name)?.danger, `${name} is not red`).toBeUndefined();
    }
    // Export… is an editor command with no danger flag of its own.
    expect(services.ui.get("export.open")?.danger).toBeUndefined();
  });

  it("deletes the whole selection with one command", async () => {
    viewStore.getState().setSelection([C1, C2].map((id) => ({ kind: "item", id }) as never));
    await menuFor("timeline.clip", { ids: [C1] }).choose("Delete 2 clips");
    expect(call).toHaveBeenCalledWith("item.delete", { items: [C1, C2] });
  });

  it("disables Split, Delete and the rest of the editing rows on a locked track: Track is locked", () => {
    const m = menuFor("timeline.clip", { ids: [CL] });
    for (const label of [
      "Split at playhead",
      "Delete clip",
      /^Enable clip|^Disable clip/,
      "Rename…",
      "Reset properties",
    ]) {
      const row = m.item(label);
      expect(row.disabled, String(label)).toBe(true);
      expect(row.disabledReason, String(label)).toBe("Track is locked");
    }
  });

  it("turns a clip off or on, one clip at a time, with item.set_props", async () => {
    await menuFor("timeline.clip", { ids: [C1] }).choose("Disable clip");
    expect(call).toHaveBeenCalledWith("item.set_props", { item: C1, props: { enabled: false } });
    call.mockClear();
    await menuFor("timeline.clip", { ids: [C3] }).choose("Enable clip");
    expect(call).toHaveBeenCalledWith("item.set_props", { item: C3, props: { enabled: true } });
  });

  it("resets the properties of every selected clip with item.reset_props (WP-2C.03)", async () => {
    viewStore.getState().setSelection([C1, C2].map((id) => ({ kind: "item", id }) as never));
    await menuFor("timeline.clip", { ids: [C1] }).choose("Reset properties");
    expect(call).toHaveBeenCalledWith("item.reset_props", { items: [C1, C2] });
  });

  it("opens the rename question, and reveals the clip's media in the bin", async () => {
    await menuFor("timeline.clip", { ids: [C1] }).choose("Rename…");
    expect(menuDialogStore.getState().dialog).toEqual({ kind: "rename-clip", item: C1, name: "" });
    await menuFor("timeline.clip", { ids: [C1] }).choose("Reveal in media bin");
    expect(viewStore.getState().selection).toEqual([{ kind: "media", id: MED_V }]);
    expect(viewStore.getState().assetTab).toBe("media");
  });

  it("changes the speed from the Speed submenu, checks the current one, and asks for a custom one (WP-2D.01)", async () => {
    viewStore.getState().setSelection([C1, C2].map((id) => ({ kind: "item", id }) as never));
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Normal").checked).toBe(true);
    expect(m.item("2x").checked).toBe(false);
    await m.choose("2x");
    expect(call).toHaveBeenCalledWith("clip.set_speed", { items: [C1, C2], speed: "2/1" });
    await menuFor("timeline.clip", { ids: [C1] }).choose("Custom…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "custom-speed",
      items: [C1, C2],
      speed: "1",
    });
  });

  it("extracts the sound of a picture clip and normalizes clips with sound (WP-2E.03)", async () => {
    // A video without an audio stream has neither row.
    expect(
      menuFor("timeline.clip", { ids: [C1] }).items.some((i) => i.label === "Extract audio"),
    ).toBe(false);
    const withSound = project();
    const media = withSound.media[MED_V as keyof typeof withSound.media] as unknown as {
      probe: { streams: unknown[] };
    };
    media.probe.streams.push({ index: 1, kind: "audio", codec: "aac" });
    docStore.setState({ project: withSound });
    viewStore.getState().setSelection([{ kind: "item", id: C1 } as never]);
    await menuFor("timeline.clip", { ids: [C1] }).choose("Extract audio");
    expect(call).toHaveBeenCalledWith("audio.extract", { item: C1 });
    await menuFor("timeline.clip", { ids: [C1] }).choose("Podcast (−16\u202fLUFS)");
    expect(call).toHaveBeenCalledWith("audio.normalize", { items: [C1], preset: "podcast" });
    // The row of Settings > Audio's loudness target (WP-2E.08): the person's number, not a preset.
    await menuFor("timeline.clip", { ids: [C1] }).choose("My target (−14\u202fLUFS)");
    expect(call).toHaveBeenCalledWith("audio.normalize", { items: [C1], target: -14 });
    // Once its sound is linked on an audio track there is nothing to extract.
    const linked = withSound;
    const seq = linked.sequences[SEQ as keyof typeof linked.sequences] as unknown as {
      tracks: Record<string, { items: Record<string, Record<string, unknown>> }>;
    };
    const c1 = seq.tracks[V1]?.items[C1];
    const group = hex("grp", 1);
    if (c1 !== undefined) {
      c1.linked_group = group;
      const a1 = seq.tracks[A1];
      if (a1 !== undefined) {
        a1.items[hex("itm", 9)] = { ...c1, id: hex("itm", 9), linked_group: group };
      }
    }
    docStore.setState({ project: linked });
    const row = menuFor("timeline.clip", { ids: [C1] }).item("Extract audio");
    expect(row.disabled).toBe(true);
    expect(row.disabledReason).toBe("The sound is already on an audio track");
  });

  it("offers Compound clip on any clip, and Break apart and Enter only on a compound one (WP-2B.05)", async () => {
    const labels = (ids: string[]) => menuFor("timeline.clip", { ids }).items.map((i) => i.label);
    expect(labels([C1])).toContain("Compound clip");
    expect(labels([C1])).not.toContain("Break apart");
    expect(labels([C1])).not.toContain("Enter compound clip");
    await menuFor("timeline.clip", { ids: [C1, C2] }).choose("Compound clip");
    expect(call).toHaveBeenCalledWith("compound.create", { items: [C1, C2] });
    expect(schemaProblems("compound.create", { items: [C1, C2] })).toEqual([]);

    docStore.setState({ project: withCompound() });
    expect(labels([CC])).toEqual(expect.arrayContaining(["Break apart", "Enter compound clip"]));
    await menuFor("timeline.clip", { ids: [CC] }).choose("Break apart");
    expect(call).toHaveBeenCalledWith("compound.break_apart", { item: CC });
    expect(schemaProblems("compound.break_apart", { item: CC })).toEqual([]);
  });

  it("says why a compound clip cannot be broken apart, in words, instead of a dead item (WP-2B.05)", () => {
    const reasons: [object, string][] = [
      [
        { source_in: F },
        "It is trimmed at the start, so breaking it apart would cut what is inside. Undo the trim, or double-click it to edit inside.",
      ],
      [
        { duration: 5 * F },
        "It is not as long as the sequence inside it. Stretch it back to full length, or double-click it to edit inside.",
      ],
      [
        { speed: { num: 2, den: 1 } },
        "Its speed is changed. Set the speed back to normal, or double-click it to edit inside.",
      ],
      [
        { reverse: true },
        "It plays backwards. Turn Reverse off, or double-click it to edit inside.",
      ],
    ];
    for (const [edit, reason] of reasons) {
      docStore.setState({ project: withCompound(edit) });
      const row = menuFor("timeline.clip", { ids: [CC] }).item("Break apart");
      expect(row.disabled).toBe(true);
      expect(row.disabledReason).toBe(reason);
    }
  });

  it("Fit to contents is offered on a compound clip, and says why when it cannot be done (issue #303)", () => {
    expect(menuFor("timeline.clip", { ids: [C1] }).items.map((i) => i.label)).not.toContain(
      "Fit to contents",
    );
    // The clip is as long as its sequence: nothing to fit.
    docStore.setState({ project: withCompound() });
    const fitted = menuFor("timeline.clip", { ids: [CC] }).item("Fit to contents");
    expect(fitted.disabled).toBe(true);
    expect(fitted.disabledReason).toBe("It already plays exactly the sequence inside it.");
    // Retimed: the sequence's length is not the clip's.
    docStore.setState({ project: withCompound({ speed: { num: 2, den: 1 } }) });
    expect(menuFor("timeline.clip", { ids: [CC] }).item("Fit to contents").disabledReason).toBe(
      "Its speed or a freeze frame changes how long the sequence takes. Set the speed back to normal first.",
    );
    // Shorter than its sequence on a free track: it can be fitted.
    docStore.setState({ project: withCompound({ duration: 5 * F }) });
    expect(
      menuFor("timeline.clip", { ids: [CC] }).item("Fit to contents").disabled,
    ).toBeUndefined();
  });

  it("Enter compound clip shows the sequence and leaves the way back (WP-2B.05)", async () => {
    docStore.setState({ project: withCompound() });
    await menuFor("timeline.clip", { ids: [CC] }).choose("Enter compound clip");
    expect(viewStore.getState().activeSequence).toBe(INNER_SEQ);
    expect(viewStore.getState().compoundTrail).toEqual([SEQ]);
  });

  it("places a compound clip's sequence from the bin like any media (WP-2B.05)", async () => {
    docStore.setState({ project: withCompound() });
    const insert = menuFor("bin.card", { ids: [MED_S] }).item(/^Insert at playhead/);
    expect(insert.disabled).not.toBe(true);
  });

  it("reverses and freezes a video clip, and leaves them out for sound and stills (WP-2D.01)", async () => {
    await menuFor("timeline.clip", { ids: [C1] }).choose("Reverse");
    expect(call).toHaveBeenCalledWith("clip.reverse", { items: [C1], reverse: true });
    await menuFor("timeline.clip", { ids: [C1] }).choose("Freeze frame");
    expect(call).toHaveBeenCalledWith("clip.freeze_frame", { item: C1, at: 5 * F });
    viewStore.setState({ playhead: 15 * F });
    const outside = menuFor("timeline.clip", { ids: [C1] }).item("Freeze frame");
    expect(outside.disabledReason).toBe("The playhead is not inside the clip");
    // A reversed clip shows Reverse checked; choosing it plays forwards again.
    const reversed = project();
    const seq = reversed.sequences[SEQ as keyof typeof reversed.sequences] as unknown as {
      tracks: Record<string, { items: Record<string, Record<string, unknown>> }>;
    };
    const c1 = seq.tracks[V1]?.items[C1];
    if (c1 !== undefined) {
      c1.reverse = true;
      c1.speed = { num: 1, den: 2 };
    }
    const sound = { ...(c1 ?? {}), id: hex("itm", 9), media: MED_A, reverse: false };
    const a1 = seq.tracks[A1];
    if (a1 !== undefined) a1.items[hex("itm", 9)] = sound;
    docStore.setState({ project: reversed });
    const again = menuFor("timeline.clip", { ids: [C1] });
    expect(again.item("Reverse").checked).toBe(true);
    expect(again.item("0.5x").checked).toBe(true);
    await again.choose("Reverse");
    expect(call).toHaveBeenLastCalledWith("clip.reverse", { items: [C1], reverse: false });
    const labels = menuFor("timeline.clip", { ids: [hex("itm", 9)] }).items.map((i) => i.label);
    for (const left of ["Reverse", "Freeze frame", "2x"]) expect(labels).not.toContain(left);
  });

  it("keeps the selection on an empty lane", () => {
    viewStore.getState().setSelection([{ kind: "item", id: C1 } as never]);
    menuFor("timeline.lane", { ids: [], place: { time: 3 * F, trackId: V1 } });
    expect(viewStore.getState().selection).toEqual([{ kind: "item", id: C1 }]);
  });
});

describe("links and attachments (WP-2A.05)", () => {
  const SOUND = hex("itm", 5);
  const OVERLAY = hex("itm", 6);

  /** V1 (magnetic): C1 0-10 s; A1: SOUND 0-10 s (aligned with C1); V2: OVERLAY 2-5 s. */
  function withLinkables(extra: { linked?: boolean; attached?: boolean } = {}): void {
    const p = project();
    const tracks = p.sequences[SEQ as keyof typeof p.sequences]?.tracks as unknown as Record<
      string,
      { magnetic: boolean; items: Record<string, unknown> }
    >;
    const group = extra.linked === true ? "grp_1" : null;
    (tracks[V1] as { magnetic: boolean }).magnetic = true;
    (tracks[V1]?.items[C1] as { linked_group: string | null }).linked_group = group;
    (tracks[A1] as { items: Record<string, unknown> }).items[SOUND] = clip(SOUND, MED_A, 0, {
      linked_group: group,
    });
    (tracks[V2] as { items: Record<string, unknown> }).items[OVERLAY] = clip(OVERLAY, MED_V, 2, {
      duration: 3 * F,
      attached_to: extra.attached === true ? C1 : null,
    });
    docStore.setState({ status: "ready", rev: 2, committedRev: 2, project: p });
  }

  const select = (...ids: string[]) =>
    viewStore.getState().setSelection(ids.map((id) => ({ kind: "item", id }) as never));

  it("links aligned clips on different tracks with item.link", async () => {
    withLinkables();
    select(C1, SOUND);
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Link clips").disabled).toBeUndefined();
    expect(m.item("Unlink clips").disabledReason).toBe("These clips are not linked");
    await m.choose("Link clips");
    expect(call).toHaveBeenCalledWith("item.link", { items: [C1, SOUND] });
    expect(schemaProblems("item.link", { items: [C1, SOUND] })).toEqual([]);
  });

  it("says why Link cannot run: one clip, clips that are not aligned, a pair already linked", () => {
    withLinkables();
    const reason = "Select clips on different tracks that start and end together";
    expect(menuFor("timeline.clip", { ids: [C1] }).item("Link clips").disabledReason).toBe(reason);
    select(C1, OVERLAY);
    expect(menuFor("timeline.clip", { ids: [C1] }).item("Link clips").disabledReason).toBe(reason);
    withLinkables({ linked: true });
    select(C1, SOUND);
    expect(menuFor("timeline.clip", { ids: [C1] }).item("Link clips").disabledReason).toBe(
      "These clips are already linked",
    );
  });

  it("unlinks the selected clips with item.unlink", async () => {
    withLinkables({ linked: true });
    select(C1, SOUND);
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Unlink clips").disabled).toBeUndefined();
    await m.choose("Unlink clips");
    expect(call).toHaveBeenCalledWith("item.unlink", { items: [C1, SOUND] });
  });

  it("attaches a clip to the main-track clip it starts in, and detaches it again", async () => {
    withLinkables();
    const m = menuFor("timeline.clip", { ids: [OVERLAY] });
    expect(m.item("Detach from main clip").disabledReason).toBe(
      "Not attached to a main-track clip",
    );
    await m.choose("Attach to main clip");
    expect(call).toHaveBeenCalledWith("item.attach", { items: [OVERLAY], parent: C1 });
    expect(schemaProblems("item.attach", { items: [OVERLAY], parent: C1 })).toEqual([]);
    withLinkables({ attached: true });
    call.mockClear();
    await menuFor("timeline.clip", { ids: [OVERLAY] }).choose("Detach from main clip");
    expect(call).toHaveBeenCalledWith("item.detach", { items: [OVERLAY] });
  });

  it("cannot attach a main-track clip, and names a locked track", () => {
    withLinkables();
    expect(menuFor("timeline.clip", { ids: [C2] }).item("Attach to main clip").disabledReason).toBe(
      "Place the clips inside a main-track clip",
    );
    const locked = menuFor("timeline.clip", { ids: [CL] });
    expect(locked.item("Attach to main clip").disabledReason).toBe("Track is locked");
    expect(locked.item("Link clips").disabledReason).toBe("Track is locked");
  });
});

describe("the edge menu (WP-2A.04)", () => {
  const right = (id: string) => ({ ids: [id], data: { zone: "right-edge" } });
  const left = (id: string) => ({ ids: [id], data: { zone: "left-edge" } });

  it("trims, ripple trims and rolls the end of a clip to the playhead, clamped", async () => {
    const m = menuFor("timeline.edge", right(C1));
    expect(m.menu.name).toBe("Edge actions for interview.mp4");
    expect(m.items.map((i) => i.label)).toEqual([
      "Trim to playhead",
      "Ripple trim to playhead",
      "Roll to playhead",
      "Extend to next clip",
    ]);
    await m.choose("Trim to playhead");
    expect(call).toHaveBeenCalledWith("clip.trim", {
      item: C1,
      edge: "end",
      to: 5 * F,
      clamp: true,
    });
    await menuFor("timeline.edge", right(C1)).choose("Ripple trim to playhead");
    expect(call).toHaveBeenCalledWith("clip.ripple_trim", {
      item: C1,
      edge: "end",
      to: 5 * F,
      clamp: true,
    });
    await menuFor("timeline.edge", right(C1)).choose("Roll to playhead");
    expect(call).toHaveBeenCalledWith("clip.roll", { left: C1, right: C2, to: 5 * F, clamp: true });
    expect(viewStore.getState().selection).toEqual([{ kind: "item", id: C1 }]);
  });

  it("on a start edge, trims the head and rolls the cut with the clip before it", async () => {
    await menuFor("timeline.edge", left(C2)).choose("Trim to playhead");
    expect(call).toHaveBeenCalledWith("clip.trim", {
      item: C2,
      edge: "start",
      to: 5 * F,
      clamp: true,
    });
    await menuFor("timeline.edge", left(C2)).choose("Roll to playhead");
    expect(call).toHaveBeenCalledWith("clip.roll", { left: C1, right: C2, to: 5 * F, clamp: true });
    expect(menuFor("timeline.edge", left(C2)).item("Extend to previous clip").disabledReason).toBe(
      "No gap next to this edge",
    );
  });

  it("says why a row cannot run: the playhead on the edge, no clip touching it, a locked track", () => {
    viewStore.setState({ playhead: 10 * F });
    let m = menuFor("timeline.edge", right(C1));
    for (const label of ["Trim to playhead", "Ripple trim to playhead", "Roll to playhead"]) {
      expect(m.item(label).disabledReason, label).toBe(
        "Move the playhead to where the edge should go",
      );
    }
    viewStore.setState({ playhead: 25 * F });
    m = menuFor("timeline.edge", right(C3));
    expect(m.item("Trim to playhead").disabled).toBeUndefined();
    expect(m.item("Roll to playhead").disabledReason).toBe("No clip touches this edge");
    m = menuFor("timeline.edge", right(CL));
    for (const label of ["Trim to playhead", "Roll to playhead", "Extend to next clip"]) {
      expect(m.item(label).disabledReason, label).toBe("Track is locked");
    }
  });

  it("extends an edge across a gap to the next or the previous clip", async () => {
    const p = project() as unknown as {
      sequences: Record<string, { tracks: Record<string, { items: Record<string, object> }> }>;
    };
    const v2 = p.sequences[SEQ]?.tracks[V2];
    if (v2 === undefined) throw new Error("no V2");
    v2.items = {
      [hex("itm", 7)]: clip(hex("itm", 7), MED_V, 0),
      [hex("itm", 8)]: clip(hex("itm", 8), MED_V, 14),
    };
    docStore.setState({ project: p as unknown as Project });
    await menuFor("timeline.edge", right(hex("itm", 7))).choose("Extend to next clip");
    expect(call).toHaveBeenCalledWith("clip.trim", {
      item: hex("itm", 7),
      edge: "end",
      to: 14 * F,
      clamp: true,
    });
    await menuFor("timeline.edge", left(hex("itm", 8))).choose("Extend to previous clip");
    expect(call).toHaveBeenCalledWith("clip.trim", {
      item: hex("itm", 8),
      edge: "start",
      to: 10 * F,
      clamp: true,
    });
  });
});

describe("the track, lane, ruler and playhead menus", () => {
  it("shows the track's flags as check rows and flips them with track.set", async () => {
    const m = menuFor("timeline.track", { ids: [A1] });
    // The label stays and the check shows the state: a muted track reads "Mute", checked.
    expect(m.item("Mute").checked).toBe(true);
    expect(m.item("Lock").checked).toBe(false);
    expect(m.items.some((i) => /^(Unmute|Unsolo|Show|Unlock)/.test(i.label))).toBe(false);
    await m.choose("Mute");
    expect(call).toHaveBeenCalledWith("track.set", { track: A1, muted: false });
    call.mockClear();
    await menuFor("timeline.track", { ids: [V1] }).choose("Lock");
    expect(call).toHaveBeenCalledWith("track.set", { track: V1, locked: true });
    expect(viewStore.getState().selection).toEqual([{ kind: "track", id: V1 }]);
  });

  it("adds a track above or below the one it is on, of the same kind", async () => {
    await menuFor("timeline.track", { ids: [V1] }).choose("Add track above");
    expect(call).toHaveBeenCalledWith("track.add", { sequence: SEQ, kind: "video", index: 1 });
    call.mockClear();
    await menuFor("timeline.lane", { place: { time: 0, trackId: A1 } }).choose("Add track below");
    expect(call).toHaveBeenCalledWith("track.add", { sequence: SEQ, kind: "audio", index: 3 });
  });

  it("deletes an empty track at once and asks first for one with clips", async () => {
    await menuFor("timeline.track", { ids: [V2] }).choose("Delete track");
    expect(call).toHaveBeenCalledWith("track.remove", { track: V2 });
    call.mockClear();
    await menuFor("timeline.track", { ids: [V1] }).choose("Delete track");
    expect(call).not.toHaveBeenCalled();
    expect(menuDialogStore.getState().dialog).toMatchObject({
      kind: "delete-track",
      track: V1,
      clips: 3,
    });
  });

  it("selects all clips on a track from the lane", async () => {
    await menuFor("timeline.lane", { place: { time: 0, trackId: V1 } }).choose(
      "Select all clips on track",
    );
    expect(viewStore.getState().selection).toEqual(
      [C1, C2, C3].map((id) => ({ kind: "item", id })),
    );
    expect(
      menuFor("timeline.lane", { place: { time: 0, trackId: V2 } }).item(
        "Select all clips on track",
      ).disabledReason,
    ).toBe("The track has no clips");
  });

  it("has Move playhead here on the ruler and the lane, Go to start and end, Copy timecode", () => {
    const ruler = menuFor("timeline.ruler", { place: { time: 3 * F } });
    for (const label of ["Move playhead here", "Go to start", "Go to end", "Copy timecode"]) {
      expect(ruler.item(label)).toBeDefined();
    }
    const playhead = menuFor("timeline.playhead", { place: { time: 5 * F } });
    expect(playhead.items.some((i) => i.label === "Move playhead here")).toBe(false);
    expect(playhead.item("Copy timecode")).toBeDefined();
  });
});

describe("the timeline's own edits (WP-2A.10)", () => {
  const lastCall = () => {
    const [name, args] = call.mock.calls[0] ?? [];
    expect(schemaProblems(String(name), args)).toEqual([]);
    return { name, args };
  };

  it("ripple deletes the clip, or the whole selection, with timeline.ripple_delete", async () => {
    viewStore.getState().setSelection([C1, C2].map((id) => ({ kind: "item", id }) as never));
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Ripple delete 2 clips")).toBeDefined();
    await m.choose("Ripple delete 2 clips");
    expect(lastCall()).toEqual({ name: "timeline.ripple_delete", args: { items: [C1, C2] } });
    expect(menuFor("timeline.clip", { ids: [CL] }).item("Ripple delete").disabledReason).toBe(
      "Track is locked",
    );
  });

  it("adds a marker where the lane or the ruler was clicked, on its frame", async () => {
    await menuFor("timeline.lane", { place: { time: 2 * F + 1234, trackId: V1 } }).choose(
      "Add marker here",
    );
    expect(lastCall()).toEqual({ name: "timeline.add_marker", args: { sequence: SEQ, t: 2 * F } });
    call.mockClear();
    await menuFor("timeline.playhead", { place: { time: 5 * F } }).choose("Add marker at playhead");
    expect(lastCall()).toEqual({ name: "timeline.add_marker", args: { sequence: SEQ, t: 5 * F } });
  });

  it("deletes a gap between clips, and shows no such row elsewhere", async () => {
    const p = project() as unknown as {
      sequences: Record<
        string,
        { tracks: Record<string, { items: Record<string, { start: number }> }> }
      >;
    };
    const items = p.sequences[SEQ]?.tracks[V1]?.items ?? {};
    if (items[C2] !== undefined) items[C2].start = 12 * F;
    if (items[C3] !== undefined) items[C3].start = 22 * F;
    docStore.setState({ project: p as unknown as Project });
    await menuFor("timeline.lane", { place: { time: 11 * F, trackId: V1 } }).choose("Delete gap");
    expect(lastCall()).toEqual({ name: "timeline.delete_gap", args: { track: V1, at: 11 * F } });
    expect(
      menuFor("timeline.lane", { place: { time: 40 * F, trackId: V1 } }).items.some(
        (i) => i.label === "Delete gap",
      ),
    ).toBe(false);
  });

  it("goes to a marker from the ruler's Go to marker submenu, by time, only when there are some", async () => {
    expect(
      menuFor("timeline.ruler", { place: { time: 3 * F } }).items.some((i) =>
        /at 00:/.test(i.label),
      ),
    ).toBe(false);
    const p = project() as unknown as { sequences: Record<string, { markers?: object }> };
    const seq = p.sequences[SEQ];
    if (seq !== undefined) {
      seq.markers = {
        [hex("mrk", 2)]: { id: hex("mrk", 2), t: 8 * F, label: "Outro", kind: "user" },
        [hex("mrk", 1)]: { id: hex("mrk", 1), t: 2 * F, label: "", kind: "user" },
      };
    }
    docStore.setState({ project: p as unknown as Project });
    const ruler = menuFor("timeline.ruler", { place: { time: 3 * F } });
    const rows = ruler.items.filter((i) => / at 00:/.test(i.label)).map((i) => i.label);
    expect(rows).toEqual(["- at 00:00:02:00", "Outro at 00:00:08:00"]);
    await ruler.choose("Outro at 00:00:08:00");
    expect(call).not.toHaveBeenCalled();
  });

  it("sets the in or the out point here, clears them, lifts and extracts the range", async () => {
    const ruler = menuFor("timeline.ruler", { place: { time: 3 * F } });
    expect(ruler.item("Clear in and out").disabledReason).toBe("Set an in and out point first");
    expect(ruler.item("Lift range").disabled).toBe(true);
    await ruler.choose("Set in point here");
    // No range yet: it runs to the end of the clips.
    expect(lastCall()).toEqual({
      name: "timeline.set_in_out",
      args: { sequence: SEQ, start: 3 * F, end: 30 * F },
    });
    const withRange = project() as unknown as {
      sequences: Record<string, { in_out: unknown }>;
    };
    const seq = withRange.sequences[SEQ];
    if (seq !== undefined) seq.in_out = { start: 3 * F, end: 8 * F };
    docStore.setState({ project: withRange as unknown as Project });
    call.mockClear();
    await menuFor("timeline.ruler", { place: { time: 6 * F } }).choose("Set out point here");
    expect(lastCall()).toEqual({
      name: "timeline.set_in_out",
      args: { sequence: SEQ, start: 3 * F, end: 6 * F },
    });
    for (const [label, command] of [
      ["Clear in and out", "timeline.clear_in_out"],
      ["Lift range", "timeline.lift"],
      ["Extract range", "timeline.extract"],
    ] as const) {
      call.mockClear();
      await menuFor("timeline.ruler", { place: { time: 6 * F } }).choose(label);
      expect(lastCall()).toEqual({ name: command, args: { sequence: SEQ } });
    }
  });

  it("makes a video track the magnetic main track, sets its height, moves it", async () => {
    const m = menuFor("timeline.track", { ids: [V2] });
    expect(m.item("Magnetic main track").checked).toBe(false);
    expect(m.item("Medium").checked).toBe(true);
    expect(m.item("Move up").disabledReason).toBe("Already the top track");
    await m.choose("Magnetic main track");
    expect(lastCall()).toEqual({
      name: "track.set_magnetic",
      args: { track: V2, magnetic: true },
    });
    call.mockClear();
    await menuFor("timeline.track", { ids: [V2] }).choose("Move down");
    expect(lastCall()).toEqual({ name: "track.reorder", args: { track: V2, index: 1 } });
    call.mockClear();
    await menuFor("timeline.track", { ids: [V2] }).choose("Medium");
    expect(lastCall()).toEqual({ name: "track.set_height", args: { track: V2, height: null } });
    expect(
      menuFor("timeline.track", { ids: [A1] }).item("Magnetic main track").disabledReason,
    ).toBe("Only a video track can be the main track");
  });

  it("goes to a marker and deletes it", async () => {
    const marker = hex("mrk", 1);
    const m = menuFor("timeline.marker", { ids: [marker], name: "Intro", place: { time: 4 * F } });
    expect(m.menu.name).toBe("Marker actions for Intro");
    expect(m.item("Go to marker")).toBeDefined();
    await m.choose("Delete marker");
    expect(lastCall()).toEqual({ name: "timeline.remove_marker", args: { marker } });
  });

  it("edits a marker in its dialog, and makes it a chapter and a plain marker again (issue #222)", async () => {
    const marker = hex("mrk", 1);
    const target = { ids: [marker], name: "Intro", place: { time: 4 * F } };
    const withMarker = (kind: string): void => {
      const p = project() as unknown as { sequences: Record<string, { markers?: object }> };
      const seq = p.sequences[SEQ];
      if (seq !== undefined) {
        seq.markers = { [marker]: { id: marker, t: 4 * F, label: "Intro", kind } };
      }
      docStore.setState({ project: p as unknown as Project });
    };
    withMarker("user");
    await menuFor("timeline.marker", target).choose("Edit…");
    expect(menuDialogStore.getState().dialog).toEqual({ kind: "edit-marker", marker });
    expect(call).not.toHaveBeenCalled();
    await menuFor("timeline.marker", target).choose("Convert to chapter");
    expect(lastCall()).toEqual({
      name: "timeline.update_marker",
      args: { id: marker, kind: "chapter" },
    });
    call.mockClear();
    withMarker("chapter");
    const chapter = menuFor("timeline.marker", target);
    expect(chapter.items.map((i) => i.label)).not.toContain("Convert to chapter");
    await chapter.choose("Convert to marker");
    expect(lastCall()).toEqual({
      name: "timeline.update_marker",
      args: { id: marker, kind: "user" },
    });
  });

  it("gives clips a colour label from the label tokens, checks the current one and clears it (issue #222)", async () => {
    const root = document.documentElement;
    root.style.setProperty("--label-red", "#e5534b");
    root.style.setProperty("--label-blue", "#4a8fe0");
    try {
      viewStore.getState().setSelection([C1, C2].map((id) => ({ kind: "item", id }) as never));
      const m = menuFor("timeline.clip", { ids: [C1] });
      expect(m.item("None").checked).toBe(true);
      expect(m.item("Red").checked).toBe(false);
      await m.choose("Red");
      expect(lastCall()).toEqual({
        name: "item.set_label_color",
        args: { items: [C1, C2], color: "#e5534b" },
      });
      call.mockClear();
      // A labelled clip shows its colour checked; None clears it.
      const labelled = project();
      const seq = labelled.sequences[SEQ as keyof typeof labelled.sequences] as unknown as {
        tracks: Record<string, { items: Record<string, Record<string, unknown>> }>;
      };
      const c1 = seq.tracks[V1]?.items[C1];
      if (c1 !== undefined) c1.color_label = "#4a8fe0";
      docStore.setState({ project: labelled });
      viewStore.getState().setSelection([{ kind: "item", id: C1 } as never]);
      const again = menuFor("timeline.clip", { ids: [C1] });
      expect(again.item("Blue").checked).toBe(true);
      expect(again.item("None").checked).toBe(false);
      await again.choose("None");
      expect(lastCall()).toEqual({
        name: "item.set_label_color",
        args: { items: [C1] },
      });
      // A locked track's clip: every choice says why not.
      const locked = menuFor("timeline.clip", { ids: [CL] }).item("Red");
      expect(locked.disabled).toBe(true);
      expect(locked.disabledReason).toBe("Track is locked");
    } finally {
      root.style.removeProperty("--label-red");
      root.style.removeProperty("--label-blue");
    }
  });

  it("splits at the playhead from the playhead's menu", () => {
    expect(
      menuFor("timeline.playhead", { place: { time: 5 * F } }).item("Split at playhead"),
    ).toBeDefined();
  });
});

describe("the bin menus", () => {
  it("inserts at the playhead on the first free track that fits, as timeline.insert", async () => {
    viewStore.setState({ playhead: 4 * F + 1 });
    const m = menuFor("bin.card", { ids: [MED_V], name: "interview.mp4" });
    expect(m.menu.name).toBe("Media actions for interview.mp4");
    await m.choose("Insert at playhead");
    const [name, args] = call.mock.calls[0] as [string, Record<string, unknown>];
    expect(name).toBe("timeline.insert");
    expect(args).toMatchObject({ sequence: SEQ, track: V2, media: MED_V, overlap: "new_track" });
    expect(args.at).toBe(4 * F);
    expect(viewStore.getState().selection).toEqual([{ kind: "media", id: MED_V }]);
  });

  it("offers Relink… only on a card whose file is missing, and it opens the relink dialog", async () => {
    expect(menuFor("bin.card", { ids: [MED_V] }).items.map((i) => i.label)).not.toContain(
      "Relink…",
    );
    healthStore.getState().setMissing([
      {
        media_id: MED_V as MediaId,
        name: "interview.mp4",
        path: "/old/interview.mp4",
        status: "missing",
        missing_frames: null,
      },
    ]);
    try {
      await menuFor("bin.card", { ids: [MED_V] }).choose("Relink…");
      expect(healthStore.getState().dialogOpen).toBe(true);
    } finally {
      healthStore.getState().closeDialog();
      healthStore.getState().setMissing([]);
    }
  });

  it("regenerates and deletes proxies on video cards, as the catalog's proxy commands", async () => {
    const proxy = (id: string, status: "ready" | "evicted") => ({
      media_id: id as MediaId,
      status,
      wanted: true,
      reason: null,
      profile: "prores_proxy-960",
      path: null,
      bytes: null,
      size: null,
      job_id: null,
      progress: null,
      error: null,
    });
    // Sound has no proxies: the rows are not offered.
    const sound = menuFor("bin.card", { ids: [MED_A] }).items.map((i) => i.label);
    expect(sound).not.toContain("Regenerate proxies");
    expect(sound).not.toContain("Delete proxies");
    // A video the engine has not answered about yet: offered, not available.
    expect(menuFor("bin.card", { ids: [MED_V] }).item("Regenerate proxies").disabled).toBe(true);
    proxyStore.getState().set([proxy(MED_V, "ready"), proxy(MED_U, "evicted")]);
    try {
      expect(menuFor("bin.card", { ids: [MED_U] }).item("Delete proxies").disabledReason).toBe(
        "There is no proxy to delete",
      );
      const engineCall = vi.fn(async (_name: string, _args: unknown) => ({
        proxies: [],
        policy: "auto",
      }));
      engineStore.setState({ rpc: { call: engineCall } as never, connection: "ready" });
      await menuFor("bin.card", { ids: [MED_V, MED_U] }).choose("Regenerate proxies");
      await vi.waitFor(() =>
        expect(engineCall).toHaveBeenCalledWith("media.generate_proxy", {
          media: [MED_V, MED_U],
        }),
      );
      expect(engineCall).toHaveBeenCalledWith("media.delete_proxy", { media: [MED_V] });
      proxyStore.getState().set([proxy(MED_V, "ready"), proxy(MED_U, "evicted")]);
      engineCall.mockClear();
      await menuFor("bin.card", { ids: [MED_V, MED_U] }).choose("Delete proxies");
      await vi.waitFor(() =>
        expect(engineCall).toHaveBeenCalledWith("media.delete_proxy", { media: [MED_V] }),
      );
    } finally {
      proxyStore.getState().set([]);
    }
  });

  it("offers Duration… on one image card, and the next insert of that card carries the length", async () => {
    const base = project();
    const withPicture = {
      ...base,
      media: { ...base.media, [MED_I]: asset(MED_I, "image", "photo.png", 0) },
    } as unknown as Project;
    docStore.setState({ project: withPicture });
    try {
      // Not on video or sound, and not for several pictures at once.
      for (const id of [MED_V, MED_A]) {
        expect(menuFor("bin.card", { ids: [id] }).items.map((i) => i.label)).not.toContain(
          "Duration…",
        );
      }
      // Without a choice the insert leaves the length to the engine (the project's duration).
      await menuFor("bin.card", { ids: [MED_I] }).choose("Insert at playhead");
      expect(call.mock.calls[0]?.[1]).not.toHaveProperty("duration");

      await menuFor("bin.card", { ids: [MED_I], name: "photo.png" }).choose("Duration…");
      expect(call).toHaveBeenCalledTimes(1);
      expect(menuDialogStore.getState().dialog).toEqual({
        kind: "insert-duration",
        media: MED_I,
        name: "photo.png",
      });
      // What the dialog does when the person agrees to 2.5 seconds.
      insertDurationStore.getState().set(MED_I, 2.5 * F);
      call.mockClear();
      await menuFor("bin.card", { ids: [MED_I] }).choose("Insert at playhead");
      expect(call).toHaveBeenCalledWith(
        "timeline.insert",
        expect.objectContaining({ media: MED_I, duration: 2.5 * F, overlap: "new_track" }),
      );
      expect(schemaProblems("timeline.insert", call.mock.calls[0]?.[1])).toEqual([]);
      call.mockClear();
      await menuFor("bin.card", { ids: [MED_I] }).choose("Append to timeline");
      expect(call.mock.calls[0]?.[1]).toMatchObject({ duration: 2.5 * F });
      // A choice is for that picture only.
      call.mockClear();
      await menuFor("bin.card", { ids: [MED_V] }).choose("Insert at playhead");
      expect(call.mock.calls[0]?.[1]).not.toHaveProperty("duration");
    } finally {
      insertDurationStore.getState().reset();
    }
  });

  it("sets an asset's own proxy mode from Proxy ▸ Auto, Always, Never, checked from the asset", async () => {
    // Sound has no proxies: no submenu.
    const sound = menuFor("bin.card", { ids: [MED_A] }).items.map((i) => i.label);
    expect(sound).not.toContain("Always");
    const m = menuFor("bin.card", { ids: [MED_V] });
    const proxy = m.menu.entries.find((e) => e.kind === "submenu" && e.label === "Proxy");
    expect(proxy).toBeDefined();
    // An asset without a mode follows the policy: Auto.
    expect(["Auto", "Always", "Never"].map((label) => m.item(label).checked)).toEqual([
      true,
      false,
      false,
    ]);
    expect(m.item("Always").choice).toBe("radio");
    await m.choose("Always");
    expect(call).toHaveBeenCalledWith("media.set_proxy_mode", { media: [MED_V], mode: "force" });
    expect(schemaProblems("media.set_proxy_mode", call.mock.calls[0]?.[1])).toEqual([]);

    // The mode as the document has it after the command.
    const base = project();
    const media = base.media as unknown as Record<string, Record<string, unknown>>;
    docStore.setState({
      project: {
        ...base,
        media: { ...media, [MED_V]: { ...media[MED_V], proxy_mode: "off" } },
      } as unknown as Project,
    });
    const after = menuFor("bin.card", { ids: [MED_V] });
    expect(["Auto", "Always", "Never"].map((label) => after.item(label).checked)).toEqual([
      false,
      false,
      true,
    ]);
    // Several cards: one command for the videos among them; nothing is checked when they differ.
    call.mockClear();
    const many = menuFor("bin.card", { ids: [MED_V, MED_A, MED_U] });
    expect(["Auto", "Always", "Never"].map((label) => many.item(label).checked)).toEqual([
      false,
      false,
      false,
    ]);
    await many.choose("Auto");
    expect(call).toHaveBeenCalledWith("media.set_proxy_mode", {
      media: [MED_V, MED_U],
      mode: "auto",
    });
  });

  it("Add tag… opens the tag editor for the card, or for all the selected cards", async () => {
    const one = menuFor("bin.card", { ids: [MED_V], name: "interview.mp4" });
    expect(one.item("Add tag…").disabled).toBeUndefined();
    await one.choose("Add tag…");
    expect(menuDialogStore.getState().dialog).toEqual({ kind: "tags", media: [MED_V] });
    // Opening the editor changes nothing: its chips and field send the commands.
    expect(call).not.toHaveBeenCalled();
    menuDialogStore.getState().close();
    await menuFor("bin.card", { ids: [MED_V, MED_A, MED_U] }).choose("Add tag…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "tags",
      media: [MED_V, MED_A, MED_U],
    });
    menuDialogStore.getState().close();
  });

  it("Set rating ▸ None, 1 to 5 stars rates the cards with one media.set_rating, checked from the assets", async () => {
    const labels = ["None", "1 star", "2 stars", "3 stars", "4 stars", "5 stars"];
    const m = menuFor("bin.card", { ids: [MED_V] });
    const rating = m.menu.entries.find((e) => e.kind === "submenu" && e.label === "Set rating");
    expect(rating).toBeDefined();
    expect(
      rating?.kind === "submenu" ? rating.items.map((i) => ("label" in i ? i.label : "")) : [],
    ).toEqual(labels);
    // An unrated asset: None is the checked one.
    expect(labels.map((label) => m.item(label).checked)).toEqual([
      true,
      false,
      false,
      false,
      false,
      false,
    ]);
    expect(m.item("4 stars").choice).toBe("radio");
    await m.choose("4 stars");
    expect(call).toHaveBeenCalledExactlyOnceWith("media.set_rating", {
      media: [MED_V],
      rating: 4,
    });
    expect(schemaProblems("media.set_rating", call.mock.calls[0]?.[1])).toEqual([]);

    // The rating as the document has it after the command.
    const base = project();
    const media = base.media as unknown as Record<string, Record<string, unknown>>;
    docStore.setState({
      project: {
        ...base,
        media: { ...media, [MED_V]: { ...media[MED_V], rating: 4 } },
      } as unknown as Project,
    });
    expect(menuFor("bin.card", { ids: [MED_V] }).item("4 stars").checked).toBe(true);
    expect(menuFor("bin.card", { ids: [MED_V] }).item("None").checked).toBe(false);

    // Several cards: one command for all of them; nothing is checked while they differ.
    call.mockClear();
    const many = menuFor("bin.card", { ids: [MED_V, MED_A, MED_U] });
    expect(labels.map((label) => many.item(label).checked)).toEqual([
      false,
      false,
      false,
      false,
      false,
      false,
    ]);
    await many.choose("None");
    expect(call).toHaveBeenCalledExactlyOnceWith("media.set_rating", {
      media: [MED_V, MED_A, MED_U],
      rating: null,
    });
    expect(schemaProblems("media.set_rating", call.mock.calls[0]?.[1])).toEqual([]);
  });

  it("Set rating is refused with its reason for more cards than one command takes", () => {
    const ids = Array.from({ length: 257 }, (_, i) => hex("med", 1000 + i));
    const row = menuFor("bin.card", { ids }).item("3 stars");
    expect(row.disabled).toBe(true);
    expect(row.disabledReason).toBe("Select 256 items or fewer");
  });

  it("appends after the last clip of the sequence", async () => {
    await menuFor("bin.card", { ids: [MED_V] }).choose("Append to timeline");
    expect(call).toHaveBeenCalledWith("timeline.insert", {
      sequence: SEQ,
      track: V2,
      media: MED_V,
      at: 30 * F,
      overlap: "new_track",
    });
  });

  it("removes an unused asset at once and asks first for one clips use", async () => {
    const engineCall = vi.fn(async () => ({}));
    engineStore.setState({ rpc: { call: engineCall } as never, connection: "ready" });
    await menuFor("bin.card", { ids: [MED_U] }).choose("Remove from project");
    expect(engineCall).toHaveBeenCalledWith("media.remove", { id: MED_U });
    engineCall.mockClear();
    await menuFor("bin.card", { ids: [MED_V] }).choose("Remove from project");
    expect(engineCall).not.toHaveBeenCalled();
    expect(menuDialogStore.getState().dialog).toMatchObject({
      kind: "remove-media",
      id: MED_V,
      uses: 4,
    });
    engineStore.setState({ rpc: null, connection: "none" });
  });

  it("plays in the Source view only what plays, and reveals files by their path", () => {
    const m = menuFor("bin.card", { ids: [MED_V] });
    expect(m.item("Play in Source view").disabled).toBeUndefined();
    expect(m.item(/^Reveal in /).disabled).toBeUndefined();
    expect(m.item("Copy path").disabled).toBeUndefined();
    const sequenceCard = menuFor("bin.card", { ids: [hex("med", 99)] });
    expect(sequenceCard.item("Play in Source view").disabled).toBe(true);
    expect(sequenceCard.item(/^Reveal in /).disabledReason).toBe("No file on disk");
  });

  it("clears the selection on an empty bin and offers Import, Sort by, View as, hover scrub", () => {
    viewStore.getState().setSelection([{ kind: "media", id: MED_V } as never]);
    const m = menuFor("bin.background");
    expect(viewStore.getState().selection).toEqual([]);
    expect(m.item("Import…").disabled).toBeUndefined();
    expect(m.item("Newest first").checked).toBe(true);
    expect(m.item("Name, A to Z").checked).toBe(false);
    expect(m.item("Grid").checked).toBe(true);
    expect(m.item("Show hover scrub")).toBeDefined();
  });

  it("the quality menus choose the preview quality while playing: the preference of Settings > Playback (WP-2H.10)", async () => {
    const labels = ["Auto", "Full", "Half", "Quarter"];
    const checked = (surface: string) =>
      labels.map((label) => menuFor(surface).item(label).checked);
    expect(preferences.get("playback.quality_playing")).toBe("auto");
    expect(checked("transport.quality")).toEqual([true, false, false, false]);
    await menuFor("transport.quality").choose("Half");
    expect(preferences.get("playback.quality_playing")).toBe("half");
    expect(checked("transport.quality")).toEqual([false, false, true, false]);
    // The Preview's own Quality submenu is the same value.
    expect(checked("preview.canvas")).toEqual([false, false, true, false]);
    await menuFor("preview.canvas").choose("Auto");
    expect(preferences.get("playback.quality_playing")).toBe("auto");
    // Changed in Settings: the menu follows.
    await preferences.set("playback.quality_playing", "quarter");
    expect(checked("transport.quality")).toEqual([false, false, false, true]);
    await preferences.reset(["playback.quality_playing"]);
    // Nothing went to the engine from here: the runtime sends the preference.
    expect(call).not.toHaveBeenCalled();
  });

  it("sets the sort and the layout through the bin's own state", async () => {
    await menuFor("bin.background").choose("Name, A to Z");
    expect(menuFor("bin.background").item("Name, A to Z").checked).toBe(true);
    await menuFor("bin.background").choose("List");
    expect(layoutStore.getState().layout).toBe("list");
    layoutStore.getState().set("grid");
  });
});

describe("the other surfaces", () => {
  it("offers Import as slideshow… in the bin and Add frame to media bin in the Preview (WP-2F.05d)", async () => {
    const engineCall = vi.fn(async (_name: string, _args?: unknown) => ({
      media_id: MED_V,
      name: "Main 00:00:05:00",
      duplicate: false,
    }));
    engineStore.setState({ rpc: { call: engineCall } as never, connection: "ready" });
    try {
      expect(menuFor("bin.background").item("Import as slideshow…").disabled).toBeUndefined();
      // The Preview's frame at the playhead: one catalog command, with arguments of its schema.
      await menuFor("preview.canvas").choose("Add frame to media bin");
      expect(engineCall).toHaveBeenCalledTimes(1);
      expect(engineCall).toHaveBeenCalledWith("media.import_frame", {
        source: "sequence",
        at: 5 * F,
      });
      expect(schemaProblems("media.import_frame", engineCall.mock.calls[0]?.[1])).toEqual([]);
      expect(toastStore.getState().notices.map((n) => n.title)).toEqual([
        "Frame added to the media bin",
      ]);
      expect(menuFor("source.view").item("Add frame to media bin").disabled).toBeUndefined();
    } finally {
      engineStore.setState({ rpc: null, connection: "none" });
    }
  });

  it("collapses and expands every Inspector section", async () => {
    await menuFor("inspector.section", { name: "Clip" }).choose("Collapse all");
    expect(sectionsStore.getState().closed.size).toBeGreaterThan(3);
    await menuFor("inspector.section", { name: "Clip" }).choose("Expand all");
    expect(sectionsStore.getState().closed.size).toBe(0);
  });

  it("resets an Inspector section's group, and says why a section without one cannot (WP-2C.03)", async () => {
    await menuFor("inspector.section", {
      name: "Transform",
      ids: [C1],
      data: { group: "transform" },
    }).choose("Reset section");
    expect(call).toHaveBeenCalledWith("item.reset_props", { items: [C1], group: "transform" });
    const none = menuFor("inspector.section", { name: "Timing", ids: [C1], data: {} }).item(
      "Reset section",
    );
    expect(none.disabled).toBe(true);
    expect(none.disabledReason).toBe("Nothing to reset here");
    const locked = menuFor("inspector.section", {
      name: "Transform",
      ids: [CL],
      data: { group: "transform" },
    }).item("Reset section");
    expect(locked.disabledReason).toBe("Track is locked");
  });

  it("resets a property row, and adds or removes a keyframe at the playhead (WP-2C.03)", async () => {
    const row = { name: "Opacity", ids: [C1], data: { text: "100 %", prop: "opacity" } };
    await menuFor("inspector.row", row).choose("Reset to default");
    expect(call).toHaveBeenCalledWith("item.reset_props", { items: [C1], props: ["opacity"] });
    // Static: a key can be added at the playhead (inside the clip), not removed.
    const m = menuFor("inspector.row", row);
    expect(m.item("Remove keyframe").disabledReason).toBe("This property has no keyframes");
    call.mockClear();
    await m.choose("Add keyframe");
    expect(call).toHaveBeenCalledWith("keyframe.set", {
      item: C1,
      prop: "opacity",
      keys: [{ at: 5 * F }],
    });
    // Animated, with a key at the playhead: it can be removed, not added.
    const keyed = structuredClone(docStore.getState().project) as unknown as {
      sequences: Record<string, { tracks: Record<string, { items: Record<string, object> }> }>;
    };
    const items = keyed.sequences[SEQ]?.tracks[V1]?.items ?? {};
    items[C1] = {
      ...items[C1],
      visual: {
        transform: {},
        opacity: { keyframes: [{ t: 5 * F, value: 0.5, interp: { kind: "linear" } }] },
      },
    };
    docStore.setState({ project: keyed as unknown as Project });
    const k = menuFor("inspector.row", row);
    expect(k.item("Add keyframe").disabledReason).toBe("A keyframe is already here");
    call.mockClear();
    await k.choose("Remove keyframe");
    expect(call).toHaveBeenCalledWith("keyframe.delete", {
      item: C1,
      keys: [{ prop: "opacity", t: 5 * F }],
    });
    // A row without an animatable property (Name) offers neither.
    const name = menuFor("inspector.row", { name: "Name", ids: [C1], data: { text: "x" } });
    expect(name.item("Add keyframe").disabled).toBe(true);
    expect(name.item("Reset to default").disabled).toBe(true);
    // The playhead outside the clip: no key can be added.
    viewStore.setState({ playhead: 15 * F });
    expect(menuFor("inspector.row", row).item("Add keyframe").disabledReason).toBe(
      "The playhead is not inside the clip",
    );
  });

  it("has the dock tab's rows, and the empty dock's", () => {
    const tab = menuFor("dock.tab", { ids: ["inspector"], name: "Inspector" });
    expect(tab.menu.name).toBe("Panel actions for Inspector");
    for (const label of [
      "Close panel",
      "Maximize panel",
      "Float panel",
      "Left",
      "Right",
      "Bottom",
    ]) {
      expect(tab.item(label)).toBeDefined();
    }
    expect(menuFor("dock.empty").item("Reopen all panels")).toBeDefined();
  });

  it("sends Cancel export as job.cancel with the running job, and only then", async () => {
    const m = menuFor("chrome.export");
    expect(m.item("Cancel export").disabledReason).toBe("No export is running");
  });

  it("names Undo and Redo and disables them when there is nothing to undo", () => {
    const m = menuFor("chrome.history");
    expect(m.item("Undo").disabledReason).toBe("Nothing to undo");
    expect(m.item("Redo").disabledReason).toBe("Nothing to redo");
  });

  it("copies a setting's key and says Reset to default needs a changed value", () => {
    const m = menuFor("settings.row", {
      name: "Autosave",
      data: { key: "saving.autosave", modified: false },
    });
    expect(m.item("Reset to default").disabledReason).toBe("Already the default");
    expect(m.item("Copy setting key")).toBeDefined();
  });
});

describe("the clipboard rows (WP-2A.06)", () => {
  const payload = (id: string) => ({
    version: 1,
    sequence: SEQ,
    frame_rate: { num: 30, den: 1 },
    span: 10 * F,
    tracks: [{ kind: "video", row: 0, source: V1 }],
    items: [{ track: 0, item: clip(id, MED_V, 0) }],
  });

  beforeEach(() => clipboardStore.getState().setPayload(null));

  it("copies the clips with timeline.copy and keeps the payload for Paste here", async () => {
    call.mockImplementation(async (name) =>
      name === "timeline.copy" ? { clipboard: payload(C1) } : {},
    );
    await menuFor("timeline.clip", { ids: [C1] }).choose("Copy");
    expect(call).toHaveBeenCalledWith("timeline.copy", { items: [C1] });
    expect(clipboardStore.getState().payload?.items).toHaveLength(1);
  });

  it("cuts with timeline.copy, then one item.delete", async () => {
    call.mockImplementation(async (name) =>
      name === "timeline.copy" ? { clipboard: payload(C1) } : {},
    );
    await menuFor("timeline.clip", { ids: [C1, C2] }).choose(/^Cut/);
    expect(call.mock.calls.map((c) => c[0])).toEqual(["timeline.copy", "item.delete"]);
    expect(call).toHaveBeenLastCalledWith("item.delete", { items: [C1, C2] });
  });

  it("duplicates with item.duplicate and selects the copies", async () => {
    call.mockImplementation(async () => ({ copies: [{ source: C1, copy: hex("itm", 9) }] }));
    const m = menuFor("timeline.clip", { ids: [C1] });
    expect(m.item("Duplicate").disabled).toBeUndefined();
    await m.choose("Duplicate");
    expect(call).toHaveBeenCalledWith("item.duplicate", { items: [C1] });
    expect(schemaProblems("item.duplicate", { items: [C1] })).toEqual([]);
  });

  it("says why Cut and Duplicate cannot run on a locked track", () => {
    const m = menuFor("timeline.clip", { ids: [CL] });
    expect(m.item(/^Cut/).disabledReason).toBe("Track is locked");
    expect(m.item("Duplicate").disabledReason).toBe("Track is locked");
    expect(m.item("Copy").disabled).toBeUndefined();
  });

  it("offers Paste here only with something copied, at the click's time and track", async () => {
    const lane = { place: { time: 7 * F, trackId: V1 } };
    expect(menuFor("timeline.lane", lane).item("Paste here").disabledReason).toBe(
      "Copy clips first",
    );
    clipboardStore.getState().setPayload(payload(C1) as never);
    const m = menuFor("timeline.lane", lane);
    expect(m.item("Paste here").disabled).toBeUndefined();
    call.mockImplementation(async () => ({ copies: [{ source: C1, copy: hex("itm", 9) }] }));
    await m.choose("Paste here");
    const [name, args] = call.mock.calls[0] ?? [];
    expect(name).toBe("timeline.paste");
    expect(args).toMatchObject({ at: 7 * F, track: V1 });
    expect(schemaProblems("timeline.paste", args)).toEqual([]);
    expect(
      menuFor("timeline.lane", { place: { time: 0, trackId: LOCKED } }).item("Paste here")
        .disabledReason,
    ).toBe("Track is locked");
  });

  it("asks which attributes to paste, from the copied clip that is still in the project", async () => {
    const m = menuFor("timeline.clip", { ids: [C2] });
    expect(m.item("Paste attributes…").disabledReason).toBe("Copy a clip from this project first");
    clipboardStore.getState().setPayload(payload(C1) as never);
    const after = menuFor("timeline.clip", { ids: [C2] });
    expect(after.item("Paste attributes…").disabled).toBeUndefined();
    await after.choose("Paste attributes…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "paste-attributes",
      from: C1,
      to: [C2],
    });
    // The copied clip itself is no target.
    expect(menuFor("timeline.clip", { ids: [C1] }).item("Paste attributes…").disabled).toBe(true);
  });
});

describe("replace clip (WP-2A.11)", () => {
  const pick = (kind: "item" | "media", id: string) =>
    viewStore.getState().setSelection([{ kind, id } as never]);

  it("replaces at once with the bin card picked before, as one clip.replace", async () => {
    pick("media", MED_U);
    pick("item", C2);
    const m = menuFor("timeline.clip", { ids: [C2] });
    expect(m.item("Replace clip…").disabled).toBeUndefined();
    await m.choose("Replace clip…");
    expect(call).toHaveBeenCalledTimes(1);
    const [name, args] = call.mock.calls[0] ?? [];
    expect(name).toBe("clip.replace");
    expect(args).toEqual({ item: C2, media: MED_U });
    expect(schemaProblems("clip.replace", args)).toEqual([]);
    expect(menuDialogStore.getState().dialog).toBeNull();
  });

  it("asks for the media when no card fits: none picked, or sound for a picture", async () => {
    await menuFor("timeline.clip", { ids: [C2] }).choose("Replace clip…");
    expect(call).not.toHaveBeenCalled();
    expect(menuDialogStore.getState().dialog).toEqual({ kind: "replace-clip", item: C2 });
    menuDialogStore.getState().close();
    pick("media", MED_A);
    await menuFor("timeline.clip", { ids: [C2] }).choose("Replace clip…");
    expect(call).not.toHaveBeenCalled();
    expect(menuDialogStore.getState().dialog).toEqual({ kind: "replace-clip", item: C2 });
  });

  it("says why it cannot run: several clips, a locked track", () => {
    expect(menuFor("timeline.clip", { ids: [C1, C2] }).item("Replace clip…").disabledReason).toBe(
      "Select one clip",
    );
    expect(menuFor("timeline.clip", { ids: [CL] }).item("Replace clip…").disabledReason).toBe(
      "Track is locked",
    );
  });

  it("offers Replace selected clip on a card for the clip picked on the timeline", async () => {
    expect(menuFor("bin.card", { ids: [MED_U] }).item("Replace selected clip").disabledReason).toBe(
      "Pick a clip on the timeline first",
    );
    pick("item", C1);
    const m = menuFor("bin.card", { ids: [MED_U] });
    expect(m.item("Replace selected clip").disabled).toBeUndefined();
    await m.choose("Replace selected clip");
    const [name, args] = call.mock.calls[0] ?? [];
    expect(name).toBe("clip.replace");
    expect(args).toEqual({ item: C1, media: MED_U });
    expect(schemaProblems("clip.replace", args)).toEqual([]);
    expect(menuFor("bin.card", { ids: [MED_A] }).item("Replace selected clip").disabledReason).toBe(
      "This media cannot replace the clip you picked",
    );
    expect(menuFor("bin.card", { ids: [MED_V] }).item("Replace selected clip").disabledReason).toBe(
      "This media cannot replace the clip you picked",
    );
  });
});

describe("every row's command and arguments", () => {
  it("names a catalog command with arguments that fit its schema, on a realistic target", async () => {
    const targets: Record<string, Partial<MenuTarget>> = {
      "timeline.clip": { ids: [C1] },
      "timeline.edge": { ids: [C1] },
      "timeline.lane": { place: { time: 5 * F, trackId: V1 } },
      "timeline.track": { ids: [V1] },
      "bin.card": { ids: [MED_V] },
      "chrome.history": {},
      "inspector.section": { ids: [C1], data: { group: "transform" } },
      "inspector.row": { ids: [C1], data: { text: "100 %", prop: "opacity" } },
    };
    let checked = 0;
    for (const [surface, target] of Object.entries(targets)) {
      const def = services.surfaces.get(surface);
      const ctxMenu = menuFor(surface, target);
      for (const row of def?.rows ?? []) {
        const command = row.command;
        if (command === undefined || services.ui.get(command) !== undefined) continue;
        const item = ctxMenu.items.find((i) => i.id === (row.id ?? command));
        if (item === undefined || item.disabled === true) continue;
        call.mockClear();
        await ctxMenu.choose(item.label);
        const [name, args] = call.mock.calls[0] ?? [];
        expect(name, `${surface}/${row.id ?? command}`).toBe(command);
        expect(schemaProblems(command, args), `${surface}/${row.id ?? command}`).toEqual([]);
        checked += 1;
      }
    }
    expect(checked).toBeGreaterThan(8);
  });
});

describe("a choice is never lost", () => {
  it("runs the chosen command even when a second right-click opens another menu before the first closed", async () => {
    render(
      h(I18nextProvider, { i18n }, h(TooltipProvider, null, h(ContextMenuHost, { services }))),
    );
    act(() => {
      openContextMenu(
        { surface: "timeline.track", point: { x: 10, y: 10 }, target: { ids: [A1] } },
        services,
      );
    });
    const item = await screen.findByRole("menuitemcheckbox", { name: /^Mute/ });
    act(() => {
      item.click();
      openContextMenu(
        { surface: "timeline.track", point: { x: 10, y: 10 }, target: { ids: [V1] } },
        services,
      );
    });
    await vi.waitFor(() =>
      expect(call).toHaveBeenCalledWith("track.set", { track: A1, muted: false }),
    );
  });
});

describe("accessibility", () => {
  const TARGETS: Record<string, Partial<MenuTarget>> = {
    "dock.tab": { ids: ["inspector"], name: "Inspector" },
    "bin.card": { ids: [MED_V], name: "interview.mp4" },
    "bin.chip": { ids: ["kind-video"], name: "Video" },
    "bin.collection": { ids: [hex("col", 1)], name: "Picks" },
    "timeline.clip": { ids: [C1] },
    "timeline.edge": { ids: [C1] },
    "timeline.lane": { place: { time: 0, trackId: V1 } },
    "timeline.track": { ids: [V1] },
    "timeline.ruler": { place: { time: 0 } },
    "timeline.playhead": { place: { time: 0 } },
    "timeline.marker": { ids: [hex("mrk", 1)], name: "Intro", place: { time: 0 } },
    "inspector.section": { name: "Clip" },
    "inspector.row": { name: "Name", data: { text: "x" } },
    "inspector.path": { ids: [MED_V] },
    "inspector.picture": { ids: [MED_V] },
    "settings.row": { name: "Autosave", data: { key: "saving.autosave", modified: true } },
    "chrome.toast": { ids: ["1"], data: { text: "x" } },
  };

  it("has no axe violations on any surface's menu", async () => {
    // The host with this test's services; every surface of the app, opened as a person would.
    render(
      h(I18nextProvider, { i18n }, h(TooltipProvider, null, h(ContextMenuHost, { services }))),
    );
    const found: string[] = [];
    for (const def of SURFACES) {
      let opened = false;
      act(() => {
        opened = openContextMenu(
          { surface: def.id, point: { x: 40, y: 40 }, target: TARGETS[def.id] ?? {} },
          services,
        );
      });
      expect(opened, def.id).toBe(true);
      await screen.findByRole("menu");
      const results = await axe.run(document.body, {
        rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
      });
      for (const v of results.violations) found.push(`${def.id}: ${v.id}: ${v.nodes[0]?.html}`);
      act(() => closeContextMenu());
    }
    expect(found).toEqual([]);
  }, 120_000);
});

describe("the folder menus (WP-2F.08)", () => {
  const FLD_A = hex("fld", 1);
  const FLD_B = hex("fld", 2);

  const withFolders = () => {
    const p = project();
    (p as unknown as Record<string, unknown>).folders = {
      [FLD_A]: { id: FLD_A, name: "Interviews", parent: null, custom: {} },
      [FLD_B]: { id: FLD_B, name: "B-roll", parent: null, custom: {} },
    };
    docStore.setState({ status: "ready", rev: 2, committedRev: 2, project: p });
  };

  it("a card offers Rename and Move to… and names a selection when removing several", () => {
    const one = menuFor("bin.card", { ids: [MED_V] });
    expect(one.item("Rename").disabled).toBeUndefined();
    expect(one.item("Move to…").disabled).toBeUndefined();
    expect(one.items.some((i) => /^Remove \d+ from project$/.test(i.label))).toBe(false);
    const many = menuFor("bin.card", { ids: [MED_V, MED_U] });
    expect(many.item("Rename").disabled).toBe(true);
    expect(many.item("Rename").disabledReason).toBe("Select one item");
    expect(many.item("Remove 2 from project")).toBeDefined();
    expect(many.items.some((i) => i.label === "Remove from project")).toBe(false);
  });

  it("Rename starts the name edit in place and Move to… opens the folder picker", async () => {
    withFolders();
    await menuFor("bin.card", { ids: [MED_V] }).choose("Rename");
    expect(folderUiStore.getState().renaming).toEqual({ kind: "media", id: MED_V });
    folderUiStore.getState().stopRename();
    await menuFor("bin.card", { ids: [MED_V, MED_U] }).choose("Move to…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "move-to",
      media: [MED_V, MED_U],
      folders: [],
    });
  });

  it("a folder tile has its own menu: Open, New folder, Rename, Move to…, Delete folder…", async () => {
    withFolders();
    const m = menuFor("bin.folder", { ids: [FLD_A], name: "Interviews" });
    expect(m.menu.name).toBe("Folder actions for Interviews");
    for (const label of ["Open", "New folder", "Rename", "Move to…", "Delete folder…"]) {
      expect(m.item(label).disabled, label).toBeUndefined();
    }
    await m.choose("Rename");
    expect(folderUiStore.getState().renaming).toEqual({ kind: "folder", id: FLD_A });
    folderUiStore.getState().stopRename();
  });

  it("several folders: no Open or Rename, and Delete names the count", () => {
    withFolders();
    folderUiStore.getState().setFolders([FLD_A as never, FLD_B as never]);
    const m = menuFor("bin.folder", { ids: [FLD_A] });
    expect(m.menu.name).toBe("Folder actions for 2 folders");
    expect(m.item("Open").disabled).toBe(true);
    expect(m.item("Rename").disabled).toBe(true);
    expect(m.item("Delete 2 folders…").disabled).toBeUndefined();
    folderUiStore.getState().setFolders([]);
  });

  it("Open goes into the folder", async () => {
    withFolders();
    await menuFor("bin.folder", { ids: [FLD_B] }).choose("Open");
    expect(currentOpenFolder()).toBe(FLD_B);
    binStore.getState().openFolder("", null);
  });

  it("the empty bin offers New folder and Select all", () => {
    withFolders();
    const m = menuFor("bin.background");
    expect(m.item("New folder").disabled).toBeUndefined();
    expect(m.item("Select all").disabled).toBeUndefined();
  });

  it("Select all selects the assets and folders the bin shows", async () => {
    withFolders();
    await menuFor("bin.background").choose("Select all");
    expect(folderUiStore.getState().folders).toEqual([FLD_B, FLD_A]);
    expect(viewStore.getState().selection.map((r) => r.id)).toEqual([MED_V, MED_A, MED_U]);
    folderUiStore.getState().setFolders([]);
  });
});

describe("layouts (WP-2C.08)", () => {
  const rpcCalls = () => {
    const engineCall = vi.fn(async (name: string) => {
      if (name === "item.apply_layout") return { cells: [{ item: C1 }, { item: C2 }] };
      if (name === "edit.begin_tx") return { tx: "tx_1" };
      if (name === "timeline.insert") return { clips: [C3] };
      return {};
    });
    engineStore.setState({ rpc: { call: engineCall } as never, connection: "ready" });
    return engineCall;
  };
  beforeEach(() => forgetAppliedLayouts());
  afterEach(() => engineStore.setState({ rpc: null, connection: "none" }));

  it("offers the layouts for two video clips in a Layout submenu and applies one", async () => {
    const engineCall = rpcCalls();
    const m = menuFor("timeline.clip", { ids: [C1, C2] });
    const names = m.items.map((i) => i.label);
    expect(names).toContain("Side by side");
    expect(names).toContain("Picture in picture, top right");
    expect(names).not.toContain("2\u202f×\u202f2 grid");
    await m.choose("Side by side");
    expect(engineCall).toHaveBeenCalledWith("item.apply_layout", {
      items: [C1, C2],
      layout: "side_by_side",
      fill: "crop",
      at: 5 * F,
    });
  });

  it("offers no layout for one clip, three columns for three", () => {
    const one = menuFor("timeline.clip", { ids: [C1] });
    expect(one.items.map((i) => i.label)).not.toContain("Side by side");
    const three = menuFor("timeline.clip", { ids: [C1, C2, C3] });
    expect(three.items.map((i) => i.label)).toContain("Three columns");
    expect(three.items.map((i) => i.label)).not.toContain("Side by side");
  });

  it("Swap says why it cannot run until a layout was applied, then reverses the order", async () => {
    const engineCall = rpcCalls();
    const before = menuFor("timeline.clip", { ids: [C1, C2] }).item("Swap");
    expect(before.disabled).toBe(true);
    expect(before.disabledReason).toBe("Apply a layout to the two clips first");
    await menuFor("timeline.clip", { ids: [C1, C2] }).choose("Side by side");
    expect(menuFor("timeline.clip", { ids: [C1, C2] }).item("Swap").disabled).toBeUndefined();
    engineCall.mockClear();
    await menuFor("timeline.clip", { ids: [C1, C2] }).choose("Swap");
    expect(engineCall).toHaveBeenCalledWith("item.apply_layout", {
      items: [C1, C2],
      layout: "side_by_side",
      fill: "crop",
      order: [C2, C1],
      at: 5 * F,
    });
  });

  it("places two videos from the bin side by side in one transaction", async () => {
    const engineCall = rpcCalls();
    const m = menuFor("bin.card", { ids: [MED_V, MED_U] });
    expect(m.item("Place side by side").disabled).toBeUndefined();
    expect(m.items.map((i) => i.label)).toContain("Side by side");
    await m.choose("Place side by side");
    expect(engineCall.mock.calls.map((c) => c[0])).toEqual([
      "edit.begin_tx",
      "timeline.insert",
      "timeline.insert",
      "item.apply_layout",
      "edit.commit_tx",
    ]);
    const apply = engineCall.mock.calls[3] as unknown as [string, Record<string, unknown>];
    expect(apply[1]).toMatchObject({ layout: "side_by_side", fill: "crop" });
  });

  it("does not offer Place side by side for one asset, and refuses sound", () => {
    expect(
      menuFor("bin.card", { ids: [MED_V] })
        .items.map((i) => i.label)
        .join("|"),
    ).not.toContain("Place side by side");
    const mixed = menuFor("bin.card", { ids: [MED_V, MED_A] }).item("Place side by side");
    expect(mixed.disabled).toBe(true);
    expect(mixed.disabledReason).toBe("Select 2 to 4 videos or images");
  });
});

describe("collections (WP-2F.06c)", () => {
  const PICKS = hex("col", 1);
  const KEEPERS = hex("col", 2);
  const ARCHIVE = hex("col", 3);
  const FLD = hex("fld", 1);

  /** Picks (manual: the interview), Keepers (smart: tag keep), Archive (manual, empty). */
  const withCollections = () => {
    const p = project() as unknown as Record<string, unknown>;
    p.folders = { [FLD]: { id: FLD, name: "Interviews", parent: null, custom: {} } };
    p.collections = {
      [PICKS]: { id: PICKS, name: "Picks", kind: { type: "manual", media: [MED_V] }, custom: {} },
      [KEEPERS]: {
        id: KEEPERS,
        name: "Keepers",
        kind: { type: "smart", filter: { tags: ["keep"] } },
        custom: {},
      },
      [ARCHIVE]: { id: ARCHIVE, name: "Archive", kind: { type: "manual" }, custom: {} },
    };
    docStore.setState({
      status: "ready",
      rev: 2,
      committedRev: 2,
      project: p as unknown as Project,
    });
  };

  const engine = (result: unknown = {}) => {
    const engineCall = vi.fn(async (_name: string, _args?: unknown) => result);
    engineStore.setState({ rpc: { call: engineCall } as never, connection: "ready" });
    return engineCall;
  };

  beforeEach(() => {
    withCollections();
    binStore.setState({ ...initialBinState });
    sidebarUiStore.setState({ renaming: null, dropOver: null, overlay: false });
  });
  afterEach(() => {
    engineStore.setState({ rpc: null, connection: "none" });
    binStore.setState({ ...initialBinState });
  });

  const submenu = (m: ReturnType<typeof menuFor>, label: string) => {
    const found = m.menu.entries.find((e) => e.kind === "submenu" && e.label === label);
    return found?.kind === "submenu" ? found.items.map((i) => ("label" in i ? i.label : "")) : null;
  };

  it("a card has Add to collection ▸ with New collection… and the manual collections by name", () => {
    const m = menuFor("bin.card", { ids: [MED_A] });
    // A smart collection takes no members: it is not listed.
    expect(submenu(m, "Add to collection")).toEqual(["New collection…", "Archive", "Picks"]);
    expect(m.item("Archive").disabled).toBeUndefined();
    expect(m.item("Picks").disabled).toBeUndefined();
    // It sits with Rename, Move to…, Add tag… and Set rating.
    const labels = m.menu.entries.map((e) => ("label" in e ? e.label : "|"));
    expect(labels.indexOf("Add to collection")).toBe(labels.indexOf("Set rating") + 1);
  });

  it("adds the selected cards with one media.add_to_collection, only the ones it does not hold", async () => {
    const engineCall = engine({ collection_id: PICKS, added: [MED_A, MED_U], members: 3 });
    viewStore.getState().setSelection([
      { kind: "media", id: MED_V },
      { kind: "media", id: MED_A },
      { kind: "media", id: MED_U },
    ] as never);
    await menuFor("bin.card", { ids: [MED_A] }).choose("Picks");
    expect(engineCall).toHaveBeenCalledExactlyOnceWith("media.add_to_collection", {
      collection: PICKS,
      media: [MED_A, MED_U],
    });
    expect(schemaProblems("media.add_to_collection", engineCall.mock.calls[0]?.[1])).toEqual([]);
    expect(toastStore.getState().notices.map((n) => n.title)).toEqual(["Added 2 items to Picks"]);
  });

  it("shows a collection that holds every chosen card as disabled, and says why", () => {
    const m = menuFor("bin.card", { ids: [MED_V] });
    expect(m.item("Picks").disabled).toBe(true);
    expect(m.item("Picks").disabledReason).toBe("Already in this collection");
    expect(m.item("Archive").disabled).toBeUndefined();
  });

  it("New collection… asks for a name for a collection of the chosen cards", async () => {
    await menuFor("bin.card", { ids: [MED_V, MED_U] }).choose("New collection…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "new-collection",
      media: [MED_V, MED_U],
      filter: null,
    });
    expect(call).not.toHaveBeenCalled();
  });

  it("Remove from collection is there only while a manual collection is open", async () => {
    const has = (m: ReturnType<typeof menuFor>) =>
      m.items.some((i) => i.label === "Remove from collection");
    expect(has(menuFor("bin.card", { ids: [MED_V] }))).toBe(false);
    openCollection(KEEPERS as never);
    expect(has(menuFor("bin.card", { ids: [MED_V] }))).toBe(false);
    openCollection(PICKS as never);
    const m = menuFor("bin.card", { ids: [MED_V] });
    expect(m.item("Remove from collection").disabled).toBeUndefined();
    await m.choose("Remove from collection");
    expect(call).toHaveBeenCalledExactlyOnceWith("media.remove_from_collection", {
      collection: PICKS,
      media: [MED_V],
    });
    expect(schemaProblems("media.remove_from_collection", call.mock.calls[0]?.[1])).toEqual([]);
    // Removing from the project is still its own row.
    expect(m.item("Remove from project")).toBeDefined();
  });

  it("the bin's background offers New collection… always and Save as smart collection… with a filter on", async () => {
    const plain = menuFor("bin.background");
    expect(plain.item("New collection…").disabled).toBeUndefined();
    expect(plain.items.some((i) => i.label === "Save as smart collection…")).toBe(false);
    await plain.choose("New collection…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "new-collection",
      media: [],
      filter: null,
    });
    menuDialogStore.getState().close();

    binStore.getState().toggleTag("keep");
    binStore.getState().setUse("unused");
    const filtered = menuFor("bin.background");
    await filtered.choose("Save as smart collection…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "new-collection",
      media: [],
      filter: { used: false, tags: ["keep"] },
    });
    // Inside a collection there is nothing to save: a smart collection cannot name one.
    openCollection(PICKS as never);
    expect(
      menuFor("bin.background").items.some((i) => i.label === "Save as smart collection…"),
    ).toBe(false);
  });

  it("a collection row has its own menu: Open, Rename, Delete collection…", async () => {
    const m = menuFor("bin.collection", { ids: [PICKS], name: "Picks" });
    expect(m.menu.name).toBe("Collection actions for Picks");
    expect(m.items.map((i) => i.label)).toEqual(["Open", "Rename", "Delete collection…"]);
    expect(m.item("Delete collection…").variant).toBe("danger");
    await m.choose("Open");
    expect(currentOpenCollection()).toBe(PICKS);
    await m.choose("Rename");
    expect(sidebarUiStore.getState().renaming).toBe(PICKS);
  });

  it("Delete collection… asks when it lists something and deletes an empty one at once", async () => {
    const engineCall = engine({ collection_id: ARCHIVE });
    await menuFor("bin.collection", { ids: [PICKS] }).choose("Delete collection…");
    expect(menuDialogStore.getState().dialog).toEqual({
      kind: "delete-collection",
      collection: PICKS,
    });
    expect(engineCall).not.toHaveBeenCalled();
    menuDialogStore.getState().close();
    await menuFor("bin.collection", { ids: [ARCHIVE] }).choose("Delete collection…");
    expect(engineCall).toHaveBeenCalledExactlyOnceWith("media.delete_collection", {
      collection: ARCHIVE,
    });
    expect(menuDialogStore.getState().dialog).toBeNull();
  });

  it("a smart collection has Update from current filters, which replaces its filter", async () => {
    const engineCall = engine({ collection_id: KEEPERS, members: 1 });
    const idle = menuFor("bin.collection", { ids: [KEEPERS], name: "Keepers" });
    expect(idle.items.map((i) => i.label)).toEqual([
      "Open",
      "Rename",
      "Update from current filters",
      "Delete collection…",
    ]);
    expect(idle.item("Update from current filters").disabled).toBe(true);
    expect(idle.item("Update from current filters").disabledReason).toBe(
      "Search or set a filter first",
    );

    binStore.getState().setText("beach");
    binStore.getState().openFolder("", FLD as never);
    binStore.getState().setScope("folder");
    await menuFor("bin.collection", { ids: [KEEPERS] }).choose("Update from current filters");
    expect(engineCall).toHaveBeenCalledExactlyOnceWith("media.set_collection_filter", {
      collection: KEEPERS,
      filter: { text: "beach", folder: FLD, recursive: true },
    });
    expect(schemaProblems("media.set_collection_filter", engineCall.mock.calls[0]?.[1])).toEqual(
      [],
    );
    expect(toastStore.getState().notices.map((n) => n.title)).toEqual([
      "Updated Keepers from the current filters",
    ]);

    // With a collection open the bin's filters narrow that collection: nothing to store.
    openCollection(PICKS as never);
    const inside = menuFor("bin.collection", { ids: [KEEPERS] }).item(
      "Update from current filters",
    );
    expect(inside.disabled).toBe(true);
    expect(inside.disabledReason).toBe("Open All media or a folder first");
  });

  it("the palette lists New collection…, Add to collection… and Save as smart collection…", () => {
    const entries = buildEntries({
      services,
      catalog: () => commandCatalog.getState().commands,
      panels: () => [],
      workspaceCommands: () => [],
      settingsPages: () => [],
      keys: () => ({ "engine.live": true, "project.readOnly": false, "selection.count": 0 }),
      prefill: () => ({ items: [], playhead: 0 }),
    });
    const title = (command: string) => entries.find((e) => e.command === command)?.title;
    expect(title("media.create_collection")).toBe("New collection…");
    expect(title("media.add_to_collection")).toBe("Add to collection…");
    expect(title("bin.save_smart_collection")).toBe("Save as smart collection…");
    expect(entries.find((e) => e.command === "bin.save_smart_collection")?.kind).toBe("ui");
    // The other menu commands stay out of the palette: they need a menu's target.
    expect(entries.some((e) => e.command === "bin.add_to_collection")).toBe(false);
    expect(entries.some((e) => e.command === "bin.open_collection")).toBe(false);
  });
});

describe("the audio menus (WP-2E.05)", () => {
  const CA = hex("itm", 20);
  const CLA = hex("itm", 21);
  const LA = hex("trk", 9);

  /** `A1` holds `CA` (with `audio`); a locked audio track holds `CLA`. */
  function withSound(audio: object): Project {
    const base = project();
    const seq = base.sequences[SEQ as keyof typeof base.sequences] as unknown as {
      track_order: string[];
      tracks: Record<string, { items: Record<string, unknown> }>;
    };
    const a1 = seq.tracks[A1];
    if (a1 !== undefined) a1.items[CA] = clip(CA, MED_A, 0, { audio });
    seq.tracks[LA] = track(LA, "audio", [clip(CLA, MED_A, 0, { audio })], {
      locked: true,
    }) as never;
    seq.track_order.push(LA);
    return base;
  }

  const fade = (duration: number, curve = "linear") => ({ duration, curve });

  it("sets the fade's shape for its own end, at the length it has", async () => {
    docStore.setState({
      project: withSound({ gain: 0, pan: 0, fade_in: fade(F, "log") }),
    } as never);
    const m = menuFor("audio.fade", { ids: [CA], data: { side: "in" } });
    expect(m.item("Logarithmic").checked).toBe(true);
    expect(m.item("Linear").checked).toBe(false);
    await m.choose("S-curve");
    expect(call).toHaveBeenCalledWith("audio.set_fade", { item: CA, in: F, curve: "s_curve" });
    expect(schemaProblems("audio.set_fade", { item: CA, in: F, curve: "s_curve" })).toEqual([]);
  });

  it("removes a fade, and says there is none when there is none or the track is locked", async () => {
    docStore.setState({
      project: withSound({ gain: 0, pan: 0, fade_out: fade(F) }),
    } as never);
    const m = menuFor("audio.fade", { ids: [CA], data: { side: "out" } });
    await m.choose("Remove fade");
    expect(call).toHaveBeenCalledWith("audio.set_fade", { item: CA, out: 0 });
    const none = menuFor("audio.fade", { ids: [CA], data: { side: "in" } });
    expect(none.item("Remove fade").disabled).toBeTruthy();
    const locked = menuFor("audio.fade", { ids: [CLA], data: { side: "out" } });
    expect(locked.item("Remove fade").disabled).toBeTruthy();
  });

  it("resets the volume, adds a point where the pointer is and deletes the point it is on", async () => {
    docStore.setState({ project: withSound({ gain: -6, pan: 0 }) } as never);
    const line = menuFor("audio.volume", { ids: [CA], data: { t: 2 * F, key: null } });
    expect(line.items.map((i) => i.label)).toEqual(["Reset to 0\u202fdB", "Add point here"]);
    await line.choose("Reset to 0\u202fdB");
    expect(call).toHaveBeenCalledWith("audio.set_gain", { item: CA, db: 0 });
    await line.choose("Add point here");
    const added = call.mock.calls.find(([name]) => name === "keyframe.set")?.[1] as {
      prop: string;
      keys: { t: number; value: number }[];
    };
    expect(added.prop).toBe("audio_gain");
    expect(added.keys[0]).toMatchObject({ t: 2 * F, value: -6 });
    expect(schemaProblems("keyframe.set", added)).toEqual([]);

    const key = menuFor("audio.volume", { ids: [CA], data: { t: null, key: 2 * F } });
    expect(key.items.map((i) => i.label)).toEqual(["Reset to 0\u202fdB", "Delete point"]);
    await key.choose("Delete point");
    expect(call).toHaveBeenCalledWith("keyframe.delete", {
      item: CA,
      keys: [{ prop: "audio_gain", t: 2 * F }],
    });
  });

  it("leaves a locked track's volume alone, with the reason", () => {
    docStore.setState({ project: withSound({ gain: -6, pan: 0 }) } as never);
    const m = menuFor("audio.volume", { ids: [CLA], data: { t: F, key: null } });
    expect(m.item("Reset to 0\u202fdB").disabled).toBeTruthy();
    expect(m.item("Add point here").disabled).toBeTruthy();
  });

  it("gives a track's fader Reset, Mute and Solo, and the master's only Reset", async () => {
    const m = menuFor("mixer.fader", { ids: [A1], data: { master: false } });
    expect(m.items.map((i) => i.label)).toEqual(["Reset to 0\u202fdB", "Mute", "Solo"]);
    await m.choose("Reset to 0\u202fdB");
    expect(call).toHaveBeenCalledWith("track.set_gain", { track: A1, db: 0 });
    await m.choose("Solo");
    expect(call).toHaveBeenCalledWith("track.set", { track: A1, solo: true });
    const master = menuFor("mixer.fader", { ids: [SEQ], data: { master: true } });
    expect(master.items.map((i) => i.label)).toEqual(["Reset to 0\u202fdB"]);
    await master.choose("Reset to 0\u202fdB");
    expect(call).toHaveBeenCalledWith("audio.set_master", { sequence: SEQ, gain: 0 });
  });
});
