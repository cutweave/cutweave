// SPDX-License-Identifier: GPL-3.0-or-later
// The voiceover recorder in the timeline's toolbar (WP-2E.04): the record button, the 3-2-1
// count-in, the input level and the length of the take, and the word when the microphone went
// away. What it shows comes from the engine's `audio.recording` events (`recordingStore`).
import type { AudioRecording } from "@cutweave/protocol";
import { Toolbar } from "@cutweave/ui";
import { useTranslation } from "react-i18next";
import { recordingStore } from "../state/recordingStore.ts";
import { EditorStory, sec } from "../stories/EditorStory.tsx";
import type { TimelineHost } from "./host.ts";
import { RecordButton } from "./RecordButton.tsx";

export default {
  title: "Editor/Voiceover",
};

const noop = (): void => {};
/** The button starts and stops a take through the timeline host; here nothing is sent. */
const HOST = { startVoiceover: noop, stopVoiceover: noop } as unknown as TimelineHost;

/** An `audio.recording` event from the engine. */
const take = (event: Partial<AudioRecording>): AudioRecording => ({
  state: "recording",
  level: [null, null],
  at: sec(12),
  duration: 0,
  device: "USB microphone",
  ...event,
});

const COUNTING_IN = take({ state: "count_in", level: [-31.5, -33], count_in_left: sec(1.6) });
const RECORDING = take({ level: [-11.5, -13.2], duration: sec(83.4) });
const LOUD = take({ level: [-3.5, -5.2], duration: sec(21) });
const INTERRUPTED = take({ state: "interrupted", duration: sec(47.2) });

function Recorder({ live }: { readonly live: boolean }) {
  const { t } = useTranslation();
  return (
    <Toolbar aria-label={t("timeline.toolbarLabel")} className="cw-timeline__tools">
      <RecordButton host={HOST} live={live} />
    </Toolbar>
  );
}

/** The recorder with the engine's last word on the take, `null` for none. */
const recorder = (event: AudioRecording | null, live = true) => ({
  render: () => (
    <EditorStory
      seed={() => recordingStore.setState({ live: event, busy: false })}
      size={{ width: "var(--layer-width-md)" }}
    >
      <Recorder live={live} />
    </EditorStory>
  ),
});

/** Ready to record at the playhead. */
export const Idle = recorder(null);

/** No sequence on the timeline: there is nowhere to put a take. */
export const Unavailable = recorder(null, false);

/** The count-in: the device is open, and the take starts when it reaches zero. */
export const CountIn = recorder(COUNTING_IN);

/** Recording: the button stops the take, the meter shows the input, the clock its length. */
export const Recording = recorder(RECORDING);

/** A loud take: the bar runs through the safe, hot and over zones of the meter tokens. */
export const Loud = recorder(LOUD);

/** The microphone went away mid-take: the file keeps what was captured, and the bar says so. */
export const MicrophoneLost = recorder(INTERRUPTED);
