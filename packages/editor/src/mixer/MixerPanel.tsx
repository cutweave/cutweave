// SPDX-License-Identifier: GPL-3.0-or-later
// The Mixer panel (WP-2E.05): one strip for each audio track of the shown sequence, in the order
// of the timeline, and the master. A strip has a fader (the track's gain, `track.set_gain`), a pan
// knob (`track.set`), mute and solo, an arm for the next voiceover take, the track's role and
// ducking, and a meter that follows `playback.meters`; the master has its fader and limiter
// (`audio.set_master`) and the loudness readout. Double-click a fader or the knob to put it back.
//
// Every strip has the same anatomy, top to bottom (design/components/ChannelStrip): its slot and
// role, Duck, the pan knob, M / S / R, then the fader with its dB scale beside the meter with its
// own, the level and peak readouts, and the name plate. The strips are one compact width side by
// side with the master right after them; the panel's grid lines their rows up (subgrid), so every
// fader starts at the same height whatever sits above it.
//
// It is an ordinary registered panel, so it docks, tabs and detaches like the others: nothing in
// it reaches for `window` or `document`, the meters draw on the animation frames of whichever
// window they are in, and the pointer drags capture the pointer on their own element. The meters
// are the only thing that changes 30 times a second, and they do it without a render (`Meter.tsx`).
// A strip renders again only when its own track (or whether it is silenced or armed) changes.
import type { Sequence, Track, TrackId } from "@cutweave/protocol";
import { Icon, Switch, Tooltip } from "@cutweave/ui";
import type { TFunction } from "i18next";
import { memo, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useContextMenu } from "../menus/host.tsx";
import type { FaderData } from "../menus/surfaces/audio.ts";
import { EmptyState } from "../panels/EmptyState.tsx";
import { framesOf } from "../shell/windows.ts";
import { useDocStore } from "../state/docStore.ts";
import { recordingStore, useRecordingStore } from "../state/recordingStore.ts";
import { selectActiveSequenceId } from "../state/selectors.ts";
import { useViewStore } from "../state/viewStore.ts";
import { audioEditor } from "../timeline/audioEdits.ts";
import { DuckingSection } from "./DuckingSection.tsx";
import { Fader, type FaderDrag } from "./Fader.tsx";
import { busPeaks, Meter, masterPeaks } from "./Meter.tsx";
import { type MeterFrame, meterBus } from "./meters.ts";
import { FaderScale, MeterScale } from "./Scales.tsx";
import {
  faderDb,
  faderPosition,
  formatDb,
  formatLufs,
  panAt,
  panPosition,
  SILENT_DB,
} from "./taper.ts";

/** A track's gain at sequence time `at`: a number, or linear between its keys. */
export function trackGainDb(gain: Track["gain"], at: number): number {
  if (typeof gain === "number") return gain;
  const keys = (gain as { keyframes?: readonly { t: number; value: number }[] }).keyframes ?? [];
  const first = keys[0];
  if (first === undefined) return 0;
  if (at <= first.t) return first.value;
  for (let i = 1; i < keys.length; i++) {
    const a = keys[i - 1] as { t: number; value: number };
    const b = keys[i] as { t: number; value: number };
    if (at <= b.t) return a.value + ((at - a.t) / (b.t - a.t)) * (b.value - a.value);
  }
  return (keys[keys.length - 1] as { value: number }).value;
}

export function MixerPanel() {
  const { t } = useTranslation();
  const project = useDocStore((s) => s.project);
  const id = selectActiveSequenceId(project);
  const sequence = id === null ? undefined : project?.sequences[id];
  const tracks = sequence?.track_order
    .map((trackId) => sequence.tracks[trackId])
    .filter((track): track is Track => track !== undefined && track.kind === "audio");
  if (sequence === undefined || tracks === undefined || tracks.length === 0) {
    return (
      <div className="cw-mixer cw-mixer--empty">
        <EmptyState
          icon="audio-waveform"
          title={t("mixer.empty.title")}
          body={t("mixer.empty.body")}
        />
      </div>
    );
  }
  const soloing = tracks.some((track) => track.solo);
  return (
    // biome-ignore lint/a11y/useSemanticElements: a labelled group of controls, not a form
    <div className="cw-mixer" role="group" aria-label={t("mixer.label")}>
      <div className="cw-mixer__strips">
        {tracks.map((track, index) => (
          <TrackStrip
            key={track.id}
            track={track}
            slot={t("mixer.slot", { n: index + 1 })}
            silenced={soloing && !track.solo}
          />
        ))}
      </div>
      <MasterStrip sequence={sequence} />
    </div>
  );
}

