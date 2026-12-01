// SPDX-License-Identifier: GPL-3.0-or-later
// The Mixer panel (WP-2E.05): a strip for each audio track and the master, every meter fed one
// fixed `playback.meters` frame so the bars stand still. Then its parts on their own: the fader
// (vertical, horizontal, disabled) and a meter.
import type { MasterMeters } from "@cutweave/protocol";
import { useTranslation } from "react-i18next";
import { EditorStory, FixedMeters, showProject, storyProject } from "../stories/EditorStory.tsx";
import { Fader } from "./Fader.tsx";
import { Meter, masterPeaks } from "./Meter.tsx";
import { MixerPanel } from "./MixerPanel.tsx";
import { faderPosition, formatDb, panPosition } from "./taper.ts";

export default {
  title: "Editor/Mixer",
};

const MIX = storyProject(
  [{ id: "med_interview", kind: "video", file: "interview_A.mov", seconds: 40 }],
  [
    {
      id: "seq_main",
      name: "Launch teaser",
      with: { mix: { master_gain_db: -1.5, limiter: { enabled: true, ceiling: -1 } } },
      tracks: [
        { id: "trk_video", kind: "video", name: "Video 1" },
        {
          id: "trk_dialogue",
          kind: "audio",
          name: "Dialogue",
          with: { gain: -2, solo: true, role: "voice" },
        },
        {
          id: "trk_music",
          kind: "audio",
          name: "Music",
          with: {
            gain: -8,
            pan: -0.3,
            role: "music",
            ducking: {
              enabled: true,
              sources: ["trk_dialogue"],
              reduction_db: -12,
              attack_ms: 50,
              release_ms: 400,
            },
          },
        },
        {
          id: "trk_effects",
          kind: "audio",
          name: "Effects",
          with: { gain: -4, muted: true, role: "sfx" },
        },
      ],
    },
  ],
);

/**
 * One `playback.meters` frame: Dialogue peaks over full scale (its Clip button lights), Music is
 * ducked under it, the muted Effects track is silent, and the limiter holds the master down.
 */
const LEVELS = {
  t: 0,
  master: {
    peak_db: [-2.4, -2.9],
    rms_db: [-15.1, -15.6],
    true_peak_dbtp: -1,
    lufs_momentary: -13.6,
    lufs_short_term: -14.2,
    integrated_lufs: -14.9,
    gr_db: 1.8,
  } satisfies MasterMeters,
  buses: [
    { track: "trk_dialogue", peak_db: [0.6, -1.3], rms_db: [-12.4, -13.1], gr_db: 0 },
    { track: "trk_music", peak_db: [-19.5, -20.8], rms_db: [-26.4, -27.2], gr_db: 9.4 },
    { track: "trk_effects", peak_db: [null, null], rms_db: [null, null], gr_db: 0 },
  ],
};

/** The master alone, a little under full scale. */
const MASTER_ONLY = {
  t: 0,
  master: {
    peak_db: [-6.2, -7.4],
    rms_db: [-18.2, -18.6],
    true_peak_dbtp: -5.8,
    lufs_momentary: -16.1,
    lufs_short_term: -16.4,
    integrated_lufs: -16.9,
    gr_db: 0,
  } satisfies MasterMeters,
  buses: [],
};

/**
 * Dialogue soloed and clipping, Music panned left and ducked under it (the reduction reads under
 * its Duck button), Effects muted (its level column dims), and the master with its limiter on and
 * the loudness readout.
 */
export const Strips = {
  render: () => (
    <EditorStory
      seed={() => showProject(MIX)}
      size={{ width: "var(--layer-width-lg)", height: "var(--layer-width-md)" }}
    >
      <FixedMeters frame={LEVELS}>
        <MixerPanel />
      </FixedMeters>
    </EditorStory>
  ),
};

/** No audio track in the sequence: the panel says what will appear. */
export const NoAudioTracks = {
  render: () => (
    <EditorStory size={{ width: "var(--layer-width-md)", height: "var(--layer-width-sm)" }}>
      <MixerPanel />
    </EditorStory>
  ),
};

const noop = (): void => {};
/** A fader that is only shown: nothing starts a drag, no key moves it. */
const still = { begin: () => null, step: noop, reset: noop };

const row = {
  display: "flex",
  gap: "var(--space-6)",
  height: "calc(var(--space-12) * 4)",
  padding: "var(--space-4)",
} as const;
const panBox = { alignSelf: "center", width: "calc(var(--space-12) * 2)" } as const;
const knobBox = { alignSelf: "center" } as const;

function Controls() {
  const { t } = useTranslation();
  return (
    <div style={row}>
      <Fader
        orientation="vertical"
        label={t("mixer.level", { track: "Dialogue" })}
        position={faderPosition(-6)}
        valueText={t("mixer.db", { db: formatDb(-6) })}
        {...still}
      />
      <Fader
        orientation="vertical"
        disabled
        label={t("mixer.masterLevel")}
        position={faderPosition(0)}
        valueText={t("mixer.db", { db: formatDb(0) })}
        {...still}
      />
      <div style={panBox}>
        <Fader
          orientation="horizontal"
          label={t("mixer.pan", { track: "Music" })}
          position={panPosition(-0.3)}
          valueText={t("mixer.panLeft", { n: 30 })}
          {...still}
        />
      </div>
      <div style={knobBox}>
        <Fader
          orientation="rotary"
          label={t("mixer.pan", { track: "Voice" })}
          position={panPosition(0.45)}
          valueText={t("mixer.panRight", { n: 45 })}
          marks={[t("mixer.panMarkLeft"), t("mixer.panMarkRight")]}
          {...still}
        />
      </div>
      <Meter pick={masterPeaks} label={t("mixer.meter", { name: t("mixer.master") })} />
    </div>
  );
}

/**
 * A level fader at -6 dB, the master's fader disabled, a pan fader 30 % left, the strip's pan
 * knob 45 % right, and the master's meter with its peak readout.
 */
export const FadersAndMeter = {
  render: () => (
    <EditorStory size={{ width: "var(--layer-width-md)" }}>
      <FixedMeters frame={MASTER_ONLY}>
        <Controls />
      </FixedMeters>
    </EditorStory>
  ),
};
