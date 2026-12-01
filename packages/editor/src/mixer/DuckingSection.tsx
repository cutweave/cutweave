// SPDX-License-Identifier: GPL-3.0-or-later
// The ducking controls of a mixer strip (WP-2E.06): what the track is for (its role), the
// one-click "Duck" that pulls it down under every voice track, and, once it has a ducker, what
// ducks it, how far and how fast, with the gain reduction as it happens. Every change is one named
// undo step like the rest of the strip; the reduction readout follows `playback.meters` without a
// render, like the meters (it writes text on the animation frame after a frame, and is not
// subscribed while the strip is not mounted).
//
// The role is the design system's Select. The settings fold open from the button beside Duck,
// over the strip's fader, inside the strip (so a mixer that scrolls sideways never cuts them off).
import type { Track, TrackId } from "@cutweave/protocol";
import { Checkbox, Icon, Select, TextField, Tooltip } from "@cutweave/ui";
import { useEffect, useId, useRef, useState } from "react";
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
  const toggleSource = (source: TrackId, on: boolean): void => {
    const now = ducking?.sources ?? [];
    const next = on
      ? [...now.filter((s) => s !== source), source]
      : now.filter((s) => s !== source);
    set(t("mixer.history.duckSources"), { sources: next });
  };

  return (
    <>
      <Select
        size="sm"
        className="cw-select--fill"
        aria-label={t("mixer.ducking.role", { track: name })}
        value={role}
        options={ROLES.map((r) => ({ value: r, label: roleLabel[r] }))}
        onValueChange={(next) =>
          void audioEditor().run(t("mixer.history.role"), name, (rpc, tx) =>
            rpc.call("track.set_role", { track: track.id, role: next }, { tx }),
          )
        }
      />
      <div className="cw-duck">
        <Tooltip label={t("mixer.ducking.tip")}>
          <button
            type="button"
            className="cw-mixer__toggle cw-duck__toggle label"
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
        </Tooltip>
        {ducking === null ? null : <Reduction track={track} />}
        {ducking === null ? null : (
          <details className="cw-duck__more">
            <Tooltip label={t("mixer.ducking.settings")}>
              <summary className="cw-duck__summary">
                <Icon name="sliders-horizontal" size="sm" />
                <span className="cw-visually-hidden">
                  {t("mixer.ducking.section", { track: name })}
                </span>
              </summary>
            </Tooltip>
            <fieldset className="cw-duck__panel">
              <legend className="cw-duck__legend caption">{t("mixer.ducking.sources")}</legend>
              <Sources track={track} chosen={ducking.sources ?? []} onToggle={toggleSource} />
              <DuckNumber
                label={t("mixer.ducking.amountShort")}
                name={t("mixer.ducking.amount")}
                unit={t("mixer.unitDb")}
                value={ducking.reduction_db}
                min={-60}
                max={0}
                step={1}
                onCommit={(v) => set(t("mixer.history.duckAmount"), { reduction_db: v })}
              />
              <DuckNumber
                label={t("mixer.ducking.attackShort")}
                name={t("mixer.ducking.attack")}
                unit={t("mixer.unitMs")}
                value={ducking.attack_ms}
                min={0}
                max={2000}
                step={10}
                onCommit={(v) => set(t("mixer.history.duckAttack"), { attack_ms: v })}
              />
              <DuckNumber
                label={t("mixer.ducking.releaseShort")}
                name={t("mixer.ducking.release")}
                unit={t("mixer.unitMs")}
                value={ducking.release_ms}
                min={0}
                max={5000}
                step={50}
                onCommit={(v) => set(t("mixer.history.duckRelease"), { release_ms: v })}
              />
            </fieldset>
          </details>
        )}
      </div>
    </>
  );
}

/**
 * One number of the ducker: its short name over the field, the unit inside the field, and the
 * full name ("Amount (dB)") for screen readers. Typed and sent when the field is left or on Enter,
 * once, and only when it changed.
 */
function DuckNumber({
  label,
  name,
  unit,
  value,
  min,
  max,
  step,
  onCommit,
}: {
  readonly label: string;
  readonly name: string;
  readonly unit: string;
  readonly value: number;
  readonly min: number;
  readonly max: number;
  readonly step: number;
  readonly onCommit: (value: number) => void;
}) {
  const id = useId();
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = (): void => {
    const next = Number.parseFloat(text);
    if (Number.isFinite(next) && next !== value) onCommit(next);
    else setText(String(value));
  };
  return (
    <div className="cw-duck__field">
      <label className="caption" htmlFor={id}>
        {label}
      </label>
      <span className="cw-duck__unitfield">
        <TextField
          id={id}
          numeric
          type="number"
          aria-label={name}
          value={text}
          min={min}
          max={max}
          step={step}
          onChange={setText}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") commit();
          }}
        />
        <span className="cw-duck__unit caption" aria-hidden="true">
          {unit}
        </span>
      </span>
    </div>
  );
}

/** The ducker's gain reduction now, in dB, written as text on the frame after a meter frame. */
function Reduction({ track }: { readonly track: Track }) {
  const { t } = useTranslation();
  const root = useRef<HTMLSpanElement>(null);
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
    <span
      className="cw-duck__reduction"
      ref={root}
      role="group"
      aria-label={t("mixer.ducking.reductionLabel", { track: track.name })}
    >
      <span className="cw-visually-hidden">{t("mixer.ducking.reduction")}</span>
      <span className="numeric" data-cell="reduction" />
    </span>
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
        <Checkbox
          key={o.id}
          className="cw-duck__source"
          checked={chosen.includes(o.id)}
          onCheckedChange={(on) => onToggle(o.id, on)}
          label={o.name}
        />
      ))}
    </>
  );
}
