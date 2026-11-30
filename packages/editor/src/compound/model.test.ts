// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor reads about compound clips from the document (WP-2B.05): which clips play which
// sequence, how many play each, why a compound clip cannot be broken apart, and how much of the
// way into a sequence is still true.
import { type Project, RpcError, type SequenceId, type Track } from "@cutweave/protocol";
import { describe, expect, it } from "vitest";
import { compoundInfoKey, compoundInfoOfKey, selectMediaCards } from "../media/cards.ts";
import { selectTimelineModel } from "../state/selectors.ts";
import { DEEP, INNER, nested, OUTER, withInnerEnd } from "../testing/compoundFixture.ts";
import { FLICKS, sampleProject, sec } from "../testing/fixtures.ts";
import {
  breakApartReason,
  compoundClip,
  compoundLength,
  countsOfKey,
  fitReason,
  fittedEnd,
  lengthMismatch,
  playsSequence,
  referenceCounts,
  referenceKey,
  sequenceLength,
  validTrail,
} from "./model.ts";
import { describeCompoundRefusal } from "./reasons.ts";

describe("which clips play which sequence", () => {
  it("counts the compound clips of every sequence and says nothing about the rest", () => {
    const counts = referenceCounts(nested());
    expect(counts.get(INNER)).toBe(1);
    expect(counts.get(DEEP)).toBe(1);
    expect(counts.has(OUTER)).toBe(false);
  });

  it("counts a picture and its linked sound as one compound clip", () => {
    const project = nested();
    const outer = project.sequences[OUTER];
    const audio = (outer?.tracks as Record<string, Track> | undefined)?.trk_a;
    const video = (outer?.tracks as Record<string, Track> | undefined)?.trk_v;
    if (outer === undefined || audio === undefined || video === undefined)
      throw new Error("fixture");
    const clip = (video.items as Record<string, object>).itm_c;
    const linked = {
      ...project,
      sequences: {
        ...project.sequences,
        [OUTER]: {
          ...outer,
          tracks: {
            ...outer.tracks,
            trk_v: {
              ...video,
              items: { ...video.items, itm_c: { ...clip, linked_group: "grp_9" } },
            },
            trk_a: {
              ...audio,
              items: { ...audio.items, itm_ca: { ...clip, id: "itm_ca", linked_group: "grp_9" } },
            },
          },
        },
      },
    } as unknown as Project;
    expect(referenceCounts(linked).get(INNER)).toBe(1);
  });

  it("is empty for a project with no compound asset, and for no project", () => {
    expect(referenceCounts(sampleProject()).size).toBe(0);
    expect(referenceCounts(null).size).toBe(0);
    expect(referenceKey(sampleProject())).toBe("");
  });

  it("round-trips through its key, which only changes when a count does", () => {
    const project = nested();
    const key = referenceKey(project);
    expect([...countsOfKey(key)]).toEqual([...referenceCounts(project)]);
    expect(countsOfKey("").size).toBe(0);
    // Another clip elsewhere in the project leaves the counts, and so the key, alone.
    expect(referenceKey({ ...project, meta: { ...project.meta, name: "Renamed" } })).toBe(key);
  });

  it("knows whether a timeline holds a clip playing a sequence", () => {
    const project = nested();
    expect(playsSequence(project, OUTER, INNER)).toBe(true);
    expect(playsSequence(project, INNER, DEEP)).toBe(true);
    expect(playsSequence(project, OUTER, DEEP)).toBe(false);
    expect(playsSequence(project, DEEP, OUTER)).toBe(false);
    expect(playsSequence(null, OUTER, INNER)).toBe(false);
  });

  it("finds a compound clip and the sequence it plays; a plain clip is not one", () => {
    const project = nested();
    expect(compoundClip(project, "itm_c")).toMatchObject({ item: "itm_c", inner: INNER });
    expect(compoundClip(project, "itm_v")).toBeNull();
    expect(compoundClip(project, "itm_missing")).toBeNull();
  });

  it("measures a sequence by its last item, and a compound asset by the sequence inside", () => {
    const project = nested();
    expect(sequenceLength(project.sequences[INNER])).toBe(sec(3));
    expect(compoundLength(project, "med_c" as never)).toBe(sec(3));
    expect(compoundLength(project, "med_a" as never)).toBeNull();
    expect(FLICKS).toBeGreaterThan(0);
  });
});

