// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor's Storybook stories share (the `*.stories.tsx` beside the components, picked up
// by the packages/ui Storybook): the editor's catalog and stylesheet, a frame drawn with tokens,
// the stores put in the state a story shows (and back when it goes), a project built from a few
// lines, and a still level on the meter bus. Stories render the real components; nothing here
// changes what a component does. Importing the catalog (`../i18n/index.ts`) initialises
// react-i18next; the stylesheet is the editor's own (`app.css`).
import "../app.css";
import type { Project, SequenceId } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { TooltipProvider } from "@cutweave/ui";
import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useState } from "react";
import { I18nextProvider } from "react-i18next";
import { engineStore, initialEngineState } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { menuDialogStore } from "../menus/dialogs.ts";
import { closeContextMenu } from "../menus/host.tsx";
import { meterBus, SILENT_FRAME } from "../mixer/meters.ts";
import { normalizeLedger } from "../mixer/normalizeLedger.ts";
import { initialSessionState, sessionStore } from "../session/sessionStore.ts";
import { settingsStore } from "../settings/settingsStore.ts";
import { docStore } from "../state/docStore.ts";
import { recordingStore } from "../state/recordingStore.ts";
import { setChosenSequence } from "../state/selectors.ts";
import { toastStore } from "../state/toastStore.ts";
import { initialViewState, viewStore } from "../state/viewStore.ts";
import { voiceEffectStore } from "../state/voiceEffectStore.ts";
import { createFakeEngine } from "../testing/fakeEngine.ts";

// ---- the stores --------------------------------------------------------------------------------

/** The recorder's state before any story wrote it (no take, nothing in flight, nothing armed). */
const RECORDING_AT_LAUNCH = recordingStore.getState();

/** Every store a story writes, back to what a launch without an engine starts with. */
export function resetEditorStores(): void {
  closeContextMenu();
  menuDialogStore.getState().close();
  settingsStore.getState().setOpen(false);
  toastStore.getState().clear();
  recordingStore.setState(RECORDING_AT_LAUNCH, true);
  normalizeLedger.setState({ notes: new Map() });
  voiceEffectStore.getState().clear();
  meterBus.reset();
  setChosenSequence(null);
  engineStore.setState({ ...initialEngineState });
  sessionStore.setState({ ...initialSessionState });
  viewStore.setState({ ...initialViewState, layouts: {} });
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
}

/** Shows `project` as the engine's document; `sequence` is the one on screen (else the first). */
export function showProject(project: Project, sequence?: string): void {
  if (sequence !== undefined) {
    setChosenSequence(sequence as SequenceId);
    viewStore.setState({ activeSequence: sequence as SequenceId });
  }
  docStore.getState().resync({ rev: 1, committed_rev: 1, project });
}

/** A stand-in engine connection: the controls act, their calls are answered, nothing is sent. */
export function connectEngine(): void {
  createFakeEngine().install();
}

// ---- the frame ---------------------------------------------------------------------------------

/** A panel's ground: the surface, border and corners a docked panel has. */
const FRAME: CSSProperties = {
  position: "relative",
  boxSizing: "border-box",
  overflow: "hidden",
  color: "var(--text-primary)",
  background: "var(--surface-1)",
  border: "var(--border-thin) solid var(--border-subtle)",
  borderRadius: "var(--radius-md)",
};

export interface FrameSize {
  /** A token expression: `var(--layer-width-md)`. */
  readonly width: string;
  /** A token expression; the content's own height when left out. */
  readonly height?: string | undefined;
}

function frameStyle(size: FrameSize): CSSProperties {
  return size.height === undefined
    ? { ...FRAME, width: size.width }
    : { ...FRAME, width: size.width, height: size.height };
}

export interface EditorStoryProps {
  /** Puts the stores in the state the story shows; runs once, before anything renders. */
  readonly seed?: (() => void) | undefined;
  /** The panel frame around the content; none for a dialog or a menu, which float. */
  readonly size?: FrameSize | undefined;
  readonly children: ReactNode;
}

/** The newest story's mark: an older story going away must not undo a newer one's seed. */
let newest = 0;

/** The providers the editor's shell gives every panel, the stores seeded, and the frame. */
export function EditorStory({ seed, size, children }: EditorStoryProps) {
  const [mark] = useState(() => {
    newest += 1;
    resetEditorStores();
    seed?.();
    return newest;
  });
  useEffect(() => {
    return () => {
      if (newest === mark) resetEditorStores();
    };
  }, [mark]);
  return (
    <I18nextProvider i18n={i18n}>
      <TooltipProvider>
        {size === undefined ? children : <div style={frameStyle(size)}>{children}</div>}
      </TooltipProvider>
    </I18nextProvider>
  );
}

// ---- the meters --------------------------------------------------------------------------------

export interface FixedMetersProps {
  /** A `playback.meters` payload, as the engine sends it. */
  readonly frame: object;
  readonly children: ReactNode;
}

/**
 * Holds `frame` on the meter bus while the story shows, so the meters and the readouts draw one
 * still level. The bus falls silent a moment after its last frame, as it does when playback
 * stops (`STALE_MS`); a still picture puts the frame back at once. Subscribed before the meters
 * are, so they never see the silence in between.
 */
