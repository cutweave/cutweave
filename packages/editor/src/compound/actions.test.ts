// SPDX-License-Identifier: GPL-3.0-or-later
// Creating, breaking apart, entering and leaving compound clips (WP-2B.05), and the way into an
// inner sequence surviving what breaks tab state: an undo that removes it, another project, a
// reload. The engine here is a mock transport that records what was asked.
import { MockTransport, type Project, RpcClient, RpcError } from "@cutweave/protocol";
import { afterEach, describe, expect, it } from "vitest";
import { createEngineStore } from "../engine/engineStore.ts";
import { createDocStore } from "../state/docStore.ts";
import { selectActiveSequenceId, setChosenSequence } from "../state/selectors.ts";
import { bindShownSequence } from "../state/shownSequence.ts";
import { createToastStore } from "../state/toastStore.ts";
import {
  createViewStore,
  initialViewState,
  panelLayoutFrom,
  panelLayoutOf,
} from "../state/viewStore.ts";
import { DEEP, INNER, nested, OUTER, withInnerEnd } from "../testing/compoundFixture.ts";
import { sampleProject } from "../testing/fixtures.ts";
import {
  bindCompoundTrail,
  breakApart,
  type CompoundDeps,
  createCompound,
  enterCompound,
  fitToContents,
  leaveCompound,
  shownTrail,
} from "./actions.ts";

function setup(project: Project = nested()) {
  const transport = new MockTransport();
  const engine = createEngineStore();
  engine.setState({ rpc: new RpcClient(transport) });
  const doc = createDocStore();
  doc.setState({ project });
  const view = createViewStore();
  const toasts = createToastStore();
  const offShown = bindShownSequence(view, doc);
  const offTrail = bindCompoundTrail(view, doc);
  const deps: CompoundDeps = {
    engine,
    doc,
    view,
    toasts,
    t: (key, vars) => (vars === undefined ? key : `${key} ${JSON.stringify(vars)}`),
  };
  const sent = () => transport.requests.map((r) => [r.method, r.params]);
  const off = () => {
    offShown();
    offTrail();
  };
  return { transport, doc, view, toasts, deps, sent, off };
}

/** A project in which the sequences `gone` and the clips playing them are removed. */
function without(project: Project, ...gone: string[]): Project {
  const sequences = Object.fromEntries(
    Object.entries(project.sequences).filter(([id]) => !gone.includes(id)),
  );
  return { ...project, sequences } as unknown as Project;
}

afterEach(() => setChosenSequence(null));

describe("createCompound", () => {
  it("sends the clips to compound.create and selects the clips that replaced them", async () => {
    const s = setup();
    s.transport.handle("compound.create", () => ({ clips: ["itm_c"], sequence: INNER }));
    expect(await createCompound(["itm_v", "itm_a"], s.deps)).toBe(true);
    expect(s.sent()).toEqual([["compound.create", { items: ["itm_v", "itm_a"] }]]);
    expect(s.view.getState().selection).toEqual([{ kind: "item", id: "itm_c" }]);
    s.off();
  });

  it("with nothing selected asks for a selection and sends nothing", async () => {
    const s = setup();
    expect(await createCompound([], s.deps)).toBe(false);
    expect(s.sent()).toEqual([]);
    expect(s.toasts.getState().notices.at(-1)).toMatchObject({
      title: "compoundClip.failed.create",
      message: "compoundClip.reason.noSelection",
    });
    s.off();
  });

  it("says in words why a clip sitting inside the span stops it, not the engine's sentence", async () => {
    const s = setup();
    s.transport.handle("compound.create", () => {
      throw new RpcError(
        "invalid",
        "item `itm_x` on track `V1` sits inside the selection's span but is not selected; add it, or move it out of the way first",
      );
    });
    expect(await createCompound(["itm_v"], s.deps)).toBe(false);
    expect(s.toasts.getState().notices.at(-1)).toMatchObject({
      title: "compoundClip.failed.create",
      message: "compoundClip.reason.gap",
    });
    s.off();
  });

  it("says a locked track is locked", async () => {
    const s = setup();
    s.transport.handle("compound.create", () => {
      throw new RpcError("locked", "track `trk_v` is locked");
    });
    await createCompound(["itm_v"], s.deps);
    expect(s.toasts.getState().notices.at(-1)?.message).toBe("compoundClip.reason.locked");
    s.off();
  });
});

