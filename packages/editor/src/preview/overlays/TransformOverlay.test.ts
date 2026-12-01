// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// The preview's handles (WP-2H.06): pointer drags and keys become `item.set_props` calls inside one
// gesture or batch transaction, in canvas units at any preview zoom, keyed at the playhead. The
// engine and the drawn picture are covered by the user flow (F45); here the engine is a recorder.
import { mathModuleBytes } from "@cutweave/protocol/test-support/math-wasm";
import { initMath } from "@cutweave/protocol/wasm";
import { TooltipProvider } from "@cutweave/ui";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { createElement as h } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n/index.ts";
import { docStore } from "../../state/docStore.ts";
import { initialViewState, viewStore } from "../../state/viewStore.ts";
import { createFakeEngine, type FakeEngine } from "../../testing/fakeEngine.ts";
import { sampleProject } from "../../testing/fixtures.ts";
import { guideStore, initialGuides } from "./guides.ts";
import { TransformOverlay } from "./TransformOverlay.tsx";

/** The overlay box on screen: a 1920 x 1080 canvas shown at `zoom`. */
let zoom = 0.5;
let engine: FakeEngine;

beforeAll(async () => {
  // The overlay places its handles with the renderer's own geometry, through wasm (issue #180).
  await initMath(mathModuleBytes());
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  // jsdom has no layout and no pointer capture.
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  Element.prototype.getBoundingClientRect = function () {
    const box = this.classList?.contains("cw-xform") === true;
    const width = box ? 1920 * zoom : 0;
    const height = box ? 1080 * zoom : 0;
    return { left: 0, top: 0, right: width, bottom: height, width, height, x: 0, y: 0 } as DOMRect;
  };
}, 900_000);

function load(clip: object = {}, track: object = {}) {
  const project = sampleProject({
    itm_v: { start: 0, visual: visual(clip) },
  });
  const trackV = (project.sequences as Record<string, { tracks: Record<string, object> }>).seq_1
    ?.tracks.trk_v;
  Object.assign(trackV ?? {}, track);
  docStore.getState().resync({ rev: 1, committed_rev: 1, project });
}

const visual = (over: object) => ({
  transform: {
    position: { x: 0, y: 0 },
    scale: { x: 1, y: 1 },
    rotation: 0,
    anchor: { x: 0.5, y: 0.5 },
  },
  opacity: 1,
  crop: { left: 0, top: 0, right: 0, bottom: 0 },
  flip: { horizontal: false, vertical: false },
  blend_mode: "normal",
  ...over,
});

const mount = () =>
  render(h(I18nextProvider, { i18n }, h(TooltipProvider, null, h(TransformOverlay))));

const handle = (name: string) => {
  const el = document.querySelector<HTMLElement>(`.cw-xform__handle[data-handle="${name}"]`);
  if (el === null) throw new Error(`no ${name} handle`);
  return el;
};
const body = () => {
  const el = document.querySelector<SVGElement>(".cw-xform__body");
  if (el === null) throw new Error("no body");
  return el;
};
const root = () => {
  const el = document.querySelector<HTMLElement>(".cw-xform");
  if (el === null) throw new Error("no overlay");
  return el;
};

const down = (el: Element, x: number, y: number) =>
  fireEvent.pointerDown(el, { clientX: x, clientY: y, button: 0, pointerId: 1 });
const moveTo = (el: Element, x: number, y: number, init: object = {}) =>
  fireEvent.pointerMove(el, { clientX: x, clientY: y, pointerId: 1, ...init });
const up = (el: Element) => fireEvent.pointerUp(el, { pointerId: 1 });

const setProps = () => engine.calls.filter((c) => c.name === "item.set_props");
const lastProps = () => {
  const call = setProps().at(-1);
  if (call === undefined) throw new Error("no item.set_props");
  return call.input as {
    item: string;
    at: number;
    props: {
      transform: {
        position: { x: number; y: number } | null;
        scale: { x: number; y: number } | null;
        rotation: number | null;
      } | null;
      crop: { left: number | null; right: number | null } | null;
    };
  };
};
const settle = () => vi.waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));

