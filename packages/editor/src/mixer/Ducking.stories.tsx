// SPDX-License-Identifier: GPL-3.0-or-later
// The ducking section of the mixer's strips (WP-2E.06), in the real Mixer panel: each track's
// role and its Duck button, and once a track has a ducker, what ducks it, how far and how fast,
// with the reduction it is applying now (from a fixed `playback.meters` frame).
import type { MasterMeters } from "@cutweave/protocol";
import { type ReactNode, useLayoutEffect, useRef } from "react";
import {
  EditorStory,
  FixedMeters,
  type SequenceSpec,
  showProject,
  storyProject,
  type TrackSpec,
} from "../stories/EditorStory.tsx";
import { MixerPanel } from "./MixerPanel.tsx";

export default {
  title: "Editor/Ducking",
};

const DIALOGUE: TrackSpec = {
  id: "trk_dialogue",
  kind: "audio",
  name: "Dialogue",
  with: { role: "voice" },
};

/** Dialogue and Music; `music` is what the Music track has besides its name. */
function project(music: object) {
  const sequence: SequenceSpec = {
    id: "seq_main",
    name: "Launch teaser",
    tracks: [DIALOGUE, { id: "trk_music", kind: "audio", name: "Music", with: music }],
  };
  return storyProject([], [sequence]);
}

/** Music has its role and no ducker yet. */
const OFF = project({ role: "music" });

/** Music ducked under Dialogue: 12 dB down, in 50 ms, back in 400 ms. */
const ON = project({
  role: "music",
  ducking: {
    enabled: true,
    sources: ["trk_dialogue"],
    reduction_db: -12,
    attack_ms: 50,
    release_ms: 400,
  },
});

/** Dialogue is speaking: the ducker holds Music 9.4 dB down. */
const SPEAKING = {
  t: 0,
  master: {
    peak_db: [-4.1, -4.6],
    rms_db: [-16.2, -16.9],
    true_peak_dbtp: -3.8,
    lufs_momentary: -14.4,
    lufs_short_term: -14.8,
    integrated_lufs: -15.2,
    gr_db: 0,
  } satisfies MasterMeters,
  buses: [
    { track: "trk_dialogue", peak_db: [-5.2, -6.1], rms_db: [-17.3, -18.4], gr_db: 0 },
    { track: "trk_music", peak_db: [-21.3, -22.5], rms_db: [-28.1, -29.4], gr_db: 9.4 },
  ],
};

/** Opens every `<details>` inside before the first paint, as a click on its summary would. */
function Expanded({ children }: { readonly children: ReactNode }) {
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    for (const details of root.current?.querySelectorAll("details") ?? []) details.open = true;
  }, []);
  return (
    <div ref={root} style={{ display: "contents" }}>
      {children}
    </div>
  );
}

const SIZE = { width: "var(--layer-width-lg)", height: "var(--layer-width-lg)" };

/** Neither track ducks: each strip shows its role and a Duck button that is not pressed. */
export const Off = {
  render: () => (
    <EditorStory seed={() => showProject(OFF)} size={SIZE}>
      <FixedMeters frame={SPEAKING}>
        <MixerPanel />
      </FixedMeters>
    </EditorStory>
  ),
};

/**
 * Music ducks under Dialogue: Duck is pressed, its settings are open (Dialogue ticked as the
 * source, the amount, attack and release), and the reduction it applies now reads under them.
 */
export const On = {
  render: () => (
    <EditorStory seed={() => showProject(ON)} size={SIZE}>
      <FixedMeters frame={SPEAKING}>
        <Expanded>
          <MixerPanel />
        </Expanded>
      </FixedMeters>
    </EditorStory>
  ),
};