describe("breakApart", () => {
  it("sends the compound clip and selects what came back", async () => {
    const s = setup();
    s.transport.handle("compound.break_apart", () => ({ items: ["itm_n1", "itm_n2"] }));
    expect(await breakApart("itm_c", s.deps)).toBe(true);
    expect(s.sent()).toEqual([["compound.break_apart", { item: "itm_c" }]]);
    expect(s.view.getState().selection).toEqual([
      { kind: "item", id: "itm_n1" },
      { kind: "item", id: "itm_n2" },
    ]);
    s.off();
  });

  it.each([
    ["trimmed at the start", { source_in: 705_600_000 }, "compoundClip.reason.trimmedStart"],
    ["trimmed at the end", { duration: 705_600_000 }, "compoundClip.reason.trimmedEnd"],
    ["retimed", { speed: { num: 2, den: 1 } }, "compoundClip.reason.speed"],
    ["reversed", { reverse: true }, "compoundClip.reason.reversed"],
    ["a freeze frame", { freeze: { at_source: 0 } }, "compoundClip.reason.frozen"],
  ])("a clip that is %s is not sent: the person is told why", async (_name, edit, reason) => {
    const s = setup(nested(edit));
    expect(await breakApart("itm_c", s.deps)).toBe(false);
    expect(s.sent()).toEqual([]);
    expect(s.toasts.getState().notices.at(-1)).toMatchObject({
      tone: "warning",
      title: "compoundClip.failed.breakApart",
      message: reason,
    });
    s.off();
  });

  it("a clip that is not a compound one says so", async () => {
    const s = setup();
    expect(await breakApart("itm_v", s.deps)).toBe(false);
    expect(await breakApart("", s.deps)).toBe(false);
    expect(s.sent()).toEqual([]);
    expect(s.toasts.getState().notices.at(-1)?.message).toBe("compoundClip.reason.notCompound");
    s.off();
  });

  it("puts the engine's own refusal into words when the document had changed under it", async () => {
    const s = setup();
    s.transport.handle("compound.break_apart", () => {
      throw new RpcError(
        "invalid",
        "this compound clip cannot be broken apart because it plays backwards; reset its trim, speed, direction and freeze first, or enter the sequence and edit it there",
      );
    });
    expect(await breakApart("itm_c", s.deps)).toBe(false);
    expect(s.toasts.getState().notices.at(-1)?.message).toBe("compoundClip.reason.reversed");
    s.off();
  });
});

