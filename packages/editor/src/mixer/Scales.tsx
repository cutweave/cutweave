// SPDX-License-Identifier: GPL-3.0-or-later
// The two dB scales of a mixer strip: the fader's (gain, +12 down to silence, on the fader's own
// law) and the meter's (dBFS, 0 down to -54, on the meter's law). Each mark sits where its own
// control puts that level, so the numbers beside the fader and the meter are true for both. They
// are pictures of the numbers, not controls: screen readers hear the fader's and the meter's own
// values instead. In a short strip every other mark is left out (`data-minor`, CSS).
import { memo } from "react";
import { useTranslation } from "react-i18next";
import { FADER_FLOOR_DB, FADER_MAX_DB, faderPosition, METER_FLOOR_DB, meterFill } from "./taper.ts";

interface Mark {
  readonly db: number;
  readonly minor: boolean;
}

const FADER_MARKS: readonly Mark[] = [
  { db: FADER_MAX_DB, minor: false },
  { db: 6, minor: true },
  { db: 0, minor: false },
  { db: -6, minor: true },
  { db: -12, minor: false },
  { db: -20, minor: true },
  { db: -30, minor: false },
  { db: -40, minor: true },
  { db: FADER_FLOOR_DB, minor: false },
];

const METER_MARKS: readonly Mark[] = [0, -6, -12, -18, -24, -30, -36, -42, -48, -54].map(
  (db, i) => ({ db, minor: i % 2 === 1 }),
);

const signed = (db: number): string => (db > 0 ? `+${db}` : `${db}`);
const at = (position: number): string => `${Math.round(position * 1000) / 10}%`;

/** The fader's scale: `+12` at the top, `0` (unity) marked, silence at the bottom stop. */
export const FaderScale = memo(function FaderScale() {
  return (
    <div className="cw-scale cw-scale--fader" aria-hidden="true">
      {FADER_MARKS.map(({ db, minor }) => (
        <span
          key={db}
          className="cw-scale__mark caption"
          data-minor={minor || undefined}
          data-unity={db === 0 || undefined}
          style={{ bottom: at(faderPosition(db)) }}
        >
          {db <= FADER_FLOOR_DB ? "-∞" : signed(db)}
        </span>
      ))}
    </div>
  );
});

/** The meter's scale: 0 dBFS at the top of the bars, -54 near the bottom, and its unit below. */
export const MeterScale = memo(function MeterScale() {
  const { t } = useTranslation();
  return (
    <div className="cw-scale cw-scale--meter" aria-hidden="true">
      <div className="cw-scale__area">
        {METER_MARKS.map(({ db, minor }) => (
          <span
            key={db}
            className="cw-scale__mark caption"
            data-minor={minor || undefined}
            style={{ bottom: at(meterFill(db)) }}
          >
            {signed(db)}
          </span>
        ))}
        <span
          className="cw-scale__mark cw-scale__unit caption"
          style={{ bottom: at(meterFill(METER_FLOOR_DB)) }}
        >
          {t("mixer.unitDb")}
        </span>
      </div>
    </div>
  );
});
