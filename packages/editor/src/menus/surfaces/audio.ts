// SPDX-License-Identifier: GPL-3.0-or-later
// The menus of the audio controls (WP-2E.05, docs/research/09-context-menus.md): the fade handle
// of a clip (the fade's shape, Remove fade), the clip's volume line (Reset to 0 dB, Add point
// here, Delete point) and the mixer's faders (Reset, Mute, Solo). Every row names an existing
// command, so the CLI and an agent can do what the menu does. The elements that open them are in
// `timeline/AudioOverlays.tsx` and `mixer/MixerPanel.tsx`.
//
// Not here: the research plan's "Bus ▸". A track has no bus to choose, and no command sets one.
import type { FadeCurve } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { addedKey, keyInputs, VOLUME_PROP, volumeLine } from "../../timeline/audioLine.ts";
import type { LabelSpec, MenuContext, MenuRow, MenuSurfaceDef } from "../types.ts";
import { activeSequence, clipFact, trackFact } from "./facts.ts";

const LOCKED = "contextMenu.reason.trackLocked" as const;

/** What the fade handle says about itself: which end. */
export interface FadeData {
  readonly side: "in" | "out";
}

/** What the volume line says: the item time under the pointer, or the key it is on. */
export interface VolumeData {
  /** Item time under the pointer, flicks; null for the keyboard. */
  readonly t: number | null;
  /** The stored time of the key the menu was opened on, or null on the line between keys. */
  readonly key: number | null;
}

/** What a mixer fader says: the master's, or a track's. */
export interface FaderData {
  readonly master: boolean;
}

const clipOf = (ctx: MenuContext) => clipFact(ctx.ids[0] ?? "");
const lockedClip = (ctx: MenuContext): boolean => clipOf(ctx)?.track.locked === true;
const frameOf = (): number => {
  const sequence = activeSequence()?.sequence;
  const fps = sequence?.format.frame_rate;
  return fps === undefined ? FLICKS_PER_SECOND / 30 : (FLICKS_PER_SECOND * fps.den) / fps.num;
};

// ---- the fade handle ---------------------------------------------------------------------------

const fadeOf = (ctx: MenuContext) => {
  const side = (ctx.target.data as FadeData | undefined)?.side ?? "in";
  const audio = clipOf(ctx)?.clip.audio;
  return { side, fade: side === "in" ? audio?.fade_in : audio?.fade_out };
};

const hasFade = (ctx: MenuContext): boolean => (fadeOf(ctx).fade?.duration ?? 0) > 0;
const fadeUsable = (ctx: MenuContext): boolean => !lockedClip(ctx) && hasFade(ctx);
const fadeReason = (ctx: MenuContext) =>
  lockedClip(ctx) ? LOCKED : ("contextMenu.reason.noFade" as const);

const curveRow = (curve: FadeCurve, label: LabelSpec, order: number): MenuRow => ({
  id: `curve-${curve}`,
  command: "audio.set_fade",
  group: "curve",
  order,
  radio: true,
  label,
  checked: (ctx) => (fadeOf(ctx).fade?.curve ?? "linear") === curve,
  enabledIf: fadeUsable,
  reason: fadeReason,
  // The command takes a curve for the fade being set: this end, at the length it has.
  args: (ctx) => {
    const { side, fade } = fadeOf(ctx);
    return { item: ctx.ids[0], [side]: fade?.duration ?? 0, curve };
  },
});

export const AUDIO_FADE: MenuSurfaceDef = {
  id: "audio.fade",
  name: () => ({ key: "contextMenu.name.audioFade" }),
  groups: ["curve", "remove"],
  rows: [
    curveRow("linear", { key: "contextMenu.item.curveLinear" }, 0),
    curveRow("log", { key: "contextMenu.item.curveLog" }, 1),
    curveRow("equal_power", { key: "contextMenu.item.curveEqualPower" }, 2),
    curveRow("s_curve", { key: "contextMenu.item.curveSCurve" }, 3),
    {
      id: "remove-fade",
      command: "audio.set_fade",
      group: "remove",
      order: 0,
      label: { key: "contextMenu.item.removeFade" },
      enabledIf: fadeUsable,
      reason: fadeReason,
      args: (ctx) => ({ item: ctx.ids[0], [fadeOf(ctx).side]: 0 }),
    },
  ],
};

// ---- the volume line ---------------------------------------------------------------------------

