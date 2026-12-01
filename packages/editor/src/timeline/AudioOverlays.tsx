// SPDX-License-Identifier: GPL-3.0-or-later
// The audio controls laid over the timeline canvas (WP-2E.05): the volume line of a selected audio
// clip with its keys (the "rubber band"), a fade handle at each top corner, and a badge on a clip
// that was normalized. They are drawn here, not on the canvas, so each one is a real element a
// person can point at and a screen reader can name, as "In use by" and the compound clip's length
// mark do (`InUseMarks.tsx`, `LengthMarks.tsx`); the canvas draws the waveform under them and is
// not asked to draw again for a handle. The layer lets the pointer through everywhere but the
// line and the handles.
//
//   drag a key          moves it in time and level      drag the line   both ends of that stretch
//   drag a fade handle  the length of the fade          double-click the line   adds a key there
//   Delete on a key     removes it                      double-click a fade handle   removes it
//
// A flat line dragged grows two keys (its two ends), which is how a clip first gets a rubber band.
// Every drag is one undo step, and one that ends where it began commits nothing (`audioEdits.ts`).
import type { Clip, FadeCurve, ItemId, Project } from "@cutweave/protocol";
import { FLICKS_PER_SECOND, frameDurationFlicks } from "@cutweave/timeline";
import { StatusChip } from "@cutweave/ui";
import { type KeyboardEvent, memo, type ReactElement, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { tokenPx } from "../dock/theme.ts";
import { registerContextSurface, type SurfaceQuery } from "../menus/host.tsx";
import type { FadeData, VolumeData } from "../menus/surfaces/audio.ts";
import { normalizeLedger, noteFor } from "../mixer/normalizeLedger.ts";
import { faderPosition, formatDb } from "../mixer/taper.ts";
import { type DragHandlers, usePointerDrag } from "../mixer/usePointerDrag.ts";
import { useDocStore } from "../state/docStore.ts";
import { selectActiveSequenceId } from "../state/selectors.ts";
import { useViewStore } from "../state/viewStore.ts";
import { voiceEffectStore } from "../state/voiceEffectStore.ts";
import { audioEditor } from "./audioEdits.ts";
import {
  addedKey,
  dragged,
  fadeGain,
  fadeLength,
  type Grab,
  keyInputs,
  keysSignature,
  linePoints,
  nudgedFlat,
  VOLUME_PROP,
  type VolumeKey,
  type VolumeLine,
  volumeLine,
} from "./audioLine.ts";
import type { TimelineHost } from "./host.ts";
import { lanesLaidStore } from "./keyframes.ts";

/** An audio clip the overlays work on: the clip with what the geometry needs. */
interface AudioClip {
  readonly clip: Clip;
  readonly locked: boolean;
  /** One frame of its sequence, flicks. */
  readonly frame: number;
}

/** The audio clips of the shown sequence that `keep` takes. */
export function audioClipsOf(
  project: Project | null,
  keep: (clip: Clip) => boolean,
): readonly AudioClip[] {
  const id = selectActiveSequenceId(project);
  const sequence = id === null ? undefined : project?.sequences[id];
  if (sequence === undefined) return [];
  const frame = frameDurationFlicks(sequence.format.frame_rate);
  const out: AudioClip[] = [];
  for (const track of Object.values(sequence.tracks)) {
    if (track.kind !== "audio") continue;
    for (const item of Object.values(track.items)) {
      if (item.kind === "clip" && keep(item)) out.push({ clip: item, locked: track.locked, frame });
    }
  }
  return out;
}

/** The ids of the selected items, as a stable string (the selection array changes identity). */
const selectedKey = (selection: readonly { kind: string; id: string }[]): string =>
  selection
    .filter((s) => s.kind === "item")
    .map((s) => s.id)
    .join(",");

export const AudioOverlays = memo(function AudioOverlays({
  controller,
}: {
  readonly controller: TimelineHost;
}) {
  const selected = useViewStore((s) => selectedKey(s.selection));
  const notes = useStore(normalizeLedger, (s) => s.notes);
  const preparing = useStore(voiceEffectStore, (s) => s.pending);
  const project = useDocStore((s) => s.project);
  const ids = useMemo(() => new Set(selected.split(",")), [selected]);
  // With nothing selected and nothing normalized there is nothing to lay out, and a drag of a
  // clip changes the document every frame: do not walk its items for that.
  const clips = useMemo(
    () =>
      selected === "" && notes.size === 0 && preparing.size === 0
        ? []
        : audioClipsOf(
            project,
            (c) => ids.has(c.id) || noteFor(notes, c) !== null || preparing.has(c.id),
          ),
    [project, ids, notes, selected, preparing],
  );
  if (clips.length === 0) return null;
  return <Overlays controller={controller} clips={clips} ids={ids} />;
});

function Overlays({
  controller,
  clips,
  ids,
}: {
  readonly controller: TimelineHost;
  readonly clips: readonly AudioClip[];
  readonly ids: ReadonlySet<string>;
}) {
  // Follow the clips when the timeline scrolls or zooms, or its tracks move.
  useViewStore((s) => s.scroll);
  useViewStore((s) => s.zoom);
  useStore(lanesLaidStore);
  // The canvas lays its clips out in an effect of its own that runs before this one, so the first
  // render has no box for a new clip: render again once the effects have run.
  const [, again] = useState(0);
  const sig = clips.map((c) => c.clip.id).join();
  useEffect(() => again((n) => n + 1), [sig]);
  const notes = useStore(normalizeLedger, (s) => s.notes);
  const preparing = useStore(voiceEffectStore, (s) => s.pending);
  const out: ReactElement[] = [];
  for (const audio of clips) {
    const rect = controller.itemRect(audio.clip.id);
    if (rect === null) continue;
    out.push(
      <ClipControls
        key={audio.clip.id}
        audio={audio}
        rect={rect}
        selected={ids.has(audio.clip.id)}
        note={noteFor(notes, audio.clip)}
        preparing={preparing.has(audio.clip.id)}
      />,
    );
  }
  return <div className="cw-audio">{out}</div>;
}

interface Box {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

const FADE_STEPS = 12;
/** Past this a browser stops placing boxes: a handle far off the screen is kept within reach. */
const FAR = 1_000_000;
const near = (x: number): number => Math.max(-FAR, Math.min(FAR, x));
/** A keyboard nudge of the volume, in fader positions (a fiftieth of the line's height). */
const STEP_FINE = 0.02;

/**
 * Makes the element a context-menu surface (`menus/surfaces/audio.ts`). A ref callback that gives
 * its undo back, as React 19 allows, so the element is unregistered when it goes or is replaced.
 */
function menuRef(surface: string, ids: string[], data: (query: SurfaceQuery) => unknown) {
  return (element: Element | null) => {
    if (element === null) return undefined;
    return registerContextSurface(
      element as HTMLElement,
      (query) => ({ surface, target: { ids, data: data(query) } }),
      { name: surface },
    );
  };
}

/** The item time under a pointer over the volume line, flicks; null for a key's menu. */
function timeUnder(query: SurfaceQuery, k: number): number {
  const svg = (query.source as SVGElement).ownerSVGElement ?? (query.source as SVGElement);
  return (query.point.x - svg.getBoundingClientRect().left) / (k || 1);
}

function ClipControls({
  audio,
  rect,
  selected,
  note,
  preparing,
}: {
  readonly audio: AudioClip;
  readonly rect: Box;
  readonly selected: boolean;
  readonly note: ReturnType<typeof noteFor>;
  /** Its voice effect is being made: the original plays until it is (WP-2E.07). */
  readonly preparing: boolean;
}) {
  const { t } = useTranslation();
  const { clip, frame } = audio;
  const name = clip.name ?? clip.id;
  const strip = tokenPx("--clip-strip");
  const bandH = Math.max(1, rect.h - strip);
  const k = clip.duration > 0 ? rect.w / clip.duration : 0;
  const line = volumeLine(clip, frame);
  const yOf = (db: number): number => strip + (1 - faderPosition(db)) * bandH;
  const wide = rect.w > tokenPx("--space-12") * 4;
  return (
    <div
      className="cw-audio__clip"
      data-item={clip.id}
      style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h }}
    >
      {selected ? (
        <>
          {/* biome-ignore lint/a11y/noSvgWithoutTitle: the stretches of the line in it carry the names */}
          <svg className="cw-audio__svg" width="1" height={rect.h}>
            <FadeShape clip={clip} k={k} top={strip} bottom={rect.h} width={rect.w} />
            <VolumeLineView audio={audio} line={line} k={k} yOf={yOf} bandH={bandH} name={name} />
          </svg>
          <FadeHandle audio={audio} side="in" k={k} top={strip} name={name} width={rect.w} />
          <FadeHandle audio={audio} side="out" k={k} top={strip} name={name} width={rect.w} />
          {line.keys?.map((key, index) => (
            <KeyHandle
              key={index}
              audio={audio}
              line={line}
              index={index}
              k={k}
              bandH={bandH}
              left={near(key.t * k)}
              top={yOf(key.db)}
              name={name}
            />
          ))}
        </>
      ) : null}
      {preparing && wide ? (
        <span className="cw-audio__badge cw-audio__badge--preparing">
          <StatusChip tone="neutral">{t("audioLine.preparingEffect")}</StatusChip>
        </span>
      ) : null}
      {note !== null && wide && !preparing ? (
        <span className="cw-audio__badge" title={t("audioLine.sessionOnly")}>
          <StatusChip tone={note.limited ? "warning" : "neutral"}>
            {t(note.limited ? "audioLine.limited" : "audioLine.normalized")}
          </StatusChip>
        </span>
      ) : null}
    </div>
  );
}

