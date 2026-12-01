// SPDX-License-Identifier: GPL-3.0-or-later
import type { BusMeters, MasterMeters } from "@cutweave/protocol";
import { describe, expect, it, vi } from "vitest";
import { MeterBus, parseMeters, SILENT_FRAME, STALE_MS } from "./meters.ts";

// The fixture is typed as the generated payload, so a rename on the engine's side fails here
// too rather than leaving the test passing against a payload no engine sends (#363).
const MASTER: MasterMeters = {
  peak_db: [-6, null],
  rms_db: [-12, -13],
  true_peak_dbtp: -5.5,
  lufs_momentary: -14.2,
  lufs_short_term: null,
  integrated_lufs: -15,
  gr_db: 1.5,
};

const BUS: BusMeters = {
  track: "trk_a" as BusMeters["track"],
  peak_db: [-3, -4],
  rms_db: [null, null],
  gr_db: 4.5,
};

// The second entry is deliberately not a bus (`parseMeters` must skip it), so it stays untyped.
const PAYLOAD = { t: 705_600_000, master: MASTER, buses: [BUS, { nope: true }] };

describe("playback.meters", () => {
  it("reads the frame the engine sends, null for silence, and skips what is not a bus", () => {
    const frame = parseMeters(PAYLOAD);
    expect(frame?.master.peak).toEqual([-6, null]);
    expect(frame?.master.lufsShortTerm).toBeNull();
    expect(frame?.master.reduction).toBe(1.5);
    expect(frame?.buses).toEqual([
      { track: "trk_a", peak: [-3, -4], rms: [null, null], reduction: 4.5 },
    ]);
  });

  it("ignores a payload that is not a frame", () => {
    expect(parseMeters(null)).toBeNull();
    expect(parseMeters({ t: 1 })).toBeNull();
  });
});

describe("the meter bus", () => {
  it("keeps the newest frame and tells whoever listens", () => {
    const bus = new MeterBus();
    const heard = vi.fn();
    const off = bus.subscribe(heard);
    bus.publish(PAYLOAD);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(bus.frame.master.lufsIntegrated).toBe(-15);
    off();
    bus.publish(PAYLOAD);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(bus.received).toBe(2);
  });

  it("falls silent on reset, once", () => {
    const bus = new MeterBus();
    bus.publish(PAYLOAD);
    const heard = vi.fn();
    bus.subscribe(heard);
    bus.reset();
    bus.reset();
    expect(bus.frame).toBe(SILENT_FRAME);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("lets a frame that nothing followed fall silent, as when one lands after a stop", () => {
    vi.useFakeTimers();
    try {
      const bus = new MeterBus();
      const heard = vi.fn();
      bus.subscribe(heard);
      bus.publish(PAYLOAD);
      vi.advanceTimersByTime(STALE_MS - 1);
      expect(bus.frame).not.toBe(SILENT_FRAME);
      // A newer frame holds it for another while.
      bus.publish(PAYLOAD);
      vi.advanceTimersByTime(STALE_MS - 1);
      expect(bus.frame).not.toBe(SILENT_FRAME);
      vi.advanceTimersByTime(2);
      expect(bus.frame).toBe(SILENT_FRAME);
      expect(heard).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does nothing for a frame it cannot read", () => {
    const bus = new MeterBus();
    const heard = vi.fn();
    bus.subscribe(heard);
    bus.publish({ nonsense: 1 });
    expect(heard).not.toHaveBeenCalled();
    expect(bus.received).toBe(0);
  });
});