const volumeData = (ctx: MenuContext): VolumeData =>
  (ctx.target.data as VolumeData | undefined) ?? { t: null, key: null };

export const AUDIO_VOLUME: MenuSurfaceDef = {
  id: "audio.volume",
  name: () => ({ key: "contextMenu.name.audioVolume" }),
  groups: ["reset", "points"],
  rows: [
    {
      id: "reset-volume",
      command: "audio.set_gain",
      group: "reset",
      order: 0,
      label: { key: "contextMenu.item.resetClipVolume" },
      enabledIf: (ctx) => {
        const fact = clipOf(ctx);
        if (fact === null || fact.track.locked) return false;
        return typeof fact.clip.audio.gain !== "number" || fact.clip.audio.gain !== 0;
      },
      reason: (ctx) => (lockedClip(ctx) ? LOCKED : "contextMenu.reason.volumeAtZero"),
      args: (ctx) => ({ item: ctx.ids[0], db: 0 }),
    },
    {
      id: "add-point",
      command: "keyframe.set",
      group: "points",
      order: 0,
      label: { key: "contextMenu.item.addVolumePoint" },
      visibleIf: (ctx) => volumeData(ctx).key === null,
      enabledIf: (ctx) => !lockedClip(ctx) && clipOf(ctx) !== null,
      reason: LOCKED,
      args: (ctx) => {
        const fact = clipOf(ctx);
        if (fact === null) return undefined;
        const line = volumeLine(fact.clip, frameOf());
        // Without a pointer (the keyboard) the point goes where the playhead is in the clip.
        const at = volumeData(ctx).t ?? Math.max(0, (ctx.playhead ?? 0) - fact.clip.start);
        return { item: ctx.ids[0], prop: VOLUME_PROP, keys: keyInputs([addedKey(line, at)]) };
      },
    },
    {
      id: "delete-point",
      command: "keyframe.delete",
      group: "points",
      order: 1,
      variant: "danger",
      label: { key: "contextMenu.item.deleteVolumePoint" },
      visibleIf: (ctx) => volumeData(ctx).key !== null,
      enabledIf: (ctx) => !lockedClip(ctx),
      reason: LOCKED,
      args: (ctx) => ({
        item: ctx.ids[0],
        keys: [{ prop: VOLUME_PROP, t: volumeData(ctx).key }],
      }),
    },
  ],
};

// ---- the mixer's faders ------------------------------------------------------------------------

const isMaster = (ctx: MenuContext): boolean =>
  (ctx.target.data as FaderData | undefined)?.master === true;
const trackOf = (ctx: MenuContext) => trackFact(ctx.ids[0] ?? "")?.track;

const flagRow = (
  flag: "muted" | "solo",
  on: LabelSpec,
  off: LabelSpec,
  order: number,
): MenuRow => ({
  id: flag,
  command: "track.set",
  group: "flags",
  order,
  visibleIf: (ctx) => !isMaster(ctx),
  label: (ctx) => (trackOf(ctx)?.[flag] === true ? off : on),
  checked: (ctx) => trackOf(ctx)?.[flag] === true,
  args: (ctx) => ({ track: ctx.ids[0], [flag]: trackOf(ctx)?.[flag] !== true }),
});

export const MIXER_FADER: MenuSurfaceDef = {
  id: "mixer.fader",
  name: (target) => ({
    key: "contextMenu.name.mixerFader",
    vars: { name: target.name ?? "" },
  }),
  groups: ["reset", "flags"],
  rows: [
    {
      id: "reset-level",
      command: "track.set_gain",
      group: "reset",
      order: 0,
      label: { key: "contextMenu.item.resetLevel" },
      visibleIf: (ctx) => !isMaster(ctx),
      args: (ctx) => ({ track: ctx.ids[0], db: 0 }),
    },
    {
      id: "reset-master",
      command: "audio.set_master",
      group: "reset",
      order: 1,
      label: { key: "contextMenu.item.resetLevel" },
      visibleIf: isMaster,
      args: (ctx) => ({ sequence: ctx.ids[0], gain: 0 }),
    },
    flagRow(
      "muted",
      { key: "contextMenu.item.muteTrack" },
      { key: "contextMenu.item.unmuteTrack" },
      0,
    ),
    flagRow(
      "solo",
      { key: "contextMenu.item.soloTrack" },
      { key: "contextMenu.item.unsoloTrack" },
      1,
    ),
  ],
};