// ---- the fades ---------------------------------------------------------------------------------

/** The two fades drawn as the curve of their gain, over the waveform. */
function FadeShape({
  clip,
  k,
  top,
  bottom,
  width,
}: {
  readonly clip: Clip;
  readonly k: number;
  readonly top: number;
  readonly bottom: number;
  readonly width: number;
}) {
  const path = (length: number, curve: FadeCurve, out: boolean): string | null => {
    if (length <= 0) return null;
    const w = length * k;
    const points: string[] = [];
    for (let i = 0; i <= FADE_STEPS; i++) {
      const u = i / FADE_STEPS;
      const x = out ? width - w + u * w : u * w;
      const g = fadeGain(curve, out ? 1 - u : u);
      points.push(`${near(x)},${bottom - g * (bottom - top)}`);
    }
    return points.join(" ");
  };
  const fin = clip.audio.fade_in;
  const fout = clip.audio.fade_out;
  const a = fin === undefined ? null : path(fin.duration, fin.curve, false);
  const b = fout === undefined ? null : path(fout.duration, fout.curve, true);
  return (
    <>
      {a === null ? null : <polyline className="cw-audio__fade" points={a} />}
      {b === null ? null : <polyline className="cw-audio__fade" points={b} />}
    </>
  );
}

function FadeHandle({
  audio,
  side,
  k,
  top,
  name,
  width,
}: {
  readonly audio: AudioClip;
  readonly side: "in" | "out";
  readonly k: number;
  readonly top: number;
  readonly name: string;
  readonly width: number;
}) {
  const { t } = useTranslation();
  const { clip, frame, locked } = audio;
  const fade = side === "in" ? clip.audio.fade_in : clip.audio.fade_out;
  const length = fade?.duration ?? 0;
  const other = (side === "in" ? clip.audio.fade_out : clip.audio.fade_in)?.duration ?? 0;
  const room = Math.max(0, clip.duration - other);
  const label = t(side === "in" ? "audioLine.fadeIn" : "audioLine.fadeOut", { clip: name });
  const history = t(side === "in" ? "audioLine.history.fadeIn" : "audioLine.history.fadeOut");
  const x = side === "in" ? length * k : width - length * k;
  const drag = usePointerDrag();
  const send = (flicks: number) => ({
    name: "audio.set_fade" as const,
    input: { item: clip.id as ItemId, [side]: flicks },
  });
  const props = drag(() => {
    if (locked) return null;
    const d = audioEditor().drag({ label: history, subject: history, start: length });
    const handlers: DragHandlers = {
      move: (dx) => {
        const to = fadeLength(length + (side === "in" ? dx : -dx) / (k || 1), frame, room);
        d.move(to, send(to));
      },
      end: (commit) => void d.end(commit),
    };
    return handlers;
  });
  const change = (to: number): void => {
    void audioEditor().run(history, history, (rpc, tx) =>
      rpc.call("audio.set_fade", send(fadeLength(to, frame, room)).input, { tx }),
    );
  };
  const onKeyDown = (e: KeyboardEvent<Element>): void => {
    if (props.onKeyDown(e) || locked) return;
    const step = (e.shiftKey ? 10 : 1) * frame;
    // Right lengthens a fade in and shortens a fade out: the handle goes where the key points.
    const sign = side === "in" ? 1 : -1;
    if (e.key === "ArrowRight") change(length + sign * step);
    else if (e.key === "ArrowLeft") change(length - sign * step);
    else if (e.key === "Home" || e.key === "Delete" || e.key === "Backspace") change(0);
    else return;
    e.preventDefault();
  };
  return (
    <div
      className="cw-audio__handle cw-audio__fade-handle"
      data-side={side}
      ref={menuRef("audio.fade", [clip.id], (): FadeData => ({ side }))}
      role="slider"
      tabIndex={0}
      aria-label={label}
      aria-disabled={locked || undefined}
      aria-valuemin={0}
      aria-valuemax={Math.round(room / frame)}
      aria-valuenow={Math.round(length / frame)}
      aria-valuetext={t("audioLine.fadeLength", {
        seconds: (length / FLICKS_PER_SECOND).toFixed(2),
      })}
      style={{ left: near(x), top }}
      {...props}
      onKeyDown={onKeyDown}
      onDoubleClick={() => (locked ? undefined : change(0))}
    />
  );
}

