// SPDX-License-Identifier: GPL-3.0-or-later
// A level meter (WP-2E.05): two bars (left and right) that follow `playback.meters` without React
// in the loop. A frame from the bus only stores the new targets and asks for one animation frame
// of the window the meter is in (a detached mixer has its own); that frame writes the bars' fill
// and their peak-hold lines as custom properties and the readout as text, and asks for another
// only while a bar or a hold line is still moving. So 30 frames a second cost 30 small style
// writes and no render, nothing is scheduled while the bus is quiet, and a meter that is not
// mounted is not subscribed.
//
// Each bar sits in a dark well (`meter-well`) that shows even in silence, so a quiet meter reads
// as at rest, not missing. A white line holds the highest recent level for a moment, then falls;
// it goes with the bar when the meter comes to rest. Colour never carries the level alone: the
// peak is written under the meter, and a peak at or over 0 dBFS lights the bar's clip light and a
// "Clip" button with the word, both until the button is pressed.
//
// The meter renders two parts, the bars (`.cw-meter`) and the readout (`.cw-meter__foot`), so a
// strip can put the readout in its row of numbers under the fader and the meter.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { framesOf } from "../shell/windows.ts";
import { type MeterFrame, meterBus, type Peaks } from "./meters.ts";
import { formatDb, meterFill } from "./taper.ts";

/** How fast a bar or a hold line falls once the level drops: the whole scale in about 1.5 s. */
const FALL_PER_SECOND = 1 / 1.5;
/** How long a hold line stays at the peak before it falls. */
const HOLD_SECONDS = 1.2;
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

const CHANNELS = ["l", "r"] as const;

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
    const bars = CHANNELS.map((c) => el.querySelector<HTMLElement>(`[data-bar="${c}"]`));
    const holds = CHANNELS.map((c) => el.querySelector<HTMLElement>(`[data-hold="${c}"]`));
    const leds = CHANNELS.map((c) => el.querySelector<HTMLElement>(`[data-led="${c}"]`));
    const frames = framesOf(() => el);
    const shown = [0, 0];
    const target = [0, 0];
    const held = [0, 0];
    const age = [0, 0];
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
        const fell = goal >= was ? goal : Math.max(goal, was - FALL_PER_SECOND * dt);
        const next = Math.abs(fell - goal) <= ARRIVED ? goal : fell;
        shown[i] = next;
        bars[i]?.style.setProperty("--cut", `${(1 - next) * 100}%`);
        if (Math.abs(next - goal) > ARRIVED) moving = true;

        // The hold line: up with the bar at once, down only after it has held a while.
        let hold = held[i] ?? 0;
        if (next >= hold) {
          hold = next;
          age[i] = 0;
        } else {
          age[i] = (age[i] ?? 0) + dt;
          if ((age[i] ?? 0) > HOLD_SECONDS) hold = Math.max(next, hold - FALL_PER_SECOND * dt);
        }
        // A meter at rest shows no line: it goes with the bar.
        if (goal === 0 && next === 0) hold = 0;
        held[i] = hold;
        const line = holds[i];
        if (line != null) {
          line.style.setProperty("--hold", `${hold * 100}%`);
          line.hidden = hold <= 0;
        }
        if (hold > next + ARRIVED) moving = true;
      }
      if (moving) handle = frames.request(draw);
      else last = 0;
    };

    const onFrame = (): void => {
      const peaks = pickRef.current(meterBus.frame);
      for (let i = 0; i < 2; i++) {
        const db = peaks[i] ?? null;
        target[i] = meterFill(db);
        if (db !== null && db >= 0) leds[i]?.setAttribute("data-on", "true");
      }
      const top = Math.max(
        peaks[0] ?? Number.NEGATIVE_INFINITY,
        peaks[1] ?? Number.NEGATIVE_INFINITY,
      );
      if (readout.current !== null) {
        const text = formatDb(top);
        if (readout.current.textContent !== text) readout.current.textContent = text;
      }
      if (top >= 0 && !loud.current) {
        loud.current = true;
        setClipped(true);
      }
      if (handle === null) handle = frames.request(draw);
    };

    const off = meterBus.subscribe(onFrame);
    onFrame();
    return () => {
      off();
      if (handle !== null) frames.cancel(handle);
    };
  }, []);

  const clear = useCallback(() => {
    loud.current = false;
    for (const led of root.current?.querySelectorAll("[data-led]") ?? []) {
      led.removeAttribute("data-on");
    }
    setClipped(false);
  }, []);
  return (
    <>
      <div className="cw-meter" ref={root}>
        <div className="cw-meter__bars" role="img" aria-label={label}>
          {CHANNELS.map((c) => (
            <span key={c} className="cw-meter__well">
              <span className="cw-meter__led" data-led={c} />
              <span className="cw-meter__area">
                <span className="cw-meter__bar" data-bar={c} />
                <span className="cw-meter__hold" data-hold={c} hidden />
              </span>
            </span>
          ))}
        </div>
      </div>
      <div className="cw-meter__foot">
        {clipped ? (
          <button type="button" className="cw-meter__clip caption" onClick={clear}>
            {t("mixer.clip")}
          </button>
        ) : null}
        <span
          className="cw-meter__readout numeric"
          ref={readout}
          aria-hidden="true"
          hidden={clipped}
        />
      </div>
    </>
  );
}