export function FixedMeters({ frame, children }: FixedMetersProps) {
  useLayoutEffect(() => {
    const off = meterBus.subscribe(() => {
      if (meterBus.frame === SILENT_FRAME) meterBus.publish(frame);
    });
    meterBus.publish(frame);
    return () => {
      off();
      meterBus.reset();
    };
  }, [frame]);
  return children;
}

// ---- a project ---------------------------------------------------------------------------------

/** Seconds as flicks, the engine's time. */
export const sec = (seconds: number): number => Math.round(seconds * FLICKS_PER_SECOND);

/** A media file of the project, or a sequence played by compound clips. */
export type MediaSpec =
  | {
      readonly id: string;
      readonly kind: "video" | "audio";
      /** The file's name: what the timeline and the bin call it. */
      readonly file: string;
      readonly seconds: number;
    }
  | { readonly id: string; readonly kind: "sequence_ref"; readonly sequence: string };

export interface ClipSpec {
  readonly id: string;
  readonly media: string;
  /** Where it starts on the timeline and how long it is, in seconds. */
  readonly start: number;
  readonly duration: number;
  /** Fields of the clip itself: `name`, `audio`, `linked_group`... */
  readonly with?: object | undefined;
}

export interface TrackSpec {
  readonly id: string;
  readonly kind: "video" | "audio";
  readonly name: string;
  readonly clips?: readonly ClipSpec[] | undefined;
  /** Fields of the track itself: `muted`, `solo`, `role`, `ducking`, `height`... */
  readonly with?: object | undefined;
}

export interface SequenceSpec {
  readonly id: string;
  readonly name: string;
  /** Top to bottom, as the timeline lists them. */
  readonly tracks: readonly TrackSpec[];
  /** Fields of the sequence itself: `mix`, `markers`... */
  readonly with?: object | undefined;
}

function mediaAsset(spec: MediaSpec): object {
  if (spec.kind === "sequence_ref") {
    return {
      id: spec.id,
      kind: "sequence_ref",
      path_abs: null,
      path_rel: null,
      content_hash: null,
      sequence: spec.sequence,
      probe: { streams: [], duration: null, fps: null },
      custom: {},
    };
  }
  const video = spec.kind === "video";
  return {
    id: spec.id,
    kind: spec.kind,
    path_abs: `/footage/${spec.file}`,
    path_rel: null,
    content_hash: null,
    sequence: null,
    probe: {
      streams: video
        ? [{ index: 0, kind: "video", codec: "stub", width: 1920, height: 1080 }]
        : [{ index: 0, kind: "audio", codec: "stub" }],
      duration: sec(spec.seconds),
      fps: video ? { num: 30, den: 1 } : null,
      vfr: false,
      rotation: 0,
      color: {},
      audio: { rate: 48000, channels: 2 },
      stub: true,
    },
    custom: {},
  };
}

const clipOf = (spec: ClipSpec): object => ({
  kind: "clip",
  id: spec.id,
  name: null,
  start: sec(spec.start),
  duration: sec(spec.duration),
  enabled: true,
  linked_group: null,
  attached_to: null,
  markers: {},
  media: spec.media,
  source_in: 0,
  audio: { gain: 0, pan: 0 },
  visual: {
    transform: {
      position: { x: 0, y: 0 },
      scale: { x: 1, y: 1 },
      rotation: 0,
      anchor: { x: 0, y: 0 },
    },
    opacity: 1,
  },
  custom: {},
  ...spec.with,
});

const trackOf = (spec: TrackSpec): object => ({
  id: spec.id,
  kind: spec.kind,
  name: spec.name,
  items: Object.fromEntries((spec.clips ?? []).map((clip) => [clip.id, clipOf(clip)])),
  muted: false,
  hidden: false,
  locked: false,
  solo: false,
  magnetic: false,
  height: null,
  gain: 0,
  custom: {},
  ...spec.with,
});

const sequenceOf = (spec: SequenceSpec): object => ({
  id: spec.id,
  name: spec.name,
  format: {
    width: 1920,
    height: 1080,
    frame_rate: { num: 30, den: 1 },
    sample_rate: 48000,
    color_space: "rec709",
    background: { r: 0, g: 0, b: 0, a: 1 },
  },
  track_order: spec.tracks.map((track) => track.id),
  markers: {},
  in_out: null,
  tracks: Object.fromEntries(spec.tracks.map((track) => [track.id, trackOf(track)])),
  custom: {},
  ...spec.with,
});

/**
 * An engine document with the fields the editor reads, like the component tests' fixtures
 * (`testing/fixtures.ts`), but with the names a person would give things.
 */
export function storyProject(
  media: readonly MediaSpec[],
  sequences: readonly SequenceSpec[],
): Project {
  return {
    meta: { name: "Launch teaser", schema_version: 3, created: null, app_version: null },
    settings: { default_format: {} },
    media: Object.fromEntries(media.map((spec) => [spec.id, mediaAsset(spec)])),
    sequences: Object.fromEntries(sequences.map((spec) => [spec.id, sequenceOf(spec)])),
    transcripts: {},
    compositions: {},
    custom: {},
  } as unknown as Project;
}
