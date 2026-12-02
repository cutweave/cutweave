// SPDX-License-Identifier: GPL-3.0-or-later
// The engine's `playback.meters` (WP-2E.02): about 30 times a second while playing, the levels of
// the master and of each track bus. They do not go into a store the timeline reads: 30 writes a
// second to `docStore` or `viewStore` would redraw the canvas for a number only the mixer shows.
// This is a bus beside them. The latest frame is kept; whoever draws it (the mixer's meters, one
// per window it is in) subscribes, draws on its own animation frame and unsubscribes when it is
// hidden. With nobody subscribed a frame is one assignment, and while nothing plays no frame
// comes at all, so an idle mixer costs nothing.
import type { BusMeters, MasterMeters, PlaybackMeters } from "@cutweave/protocol";

/** A level reading `[left, right]` in dBFS; `null` is silent. */
export type Peaks = readonly [number | null, number | null];

export interface MasterMeter {
  readonly peak: Peaks;
  readonly rms: Peaks;
  readonly truePeak: number | null;
  readonly lufsMomentary: number | null;
  readonly lufsShortTerm: number | null;
  readonly lufsIntegrated: number | null;
  /** The limiter's deepest gain reduction in dB, as the engine sends it: positive (0: none). */
  readonly reduction: number;
}

export interface BusMeter {
  readonly track: string;
  readonly peak: Peaks;
  readonly rms: Peaks;
  /** The track's ducker's deepest gain reduction in dB (0: none, or not ducked). */
  readonly reduction: number;
}

export interface MeterFrame {
  /** The timeline time, flicks, at the end of the window the levels cover. */
  readonly t: number;
  readonly master: MasterMeter;
  readonly buses: readonly BusMeter[];
}

const level = (v: unknown): number | null =>
  typeof v === "number" && Number.isFinite(v) ? v : null;

const pair = (v: unknown): Peaks => {
  const list = Array.isArray(v) ? (v as unknown[]) : [];
  return [level(list[0]), level(list[1])];
};

/**
 * The frame an event payload carries, or `null` when it is not one (the engine is newer).
 *
 * The payload is read as a `Partial` of the generated {@link PlaybackMeters}, not as a
 * `Record<string, unknown>`: every key below is checked against the type `cargo xtask gen`
 * writes from the engine's own struct, so a renamed or dropped field fails to compile here
 * instead of quietly reading as silence (#363). `Partial` keeps the runtime tolerance — an
 * engine that sends less still parses — and `level`/`pair` still turn anything that is not a
 * finite number into `null`.
 */
export function parseMeters(payload: unknown): MeterFrame | null {
  if (typeof payload !== "object" || payload === null) return null;
  const p = payload as Partial<PlaybackMeters>;
  const m: unknown = p.master;
  if (typeof m !== "object" || m === null) return null;
  const master = m as Partial<MasterMeters>;
  const buses: readonly unknown[] = Array.isArray(p.buses) ? p.buses : [];
  return {
    t: typeof p.t === "number" ? p.t : 0,
    master: {
      peak: pair(master.peak_db),
      rms: pair(master.rms_db),
      truePeak: level(master.true_peak_dbtp),
      lufsMomentary: level(master.lufs_momentary),
      lufsShortTerm: level(master.lufs_short_term),
      lufsIntegrated: level(master.integrated_lufs),
      reduction: level(master.gr_db) ?? 0,
    },
    buses: buses.flatMap((b) => {
      if (typeof b !== "object" || b === null) return [];
      const bus = b as Partial<BusMeters>;
      return typeof bus.track === "string"
        ? [
            {
              track: bus.track,
              peak: pair(bus.peak_db),
              rms: pair(bus.rms_db),
              reduction: level(bus.gr_db) ?? 0,
            },
          ]
        : [];
    }),
  };
}

export const SILENT_FRAME: MeterFrame = {
  t: 0,
  master: {
    peak: [null, null],
    rms: [null, null],
    truePeak: null,
    lufsMomentary: null,
    lufsShortTerm: null,
    lufsIntegrated: null,
    reduction: 0,
  },
  buses: [],
};

/**
 * How long the newest frame stands without a successor. The engine sends nothing while paused, and
 * a frame already on its way when playback stops can land after the stop: without this the last
 * loud frame would hang on the meters. About six frames at the engine's rate.
 */
export const STALE_MS = 200;

export class MeterBus {
  #frame: MeterFrame = SILENT_FRAME;
  #stale: ReturnType<typeof setTimeout> | null = null;
  readonly #listeners = new Set<() => void>();
  /** Frames received since the bus was made (the perf probe reads it). */
  received = 0;

  /** The newest frame (silent before the first and after `reset`). */
  get frame(): MeterFrame {
    return this.#frame;
  }

  get listeners(): number {
    return this.#listeners.size;
  }

  publish(payload: unknown): void {
    const frame = parseMeters(payload);
    if (frame === null) return;
    this.#frame = frame;
    this.received += 1;
    if (this.#stale !== null) clearTimeout(this.#stale);
    this.#stale = setTimeout(() => this.reset(), STALE_MS);
    for (const listener of this.#listeners) listener();
  }

  /** Playback stopped or the project closed: the meters fall back to silence. */
  reset(): void {
    if (this.#stale !== null) clearTimeout(this.#stale);
    this.#stale = null;
    if (this.#frame === SILENT_FRAME) return;
    this.#frame = SILENT_FRAME;
    for (const listener of this.#listeners) listener();
  }

  subscribe(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  }
}

/** The one bus of the editor. */
export const meterBus = new MeterBus();