// ---- a track -----------------------------------------------------------------------------------

const TrackStrip = memo(function TrackStrip({
  track,
  slot,
  silenced,
}: {
  readonly track: Track;
  /** Where it sits among the audio tracks: `A1`, `A2`… */
  readonly slot: string;
  /** Another track is soloed and this one is not: it plays nothing. */
  readonly silenced: boolean;
}) {
  const { t } = useTranslation();
  const name = track.name;
  const pan = track.pan ?? 0;
  const armed = useRecordingStore((s) => s.armed === track.id);
  const recording = useRecordingStore((s) => s.live !== null);
  const toggle = (field: "muted" | "solo"): void => {
    const on = !track[field];
    const label = t(
      field === "muted"
        ? on
          ? "mixer.history.mute"
          : "mixer.history.unmute"
        : on
          ? "mixer.history.solo"
          : "mixer.history.unsolo",
    );
    void audioEditor().run(label, name, (rpc, tx) =>
      rpc.call("track.set", { track: track.id, [field]: on }, { tx }),
    );
  };
  const panDrag = (): FaderDrag => {
    const label = t("mixer.history.pan", { track: name });
    const d = audioEditor().drag({ label, subject: name, start: pan });
    return {
      set: (position) => {
        const to = panAt(position);
        d.move(to, { name: "track.set", input: { track: track.id, pan: to } });
      },
      end: (commit) => void d.end(commit),
    };
  };
  const setPan = (to: number): void =>
    void audioEditor().run(t("mixer.history.pan", { track: name }), name, (rpc, tx) =>
      rpc.call("track.set", { track: track.id, pan: to }, { tx }),
    );
  return (
    // biome-ignore lint/a11y/useSemanticElements: a labelled group of controls, not a form
    <div
      className="cw-strip"
      role="group"
      aria-label={name}
      data-muted={track.muted || undefined}
      data-silenced={silenced || undefined}
    >
      <div className="cw-strip__top">
        <div className="cw-strip__slot caption">
          <Icon name="volume-2" size="sm" />
          {slot === name ? null : <span>{slot}</span>}
        </div>
        <DuckingSection track={track} />
        <div className="cw-strip__pan">
          <Fader
            orientation="rotary"
            className="cw-strip__knob"
            label={t("mixer.pan", { track: name })}
            position={panPosition(pan)}
            valueText={panText(pan, t)}
            marks={[t("mixer.panMarkLeft"), t("mixer.panMarkRight")]}
            begin={panDrag}
            step={(position) => setPan(panAt(position))}
            reset={() => setPan(0)}
          />
          <span className="cw-strip__panvalue caption" aria-hidden="true">
            {panText(pan, t)}
          </span>
        </div>
        <div className="cw-strip__switches">
          <Tooltip label={t("mixer.muteTip")}>
            <button
              type="button"
              className="cw-mixer__toggle label"
              aria-pressed={track.muted}
              aria-label={t("mixer.mute", { track: name })}
              onClick={() => toggle("muted")}
            >
              {t("mixer.muteShort")}
            </button>
          </Tooltip>
          <Tooltip label={t("mixer.soloTip")}>
            <button
              type="button"
              className="cw-mixer__toggle label"
              aria-pressed={track.solo}
              aria-label={t("mixer.solo", { track: name })}
              onClick={() => toggle("solo")}
            >
              {t("mixer.soloShort")}
            </button>
          </Tooltip>
          <Tooltip label={t("mixer.armTip")}>
            <button
              type="button"
              className="cw-mixer__toggle cw-mixer__toggle--arm label"
              aria-pressed={armed}
              aria-label={t("mixer.arm", { track: name })}
              disabled={recording}
              onClick={() => recordingStore.getState().arm(armed ? null : track.id)}
            >
              {t("mixer.armShort")}
            </button>
          </Tooltip>
        </div>
      </div>
      <div className="cw-strip__body">
        <FaderScale />
        {typeof track.gain === "number" ? (
          <GainFader track={track} at={null} />
        ) : (
          <KeyedGainFader track={track} />
        )}
        <Meter pick={busPeaks(track.id)} label={t("mixer.meter", { name })} />
        <MeterScale />
      </div>
      <div className="cw-strip__plate label" title={name}>
        <span>{name}</span>
      </div>
    </div>
  );
});