describe("entering and leaving", () => {
  it("shows the sequence the clip plays and remembers where it came from", async () => {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.transport.handle("view.enter_compound", () => ({ sequence: INNER }));
    expect(await enterCompound("itm_c", s.deps)).toBe(true);
    expect(s.sent()).toEqual([["view.enter_compound", { item: "itm_c" }]]);
    expect(s.view.getState().activeSequence).toBe(INNER);
    expect(selectActiveSequenceId(s.doc.getState().project)).toBe(INNER);
    expect(shownTrail(s.deps)).toEqual({ shown: INNER, trail: [OUTER] });
    s.off();
  });

  it("gives a closed tab back to the sequence entered", async () => {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.view.getState().setSequenceTabs({ order: [], closed: [INNER] });
    s.transport.handle("view.enter_compound", () => ({ sequence: INNER }));
    await enterCompound("itm_c", s.deps);
    expect(s.view.getState().sequenceTabs.closed).toEqual([]);
    s.off();
  });

  it("goes in more than one level and out one level at a time, selecting the clip it came from", async () => {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.transport.handle("view.enter_compound", (p) => ({
      sequence: (p as { item: string }).item === "itm_c" ? INNER : DEEP,
    }));
    await enterCompound("itm_c", s.deps);
    await enterCompound("itm_d", s.deps);
    expect(shownTrail(s.deps)).toEqual({ shown: DEEP, trail: [OUTER, INNER] });

    expect(leaveCompound(1, s.deps)).toBe(true);
    expect(shownTrail(s.deps)).toEqual({ shown: INNER, trail: [OUTER] });
    expect(s.view.getState().selection).toEqual([{ kind: "item", id: "itm_d" }]);

    expect(leaveCompound(1, s.deps)).toBe(true);
    expect(shownTrail(s.deps)).toEqual({ shown: OUTER, trail: [] });
    expect(s.view.getState().selection).toEqual([{ kind: "item", id: "itm_c" }]);

    // Nothing above the outermost sequence: Esc there is nothing.
    expect(leaveCompound(1, s.deps)).toBe(false);
    s.off();
  });

  it("a click on the first segment of the breadcrumb leaves every level at once", async () => {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.transport.handle("view.enter_compound", (p) => ({
      sequence: (p as { item: string }).item === "itm_c" ? INNER : DEEP,
    }));
    await enterCompound("itm_c", s.deps);
    await enterCompound("itm_d", s.deps);
    expect(leaveCompound(2, s.deps)).toBe(true);
    expect(shownTrail(s.deps)).toEqual({ shown: OUTER, trail: [] });
    s.off();
  });

  it("does not enter what the engine says is not a compound clip, and tells the person", async () => {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.transport.handle("view.enter_compound", () => {
      throw new RpcError("invalid", "item `itm_c` is not a compound clip (it plays no sequence)");
    });
    expect(await enterCompound("itm_c", s.deps)).toBe(false);
    expect(s.view.getState().activeSequence).toBe(OUTER);
    expect(s.toasts.getState().notices.at(-1)?.title).toBe("compoundClip.failed.enter");
    s.off();
  });

  it("a plain clip is not entered and nothing is asked of the engine", async () => {
    const s = setup();
    expect(await enterCompound("itm_v", s.deps)).toBe(false);
    expect(s.sent()).toEqual([]);
    s.off();
  });
});

describe("what breaks tab state", () => {
  async function inside() {
    const s = setup();
    s.view.getState().setActiveSequence(OUTER);
    s.transport.handle("view.enter_compound", () => ({ sequence: INNER }));
    await enterCompound("itm_c", s.deps);
    return s;
  }

  it.each([
    ["the engine's answer first", true],
    ["the document's patch first", false],
  ])(
    "an undo that takes the compound clip away brings the person back to where they came from (%s)",
    async (_order, engineFirst) => {
      const s = await inside();
      const outerOnly = without(s.doc.getState().project as Project, INNER, DEEP);
      // The engine forgets the active sequence and the document loses it with the clip, in either
      // order: the two arrive on separate paths.
      if (engineFirst) s.view.getState().applyEngineView({ active_sequence: null });
      s.doc.setState({ project: outerOnly });
      if (!engineFirst) s.view.getState().applyEngineView({ active_sequence: null });
      expect(s.view.getState().activeSequence ?? OUTER).toBe(OUTER);
      expect(selectActiveSequenceId(outerOnly)).toBe(OUTER);
      expect(shownTrail(s.deps)).toEqual({ shown: OUTER, trail: [] });
      s.off();
    },
  );

  it("an undo that only changes something inside leaves the person inside", async () => {
    const s = await inside();
    s.doc.setState({ project: nested({ name: "Renamed" }) });
    expect(shownTrail(s.deps)).toEqual({ shown: INNER, trail: [OUTER] });
    s.off();
  });

  it("choosing a sequence from its tab is not a way in: the breadcrumb goes", async () => {
    const s = await inside();
    s.view.getState().setActiveSequence(DEEP);
    expect(s.view.getState().compoundTrail).toEqual([]);
    expect(shownTrail(s.deps).trail).toEqual([]);
    s.off();
  });

  it("a trail that no longer leads to the shown sequence is not shown even if it lingers", async () => {
    const s = await inside();
    // Another client chose a sequence: the engine's state is taken in, the trail is left alone.
    s.view.getState().applyEngineView({ active_sequence: DEEP });
    expect(s.view.getState().compoundTrail).toEqual([OUTER]);
    expect(shownTrail(s.deps)).toEqual({ shown: DEEP, trail: [] });
    s.off();
  });

  it("another project opening takes the way in with the rest of the view", async () => {
    const s = await inside();
    s.view.getState().resetProjectView();
    expect(s.view.getState().compoundTrail).toEqual([]);
    expect(s.view.getState().activeSequence).toBeNull();
    s.off();
  });

  it("another project's document does not write the view of the project before it", async () => {
    const s = await inside();
    const before = s.view.getState();
    // The new project's document arrives first; none of the trail's sequences is in it.
    const other = sampleProject();
    s.doc.setState({
      project: {
        ...other,
        sequences: {
          seq_other: { ...(other.sequences as Record<string, object>).seq_1, id: "seq_other" },
        },
      } as never,
    });
    expect(s.view.getState().compoundTrail).toBe(before.compoundTrail);
    expect(s.view.getState().activeSequence).toBe(INNER);
    s.off();
  });

  it("a reload gets the way in back from the engine's copy of the view", async () => {
    const s = await inside();
    const stored = panelLayoutOf(s.view.getState());
    const reloaded = createViewStore();
    reloaded.getState().applyEngineView({ active_sequence: INNER, panel_layout: stored });
    expect(reloaded.getState().compoundTrail).toEqual([OUTER]);
    expect(reloaded.getState().activeSequence).toBe(INNER);
    s.off();
  });
});