// ---- the volume line ---------------------------------------------------------------------------

/** What a drag of the volume starts from and sends. */
function volumeDrag(
  audio: AudioClip,
  line: VolumeLine,
  grab: Grab,
  k: number,
  bandH: number,
  label: string,
): DragHandlers | null {
  if (audio.locked) return null;
  // Compared with where the line is now, in keys: a flat line dragged back is flat again.
  const start = keysSignature(dragged(line, grab, 0, 0));
  const d = audioEditor().drag({ label, subject: label, start });
  return {
    move: (dx, dy) => {
      const keys = dragged(line, grab, dx / (k || 1), -dy / bandH);
      d.move(keysSignature(keys), {
        name: "keyframe.set",
        input: {
          item: audio.clip.id as ItemId,
          prop: VOLUME_PROP,
          keys: keyInputs(keys),
          replace: true,
        },
      });
    },
    end: (commit) => void d.end(commit),
  };
}

function VolumeLineView({
  audio,
  line,
  k,
  yOf,
  bandH,
  name,
}: {
  readonly audio: AudioClip;
  readonly line: VolumeLine;
  readonly k: number;
  readonly yOf: (db: number) => number;
  readonly bandH: number;
  readonly name: string;
}) {
  const { t } = useTranslation();
  const label = t("audioLine.history.volume");
  const drag = usePointerDrag();
  const points = linePoints(line);
  const segments: ReactElement[] = [];
  for (let i = 0; i + 1 < points.length; i++) {
    const a = points[i] as { t: number; db: number };
    const b = points[i + 1] as { t: number; db: number };
    const grab: Grab = { kind: "segment", index: line.keys === null ? -1 : i };
    const props = drag(() => volumeDrag(audio, line, grab, k, bandH, label));
    const nudge = (by: number): void => {
      if (audio.locked) return;
      void audioEditor().run(label, label, (rpc, tx) =>
        // A flat volume stays flat when nudged from the keyboard; a keyed one moves its stretch.
        line.keys === null
          ? rpc.call(
              "audio.set_volume",
              { item: audio.clip.id as ItemId, db: nudgedFlat(line.flat, by) },
              { tx },
            )
          : rpc.call(
              "keyframe.set",
              {
                item: audio.clip.id as ItemId,
                prop: VOLUME_PROP,
                keys: keyInputs(dragged(line, grab, 0, by)),
                replace: true,
              },
              { tx },
            ),
      );
    };
    segments.push(
      <line
        key={i}
        className="cw-audio__hit"
        ref={menuRef(
          "audio.volume",
          [audio.clip.id],
          (q): VolumeData => ({ t: timeUnder(q, k), key: null }),
        )}
        x1={near(a.t * k)}
        x2={near(b.t * k)}
        y1={yOf(a.db)}
        y2={yOf(b.db)}
        role="slider"
        tabIndex={0}
        aria-label={t("audioLine.volume", { clip: name })}
        aria-disabled={audio.locked || undefined}
        aria-valuemin={-60}
        aria-valuemax={12}
        aria-valuenow={Math.round(a.db * 10) / 10}
        aria-valuetext={t("audioLine.db", { db: formatDb(a.db) })}
        {...props}
        onKeyDown={(e) => {
          if (props.onKeyDown(e)) return;
          const step = e.shiftKey ? STEP_FINE * 5 : STEP_FINE;
          if (e.key === "ArrowUp") nudge(step);
          else if (e.key === "ArrowDown") nudge(-step);
          else return;
          e.preventDefault();
        }}
        onDoubleClick={(e) => {
          if (audio.locked) return;
          const box = (e.currentTarget as SVGLineElement).ownerSVGElement?.getBoundingClientRect();
          const key = addedKey(line, (e.clientX - (box?.left ?? 0)) / (k || 1));
          void audioEditor().run(t("audioLine.history.addPoint"), label, (rpc, tx) =>
            rpc.call(
              "keyframe.set",
              { item: audio.clip.id as ItemId, prop: VOLUME_PROP, keys: keyInputs([key]) },
              { tx },
            ),
          );
        }}
      />,
    );
  }
  return (
    <>
      <line
        className="cw-audio__zero"
        x1={0}
        x2={near(line.duration * k)}
        y1={yOf(0)}
        y2={yOf(0)}
      />
      <polyline
        className="cw-audio__line"
        points={points.map((p) => `${near(p.t * k)},${yOf(p.db)}`).join(" ")}
      />
      {segments}
    </>
  );
}