function panText(pan: number, t: TFunction): string {
  const n = Math.round(Math.abs(pan) * 100);
  if (n === 0) return t("mixer.panCentre");
  return t(pan < 0 ? "mixer.panLeft" : "mixer.panRight", { n });
}

/** A track whose gain has keys: the fader shows the level at the playhead and keys there. */
function KeyedGainFader({ track }: { readonly track: Track }) {
  const at = useViewStore((s) => s.playhead);
  return <GainFader track={track} at={at} />;
}

function GainFader({ track, at }: { readonly track: Track; readonly at: number | null }) {
  const { t } = useTranslation();
  const name = track.name;
  const db = trackGainDb(track.gain, at ?? 0);
  const send = (to: number) => ({
    name: "track.set_gain" as const,
    input: { track: track.id as TrackId, db: to, ...(at !== null && { at }) },
  });
  const label = t("mixer.history.gain", { track: name });
  const menuRef = useContextMenu<HTMLDivElement>("mixer.fader", () => ({
    ids: [track.id],
    name,
    data: { master: false } satisfies FaderData,
  }));
  const run = (to: number, history: string): void =>
    void audioEditor().run(history, name, (rpc, tx) =>
      rpc.call("track.set_gain", send(to).input, { tx }),
    );
  return (
    <>
      <Fader
        orientation="vertical"
        className="cw-strip__fader"
        menuRef={menuRef}
        label={t("mixer.level", { track: name })}
        position={faderPosition(db)}
        valueText={t("mixer.db", { db: formatDb(db) })}
        begin={() => {
          const d = audioEditor().drag({ label, subject: name, start: db });
          return {
            set: (position) => {
              const to = faderDb(position);
              d.move(to, send(to));
            },
            end: (commit) => void d.end(commit),
          };
        }}
        step={(position) => run(faderDb(position), label)}
        reset={() => run(0, t("mixer.history.resetLevel", { track: name }))}
      />
      <span className="cw-strip__value numeric" aria-hidden="true">
        {formatDb(db)}
      </span>
    </>
  );
}

// ---- the master --------------------------------------------------------------------------------