describe("the saved way in", () => {
  it("is left out of the stored layout until there is one, so an old blob reads as before", () => {
    const view = createViewStore().getState();
    expect(panelLayoutOf(view)).not.toHaveProperty("compoundTrail");
    expect(panelLayoutFrom(panelLayoutOf(view))?.compoundTrail).toEqual([]);
    expect(
      panelLayoutFrom(panelLayoutOf({ ...initialViewState, compoundTrail: [OUTER] })),
    ).toMatchObject({
      compoundTrail: [OUTER],
    });
  });

  it("is taken in from the engine without rebuilding the dock", () => {
    const view = createViewStore();
    const stored = panelLayoutOf({ ...view.getState(), compoundTrail: [OUTER] });
    const revision = view.getState().layoutRevision;
    view.getState().applyEngineView({ panel_layout: stored });
    expect(view.getState().compoundTrail).toEqual([OUTER]);
    expect(view.getState().layoutRevision).toBe(revision);
  });

  it("ignores what is not a list of sequences", () => {
    const stored = {
      ...(panelLayoutOf(createViewStore().getState()) as object),
      compoundTrail: "nope",
    };
    expect(panelLayoutFrom(stored)?.compoundTrail).toEqual([]);
  });
});

describe("fitToContents (issue #303)", () => {
  it("is one clip.trim of the end edge to the sequence's end", async () => {
    const s = setup(withInnerEnd(nested(), 5));
    s.transport.handle("clip.trim", () => ({}));
    expect(await fitToContents("itm_c", s.deps)).toBe(true);
    expect(s.sent()).toEqual([["clip.trim", { item: "itm_c", edge: "end", to: 705_600_000 * 11 }]]);
    s.off();
  });

  it.each([
    ["it already fits", nested(), "compoundClip.fit.fits"],
    [
      "it is retimed",
      withInnerEnd(nested({ speed: { num: 2, den: 1 } }), 5),
      "compoundClip.fit.retimed",
    ],
    ["its track is locked", withInnerEnd(nested({}, true), 5), "compoundClip.reason.locked"],
  ])("sends nothing and says why when %s", async (_name, project, reason) => {
    const s = setup(project);
    expect(await fitToContents("itm_c", s.deps)).toBe(false);
    expect(s.sent()).toEqual([]);
    expect(s.toasts.getState().notices.at(-1)).toMatchObject({
      title: "compoundClip.failed.fit",
      message: reason,
    });
    s.off();
  });

  it("a clip that is not a compound one says so", async () => {
    const s = setup();
    expect(await fitToContents("itm_v", s.deps)).toBe(false);
    expect(s.toasts.getState().notices.at(-1)?.message).toBe("compoundClip.reason.notCompound");
    s.off();
  });
});