describe("the way into a sequence", () => {
  const project = nested();

  it("keeps a trail that leads to the shown sequence", () => {
    expect(validTrail(project, [OUTER], INNER)).toEqual([OUTER]);
    expect(validTrail(project, [OUTER, INNER], DEEP)).toEqual([OUTER, INNER]);
  });

  it("drops the part that no longer leads there, keeping the nearest levels", () => {
    // OUTER does not play DEEP directly: only the level just above is true of it.
    expect(validTrail(project, [OUTER, INNER], DEEP)).toEqual([OUTER, INNER]);
    expect(validTrail(project, [OUTER], DEEP)).toEqual([]);
    expect(validTrail(project, ["seq_gone" as SequenceId, INNER], DEEP)).toEqual([INNER]);
  });

  it("is empty when the shown sequence is the one the trail starts from, or none is shown", () => {
    expect(validTrail(project, [OUTER], OUTER)).toEqual([]);
    expect(validTrail(project, [OUTER], null)).toEqual([]);
    expect(validTrail(null, [OUTER], INNER)).toEqual([]);
  });

  it("is empty once the compound clip is gone, as after an undo", () => {
    const gone = nested();
    const outer = gone.sequences[OUTER];
    const track = (outer?.tracks as Record<string, Track> | undefined)?.trk_v;
    if (outer === undefined || track === undefined) throw new Error("fixture");
    const { itm_c: _removed, ...rest } = track.items as Record<string, unknown>;
    const after = {
      ...gone,
      sequences: {
        ...gone.sequences,
        [OUTER]: { ...outer, tracks: { ...outer.tracks, trk_v: { ...track, items: rest } } },
      },
    } as unknown as Project;
    expect(validTrail(after, [OUTER], INNER)).toEqual([]);
  });
});

describe("why a compound clip cannot be broken apart", () => {
  it("allows a clip that plays all of its sequence at normal speed", () => {
    expect(breakApartReason(nested(), "itm_c")).toBeNull();
    expect(breakApartReason(nested({ speed: { num: 1, den: 1 } }), "itm_c")).toBeNull();
  });

  it("names each thing the engine refuses, in the order it checks them", () => {
    expect(breakApartReason(nested({ source_in: sec(1) }), "itm_c")).toBe("trimmedStart");
    expect(breakApartReason(nested({ duration: sec(2) }), "itm_c")).toBe("trimmedEnd");
    // The sequence inside was shortened after the clip was made: the clip is now the longer one.
    expect(breakApartReason(nested({ duration: sec(4) }), "itm_c")).toBe("outgrown");
    expect(breakApartReason(nested({ speed: { num: 2, den: 1 } }), "itm_c")).toBe("speed");
    expect(breakApartReason(nested({ reverse: true }), "itm_c")).toBe("reversed");
    expect(breakApartReason(nested({ freeze: { at_source: 0 } }), "itm_c")).toBe("frozen");
    expect(breakApartReason(nested({}, true), "itm_c")).toBe("locked");
  });

  it("has no opinion about a clip that is not a compound one", () => {
    expect(breakApartReason(nested(), "itm_v")).toBeNull();
    expect(breakApartReason(null, "itm_c")).toBeNull();
  });
});

