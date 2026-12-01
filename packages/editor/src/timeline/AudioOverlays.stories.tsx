// SPDX-License-Identifier: GPL-3.0-or-later
// The audio controls laid over the timeline (WP-2E.05, WP-2E.07): on the real canvas, the selected
// clip's volume line with its keys and its fade-in and fade-out curves and handles, and the badges
// of the clips around it (Normalized, Limited, Preparing voice effect). The overlay takes each
// clip's box from the canvas, as the timeline panel's host does.
import type { ItemId } from "@cutweave/protocol";
import {
  FLICKS_PER_SECOND,
  type MediaLoaders,
  syntheticLoaders,
  TimelineCanvas,
  type TimelineView,
  type ViewState,
  type WaveformPeaks,
} from "@cutweave/timeline";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { type NormalizeNote, normalizeLedger } from "../mixer/normalizeLedger.ts";
import { useDocStore } from "../state/docStore.ts";
import { selectTimelineModel } from "../state/selectors.ts";
import { viewStore } from "../state/viewStore.ts";
import { voiceEffectStore } from "../state/voiceEffectStore.ts";
import { EditorStory, sec, showProject, storyProject } from "../stories/EditorStory.tsx";
import { AudioOverlays } from "./AudioOverlays.tsx";
import type { TimelineHost } from "./host.ts";

export default {
  title: "Editor/Audio on clips",
};

const linear = { kind: "linear" };

const CLIPS = storyProject(
  [
    { id: "med_interview", kind: "video", file: "interview_A.mov", seconds: 40 },
    { id: "med_music", kind: "audio", file: "music_bed.wav", seconds: 90 },
    { id: "med_vo", kind: "audio", file: "voiceover_take3.wav", seconds: 20 },
  ],
  [
    {
      id: "seq_main",
      name: "Launch teaser",
      tracks: [
        {
          id: "trk_video",
          kind: "video",
          name: "Video 1",
          with: { magnetic: true },
          clips: [
            {
              id: "itm_video",
              media: "med_interview",
              start: 0.5,
              duration: 6,
              with: { name: "Interview A", linked_group: "grp_interview" },
            },
          ],
        },
        {
          id: "trk_dialogue",
          kind: "audio",
          name: "Dialogue",
          with: { height: 96 },
          clips: [
            {
              id: "itm_dialogue",
              media: "med_interview",
              start: 0.5,
              duration: 6,
              with: {
                name: "Interview A",
                linked_group: "grp_interview",
                audio: {
                  gain: {
                    keyframes: [
                      { t: sec(0.9), value: -9, interp: linear },
                      { t: sec(1.6), value: 0, interp: linear },
                      { t: sec(4.2), value: 0, interp: linear },
                      { t: sec(4.9), value: -6, interp: linear },
                    ],
                  },
                  pan: 0,
                  fade_in: { duration: sec(0.6), curve: "linear" },
                  fade_out: { duration: sec(1.1), curve: "equal_power" },
                },
              },
            },
          ],
        },
        {
          id: "trk_music",
          kind: "audio",
          name: "Music",
          clips: [
            {
              id: "itm_music",
              media: "med_music",
              start: 0,
              duration: 5.4,
              with: { name: "Music bed", audio: { gain: 4.5, pan: 0 } },
            },
            {
              id: "itm_music_outro",
              media: "med_music",
              start: 5.8,
              duration: 4,
              with: { name: "Music bed, outro", audio: { gain: 6, pan: 0 } },
            },
          ],
        },
        {
          id: "trk_voiceover",
          kind: "audio",
          name: "Voiceover",
          clips: [
            {
              id: "itm_vo",
              media: "med_vo",
              start: 2,
              duration: 4.5,
              with: { name: "Take 3" },
            },
          ],
        },
      ],
    },
  ],
);

