// SPDX-License-Identifier: GPL-3.0-or-later
// A level meter (WP-2E.05): two bars (left and right) that follow `playback.meters` without React
// in the loop. A frame from the bus only stores the new targets and asks for one animation frame
// of the window the meter is in (a detached mixer has its own); that frame writes the bars' fill
// as a custom property and the readout as text, and asks for another only while a bar is still
// falling. So 30 frames a second cost 30 small style writes and no render, nothing is scheduled
// while the bus is quiet, and a meter that is not mounted is not subscribed.
//
// Colour never carries the level alone: the number next to the bars says it, and a peak at or
// over 0 dBFS lights a "Clip" button with the word until it is cleared.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { framesOf } from "../shell/windows.ts";
import { type MeterFrame, meterBus, type Peaks } from "./meters.ts";
import { formatDb, meterFill } from "./taper.ts";

/** How fast a bar falls once the level drops: the whole scale in about one and a half seconds. */
const FALL_PER_SECOND = 1 / 1.5;
/** A bar this close to its target has arrived. */
const ARRIVED = 0.002;
/** A frame this late is a stall, not time passing: the bar does not jump on it. */
const LONGEST_STEP = 0.1;

/** What a meter reads out of a frame: the master's, or one track's. */
export type Pick = (frame: MeterFrame) => Peaks;

export const masterPeaks: Pick = (frame) => frame.master.peak;
export const busPeaks =
  (track: string): Pick =>
  (frame) =>
    frame.buses.find((b) => b.track === track)?.peak ?? [null, null];

export function Meter({ pick, label }: { readonly pick: Pick; readonly label: string }) {
  const { t } = useTranslation();
  const root = useRef<HTMLDivElement>(null);
  const readout = useRef<HTMLSpanElement>(null);
  const [clipped, setClipped] = useState(false);
  const loud = useRef(false);
  const pickRef = useRef(pick);
  pickRef.current = pick;

  useEffect(() => {
    const el = root.current;
    if (el === null) return undefined;
    const bars = [...el.querySelectorAll<HTMLElement>("[data-bar]")];
    const frames = framesOf(() => el);
    const shown = [0, 0];
    const target = [0, 0];
    let handle: unknown = null;
    let last = 0;

    const draw = (): void => {
      handle = null;
      const now = performance.now();
      const dt = last === 0 ? 0 : Math.min(LONGEST_STEP, (now - last) / 1000);
      last = now;
      let moving = false;
      for (let i = 0; i < 2; i++) {
        const goal = target[i] ?? 0;
        const was = shown[i] ?? 0;
        // Up at once, down at a steady rate: a peak is seen however brief it was.
        const fell = goal >= was ? goal : Math.max(goal, was - FALL_PER_SECOND * dt);
        // Close enough is there: the bar rests exactly on its level, not a hair off it.
        const next = Math.abs(fell - goal) <= ARRIVED ? goal : fell;
        shown[i] = next;
        bars[i]?.style.setProperty("--cut", `${(1 - next) * 100}%`);
        if (Math.abs(next - goal) > ARRIVED) moving = true;
      }
      if (moving) handle = frames.request(draw);
      else last = 0;
    };

    const onFrame = (): void => {
      const [l, r] = pickRef.current(meterBus.frame);
      target[0] = meterFill(l);
      target[1] = meterFill(r);
      const top = Math.max(l ?? Number.NEGATIVE_INFINITY, r ?? Number.NEGATIVE_INFINITY);
      if (readout.current !== null) {
        readout.current.textContent = Number.isFinite(top) ? formatDb(top) : "";
      }
      if (top >= 0 && !loud.current) {
        loud.current = true;
        setClipped(true);
      }
      if (handle === null) handle = frames.request(draw);
    };

    const off = meterBus.subscribe(onFrame);
    // The newest frame is on screen from the start (the panel opened mid-playback).
    onFrame();
    return () => {
      off();
      if (handle !== null) frames.cancel(handle);
    };
  }, []);

  const clear = useCallback(() => {
    loud.current = false;
    setClipped(false);
  }, []);
  return (
    <div className="cw-meter" ref={root}>
      <div className="cw-meter__bars" role="img" aria-label={label}>
        <span className="cw-meter__bar" data-bar="l" />
        <span className="cw-meter__bar" data-bar="r" />
      </div>
      <span className="cw-meter__readout numeric" ref={readout} aria-hidden="true" />
      {clipped ? (
        <button type="button" className="cw-meter__clip label" onClick={clear}>
          {t("mixer.clip")}
        </button>
      ) : null}
    </div>
  );
}