function MasterStrip({ sequence }: { readonly sequence: Sequence }) {
  const { t } = useTranslation();
  const db = sequence.mix?.master_gain_db ?? 0;
  const limiterOn = sequence.mix?.limiter?.enabled ?? true;
  const label = t("mixer.history.masterLevel");
  const menuRef = useContextMenu<HTMLDivElement>("mixer.fader", () => ({
    ids: [sequence.id],
    name: t("mixer.master"),
    data: { master: true } satisfies FaderData,
  }));
  const send = (to: number) => ({
    name: "audio.set_master" as const,
    input: { sequence: sequence.id, gain: to },
  });
  const run = (to: number, history: string): void =>
    void audioEditor().run(history, t("mixer.master"), (rpc, tx) =>
      rpc.call("audio.set_master", send(to).input, { tx }),
    );
  return (
    // biome-ignore lint/a11y/useSemanticElements: a labelled group of controls, not a form
    <div className="cw-strip cw-strip--master" role="group" aria-label={t("mixer.master")}>
      <div className="cw-strip__top">
        <div className="cw-strip__limiter">
          <span className="label" aria-hidden="true">
            {t("mixer.limiter")}
          </span>
          <Switch
            checked={limiterOn}
            aria-label={t("mixer.limiterLabel")}
            onCheckedChange={(on) =>
              void audioEditor().run(
                t(on ? "mixer.history.limiterOn" : "mixer.history.limiterOff"),
                t("mixer.master"),
                (rpc, tx) =>
                  rpc.call(
                    "audio.set_master",
                    { sequence: sequence.id, limiter: { enabled: on, ceiling: null } },
                    { tx },
                  ),
              )
            }
          />
        </div>
        <MasterReadout />
      </div>
      <div className="cw-strip__body">
        <FaderScale />
        <Fader
          orientation="vertical"
          className="cw-strip__fader"
          menuRef={menuRef}
          label={t("mixer.masterLevel")}
          position={faderPosition(db)}
          valueText={t("mixer.db", { db: formatDb(db) })}
          begin={() => {
            const d = audioEditor().drag({ label, subject: t("mixer.master"), start: db });
            return {
              set: (position) => {
                const to = Math.max(SILENT_DB, faderDb(position));
                d.move(to, send(to));
              },
              end: (commit) => void d.end(commit),
            };
          }}
          step={(position) => run(faderDb(position), label)}
          reset={() => run(0, t("mixer.history.resetMaster"))}
        />
        <span className="cw-strip__value numeric" aria-hidden="true">
          {formatDb(db)}
        </span>
        <Meter pick={masterPeaks} label={t("mixer.meter", { name: t("mixer.master") })} />
        <MeterScale />
      </div>
      <div className="cw-strip__plate label">
        <span>{t("mixer.master")}</span>
      </div>
    </div>
  );
}

/**
 * The master's loudness: momentary, short-term and integrated LUFS, and how far the limiter is
 * pulling the signal down. Written as text on the animation frame after a meter frame, with no
 * render, like the bars.
 */
function MasterReadout() {
  const { t } = useTranslation();
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = root.current;
    if (el === null) return undefined;
    const frames = framesOf(() => el);
    const cells = new Map(
      [...el.querySelectorAll<HTMLElement>("[data-cell]")].map((c) => [c.dataset.cell, c]),
    );
    let handle: unknown = null;
    const write = (): void => {
      handle = null;
      const m: MeterFrame["master"] = meterBus.frame.master;
      const set = (key: string, text: string): void => {
        const cell = cells.get(key);
        if (cell !== undefined && cell.textContent !== text) cell.textContent = text;
      };
      set("momentary", formatLufs(m.lufsMomentary));
      set("shortTerm", formatLufs(m.lufsShortTerm));
      set("integrated", formatLufs(m.lufsIntegrated));
      // The engine sends the depth of the reduction as a positive number; the readout shows the
      // gain change, negative.
      set("reduction", m.reduction > 0 ? (-m.reduction).toFixed(1) : "0.0");
    };
    const onFrame = (): void => {
      if (handle === null) handle = frames.request(write);
    };
    const off = meterBus.subscribe(onFrame);
    onFrame();
    return () => {
      off();
      if (handle !== null) frames.cancel(handle);
    };
  }, []);
  return (
    <div className="cw-readout" ref={root}>
      <span className="cw-readout__head caption">{t("mixer.loudness")}</span>
      <dl className="cw-readout__list">
        <div className="cw-readout__row">
          <dt className="caption">{t("mixer.lufs.momentary")}</dt>
          <dd className="numeric" data-cell="momentary" />
        </div>
        <div className="cw-readout__row">
          <dt className="caption">{t("mixer.lufs.shortTerm")}</dt>
          <dd className="numeric" data-cell="shortTerm" />
        </div>
        <div className="cw-readout__row">
          <dt className="caption">{t("mixer.lufs.integrated")}</dt>
          <dd className="numeric" data-cell="integrated" />
        </div>
        <div className="cw-readout__row">
          <dt className="caption">{t("mixer.reduction")}</dt>
          <dd className="numeric" data-cell="reduction" />
        </div>
      </dl>
    </div>
  );
}
