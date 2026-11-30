// SPDX-License-Identifier: GPL-3.0-or-later
// The ducking section of a mixer strip (WP-2E.06): what the track is for (its role), the one-click
// "Duck" that pulls it down under every voice track, and, once it has a ducker, what ducks it, how
// far and how fast, with the gain reduction as it happens. Every change is one named undo step
// like the rest of the strip; the reduction readout follows `playback.meters` without a render,
// like the meters (it writes text on the animation frame after a frame, and is not subscribed
// while the section is not mounted).
import type { Track, TrackId } from "@cutweave/protocol";
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { framesOf } from "../shell/windows.ts";
import { useDocStore } from "../state/docStore.ts";
import { selectActiveSequenceId } from "../state/selectors.ts";
import { audioEditor } from "../timeline/audioEdits.ts";
import { meterBus } from "./meters.ts";

interface DuckChange {
  readonly enabled?: boolean;
  readonly sources?: TrackId[];
  readonly reduction_db?: number;
  readonly attack_ms?: number;
  readonly release_ms?: number;
}

const ROLES = ["none", "voice", "music", "sfx"] as const;
type Role = (typeof ROLES)[number];

export function DuckingSection({ track }: { readonly track: Track }) {
  const { t } = useTranslation();
  const name = track.name;
  const role: Role = (ROLES as readonly string[]).includes(track.role ?? "none")
    ? ((track.role ?? "none") as Role)
    : "none";
  const roleLabel: Record<Role, string> = {
    none: t("mixer.ducking.roles.none"),
    voice: t("mixer.ducking.roles.voice"),
    music: t("mixer.ducking.roles.music"),
    sfx: t("mixer.ducking.roles.sfx"),
  };
  const ducking = track.ducking ?? null;

  const set = (history: string, change: DuckChange): void =>
    void audioEditor().run(history, name, (rpc, tx) =>
      rpc.call("audio.set_ducking", { track: track.id, ...change }, { tx }),
    );
  const number =
    (field: "reduction_db" | "attack_ms" | "release_ms", history: string) =>
    (event: { currentTarget: HTMLInputElement }): void => {
      const value = Number.parseFloat(event.currentTarget.value);
      if (Number.isFinite(value) && value !== ducking?.[field]) set(history, { [field]: value });
    };
  const toggleSource = (source: TrackId, on: boolean): void => {
    const now = ducking?.sources ?? [];
    const next = on
      ? [...now.filter((s) => s !== source), source]
      : now.filter((s) => s !== source);
    set(t("mixer.history.duckSources"), { sources: next });
  };

  return (
    <div className="cw-duck">
      <select
        className="cw-duck__role label"
        aria-label={t("mixer.ducking.role", { track: name })}
        value={role}
        onChange={(e) => {
          // Read now: the select is controlled and has gone back to the old role by the time
          // the engine is called.
          const next = e.target.value as Role;
          void audioEditor().run(t("mixer.history.role"), name, (rpc, tx) =>
            rpc.call("track.set_role", { track: track.id, role: next }, { tx }),
          );
        }}
      >
        {ROLES.map((r) => (
          <option key={r} value={r}>
            {roleLabel[r]}
          </option>
        ))}
      </select>
      <button
        type="button"
        className="cw-mixer__toggle label"
        aria-pressed={ducking?.enabled === true}
        aria-label={t("mixer.ducking.buttonLabel", { track: name })}
        onClick={() => {
          if (ducking === null) {
            void audioEditor().run(t("mixer.history.duck"), name, (rpc, tx) =>
              rpc.call("audio.auto_duck", { track: track.id }, { tx }),
            );
          } else {
            set(t(ducking.enabled ? "mixer.history.unduck" : "mixer.history.reenable"), {
              enabled: !ducking.enabled,
            });
          }
        }}
      >
        {t("mixer.ducking.button")}
      </button>
      {ducking === null ? null : (
        <details className="cw-duck__more">
          <summary className="caption">{t("mixer.ducking.section", { track: name })}</summary>
          <fieldset className="cw-duck__field">
            <legend className="caption">{t("mixer.ducking.sources")}</legend>
            <Sources track={track} chosen={ducking.sources ?? []} onToggle={toggleSource} />
          </fieldset>
          <label className="cw-duck__field caption">
            {t("mixer.ducking.amount")}
            <input
              type="number"
              min={-60}
              max={0}
              step={1}
              key={`r${ducking.reduction_db}`}
              defaultValue={ducking.reduction_db}
              onBlur={number("reduction_db", t("mixer.history.duckAmount"))}
            />
          </label>
          <label className="cw-duck__field caption">
            {t("mixer.ducking.attack")}
            <input
              type="number"
              min={0}
              max={2000}
              step={10}
              key={`a${ducking.attack_ms}`}
              defaultValue={ducking.attack_ms}
              onBlur={number("attack_ms", t("mixer.history.duckAttack"))}
            />
          </label>
          <label className="cw-duck__field caption">
            {t("mixer.ducking.release")}
            <input
              type="number"
              min={0}
              max={5000}
              step={50}
              key={`l${ducking.release_ms}`}
              defaultValue={ducking.release_ms}
              onBlur={number("release_ms", t("mixer.history.duckRelease"))}
            />
          </label>
        </details>
      )}
      {ducking === null ? null : <Reduction track={track} />}
    </div>
  );
}

/** The ducker's gain reduction now, in dB, written as text on the frame after a meter frame. */
function Reduction({ track }: { readonly track: Track }) {
  const { t } = useTranslation();
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = root.current;
    const cell = el?.querySelector<HTMLElement>("[data-cell]");
    if (el === null || cell === null || cell === undefined) return undefined;
    const frames = framesOf(() => el);
    let handle: unknown = null;
    const write = (): void => {
      handle = null;
      const gr = meterBus.frame.buses.find((b) => b.track === track.id)?.reduction ?? 0;
      const text = gr > 0 ? (-gr).toFixed(1) : "0.0";
      if (cell.textContent !== text) cell.textContent = text;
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
  }, [track.id]);
  return (
    // biome-ignore lint/a11y/useSemanticElements: a labelled readout, not a form group
    <div
      className="cw-duck__reduction"
      ref={root}
      role="group"
      aria-label={t("mixer.ducking.reductionLabel", { track: track.name })}
    >
      <span className="caption">{t("mixer.ducking.reduction")}</span>
      <span className="numeric" data-cell="reduction" />
    </div>
  );
}

/** The other audio tracks of the sequence, each a checkbox: ticked ones duck `track`. */
function Sources({
  track,
  chosen,
  onToggle,
}: {
  readonly track: Track;
  readonly chosen: readonly TrackId[];
  readonly onToggle: (source: TrackId, on: boolean) => void;
}) {
  const project = useDocStore((s) => s.project);
  const id = selectActiveSequenceId(project);
  const sequence = id === null ? undefined : project?.sequences[id];
  const others = (sequence?.track_order ?? [])
    .map((tid) => sequence?.tracks[tid])
    .filter((o): o is Track => o !== undefined && o.kind === "audio" && o.id !== track.id);
  return (
    <>
      {others.map((o) => (
        <label key={o.id} className="cw-duck__source caption">
          <input
            type="checkbox"
            checked={chosen.includes(o.id)}
            onChange={(e) => onToggle(o.id, e.target.checked)}
          />
          {o.name}
        </label>
      ))}
    </>
  );
}