describe("the engine's refusals in the person's words", () => {
  const t = (key: string, vars?: Readonly<Record<string, string>>) =>
    vars === undefined ? key : `${key} ${JSON.stringify(vars)}`;
  // What an `invalid` carries on the wire (ADR-0052): the message is not read, only the reason.
  const said = (reason: string, extra: Record<string, unknown> = {}, message = "reworded") =>
    describeCompoundRefusal(
      new RpcError("invalid", message, "/item", { code: "invalid", reason, ...extra }),
      t as never,
    );

  it("words every code of the compound family (crates/cutweave-commands/src/error.rs)", () => {
    const keyOf: Record<string, string> = {
      cycle: "cycle",
      sequence_in_use: "inUse",
      selection_gap: "gap",
      no_length: "noLength",
      no_track: "noTrack",
      empty_sequence: "empty",
      trimmed_start: "trimmedStart",
      trimmed_end: "trimmedEnd",
      speed: "speed",
      reversed: "reversed",
      frozen: "frozen",
      no_room: "noRoom",
      too_wide: "tooWide",
    };
    for (const [code, key] of Object.entries(keyOf)) {
      expect(said(`compound.${code}`)).toBe(`compoundClip.reason.${key}`);
    }
  });

  it("takes the nesting limit from the engine's number, not from its message", () => {
    expect(said("compound.too_deep", { limit: 8 }, "nest at most 3 deep")).toBe(
      'compoundClip.reason.tooDeep {"limit":"8"}',
    );
    expect(said("compound.too_wide", { limit: 64 })).toBe("compoundClip.reason.tooWide");
  });

  it("leaves a refusal with no reason, or one this build does not know, to its caller", () => {
    expect(said("compound.something_new")).toBeNull();
    expect(said("clip.something")).toBeNull();
    expect(said("toString")).toBeNull();
    // A limit that is not there is not guessed at.
    expect(said("compound.too_deep")).toBeNull();
    // The old wording alone, with no reason, is no longer recognized.
    expect(
      describeCompoundRefusal(
        new RpcError("invalid", "a sequence cannot play itself, directly", "/media"),
        t as never,
      ),
    ).toBeNull();
    expect(
      describeCompoundRefusal(new RpcError("invalid", "the track is locked"), t as never),
    ).toBeNull();
  });
});

describe("the bin's card for a compound clip", () => {
  it("is named after its sequence and as long as it, not an ID without a length", () => {
    const project = nested();
    const card = selectMediaCards(project).find((c) => c.id === ("med_c" as never));
    expect(card).toMatchObject({ kind: "sequence_ref", name: "Name of seq_2", duration: sec(3) });
  });

  it("is named the same in the bin, whose project carries no sequences", () => {
    const project = nested();
    const bin = {
      media: project.media,
      compoundInfo: compoundInfoOfKey(compoundInfoKey(project)),
    } as unknown as Project;
    const card = selectMediaCards(bin).find((c) => c.id === ("med_c" as never));
    expect(card).toMatchObject({ name: "Name of seq_2", duration: sec(3) });
  });

  it("keeps the same cards while a patch leaves both alone, and follows a rename", () => {
    const project = nested();
    const cards = selectMediaCards(project);
    // A patch elsewhere: new sequence objects, the same names and lengths.
    const patched = { ...project, sequences: { ...project.sequences } } as Project;
    expect(selectMediaCards(patched)).toBe(cards);
    const inner = project.sequences[INNER];
    if (inner === undefined) throw new Error("fixture");
    const renamed = {
      ...project,
      sequences: { ...project.sequences, [INNER]: { ...inner, name: "Intro" } },
    } as Project;
    expect(selectMediaCards(renamed).find((c) => c.id === ("med_c" as never))?.name).toBe("Intro");
  });
});