function KeyHandle({
  audio,
  line,
  index,
  k,
  bandH,
  left,
  top,
  name,
}: {
  readonly audio: AudioClip;
  readonly line: VolumeLine;
  readonly index: number;
  readonly k: number;
  readonly bandH: number;
  readonly left: number;
  readonly top: number;
  readonly name: string;
}) {
  const { t } = useTranslation();
  const keys = line.keys as readonly VolumeKey[];
  const key = keys[index] as VolumeKey;
  const label = t("audioLine.history.volume");
  const grab: Grab = { kind: "point", index };
  const drag = usePointerDrag();
  const props = drag(() => volumeDrag(audio, line, grab, k, bandH, label));
  const set = (next: readonly VolumeKey[]): void => {
    if (audio.locked) return;
    void audioEditor().run(label, label, (rpc, tx) =>
      rpc.call(
        "keyframe.set",
        { item: audio.clip.id as ItemId, prop: VOLUME_PROP, keys: keyInputs(next), replace: true },
        { tx },
      ),
    );
  };
  const onKeyDown = (e: KeyboardEvent<Element>): void => {
    if (props.onKeyDown(e) || audio.locked) return;
    const level = e.shiftKey ? STEP_FINE * 5 : STEP_FINE;
    const time = (e.shiftKey ? 10 : 1) * line.frame;
    if (e.key === "ArrowUp") set(dragged(line, grab, 0, level));
    else if (e.key === "ArrowDown") set(dragged(line, grab, 0, -level));
    else if (e.key === "ArrowRight") set(dragged(line, grab, time, 0));
    else if (e.key === "ArrowLeft") set(dragged(line, grab, -time, 0));
    else if (e.key === "Delete" || e.key === "Backspace") {
      void audioEditor().run(t("audioLine.history.deletePoint"), label, (rpc, tx) =>
        rpc.call(
          "keyframe.delete",
          { item: audio.clip.id as ItemId, keys: [{ prop: VOLUME_PROP, t: key.t }] },
          { tx },
        ),
      );
    } else return;
    e.preventDefault();
  };
  return (
    <div
      className="cw-audio__handle cw-audio__key"
      ref={menuRef("audio.volume", [audio.clip.id], (): VolumeData => ({ t: null, key: key.t }))}
      role="slider"
      tabIndex={0}
      aria-label={t("audioLine.point", { n: index + 1, count: keys.length, clip: name })}
      aria-disabled={audio.locked || undefined}
      aria-valuemin={-60}
      aria-valuemax={12}
      aria-valuenow={Math.round(key.db * 10) / 10}
      aria-valuetext={t("audioLine.db", { db: formatDb(key.db) })}
      style={{ left, top }}
      {...props}
      onKeyDown={onKeyDown}
    />
  );
}