beforeEach(() => {
  zoom = 0.5;
  viewStore.setState({
    ...initialViewState,
    layouts: {},
    playhead: 0,
    selection: [{ kind: "item", id: "itm_v" as never }],
  });
  guideStore.setState({ ...initialGuides });
  engine = createFakeEngine();
  engine.install();
});
afterEach(() => {
  cleanup();
  engine.uninstall();
});

describe("TransformOverlay", () => {
  it("draws nothing for no selection and no handles on a locked track", () => {
    load();
    viewStore.setState({ selection: [] });
    mount();
    expect(document.querySelector(".cw-xform")).toBeNull();
    cleanup();
    viewStore.setState({ selection: [{ kind: "item", id: "itm_v" as never }] });
    load({}, { locked: true });
    mount();
    expect(document.querySelector(".cw-xform__outline")).not.toBeNull();
    expect(document.querySelector(".cw-xform__handle")).toBeNull();
  });

  it("dragging the picture moves it by the pointer's distance in sequence px at any zoom", async () => {
    for (const z of [0.25, 0.5, 1]) {
      zoom = z;
      engine.calls.length = 0;
      load();
      const view = mount();
      // 100 sequence px to the right, whatever the zoom.
      down(body(), 480, 270);
      act(() => moveTo(body(), 480 + 100 * z, 270));
      act(() => up(body()));
      await settle();
      const input = lastProps();
      expect((input.props.transform?.position?.x ?? 0) * 1920).toBeCloseTo(100, 6);
      expect(input.props.transform?.position?.y).toBe(0);
      // One gesture: begin, updates with its transaction, one commit.
      expect(engine.names().filter((n) => n === "edit.begin_tx")).toHaveLength(1);
      expect(engine.calls.find((c) => c.name === "edit.begin_tx")?.input).toMatchObject({
        kind: "gesture",
        label: "Move clip in the picture",
      });
      expect(setProps().every((c) => (c.meta as { tx: string }).tx.startsWith("tx_"))).toBe(true);
      expect(input.at).toBe(0);
      expect(engine.names().filter((n) => n === "edit.commit_tx")).toHaveLength(1);
      view.unmount();
    }
  });

  it("Escape in the middle of a drag rolls everything back", async () => {
    load();
    mount();
    down(body(), 480, 270);
    act(() => moveTo(body(), 530, 270));
    await vi.waitFor(() => expect(setProps().length).toBeGreaterThan(0));
    act(() => {
      fireEvent.keyDown(root(), { key: "Escape" });
    });
    await vi.waitFor(() => expect(engine.names()).toContain("edit.cancel_tx"));
    expect(engine.names()).not.toContain("edit.commit_tx");
  });

  it("a corner scales uniformly with the opposite corner fixed", async () => {
    load();
    mount();
    // The bottom-right corner sits at (960, 540) css; drag it to the canvas centre.
    down(handle("br"), 960, 540);
    act(() => moveTo(handle("br"), 480, 270));
    act(() => up(handle("br")));
    await settle();
    const { transform } = lastProps().props;
    expect(transform?.scale?.x).toBeCloseTo(0.5, 6);
    expect(transform?.scale?.y).toBeCloseTo(0.5, 6);
    // The top-left corner stayed at the canvas's: the centre moved to a quarter of each side.
    expect(transform?.position?.x).toBeCloseTo(-0.25, 6);
    expect(transform?.position?.y).toBeCloseTo(-0.25, 6);
  });

  it("Shift frees the corner", async () => {
    load();
    mount();
    down(handle("br"), 960, 540);
    act(() => moveTo(handle("br"), 480, 540, { shiftKey: true }));
    act(() => up(handle("br")));
    await settle();
    const { scale } = lastProps().props.transform ?? {};
    expect(scale?.x).toBeCloseTo(0.5, 6);
    expect(scale?.y).toBeCloseTo(1, 6);
  });

  it("the rotate handle turns the clip about its anchor, 15 degrees to within 0.5", async () => {
    load();
    mount();
    // Grab the handle, then sweep the pointer 15 degrees about the picture's centre (480, 270).
    const stand = handle("rotate").style;
    const hx = (Number.parseFloat(stand.left) / 100) * 1920 * zoom;
    const hy = (Number.parseFloat(stand.top) / 100) * 1080 * zoom;
    down(handle("rotate"), hx, hy);
    const radius = Math.hypot(hx - 480, hy - 270);
    const start = Math.atan2(hy - 270, hx - 480);
    const to = start + (15 * Math.PI) / 180;
    act(() => moveTo(handle("rotate"), 480 + radius * Math.cos(to), 270 + radius * Math.sin(to)));
    act(() => up(handle("rotate")));
    await settle();
    expect(lastProps().props.transform?.rotation).toBeCloseTo(15, 6);
  });

  /** `itm_v` at the playhead plus `itm_w` (scale 2, rotation 10) six seconds later, both selected. */
  function loadMany() {
    const project = sampleProject({ itm_v: { start: 0, visual: visual({}) } });
    const tracks = (
      project.sequences as unknown as Record<
        string,
        { tracks: Record<string, { items: Record<string, object> }> }
      >
    ).seq_1?.tracks;
    const trackV = tracks?.trk_v;
    if (trackV === undefined) throw new Error("no track");
    const base = trackV.items.itm_v;
    const later = (id: string, start: number, over: object) => ({
      ...base,
      id,
      start,
      linked_group: null,
      visual: visual(over),
    });
    trackV.items.itm_w = later("itm_w", 6 * 705_600_000, {
      transform: {
        position: { x: 0.1, y: 0 },
        scale: { x: 2, y: 2 },
        rotation: 10,
        anchor: { x: 0.5, y: 0.5 },
      },
    });
    docStore.getState().resync({ rev: 1, committed_rev: 1, project });
    viewStore.setState({
      selection: [
        { kind: "item", id: "itm_v" as never },
        { kind: "item", id: "itm_w" as never },
      ],
    });
  }
  const propsFor = (item: string) =>
    setProps()
      .filter((c) => (c.input as { item: string }).item === item)
      .at(-1)?.input as ReturnType<typeof lastProps> | undefined;

  it("a corner scales every selected clip by the same factor, one that is off screen too, in one transaction", async () => {
    loadMany();
    mount();
    // Half the way from the picture's centre (480, 270) to the corner: half size, about the centre.
    down(handle("br"), 960, 540);
    act(() => moveTo(handle("br"), 720, 405));
    act(() => up(handle("br")));
    await settle();
    expect(propsFor("itm_v")?.props.transform?.scale?.x).toBeCloseTo(0.5, 6);
    // Nobody moves: the clip under the handle keeps its place too.
    expect(propsFor("itm_v")?.props.transform?.position).toBeNull();
    const other = propsFor("itm_w")?.props.transform;
    // 2 x 0.5, and about its own anchor: its position is not part of the patch.
    expect(other?.scale?.x).toBeCloseTo(1, 6);
    expect(other?.scale?.y).toBeCloseTo(1, 6);
    expect(other?.position).toBeNull();
    expect(engine.names().filter((n) => n === "edit.begin_tx")).toHaveLength(1);
    expect(engine.names().filter((n) => n === "edit.commit_tx")).toHaveLength(1);
  });

  it("the rotate handle turns every selected clip by the same angle", async () => {
    loadMany();
    mount();
    const stand = handle("rotate").style;
    const hx = (Number.parseFloat(stand.left) / 100) * 1920 * zoom;
    const hy = (Number.parseFloat(stand.top) / 100) * 1080 * zoom;
    down(handle("rotate"), hx, hy);
    const radius = Math.hypot(hx - 480, hy - 270);
    const to = Math.atan2(hy - 270, hx - 480) + (15 * Math.PI) / 180;
    act(() => moveTo(handle("rotate"), 480 + radius * Math.cos(to), 270 + radius * Math.sin(to)));
    act(() => up(handle("rotate")));
    await settle();
    expect(propsFor("itm_v")?.props.transform?.rotation).toBeCloseTo(15, 6);
    expect(propsFor("itm_w")?.props.transform?.rotation).toBeCloseTo(25, 6);
  });

  it("two overlapping clips on screen: the topmost has the handles and a corner scales both about their own anchors", async () => {
    const project = sampleProject({ itm_v: { start: 0, visual: visual({}) } });
    const seq = (
      project.sequences as unknown as Record<
        string,
        { track_order: string[]; tracks: Record<string, { items: Record<string, object> }> }
      >
    ).seq_1;
    const trackV = seq?.tracks.trk_v;
    if (seq === undefined || trackV === undefined) throw new Error("no track");
    // The upper track's clip, half size and off to one side, overlapping `itm_v` on screen.
    seq.tracks.trk_up = {
      ...trackV,
      id: "trk_up",
      items: {
        itm_w: {
          ...trackV.items.itm_v,
          id: "itm_w",
          linked_group: null,
          visual: visual({
            transform: {
              position: { x: 0.2, y: 0.1 },
              scale: { x: 0.5, y: 0.5 },
              rotation: 0,
              anchor: { x: 0.5, y: 0.5 },
            },
          }),
        },
      },
    } as never;
    seq.track_order = ["trk_up", ...seq.track_order];
    docStore.getState().resync({ rev: 1, committed_rev: 1, project });
    viewStore.setState({
      selection: [
        { kind: "item", id: "itm_v" as never },
        { kind: "item", id: "itm_w" as never },
      ],
    });
    mount();
    // The handles are on the upper clip: its bottom-right corner is at ((0.5 + 0.2 + 0.25) * 960, (0.5 + 0.1 + 0.25) * 540) css.
    const corner = handle("br").style;
    expect(Number.parseFloat(corner.left) / 100).toBeCloseTo(0.95, 6);
    down(handle("br"), 0.95 * 960, 0.85 * 540);
    act(() => moveTo(handle("br"), 0.95 * 960 + 48, 0.85 * 540 + 27));
    act(() => up(handle("br")));
    await settle();
    const lead = propsFor("itm_w")?.props.transform;
    const other = propsFor("itm_v")?.props.transform;
    expect(lead?.scale?.x).toBeGreaterThan(0.5);
    // The same factor for both (itm_v started at 1, itm_w at 0.5), and neither moves.
    expect(other?.scale?.x).toBeCloseTo((lead?.scale?.x ?? 0) / 0.5, 6);
    expect(other?.position).toBeNull();
    expect(lead?.position).toBeNull();
    expect(engine.names().filter((n) => n === "edit.commit_tx")).toHaveLength(1);
  });

  it("crop and anchor stay on the clip under the handles", async () => {
    loadMany();
    mount();
    act(() => {
      guideStore.getState().set({ cropMode: true });
    });
    down(handle("l"), 0, 270);
    act(() => moveTo(handle("l"), 240, 270));
    act(() => up(handle("l")));
    await settle();
    expect(propsFor("itm_v")?.props.crop?.left).toBeCloseTo(0.25, 6);
    expect(propsFor("itm_w")).toBeUndefined();
  });

  it("crop mode: an edge handle crops that edge and the picture stays where it is", async () => {
    load();
    guideStore.getState().set({ cropMode: true });
    mount();
    down(handle("l"), 0, 270);
    act(() => moveTo(handle("l"), 240, 270));
    act(() => up(handle("l")));
    await settle();
    const { props } = lastProps();
    expect(props.crop?.left).toBeCloseTo(0.25, 6);
    expect(props.transform).toBeNull();
    expect(document.querySelector(".cw-xform__handle[data-kind='rotate']")).toBeNull();
  });

  it("crop on a horizontally flipped clip: its visible left edge is crop.right", async () => {
    load({ flip: { horizontal: true, vertical: false } });
    guideStore.getState().set({ cropMode: true });
    mount();
    down(handle("l"), 0, 270);
    act(() => moveTo(handle("l"), 240, 270));
    act(() => up(handle("l")));
    await settle();
    expect(lastProps().props.crop?.right).toBeCloseTo(0.25, 6);
    expect(lastProps().props.crop?.left).toBe(0);
  });

  it("Shift-dragging a crop edge crops the opposite edge by the same amount", async () => {
    load();
    guideStore.getState().set({ cropMode: true });
    mount();
    down(handle("l"), 0, 270);
    act(() => moveTo(handle("l"), 240, 270, { shiftKey: true }));
    act(() => up(handle("l")));
    await settle();
    expect(lastProps().props.crop).toMatchObject({ left: 0.25, right: 0.25 });
  });

  it("snaps the picture's edge to the canvas centre line and halves for side-by-side", async () => {
    load({ transform: { ...visual({}).transform, scale: { x: 0.5, y: 0.5 } } });
    mount();
    // A half-size clip centred: its right edge is at 1440. Drag it left so the edge is 4 px off
    // the centre line (960): it snaps onto it.
    down(body(), 480, 270);
    act(() => moveTo(body(), 480 - (1440 - 964) * 0.5, 270));
    act(() => up(body()));
    await settle();
    expect((lastProps().props.transform?.position?.x ?? 0) * 1920).toBeCloseTo(-480, 6);
  });

  it("arrow keys nudge one sequence px, Shift ten, as one undo step each", async () => {
    load();
    mount();
    act(() => {
      fireEvent.keyDown(root(), { key: "ArrowRight" });
    });
    await vi.waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect((lastProps().props.transform?.position?.x ?? 0) * 1920).toBeCloseTo(1, 6);
    expect(engine.calls.find((c) => c.name === "edit.begin_tx")?.input).toMatchObject({
      kind: "batch",
    });
    engine.calls.length = 0;
    act(() => {
      fireEvent.keyDown(root(), { key: "ArrowUp", shiftKey: true });
    });
    await vi.waitFor(() => expect(engine.names()).toContain("edit.commit_tx"));
    expect((lastProps().props.transform?.position?.y ?? 0) * 1080).toBeCloseTo(-10, 6);
  });

  it("C switches to crop handles and Escape back", () => {
    load();
    mount();
    act(() => {
      fireEvent.keyDown(root(), { key: "c" });
    });
    expect(guideStore.getState().cropMode).toBe(true);
    act(() => {
      fireEvent.keyDown(root(), { key: "Escape" });
    });
    expect(guideStore.getState().cropMode).toBe(false);
  });

  it("an animated property is keyed at the playhead (the item time of `at`)", async () => {
    load({
      transform: {
        ...visual({}).transform,
        position: {
          keyframes: [
            { t: 0, value: { x: 0, y: 0 }, interp: { kind: "linear" } },
            { t: 705_600_000 * 4, value: { x: 0.4, y: 0 }, interp: { kind: "linear" } },
          ],
        },
      },
    });
    viewStore.setState({ playhead: 705_600_000 * 2 });
    mount();
    // At the half-way point the picture is 0.2 of the canvas to the right; drag it 130 sequence px.
    down(body(), 480, 270);
    act(() => moveTo(body(), 545, 270));
    act(() => up(body()));
    await settle();
    const input = lastProps();
    expect(input.at).toBe(705_600_000 * 2);
    expect((input.props.transform?.position?.x ?? 0) * 1920).toBeCloseTo(0.2 * 1920 + 130, 4);
  });
});