/** What `audio.normalize` answered this session: the bed reached -14 LUFS, the outro did not. */
const NORMALIZED: ReadonlyMap<ItemId, NormalizeNote> = new Map([
  ["itm_music" as ItemId, { gainDb: 4.5, target: -14, resulting: -14, limited: false }],
  ["itm_music_outro" as ItemId, { gainDb: 6, target: -14, resulting: -15.2, limited: true }],
]);

const seed = (): void => {
  showProject(CLIPS);
  viewStore.setState({
    selection: [{ kind: "item", id: "itm_dialogue" as ItemId }],
    playhead: sec(3),
    zoom: 100,
  });
  normalizeLedger.setState({ notes: NORMALIZED });
  // The engine is still making the voiceover's effect: the original plays meanwhile.
  voiceEffectStore.getState().apply({ pending: ["itm_vo"] });
};

/** The canvas's view of the seeded state: the same zoom, playhead and selection. */
const VIEW: Partial<ViewState> = {
  pxPerSec: 100,
  scrollX: 0,
  scrollY: 0,
  playhead: sec(3),
  selection: new Set(["itm_dialogue"]),
};

/** Filmstrips and waveforms made before render and served at once, as the canvas stories do. */
const loadMedia = async (): Promise<{ media: MediaLoaders }> => {
  const synthetic = syntheticLoaders();
  const signal = new AbortController().signal;
  const tile = { sourceTime: 0, tileDuration: FLICKS_PER_SECOND, width: 96, height: 54 };
  const picture = await synthetic.filmstripTile?.({ mediaId: "med_interview", ...tile }, signal);
  const peaks = new Map<string, WaveformPeaks>();
  for (const mediaId of ["med_interview", "med_music", "med_vo"]) {
    const found = await synthetic.waveform?.({ mediaId, peaksPerSecond: 200 }, signal);
    if (found) peaks.set(mediaId, found);
  }
  const media: MediaLoaders = {
    // The cache closes what it evicts: hand out copies of the picture made here.
    filmstripTile: async (req) =>
      picture && req.mediaId === "med_interview" ? createImageBitmap(picture) : null,
    waveform: async (req) => peaks.get(req.mediaId) ?? null,
  };
  return { media };
};

type Loaded = { loaded: { media?: MediaLoaders } };

/** The overlay asks its host where a clip is drawn; the canvas's view knows. */
function hostOf(view: TimelineView): TimelineHost {
  const host = { itemRect: (id: string) => view.itemRect(id) };
  return host as unknown as TimelineHost;
}

function TimelineWithAudio({ media }: { readonly media: MediaLoaders | undefined }) {
  const { t } = useTranslation();
  const project = useDocStore((s) => s.project);
  const model = useMemo(() => selectTimelineModel(project), [project]);
  const [view, setView] = useState<TimelineView | null>(null);
  const host = useMemo(() => view && hostOf(view), [view]);
  return (
    <div className="cw-timeline">
      <div className="cw-timeline__body">
        <TimelineCanvas
          className="cw-timeline__canvas"
          aria-label={t("timeline.canvasLabel")}
          model={model}
          viewState={VIEW}
          {...(media && { loaders: media })}
          onView={setView}
        />
        {host === null ? null : <AudioOverlays controller={host} />}
      </div>
    </div>
  );
}

/**
 * The Dialogue clip selected: its volume line rises from -9 dB to 0, holds, and falls to -6 dB
 * through four keys, under a short linear fade in and a longer equal-power fade out, each with
 * its handle. Music bed carries Normalized, its outro Limited, and the voiceover take Preparing
 * voice effect.
 */
export const VolumeFadesAndBadges = {
  loaders: [loadMedia],
  render: (_args: unknown, { loaded }: Loaded) => (
    <EditorStory
      seed={seed}
      size={{ width: "100%", height: "calc(var(--layer-width-sm) + var(--space-12) * 2)" }}
    >
      <TimelineWithAudio media={loaded.media} />
    </EditorStory>
  ),
};