describe("a compound clip and the length of what it plays (issue #303)", () => {
  const at = (seconds: number, edit: object = {}) => withInnerEnd(nested(edit), seconds);

  it("has no mismatch while the clip is as long as its sequence, however it is drawn", () => {
    expect(lengthMismatch(nested(), "itm_c")).toBeNull();
    expect(lengthMismatch(nested(), "itm_v")).toBeNull();
  });

  it("says shorter when the sequence ends before the clip, longer when it runs past it", () => {
    expect(lengthMismatch(at(2), "itm_c")).toBe("shorter");
    expect(lengthMismatch(at(5), "itm_c")).toBe("longer");
    expect(lengthMismatch(at(3), "itm_c")).toBeNull();
  });

  it("reads the clip's own start and speed: a trimmed clip is fitted from its in-point", () => {
    // 3 s of sequence, played from 1 s in: 2 s are left to play.
    expect(lengthMismatch(nested({ source_in: sec(1), duration: sec(2) }), "itm_c")).toBeNull();
    // At double speed those 2 s take one.
    expect(
      lengthMismatch(
        nested({ source_in: sec(1), duration: sec(1), speed: { num: 2, den: 1 } }),
        "itm_c",
      ),
    ).toBeNull();
  });

  it("fits to the end the sequence gives", () => {
    expect(fittedEnd(at(5), "itm_c")).toBe(sec(6) + sec(5));
  });

  it("can be fitted when nothing is in the way, longer or shorter", () => {
    expect(fitReason(at(2), "itm_c")).toBeNull();
    expect(fitReason(at(5), "itm_c")).toBeNull();
  });

  it("says why it cannot: already fitted, retimed, locked", () => {
    expect(fitReason(nested(), "itm_c")).toBe("fits");
    expect(fitReason(at(5, { speed: { num: 2, den: 1 } }), "itm_c")).toBe("retimed");
    expect(fitReason(at(5, { freeze: { at_source: 0 } }), "itm_c")).toBe("retimed");
    const locked = withInnerEnd(nested({}, true), 5);
    expect(fitReason(locked, "itm_c")).toBe("locked");
  });

  it("refuses to push a neighbour and to ripple a magnetic track, instead of moving other clips", () => {
    const project = at(6); // the clip would end at 12 s
    const outer = project.sequences[OUTER];
    const track = (outer?.tracks as Record<string, Track> | undefined)?.trk_v;
    if (outer === undefined || track === undefined) throw new Error("fixture");
    const neighbour = {
      ...(track.items as Record<string, object>).itm_c,
      id: "itm_n",
      start: sec(10),
    };
    const build = (extra: object) =>
      ({
        ...project,
        sequences: {
          ...project.sequences,
          [OUTER]: {
            ...outer,
            tracks: {
              ...outer.tracks,
              trk_v: { ...track, ...extra, items: { ...track.items, itm_n: neighbour } },
            },
          },
        },
      }) as unknown as Project;
    expect(fitReason(build({}), "itm_c")).toBe("neighbour");
    // Shorter is no collision on a free track, but a magnetic track would close the gap.
    expect(fitReason(withInnerEnd(build({}), 2), "itm_c")).toBeNull();
    expect(fitReason(withInnerEnd(build({ magnetic: true }), 2), "itm_c")).toBe("ripple");
  });
});

describe("the timeline's mark follows the length of the sequence inside (issue #303)", () => {
  const markOf = (project: Project) =>
    selectTimelineModel(project, OUTER)?.items.find((i) => i.id === "itm_c")?.innerLength;

  it("appears when the inner sequence is edited to another length and goes when it is fitted again", () => {
    const fitted = nested();
    expect(markOf(fitted)).toBeUndefined();
    expect(markOf(withInnerEnd(fitted, 2))).toBe("shorter");
    expect(markOf(withInnerEnd(fitted, 5))).toBe("longer");
    expect(markOf(withInnerEnd(fitted, 3))).toBeUndefined();
  });

  it("labels the clip with the sequence it plays, and follows a rename", () => {
    const labelOf = (p: Project) =>
      selectTimelineModel(p, OUTER)?.items.find((i) => i.id === "itm_c")?.label;
    const project = nested();
    expect(labelOf(project)).toBe("Name of seq_2");
    const inner = project.sequences[INNER];
    if (inner === undefined) throw new Error("fixture");
    const renamed = {
      ...project,
      sequences: { ...project.sequences, [INNER]: { ...inner, name: "Intro" } },
    } as Project;
    expect(labelOf(renamed)).toBe("Intro");
  });

  it("is still drawn for a compound clip: the layers badge does not depend on it", () => {
    const item = selectTimelineModel(nested(), OUTER)?.items.find((i) => i.id === "itm_c");
    expect(item?.compound).toBe(true);
  });
});
