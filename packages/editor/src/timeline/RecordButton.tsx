// SPDX-License-Identifier: GPL-3.0-or-later
// The timeline toolbar's voiceover controls (WP-2E.04): the record button, the 3-2-1 countdown
// and the live input meter. Like every other button of the toolbar it goes through the timeline
// host, which sends `audio.record_start` / `audio.record_stop`; everything it shows comes from
// the `audio.recording` events in `recordingStore`, so a take an agent started shows here too.
//
// Its own memoized component, reading two small values: the toolbar around it renders on every
// tool change and on every document patch, and must not redraw the meter for that. While a take
// runs the meter does redraw, about thirty times a second, which is the one thing it is for.
//
// The input device, the count-in, monitoring and latency compensation are Settings > Audio
// (WP-2E.08); until that page exists the button takes the documented default count-in
// ([`COUNT_IN`]) and leaves the device and the compensation to the engine.
import { Icon, IconButton, ProgressBar, Tooltip } from "@cutweave/ui";
import { memo, type ReactElement } from "react";
import { useTranslation } from "react-i18next";
import { useRecordingStore } from "../state/recordingStore.ts";
import type { TimelineHost } from "./host.ts";
import { countdown, levelPercent, takeClock } from "./recordingDisplay.ts";

/**
 * The count-in the record button asks for, in whole seconds: three, the 3-2-1 the WBS entry
 * describes. Settings > Audio (WP-2E.08) will own the person's own value.
 */
export const COUNT_IN = 3;

/** The countdown, the meter and how long the take is; shown only while a take runs. */
const RecordingStatus = memo(function RecordingStatus(): ReactElement | null {
  const { t } = useTranslation();
  const live = useRecordingStore((s) => s.live);
  if (live === null) return null;
  const left = countdown(live);
  if (left !== null) {
    return (
      <span className="cw-record__countdown" role="status" aria-live="polite">
        <Icon name="mic" size="sm" />
        <span className="cw-visually-hidden">{t("timeline.recordCountdown")} </span>
        <span>{left}</span>
      </span>
    );
  }
  return (
    <span className="cw-record__status">
      <ProgressBar
        value={levelPercent(live)}
        label={t("timeline.recordLevel")}
        className="cw-record__meter"
      />
      {/* `timer` is the role for a count that runs: it carries the name of the number. */}
      <span className="cw-record__clock" role="timer" aria-label={t("timeline.recordElapsed")}>
        {takeClock(live)}
      </span>
      {live.state === "interrupted" ? (
        <span className="cw-record__lost cw-problem" role="alert">
          <Icon name="triangle-alert" size="sm" />
          <span>{t("timeline.recordLost")}</span>
        </span>
      ) : null}
    </span>
  );
});

/**
 * Record a voiceover: starts a take at the playhead with a count-in and, while one runs, stops
 * it and puts it on its audio track. Disabled without an engine sequence, and while a start or
 * a stop is in flight.
 */
export const RecordButton = memo(function RecordButton({
  host,
  live,
}: {
  readonly host: TimelineHost;
  /** An engine sequence is shown: the button acts. */
  readonly live: boolean;
}): ReactElement {
  const { t } = useTranslation();
  const take = useRecordingStore((s) => s.live);
  const busy = useRecordingStore((s) => s.busy);
  const recording = take !== null;
  const label = t(recording ? "timeline.recordStop" : "timeline.record");
  return (
    <>
      <Tooltip label={label}>
        <IconButton
          icon="mic"
          label={label}
          pressed={recording}
          disabled={!live || busy}
          onClick={() =>
            recording
              ? // Stopping during the count-in is "never mind": nothing has been written yet,
                // so the take is thrown away rather than kept as an empty one.
                host.stopVoiceover(take?.state === "count_in")
              : host.startVoiceover(COUNT_IN)
          }
        />
      </Tooltip>
      <RecordingStatus />
    </>
  );
});
